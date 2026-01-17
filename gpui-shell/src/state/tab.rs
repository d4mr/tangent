// Some methods are reserved for future use (direct setters, etc.)
#![allow(dead_code)]

use uuid::Uuid;
use serde::{Deserialize, Serialize};

pub type TabId = Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Favicon URL (if available)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favicon_url: Option<String>,
    /// Whether this tab is pinned (appears in pinned section)
    #[serde(default)]
    pub pinned: bool,
}

impl Tab {
    pub fn new(url: String) -> Self {
        let title = Self::title_from_url(&url);
        Self {
            id: Uuid::new_v4(),
            url,
            title,
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            favicon_url: None,
            pinned: false,
        }
    }

    /// Toggle the pinned state of this tab
    pub fn toggle_pinned(&mut self) {
        self.pinned = !self.pinned;
    }
    
    fn title_from_url(url: &str) -> String {
        if url == "about:blank" {
            return "New Tab".to_string();
        }
        
        // Extract domain as title placeholder
        url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_string()))
            .unwrap_or_else(|| url.to_string())
    }
    
    pub fn set_title(&mut self, title: String) {
        self.title = title;
    }
    
    pub fn set_url(&mut self, url: String) {
        self.url = url;
    }
    
    pub fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
    }
}
