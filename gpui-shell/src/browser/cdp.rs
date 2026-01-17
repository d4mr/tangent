// Chrome DevTools Protocol (CDP) Client
// This provides the communication layer with Chromium via WebSocket

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, Mutex};
use futures::{SinkExt, StreamExt};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};

/// CDP message sent to the browser
#[derive(Debug, Serialize)]
pub struct CdpRequest {
    pub id: u64,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
}

/// CDP message received from the browser
#[derive(Debug, Deserialize)]
pub struct CdpResponse {
    pub id: Option<u64>,
    pub result: Option<Value>,
    pub error: Option<CdpError>,
    pub method: Option<String>,
    pub params: Option<Value>,
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CdpError {
    pub code: i64,
    pub message: String,
    pub data: Option<String>,
}

/// Screencast frame received from Chromium
#[derive(Debug, Deserialize)]
pub struct ScreencastFrame {
    pub data: String, // base64-encoded image data
    pub metadata: ScreencastMetadata,
    #[serde(rename = "sessionId")]
    pub session_id: i64,
}

#[derive(Debug, Deserialize)]
pub struct ScreencastMetadata {
    #[serde(rename = "offsetTop")]
    pub offset_top: f64,
    #[serde(rename = "pageScaleFactor")]
    pub page_scale_factor: f64,
    #[serde(rename = "deviceWidth")]
    pub device_width: i32,
    #[serde(rename = "deviceHeight")]
    pub device_height: i32,
    #[serde(rename = "scrollOffsetX")]
    pub scroll_offset_x: f64,
    #[serde(rename = "scrollOffsetY")]
    pub scroll_offset_y: f64,
    #[serde(default)]
    pub timestamp: Option<f64>,
}

/// CDP Event subscription
pub type EventHandler = Box<dyn Fn(String, Value) + Send + Sync>;

/// CDP Client for communicating with Chromium via WebSocket
pub struct CdpClient {
    /// WebSocket URL
    ws_url: String,
    /// Next message ID
    next_id: AtomicU64,
    /// Pending requests awaiting responses
    pending_requests: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>>,
    /// Command sender to the WebSocket task
    command_tx: Option<mpsc::Sender<CdpRequest>>,
    /// Event handlers by method name
    event_handlers: Arc<Mutex<HashMap<String, Vec<EventHandler>>>>,
    /// Whether connected
    connected: Arc<Mutex<bool>>,
}

impl CdpClient {
    /// Create a new CDP client for the given WebSocket URL
    pub fn new(ws_url: String) -> Self {
        Self {
            ws_url,
            next_id: AtomicU64::new(1),
            pending_requests: Arc::new(Mutex::new(HashMap::new())),
            command_tx: None,
            event_handlers: Arc::new(Mutex::new(HashMap::new())),
            connected: Arc::new(Mutex::new(false)),
        }
    }

    /// Connect to the browser's DevTools WebSocket endpoint
    pub async fn connect(&mut self) -> Result<(), String> {
        let (ws_stream, _) = connect_async(&self.ws_url)
            .await
            .map_err(|e| format!("Failed to connect to {}: {}", self.ws_url, e))?;

        let (mut write, mut read) = ws_stream.split();

        // Channel for commands to send
        let (command_tx, mut command_rx) = mpsc::channel::<CdpRequest>(100);
        self.command_tx = Some(command_tx);

        let pending = self.pending_requests.clone();
        let handlers = self.event_handlers.clone();
        let connected = self.connected.clone();

        // Mark as connected
        *connected.lock().await = true;

        // Spawn task to handle incoming messages
        tokio::spawn(async move {
            log::debug!("CDP message receive loop started");
            let mut message_count = 0u64;
            while let Some(msg) = read.next().await {
                message_count += 1;
                log::trace!("CDP receive loop: message #{}", message_count);
                match msg {
                    Ok(Message::Text(text)) => {
                        let text_str: &str = &text;
                        log::trace!("CDP raw message ({} bytes): {}...", text_str.len(), &text_str[..text_str.len().min(200)]);
                        match serde_json::from_str::<CdpResponse>(text_str) {
                            Ok(response) => {
                                // Check if this is a response to a request
                                if let Some(id) = response.id {
                                    log::debug!("CDP response for id {}", id);
                                    let mut pending_guard = pending.lock().await;
                                    if let Some(sender) = pending_guard.remove(&id) {
                                        let result = if let Some(error) = response.error {
                                            Err(error)
                                        } else {
                                            Ok(response.result.unwrap_or(Value::Null))
                                        };
                                        let _ = sender.send(result);
                                    }
                                }
                                // Check if this is an event
                                else if let Some(method) = response.method {
                                    log::trace!("CDP event received: {}", method);
                                    let handlers_guard = handlers.lock().await;
                                    if let Some(method_handlers) = handlers_guard.get(&method) {
                                        log::debug!("Found {} handlers for {}", method_handlers.len(), method);
                                        let params = response.params.unwrap_or(Value::Null);
                                        for handler in method_handlers {
                                            handler(method.clone(), params.clone());
                                        }
                                    } else {
                                        log::trace!("No handlers registered for {}", method);
                                    }
                                }
                            }
                            Err(e) => {
                                log::error!("Failed to parse CDP response: {}", e);
                            }
                        }
                    }
                    Ok(Message::Close(_)) => {
                        log::info!("WebSocket closed");
                        break;
                    }
                    Err(e) => {
                        log::error!("WebSocket error: {}", e);
                        break;
                    }
                    _ => {}
                }
            }
            *connected.lock().await = false;
        });

        // Spawn task to send commands
        tokio::spawn(async move {
            while let Some(cmd) = command_rx.recv().await {
                if let Ok(text) = serde_json::to_string(&cmd) {
                    if let Err(e) = write.send(Message::Text(text.into())).await {
                        log::error!("Failed to send command: {}", e);
                    }
                }
            }
        });

        Ok(())
    }

    /// Send a CDP command and wait for a response with timeout
    pub async fn send(&self, method: &str, params: Option<Value>) -> Result<Value, String> {
        self.send_with_timeout(method, params, std::time::Duration::from_secs(10)).await
    }

    /// Send a CDP command and wait for a response with custom timeout
    pub async fn send_with_timeout(&self, method: &str, params: Option<Value>, timeout: std::time::Duration) -> Result<Value, String> {
        let tx = self.command_tx.as_ref()
            .ok_or_else(|| "Not connected".to_string())?;

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (response_tx, response_rx) = oneshot::channel();

        // Register pending request
        {
            let mut pending = self.pending_requests.lock().await;
            pending.insert(id, response_tx);
        }

        // Send the request
        let request = CdpRequest {
            id,
            method: method.to_string(),
            params: params.clone(),
            session_id: None,
        };

        log::debug!("CDP request {} (id={}): {:?}", method, id, params);
        tx.send(request).await.map_err(|e| format!("Failed to send: {}", e))?;

        // Wait for response with timeout
        match tokio::time::timeout(timeout, response_rx).await {
            Ok(Ok(Ok(result))) => {
                log::debug!("CDP response {} (id={}): success", method, id);
                Ok(result)
            },
            Ok(Ok(Err(error))) => {
                log::warn!("CDP error {} (id={}): {} - {}", method, id, error.code, error.message);
                Err(format!("CDP error {}: {}", error.code, error.message))
            },
            Ok(Err(_)) => {
                log::error!("CDP response channel closed for {} (id={})", method, id);
                Err("Response channel closed".to_string())
            },
            Err(_) => {
                // Timeout - clean up pending request
                let mut pending = self.pending_requests.lock().await;
                pending.remove(&id);
                log::warn!("CDP request {} (id={}) timed out after {:?}", method, id, timeout);
                Err(format!("Request '{}' timed out after {:?}", method, timeout))
            }
        }
    }

    /// Subscribe to a CDP event
    pub async fn on_event<F>(&self, method: &str, handler: F)
    where
        F: Fn(String, Value) + Send + Sync + 'static,
    {
        let mut handlers = self.event_handlers.lock().await;
        let entry = handlers.entry(method.to_string()).or_insert_with(Vec::new);
        entry.push(Box::new(handler));
    }

    /// Navigate to a URL
    /// Note: We don't wait for the full navigation to complete (which can take a long time),
    /// we just initiate it. Use Page events to track loading state.
    pub async fn navigate(&self, url: &str) -> Result<(), String> {
        // Use a short timeout - we just need to initiate the navigation
        // The actual page load completes asynchronously
        let result = self.send_with_timeout(
            "Page.navigate", 
            Some(serde_json::json!({ "url": url })),
            std::time::Duration::from_secs(2)
        ).await;
        
        // Ignore timeout - navigation was initiated
        match result {
            Ok(_) => Ok(()),
            Err(e) if e.contains("timed out") => {
                log::debug!("Navigation initiated (response pending): {}", url);
                Ok(())
            },
            Err(e) => Err(e),
        }
    }

    /// Start screencast to receive continuous frames
    pub async fn start_screencast(
        &self,
        format: &str,
        quality: i32,
        max_width: i32,
        max_height: i32,
    ) -> Result<(), String> {
        self.send("Page.startScreencast", Some(serde_json::json!({
            "format": format,
            "quality": quality,
            "maxWidth": max_width,
            "maxHeight": max_height,
            "everyNthFrame": 1
        }))).await?;
        Ok(())
    }

    /// Stop screencast
    pub async fn stop_screencast(&self) -> Result<(), String> {
        self.send("Page.stopScreencast", None).await?;
        Ok(())
    }

    /// Capture a single screenshot (works even when window is not visible)
    /// Note: This may timeout on Content Shell - full Chrome build required for reliable screenshots
    pub async fn capture_screenshot(&self, format: &str, quality: i32) -> Result<String, String> {
        // Use a slightly longer timeout - first screenshot can take a while
        let result = self.send_with_timeout(
            "Page.captureScreenshot", 
            Some(serde_json::json!({
                "format": format,
                "quality": quality
            })),
            std::time::Duration::from_secs(5)
        ).await?;
        
        // Extract the base64-encoded data from the result
        result.get("data")
            .and_then(|d| d.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| "No data in screenshot response".to_string())
    }

    /// Acknowledge a screencast frame
    pub async fn ack_screencast_frame(&self, session_id: i64) -> Result<(), String> {
        self.send("Page.screencastFrameAck", Some(serde_json::json!({
            "sessionId": session_id
        }))).await?;
        Ok(())
    }

    /// Dispatch a mouse event
    pub async fn dispatch_mouse_event(
        &self,
        event_type: &str,
        x: f64,
        y: f64,
        button: Option<&str>,
        click_count: Option<i32>,
    ) -> Result<(), String> {
        let mut params = serde_json::json!({
            "type": event_type,
            "x": x,
            "y": y
        });
        
        if let Some(b) = button {
            params["button"] = serde_json::json!(b);
        }
        if let Some(c) = click_count {
            params["clickCount"] = serde_json::json!(c);
        }
        
        self.send("Input.dispatchMouseEvent", Some(params)).await?;
        Ok(())
    }

    /// Dispatch a keyboard event
    pub async fn dispatch_key_event(
        &self,
        event_type: &str,
        key: Option<&str>,
        text: Option<&str>,
        code: Option<&str>,
    ) -> Result<(), String> {
        let mut params = serde_json::json!({
            "type": event_type
        });
        
        if let Some(k) = key {
            params["key"] = serde_json::json!(k);
        }
        if let Some(t) = text {
            params["text"] = serde_json::json!(t);
        }
        if let Some(c) = code {
            params["code"] = serde_json::json!(c);
        }
        
        self.send("Input.dispatchKeyEvent", Some(params)).await?;
        Ok(())
    }

    /// Enable page events
    pub async fn enable_page(&self) -> Result<(), String> {
        self.send("Page.enable", None).await?;
        Ok(())
    }

    /// Enable runtime for JavaScript execution
    pub async fn enable_runtime(&self) -> Result<(), String> {
        self.send("Runtime.enable", None).await?;
        Ok(())
    }

    /// Check if connected
    pub async fn is_connected(&self) -> bool {
        *self.connected.lock().await
    }

    /// Execute JavaScript in the page context
    pub async fn evaluate(&self, expression: &str) -> Result<Value, String> {
        let result = self.send("Runtime.evaluate", Some(serde_json::json!({
            "expression": expression,
            "returnByValue": true
        }))).await?;
        
        // Extract the result value
        if let Some(exception) = result.get("exceptionDetails") {
            return Err(format!("JavaScript error: {:?}", exception));
        }
        
        result.get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .ok_or_else(|| "No value in evaluation result".to_string())
    }

    /// Get page info (title, URL)
    pub async fn get_page_info(&self) -> Result<(String, String), String> {
        // Get document info
        let result = self.evaluate("JSON.stringify({title: document.title, url: window.location.href})").await?;
        
        if let Some(s) = result.as_str() {
            let info: serde_json::Value = serde_json::from_str(s)
                .map_err(|e| format!("Failed to parse page info: {}", e))?;
            
            let title = info.get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("Untitled")
                .to_string();
            let url = info.get("url")
                .and_then(|u| u.as_str())
                .unwrap_or("about:blank")
                .to_string();
            
            Ok((title, url))
        } else {
            Err("Invalid page info response".to_string())
        }
    }

    /// Bring the page to front (may help with screencast visibility)
    pub async fn bring_to_front(&self) -> Result<(), String> {
        self.send("Page.bringToFront", None).await?;
        Ok(())
    }

    /// Go back in history
    pub async fn go_back(&self) -> Result<(), String> {
        // First get navigation history
        let history = self.send("Page.getNavigationHistory", None).await?;
        let current_index = history.get("currentIndex")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        
        if current_index > 0 {
            let entries = history.get("entries")
                .and_then(|v| v.as_array())
                .ok_or("No history entries")?;
            
            if let Some(entry) = entries.get((current_index - 1) as usize) {
                if let Some(entry_id) = entry.get("id").and_then(|v| v.as_i64()) {
                    self.send("Page.navigateToHistoryEntry", Some(serde_json::json!({
                        "entryId": entry_id
                    }))).await?;
                    return Ok(());
                }
            }
        }
        Err("Cannot go back - at start of history".to_string())
    }

    /// Go forward in history
    pub async fn go_forward(&self) -> Result<(), String> {
        // First get navigation history
        let history = self.send("Page.getNavigationHistory", None).await?;
        let current_index = history.get("currentIndex")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        
        let entries = history.get("entries")
            .and_then(|v| v.as_array())
            .ok_or("No history entries")?;
        
        if (current_index as usize) < entries.len() - 1 {
            if let Some(entry) = entries.get((current_index + 1) as usize) {
                if let Some(entry_id) = entry.get("id").and_then(|v| v.as_i64()) {
                    self.send("Page.navigateToHistoryEntry", Some(serde_json::json!({
                        "entryId": entry_id
                    }))).await?;
                    return Ok(());
                }
            }
        }
        Err("Cannot go forward - at end of history".to_string())
    }

    /// Reload the current page
    pub async fn reload(&self, ignore_cache: bool) -> Result<(), String> {
        self.send("Page.reload", Some(serde_json::json!({
            "ignoreCache": ignore_cache
        }))).await?;
        Ok(())
    }

    /// Set the viewport size
    pub async fn set_viewport(&self, width: i32, height: i32, device_scale_factor: f64) -> Result<(), String> {
        self.send("Emulation.setDeviceMetricsOverride", Some(serde_json::json!({
            "width": width,
            "height": height,
            "deviceScaleFactor": device_scale_factor,
            "mobile": false
        }))).await?;
        Ok(())
    }

    /// Clear the viewport override
    pub async fn clear_viewport(&self) -> Result<(), String> {
        self.send("Emulation.clearDeviceMetricsOverride", None).await?;
        Ok(())
    }
}
