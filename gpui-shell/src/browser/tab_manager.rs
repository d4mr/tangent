// Tab Manager - Coordinates multiple browser tabs via CDP Target API
//
// Each tab corresponds to a Chrome target. The TabManager handles:
// - Creating new tabs (Target.createTarget)
// - Switching between tabs (activate + frame capture switching)
// - Closing tabs (Target.closeTarget)
// - Polling for page info updates per tab

// Some methods and variants are reserved for future use
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex, RwLock};
use uuid::Uuid;

use super::cdp::CdpClient;
use crate::state::tab::TabId;

/// Information about a managed tab
#[derive(Debug, Clone)]
pub struct ManagedTab {
    /// Our internal tab ID (matches state::Tab)
    pub tab_id: TabId,
    /// Chrome target ID
    pub target_id: String,
    /// CDP session ID for this target
    pub session_id: Option<String>,
    /// Current URL
    pub url: String,
    /// Current title
    pub title: String,
    /// Whether this tab is loading
    pub loading: bool,
    /// Favicon URL
    pub favicon_url: Option<String>,
}

/// Events emitted by the tab manager
#[derive(Debug, Clone)]
pub enum TabManagerEvent {
    /// A tab's info has been updated (tab_id, title, url, favicon_url)
    TabUpdated(TabId, String, String, Option<String>),
    /// A tab finished loading
    TabLoaded(TabId),
    /// A tab was closed
    TabClosed(TabId),
    /// Error occurred for a tab
    TabError(TabId, String),
}

/// Manages multiple browser tabs via CDP Target API
pub struct TabManager {
    /// CDP client for browser-level commands
    cdp: Arc<Mutex<Option<CdpClient>>>,
    /// Managed tabs indexed by our TabId
    tabs: Arc<RwLock<HashMap<TabId, ManagedTab>>>,
    /// Mapping from Chrome target_id to our TabId
    target_to_tab: Arc<RwLock<HashMap<String, TabId>>>,
    /// Currently active tab
    active_tab: Arc<RwLock<Option<TabId>>>,
    /// Event sender
    event_tx: mpsc::UnboundedSender<TabManagerEvent>,
    /// Whether the manager is running
    running: Arc<RwLock<bool>>,
}

impl TabManager {
    /// Create a new tab manager
    pub fn new(
        cdp: Arc<Mutex<Option<CdpClient>>>,
        event_tx: mpsc::UnboundedSender<TabManagerEvent>,
    ) -> Self {
        Self {
            cdp,
            tabs: Arc::new(RwLock::new(HashMap::new())),
            target_to_tab: Arc::new(RwLock::new(HashMap::new())),
            active_tab: Arc::new(RwLock::new(None)),
            event_tx,
            running: Arc::new(RwLock::new(false)),
        }
    }

    /// Initialize the tab manager - enable Target domain
    pub async fn initialize(&self) -> Result<(), String> {
        let cdp_guard = self.cdp.lock().await;
        let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
        
        // Enable target discovery
        cdp.enable_target().await?;
        
        *self.running.write().await = true;
        
        log::info!("TabManager initialized");
        Ok(())
    }

    /// Create a new tab with the given URL
    /// Returns the internal TabId
    pub async fn create_tab(&self, url: &str) -> Result<TabId, String> {
        let tab_id = Uuid::new_v4();
        self.create_tab_with_id(tab_id, url).await?;
        Ok(tab_id)
    }

    /// Create a new tab with a specified ID and URL
    /// Used when the UI has already created a tab locally
    pub async fn create_tab_with_id(&self, tab_id: TabId, url: &str) -> Result<(), String> {
        let (target_id, session_id) = {
            let cdp_guard = self.cdp.lock().await;
            let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
            
            // Create a new target (page)
            let target_id = cdp.create_target(url).await?;
            log::info!("Created target {} for tab {}", target_id, tab_id);
            
            // Attach to the target to get a session
            let session_id = cdp.attach_to_target(&target_id).await?;
            log::info!("Attached to target {}, session {}", target_id, session_id);
            
            // Enable Page and Runtime for this session
            cdp.enable_page_session(&session_id).await?;
            cdp.enable_runtime_session(&session_id).await?;
            
            (target_id, session_id)
        };
        
        // Create managed tab entry
        let managed_tab = ManagedTab {
            tab_id,
            target_id: target_id.clone(),
            session_id: Some(session_id),
            url: url.to_string(),
            title: "Loading...".to_string(),
            loading: true,
            favicon_url: None,
        };
        
        // Store tab info
        {
            self.tabs.write().await.insert(tab_id, managed_tab);
            self.target_to_tab.write().await.insert(target_id, tab_id);
        }
        
        log::info!("Tab {} created successfully", tab_id);
        Ok(())
    }

    /// Close a tab
    pub async fn close_tab(&self, tab_id: TabId) -> Result<(), String> {
        let target_id = {
            let tabs = self.tabs.read().await;
            tabs.get(&tab_id)
                .map(|t| t.target_id.clone())
                .ok_or("Tab not found")?
        };
        
        {
            let cdp_guard = self.cdp.lock().await;
            let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
            cdp.close_target(&target_id).await?;
        }
        
        // Remove from our tracking
        {
            self.tabs.write().await.remove(&tab_id);
            self.target_to_tab.write().await.remove(&target_id);
        }
        
        // Clear active tab if it was this one
        {
            let mut active = self.active_tab.write().await;
            if *active == Some(tab_id) {
                *active = None;
            }
        }
        
        let _ = self.event_tx.send(TabManagerEvent::TabClosed(tab_id));
        log::info!("Tab {} closed", tab_id);
        Ok(())
    }

    /// Switch to a tab (activate it in Chrome)
    pub async fn switch_to_tab(&self, tab_id: TabId) -> Result<(), String> {
        let target_id = {
            let tabs = self.tabs.read().await;
            tabs.get(&tab_id)
                .map(|t| t.target_id.clone())
                .ok_or("Tab not found")?
        };
        
        {
            let cdp_guard = self.cdp.lock().await;
            let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
            cdp.activate_target(&target_id).await?;
        }
        
        *self.active_tab.write().await = Some(tab_id);
        log::info!("Switched to tab {}", tab_id);
        Ok(())
    }

    /// Navigate a tab to a URL
    pub async fn navigate(&self, tab_id: TabId, url: &str) -> Result<(), String> {
        let session_id = {
            let tabs = self.tabs.read().await;
            tabs.get(&tab_id)
                .and_then(|t| t.session_id.clone())
                .ok_or("Tab not found or not attached")?
        };
        
        {
            let cdp_guard = self.cdp.lock().await;
            let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
            cdp.navigate_session(&session_id, url).await?;
        }
        
        // Update URL in our tracking
        {
            let mut tabs = self.tabs.write().await;
            if let Some(tab) = tabs.get_mut(&tab_id) {
                tab.url = url.to_string();
                tab.loading = true;
            }
        }
        
        log::info!("Tab {} navigating to {}", tab_id, url);
        Ok(())
    }

    /// Go back in a tab's history
    pub async fn go_back(&self, tab_id: TabId) -> Result<(), String> {
        let session_id = {
            let tabs = self.tabs.read().await;
            tabs.get(&tab_id)
                .and_then(|t| t.session_id.clone())
                .ok_or("Tab not found or not attached")?
        };
        
        let cdp_guard = self.cdp.lock().await;
        let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
        cdp.go_back_session(&session_id).await
    }

    /// Go forward in a tab's history
    pub async fn go_forward(&self, tab_id: TabId) -> Result<(), String> {
        let session_id = {
            let tabs = self.tabs.read().await;
            tabs.get(&tab_id)
                .and_then(|t| t.session_id.clone())
                .ok_or("Tab not found or not attached")?
        };
        
        let cdp_guard = self.cdp.lock().await;
        let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
        cdp.go_forward_session(&session_id).await
    }

    /// Reload a tab
    pub async fn reload(&self, tab_id: TabId, ignore_cache: bool) -> Result<(), String> {
        let session_id = {
            let tabs = self.tabs.read().await;
            tabs.get(&tab_id)
                .and_then(|t| t.session_id.clone())
                .ok_or("Tab not found or not attached")?
        };
        
        let cdp_guard = self.cdp.lock().await;
        let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
        cdp.reload_session(&session_id, ignore_cache).await
    }

    /// Get info about a tab
    pub async fn get_tab_info(&self, tab_id: TabId) -> Option<(String, String)> {
        let tabs = self.tabs.read().await;
        tabs.get(&tab_id)
            .map(|t| (t.title.clone(), t.url.clone()))
    }

    /// Get the currently active tab ID
    pub async fn active_tab(&self) -> Option<TabId> {
        *self.active_tab.read().await
    }

    /// Get all tab IDs
    pub async fn tab_ids(&self) -> Vec<TabId> {
        self.tabs.read().await.keys().copied().collect()
    }

    /// Get session ID for a tab (for external use like window capture)
    pub async fn get_session_id(&self, tab_id: TabId) -> Option<String> {
        let tabs = self.tabs.read().await;
        tabs.get(&tab_id).and_then(|t| t.session_id.clone())
    }

    /// Get target ID for a tab
    pub async fn get_target_id(&self, tab_id: TabId) -> Option<String> {
        let tabs = self.tabs.read().await;
        tabs.get(&tab_id).map(|t| t.target_id.clone())
    }

    /// Start polling for page info updates on all tabs
    pub fn start_page_info_polling(&self) {
        let cdp = self.cdp.clone();
        let tabs = self.tabs.clone();
        let event_tx = self.event_tx.clone();
        let running = self.running.clone();
        
        tokio::spawn(async move {
            log::info!("TabManager page info polling started");
            let interval = tokio::time::Duration::from_millis(500);
            
            while *running.read().await {
                tokio::time::sleep(interval).await;
                
                // Get snapshot of tabs to poll
                let tabs_snapshot: Vec<(TabId, String)> = {
                    tabs.read().await
                        .iter()
                        .filter_map(|(id, tab)| {
                            tab.session_id.as_ref().map(|s| (*id, s.clone()))
                        })
                        .collect()
                };
                
                for (tab_id, session_id) in tabs_snapshot {
                    // Get page info with favicon from this session
                    let page_info = {
                        let cdp_guard = cdp.lock().await;
                        if let Some(client) = cdp_guard.as_ref() {
                            Some(client.get_page_info_with_favicon_session(&session_id).await)
                        } else {
                            None
                        }
                    };
                    
                    if let Some(Ok((title, url, favicon))) = page_info {
                        // Check if changed
                        let changed = {
                            let tabs_guard = tabs.read().await;
                            if let Some(tab) = tabs_guard.get(&tab_id) {
                                tab.title != title || tab.url != url || tab.favicon_url != favicon
                            } else {
                                false
                            }
                        };
                        
                        if changed {
                            // Update our state
                            {
                                let mut tabs_guard = tabs.write().await;
                                if let Some(tab) = tabs_guard.get_mut(&tab_id) {
                                    tab.title = title.clone();
                                    tab.url = url.clone();
                                    tab.favicon_url = favicon.clone();
                                    tab.loading = false;
                                }
                            }
                            
                            // Notify UI
                            let _ = event_tx.send(TabManagerEvent::TabUpdated(tab_id, title, url, favicon));
                        }
                    }
                }
            }
            log::info!("TabManager page info polling stopped");
        });
    }

    /// Stop the tab manager
    pub async fn shutdown(&self) {
        *self.running.write().await = false;
        
        // Close all tabs
        let tab_ids: Vec<TabId> = self.tabs.read().await.keys().copied().collect();
        for tab_id in tab_ids {
            let _ = self.close_tab(tab_id).await;
        }
        
        log::info!("TabManager shutdown");
    }

    /// Register an existing tab (for initial page when Chrome launches)
    /// This is used to adopt the first tab that Chrome creates automatically
    pub async fn register_existing_tab(
        &self,
        tab_id: TabId,
        target_id: String,
        session_id: String,
        url: String,
        title: String,
    ) -> Result<(), String> {
        // Enable Page and Runtime for this session
        {
            let cdp_guard = self.cdp.lock().await;
            let cdp = cdp_guard.as_ref().ok_or("Not connected")?;
            cdp.enable_page_session(&session_id).await?;
            cdp.enable_runtime_session(&session_id).await?;
        }
        
        let managed_tab = ManagedTab {
            tab_id,
            target_id: target_id.clone(),
            session_id: Some(session_id),
            url,
            title,
            loading: false,
            favicon_url: None, // Will be fetched by polling
        };
        
        self.tabs.write().await.insert(tab_id, managed_tab);
        self.target_to_tab.write().await.insert(target_id, tab_id);
        *self.active_tab.write().await = Some(tab_id);
        
        log::info!("Registered existing tab {}", tab_id);
        Ok(())
    }
}
