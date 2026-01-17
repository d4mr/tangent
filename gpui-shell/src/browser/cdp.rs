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

    /// Send a CDP command and wait for a response
    pub async fn send(&self, method: &str, params: Option<Value>) -> Result<Value, String> {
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
            params,
            session_id: None,
        };

        tx.send(request).await.map_err(|e| format!("Failed to send: {}", e))?;

        // Wait for response
        match response_rx.await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(format!("CDP error {}: {}", error.code, error.message)),
            Err(_) => Err("Response channel closed".to_string()),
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
    pub async fn navigate(&self, url: &str) -> Result<(), String> {
        self.send("Page.navigate", Some(serde_json::json!({
            "url": url
        }))).await?;
        Ok(())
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
    pub async fn capture_screenshot(&self, format: &str, quality: i32) -> Result<String, String> {
        let result = self.send("Page.captureScreenshot", Some(serde_json::json!({
            "format": format,
            "quality": quality,
            "fromSurface": true,
            "captureBeyondViewport": false
        }))).await?;
        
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
}
