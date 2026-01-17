// Chromium Browser Process Management
// Handles spawning Chromium and establishing CDP connection

// Some methods are reserved for future use (direct navigation, screencast, etc.)
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::time::{sleep, Duration};

use super::cdp::CdpClient;

/// Configuration for launching Chromium
pub struct ChromiumConfig {
    /// Path to Chromium executable
    pub chromium_path: PathBuf,
    /// Remote debugging port
    pub debugging_port: u16,
    /// Initial URL to load
    pub initial_url: String,
    /// Window width
    pub width: u32,
    /// Window height
    pub height: u32,
    /// Whether to run headless
    pub headless: bool,
}

impl Default for ChromiumConfig {
    fn default() -> Self {
        let project_root = std::env::current_dir().unwrap_or_default();
        
        // Use Content Shell for now - it has better network support than
        // full Chrome in single-process mode on macOS
        let content_shell_path = project_root
            .join("chromium/src/out/Tangent/Content Shell.app/Contents/MacOS/Content Shell");
        
        // Full Chrome path (for reference - has network issues in single-process mode)
        let chrome_path = project_root
            .join("chromium/src/out/Tangent/Chromium.app/Contents/MacOS/Chromium");
        
        let chromium_path = if content_shell_path.exists() {
            log::info!("Using Content Shell");
            content_shell_path
        } else if chrome_path.exists() {
            log::warn!("Content Shell not found, using full Chrome (may have network issues)");
            log::warn!("Build Content Shell for better compatibility: ./scripts/build-chromium.sh content_shell");
            chrome_path
        } else {
            // Default to Content Shell path even if not found (will error later)
            content_shell_path
        };

        Self {
            chromium_path,
            debugging_port: 9222,
            initial_url: "about:blank".to_string(),
            width: 1280,
            height: 720,
            // Content Shell doesn't support headless mode properly
            // We'll use the visible window for now
            headless: false,
        }
    }
}

/// Manages a Chromium browser instance
pub struct ChromiumBrowser {
    /// Configuration
    config: ChromiumConfig,
    /// Child process handle
    process: Option<Child>,
    /// CDP client for communication
    cdp: Arc<Mutex<Option<CdpClient>>>,
    /// Frame callback
    frame_callback: Option<Arc<dyn Fn(Vec<u8>, u32, u32) + Send + Sync>>,
}

impl ChromiumBrowser {
    /// Create a new ChromiumBrowser with the given configuration
    pub fn new(config: ChromiumConfig) -> Self {
        Self {
            config,
            process: None,
            cdp: Arc::new(Mutex::new(None)),
            frame_callback: None,
        }
    }

    /// Set callback for receiving rendered frames
    pub fn on_frame<F>(&mut self, callback: F)
    where
        F: Fn(Vec<u8>, u32, u32) + Send + Sync + 'static,
    {
        self.frame_callback = Some(Arc::new(callback));
    }

    /// Launch the Chromium process
    pub async fn launch(&mut self) -> Result<(), String> {
        if !self.config.chromium_path.exists() {
            return Err(format!(
                "Chromium not found at: {:?}. Run ./scripts/build-chromium.sh first",
                self.config.chromium_path
            ));
        }

        log::info!("Launching Chromium from {:?}", self.config.chromium_path);

        let mut cmd = Command::new(&self.config.chromium_path);
        
        // Determine if we're using full Chrome (not Content Shell)
        let is_full_chrome = self.config.chromium_path
            .to_string_lossy()
            .contains("Chromium.app");
        
        // Common arguments
        cmd.arg(format!("--remote-debugging-port={}", self.config.debugging_port))
           .arg("--no-sandbox")  // Required for Content Shell
           .arg("--no-first-run")
           .arg("--no-default-browser-check")
           .arg(format!("--window-size={},{}", self.config.width, self.config.height));
        
        // IMPORTANT: Full Chrome requires --single-process mode for remote debugging
        // to work properly on macOS. Without this, the browser process blocks during
        // initialization before the DevTools server can start.
        // However, single-process mode has network issues (AIA cert errors).
        // Content Shell doesn't need --single-process and works better.
        if is_full_chrome {
            log::info!("Using --single-process mode for full Chrome (required for remote debugging on macOS)");
            log::warn!("Note: Full Chrome in single-process mode may have network issues");
            cmd.arg("--single-process");
        }

        // Headless mode
        if self.config.headless {
            cmd.arg("--headless=new");
        }

        // Initial URL
        cmd.arg(&self.config.initial_url);

        // Redirect stdio
        cmd.stdout(Stdio::piped())
           .stderr(Stdio::piped());

        // Spawn the process
        let child = cmd.spawn()
            .map_err(|e| format!("Failed to launch Chromium: {}", e))?;

        self.process = Some(child);

        // Wait a bit for Chromium to start
        sleep(Duration::from_millis(500)).await;

        // Connect to DevTools
        self.connect().await?;

        Ok(())
    }

    /// Connect to the browser's DevTools endpoint
    async fn connect(&mut self) -> Result<(), String> {
        // Retry connection with exponential backoff
        let mut delay = Duration::from_millis(100);
        let max_retries = 10;

        for attempt in 0..max_retries {
            log::debug!("CDP connection attempt {}", attempt + 1);

            // Try to get the WebSocket debugger URL from the JSON endpoint
            match self.get_websocket_url().await {
                Ok(actual_ws_url) => {
                    let mut client = CdpClient::new(actual_ws_url);
                    match client.connect().await {
                        Ok(()) => {
                            log::info!("Connected to Chromium DevTools");
                            
                            // Enable required domains
                            client.enable_page().await?;
                            client.enable_runtime().await?;
                            
                            // Bring page to front and set viewport
                            // This may help with screenshot capture
                            if let Err(e) = client.bring_to_front().await {
                                log::debug!("Could not bring page to front: {}", e);
                            }
                            
                            if let Err(e) = client.set_viewport(
                                self.config.width as i32, 
                                self.config.height as i32, 
                                1.0
                            ).await {
                                log::debug!("Could not set viewport: {}", e);
                            }

                            // Set up screencast frame handler
                            self.setup_screencast_handler(&client).await;

                            *self.cdp.lock().await = Some(client);
                            return Ok(());
                        }
                        Err(e) => {
                            log::debug!("Connection failed: {}", e);
                        }
                    }
                }
                Err(e) => {
                    log::debug!("Failed to get WebSocket URL: {}", e);
                }
            }

            sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(2));
        }

        Err("Failed to connect to Chromium DevTools after multiple attempts".to_string())
    }

    /// Get the WebSocket URL from the JSON endpoint
    async fn get_websocket_url(&self) -> Result<String, String> {
        let list_url = format!(
            "http://localhost:{}/json/list",
            self.config.debugging_port
        );

        // Fetch the list of available pages/targets
        let response = reqwest::get(&list_url)
            .await
            .map_err(|e| format!("Failed to fetch targets: {}", e))?;

        let targets: Vec<serde_json::Value> = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse targets JSON: {}", e))?;

        // Find a page target (not background page, service worker, etc.)
        for target in &targets {
            if let Some(target_type) = target.get("type").and_then(|v| v.as_str()) {
                if target_type == "page" {
                    if let Some(ws_url) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                        log::info!("Found page target with WebSocket URL: {}", ws_url);
                        return Ok(ws_url.to_string());
                    }
                }
            }
        }

        // If no page found, try the browser endpoint
        let version_url = format!(
            "http://localhost:{}/json/version",
            self.config.debugging_port
        );
        
        let response = reqwest::get(&version_url)
            .await
            .map_err(|e| format!("Failed to fetch version: {}", e))?;

        let version: serde_json::Value = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse version JSON: {}", e))?;

        if let Some(ws_url) = version.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
            log::info!("Using browser WebSocket URL: {}", ws_url);
            return Ok(ws_url.to_string());
        }

        Err("No WebSocket debugger URL found".to_string())
    }

    /// Set up handler for screencast frames
    async fn setup_screencast_handler(&self, client: &CdpClient) {
        let frame_callback = self.frame_callback.clone();
        let cdp = self.cdp.clone();

        client.on_event("Page.screencastFrame", move |_method, params| {
            log::debug!("Received screencast frame event");
            if let Some(ref callback) = frame_callback {
                // Parse the frame data
                match serde_json::from_value::<super::cdp::ScreencastFrame>(params.clone()) {
                    Ok(frame) => {
                        log::debug!("Parsed frame: {}x{}", frame.metadata.device_width, frame.metadata.device_height);
                        // Decode base64 image
                        match base64::Engine::decode(
                            &base64::engine::general_purpose::STANDARD,
                            &frame.data
                        ) {
                            Ok(image_data) => {
                                let width = frame.metadata.device_width as u32;
                                let height = frame.metadata.device_height as u32;
                                log::debug!("Decoded base64 image: {} bytes", image_data.len());
                                
                                callback(image_data, width, height);

                                // Acknowledge the frame (fire and forget)
                                let cdp_clone = cdp.clone();
                                let session_id = frame.session_id;
                                tokio::spawn(async move {
                                    if let Some(client) = cdp_clone.lock().await.as_ref() {
                                        let _ = client.ack_screencast_frame(session_id).await;
                                    }
                                });
                            }
                            Err(e) => {
                                log::error!("Failed to decode base64: {}", e);
                            }
                        }
                    }
                    Err(e) => {
                        log::error!("Failed to parse frame: {}", e);
                    }
                }
            } else {
                log::warn!("No frame callback set");
            }
        }).await;
    }

    /// Navigate to a URL
    pub async fn navigate(&self, url: &str) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.navigate(url).await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Go back in history
    pub async fn go_back(&self) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.go_back().await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Go forward in history
    pub async fn go_forward(&self) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.go_forward().await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Reload the current page
    pub async fn reload(&self, ignore_cache: bool) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.reload(ignore_cache).await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Start screencast for continuous frame capture
    pub async fn start_screencast(&self) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.start_screencast(
                "jpeg",
                80,
                self.config.width as i32,
                self.config.height as i32,
            ).await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Stop screencast
    pub async fn stop_screencast(&self) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.stop_screencast().await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Send a mouse event
    pub async fn send_mouse_event(
        &self,
        event_type: &str,
        x: f64,
        y: f64,
        button: Option<&str>,
        click_count: Option<i32>,
    ) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.dispatch_mouse_event(event_type, x, y, button, click_count).await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Send a keyboard event
    pub async fn send_key_event(
        &self,
        event_type: &str,
        key: Option<&str>,
        text: Option<&str>,
        code: Option<&str>,
    ) -> Result<(), String> {
        let cdp = self.cdp.lock().await;
        if let Some(client) = cdp.as_ref() {
            client.dispatch_key_event(event_type, key, text, code).await
        } else {
            Err("Not connected to browser".to_string())
        }
    }

    /// Check if browser is running and connected
    pub async fn is_connected(&self) -> bool {
        if let Some(client) = self.cdp.lock().await.as_ref() {
            client.is_connected().await
        } else {
            false
        }
    }

    /// Get the process ID of the browser
    pub fn pid(&self) -> Option<u32> {
        self.process.as_ref().map(|p| p.id())
    }

    /// Start polling for screenshots (alternative to screencast)
    /// Note: Content Shell has limited screenshot support - may timeout
    pub async fn start_screenshot_polling(&self, interval_ms: u64) {
        let cdp = self.cdp.clone();
        let frame_callback = self.frame_callback.clone();
        let width = self.config.width;
        let height = self.config.height;

        tokio::spawn(async move {
            log::info!("Screenshot polling loop started (interval={}ms)", interval_ms);
            let interval = tokio::time::Duration::from_millis(interval_ms);
            let mut consecutive_failures = 0u32;
            let max_failures = 5;
            
            loop {
                tokio::time::sleep(interval).await;
                
                // Capture screenshot result and release lock before processing
                let capture_result = {
                    let cdp_guard = cdp.lock().await;
                    if let Some(client) = cdp_guard.as_ref() {
                        Some(client.capture_screenshot("jpeg", 80).await)
                    } else {
                        None
                    }
                };
                
                match capture_result {
                    Some(Ok(base64_data)) => {
                        consecutive_failures = 0;
                        log::debug!("Screenshot captured: {} bytes base64", base64_data.len());
                        if let Some(ref callback) = frame_callback {
                            match base64::Engine::decode(
                                &base64::engine::general_purpose::STANDARD,
                                &base64_data
                            ) {
                                Ok(image_data) => {
                                    callback(image_data, width, height);
                                }
                                Err(e) => {
                                    log::error!("Failed to decode screenshot base64: {}", e);
                                }
                            }
                        }
                    }
                    Some(Err(e)) => {
                        consecutive_failures += 1;
                        if consecutive_failures == 1 {
                            log::warn!("Screenshot capture failed: {}. Content Shell may not support Page.captureScreenshot reliably.", e);
                            log::warn!("Consider building full Chrome: ./scripts/build-chromium.sh chrome");
                        } else if consecutive_failures <= max_failures {
                            log::debug!("Screenshot capture failed ({}/{}): {}", consecutive_failures, max_failures, e);
                        }
                        
                        if consecutive_failures >= max_failures {
                            log::error!("Screenshot polling disabled after {} consecutive failures", max_failures);
                            log::error!("Page.captureScreenshot is not working with Content Shell.");
                            log::error!("To enable frame capture, build full Chrome: ./scripts/build-chromium.sh chrome");
                            break;
                        }
                    }
                    None => {
                        log::warn!("No CDP client available for screenshot polling");
                        break;
                    }
                }
            }
        });
    }

    /// Start polling for page info (title, URL)
    /// This provides UI feedback even when screenshot capture doesn't work
    pub async fn start_page_info_polling<F>(&self, sender: tokio::sync::mpsc::UnboundedSender<F>)
    where
        F: From<(String, String)> + Send + 'static,
    {
        let cdp = self.cdp.clone();
        
        tokio::spawn(async move {
            log::info!("Page info polling loop started");
            let interval = tokio::time::Duration::from_millis(500);
            let mut last_title = String::new();
            let mut last_url = String::new();
            
            loop {
                tokio::time::sleep(interval).await;
                
                let page_info = {
                    let cdp_guard = cdp.lock().await;
                    if let Some(client) = cdp_guard.as_ref() {
                        Some(client.get_page_info().await)
                    } else {
                        None
                    }
                };
                
                match page_info {
                    Some(Ok((title, url))) => {
                        // Only send if changed
                        if title != last_title || url != last_url {
                            last_title = title.clone();
                            last_url = url.clone();
                            let _ = sender.send((title, url).into());
                        }
                    }
                    Some(Err(e)) => {
                        log::debug!("Failed to get page info: {}", e);
                    }
                    None => {
                        log::warn!("No CDP client available for page info polling");
                        break;
                    }
                }
            }
        });
    }

    /// Shutdown the browser
    pub fn shutdown(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    pub fn cdp_client(&self) -> Arc<Mutex<Option<CdpClient>>> {
        self.cdp.clone()
    }

    /// Get the initial page target info (for registering with TabManager)
    pub async fn get_initial_target(&self) -> Result<(String, String, String, String), String> {
        let cdp_guard = self.cdp.lock().await;
        let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
        
        // Get page info
        let (title, url) = cdp.get_page_info().await?;
        
        // Get targets to find our page
        let targets = cdp.get_targets().await?;
        
        // Find the page target
        for target in targets {
            if target.target_type == "page" {
                // Attach to get a session ID
                let session_id = cdp.attach_to_target(&target.target_id).await?;
                return Ok((target.target_id, session_id, title, url));
            }
        }
        
        Err("No page target found".to_string())
    }
}

impl Drop for ChromiumBrowser {
    fn drop(&mut self) {
        self.shutdown();
    }
}
