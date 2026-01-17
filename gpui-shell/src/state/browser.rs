// Some methods are reserved for future use (tab reordering, etc.)
#![allow(dead_code)]

use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use super::tab::{Tab, TabId};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserState {
    pub tabs: HashMap<TabId, Tab>,
    pub tab_order: Vec<TabId>,
    pub active_tab: Option<TabId>,
}

impl BrowserState {
    pub fn new() -> Self {
        Self {
            tabs: HashMap::new(),
            tab_order: Vec::new(),
            active_tab: None,
        }
    }
    
    pub fn create_tab(&mut self, url: String) -> Tab {
        let tab = Tab::new(url);
        let id = tab.id;
        self.tabs.insert(id, tab.clone());
        self.tab_order.push(id);
        tab
    }
    
    pub fn close_tab(&mut self, tab_id: TabId) {
        self.tabs.remove(&tab_id);
        self.tab_order.retain(|id| *id != tab_id);
        
        // Update active tab if needed
        if self.active_tab == Some(tab_id) {
            self.active_tab = self.tab_order.last().copied();
        }
    }
    
    pub fn get_tab(&self, tab_id: TabId) -> Option<&Tab> {
        self.tabs.get(&tab_id)
    }
    
    pub fn get_tab_mut(&mut self, tab_id: TabId) -> Option<&mut Tab> {
        self.tabs.get_mut(&tab_id)
    }
    
    pub fn active_tab(&self) -> Option<&Tab> {
        self.active_tab.and_then(|id| self.tabs.get(&id))
    }
    
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }
    
    pub fn reorder_tab(&mut self, tab_id: TabId, new_index: usize) {
        if let Some(current_index) = self.tab_order.iter().position(|id| *id == tab_id) {
            self.tab_order.remove(current_index);
            let insert_index = new_index.min(self.tab_order.len());
            self.tab_order.insert(insert_index, tab_id);
        }
    }

    /// Get all pinned tabs in order
    pub fn pinned_tabs(&self) -> Vec<&Tab> {
        self.tab_order
            .iter()
            .filter_map(|id| self.tabs.get(id))
            .filter(|tab| tab.pinned)
            .collect()
    }

    /// Get all unpinned tabs in order
    pub fn unpinned_tabs(&self) -> Vec<&Tab> {
        self.tab_order
            .iter()
            .filter_map(|id| self.tabs.get(id))
            .filter(|tab| !tab.pinned)
            .collect()
    }

    /// Toggle pinned state of a tab
    pub fn toggle_pin(&mut self, tab_id: TabId) {
        if let Some(tab) = self.tabs.get_mut(&tab_id) {
            tab.toggle_pinned();
        }
    }
}

impl Default for BrowserState {
    fn default() -> Self {
        Self::new()
    }
}
