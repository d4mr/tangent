// Some methods are reserved for future use (tab reordering, etc.)
#![allow(dead_code)]

use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use super::tab::{Tab, TabId};
use super::space::{Space, SpaceId, SpaceIcon, default_spaces};
use super::split::{SplitLayout, SplitDirection, PaneId};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserState {
    /// All tabs across all spaces (keyed by TabId)
    pub tabs: HashMap<TabId, Tab>,
    /// Tab order (for backward compatibility - will be managed per-space)
    pub tab_order: Vec<TabId>,
    /// Currently active tab (global, may be in any space)
    pub active_tab: Option<TabId>,
    /// All spaces (keyed by SpaceId)
    pub spaces: HashMap<SpaceId, Space>,
    /// Space display order
    pub space_order: Vec<SpaceId>,
    /// Currently active space
    pub active_space: Option<SpaceId>,
    /// Split view layout
    #[serde(default)]
    pub layout: SplitLayout,
    /// Currently focused pane
    pub active_pane: Option<PaneId>,
}

impl BrowserState {
    pub fn new() -> Self {
        let layout = SplitLayout::default();
        let active_pane = Some(layout.first_pane().id);
        
        let mut state = Self {
            tabs: HashMap::new(),
            tab_order: Vec::new(),
            active_tab: None,
            spaces: HashMap::new(),
            space_order: Vec::new(),
            active_space: None,
            layout,
            active_pane,
        };
        
        // Create default spaces
        for space in default_spaces() {
            let id = space.id;
            state.spaces.insert(id, space);
            state.space_order.push(id);
        }
        
        // Set first space as active
        if let Some(first_id) = state.space_order.first().copied() {
            state.active_space = Some(first_id);
        }
        
        state
    }
    
    // ========== Space Methods ==========
    
    /// Get the currently active space
    pub fn active_space(&self) -> Option<&Space> {
        self.active_space.and_then(|id| self.spaces.get(&id))
    }
    
    /// Get mutable reference to active space
    pub fn active_space_mut(&mut self) -> Option<&mut Space> {
        self.active_space.and_then(move |id| self.spaces.get_mut(&id))
    }
    
    /// Switch to a different space
    pub fn switch_space(&mut self, space_id: SpaceId) {
        if self.spaces.contains_key(&space_id) {
            self.active_space = Some(space_id);
            
            // Update active tab to the space's active tab
            if let Some(space) = self.spaces.get(&space_id) {
                self.active_tab = space.active_tab;
            }
        }
    }
    
    /// Create a new space with a random icon
    pub fn create_space(&mut self, name: impl Into<String>) -> &Space {
        let space = Space::with_icon(name, SpaceIcon::random());
        let id = space.id;
        self.spaces.insert(id, space);
        self.space_order.push(id);
        self.spaces.get(&id).unwrap()
    }
    
    /// Delete a space (moves tabs to first remaining space)
    pub fn delete_space(&mut self, space_id: SpaceId) {
        // Can't delete if it's the only space
        if self.spaces.len() <= 1 {
            return;
        }
        
        // Find a space to move tabs to
        let target_space_id = self.space_order
            .iter()
            .find(|id| **id != space_id)
            .copied();
        
        if let Some(target_id) = target_space_id {
            // Move all tabs from deleted space to target
            if let Some(deleted_space) = self.spaces.remove(&space_id) {
                if let Some(target_space) = self.spaces.get_mut(&target_id) {
                    for tab_id in deleted_space.tab_ids {
                        target_space.add_tab(tab_id);
                    }
                }
            }
            
            // Remove from order
            self.space_order.retain(|id| *id != space_id);
            
            // Switch active space if needed
            if self.active_space == Some(space_id) {
                self.active_space = Some(target_id);
                if let Some(space) = self.spaces.get(&target_id) {
                    self.active_tab = space.active_tab;
                }
            }
        }
    }
    
    /// Rename a space
    pub fn rename_space(&mut self, space_id: SpaceId, name: impl Into<String>) {
        if let Some(space) = self.spaces.get_mut(&space_id) {
            space.name = name.into();
        }
    }
    
    /// Get all spaces in order
    pub fn spaces_ordered(&self) -> Vec<&Space> {
        self.space_order
            .iter()
            .filter_map(|id| self.spaces.get(id))
            .collect()
    }
    
    // ========== Tab Methods (Space-aware) ==========
    
    /// Create a tab in the current space
    pub fn create_tab(&mut self, url: String) -> Tab {
        let tab = Tab::new(url);
        let id = tab.id;
        
        // Store tab globally
        self.tabs.insert(id, tab.clone());
        self.tab_order.push(id);
        
        // Add to active space
        if let Some(space_id) = self.active_space {
            if let Some(space) = self.spaces.get_mut(&space_id) {
                space.add_tab(id);
            }
        }
        
        tab
    }
    
    /// Create a tab in a specific space
    pub fn create_tab_in_space(&mut self, url: String, space_id: SpaceId) -> Option<Tab> {
        if !self.spaces.contains_key(&space_id) {
            return None;
        }
        
        let tab = Tab::new(url);
        let id = tab.id;
        
        // Store tab globally
        self.tabs.insert(id, tab.clone());
        self.tab_order.push(id);
        
        // Add to specified space
        if let Some(space) = self.spaces.get_mut(&space_id) {
            space.add_tab(id);
        }
        
        Some(tab)
    }
    
    /// Close a tab (removes from its space and global storage)
    pub fn close_tab(&mut self, tab_id: TabId) {
        // Remove from all spaces
        for space in self.spaces.values_mut() {
            space.remove_tab(tab_id);
        }
        
        // Remove from global storage
        self.tabs.remove(&tab_id);
        self.tab_order.retain(|id| *id != tab_id);
        
        // Update active tab if needed
        if self.active_tab == Some(tab_id) {
            // Try to get active tab from current space
            if let Some(space) = self.active_space_mut() {
                self.active_tab = space.active_tab;
            } else {
                self.active_tab = self.tab_order.last().copied();
            }
        }
    }
    
    /// Move a tab to a different space
    pub fn move_tab_to_space(&mut self, tab_id: TabId, target_space_id: SpaceId) {
        if !self.tabs.contains_key(&tab_id) || !self.spaces.contains_key(&target_space_id) {
            return;
        }
        
        // Remove from current spaces
        for space in self.spaces.values_mut() {
            space.remove_tab(tab_id);
        }
        
        // Add to target space
        if let Some(space) = self.spaces.get_mut(&target_space_id) {
            space.add_tab(tab_id);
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
    
    /// Reorder a tab within the current space
    pub fn reorder_tab(&mut self, tab_id: TabId, new_index: usize) {
        // Reorder in global tab_order (backward compatibility)
        if let Some(current_index) = self.tab_order.iter().position(|id| *id == tab_id) {
            self.tab_order.remove(current_index);
            let insert_index = new_index.min(self.tab_order.len());
            self.tab_order.insert(insert_index, tab_id);
        }
        
        // Reorder in current space
        if let Some(space) = self.active_space_mut() {
            space.reorder_tab(tab_id, new_index);
        }
    }

    /// Get all pinned tabs in the current space (in order)
    pub fn pinned_tabs(&self) -> Vec<&Tab> {
        if let Some(space) = self.active_space() {
            space.tab_ids
                .iter()
                .filter_map(|id| self.tabs.get(id))
                .filter(|tab| tab.pinned)
                .collect()
        } else {
            // Fallback to global tab order
            self.tab_order
                .iter()
                .filter_map(|id| self.tabs.get(id))
                .filter(|tab| tab.pinned)
                .collect()
        }
    }

    /// Get all unpinned tabs in the current space (in order)
    pub fn unpinned_tabs(&self) -> Vec<&Tab> {
        if let Some(space) = self.active_space() {
            space.tab_ids
                .iter()
                .filter_map(|id| self.tabs.get(id))
                .filter(|tab| !tab.pinned)
                .collect()
        } else {
            // Fallback to global tab order
            self.tab_order
                .iter()
                .filter_map(|id| self.tabs.get(id))
                .filter(|tab| !tab.pinned)
                .collect()
        }
    }

    /// Toggle pinned state of a tab
    pub fn toggle_pin(&mut self, tab_id: TabId) {
        if let Some(tab) = self.tabs.get_mut(&tab_id) {
            tab.toggle_pinned();
        }
    }
    
    /// Set the active tab (also updates the space's active tab)
    pub fn set_active_tab(&mut self, tab_id: TabId) {
        if self.tabs.contains_key(&tab_id) {
            self.active_tab = Some(tab_id);
            
            // Update the space's active tab
            if let Some(space) = self.active_space_mut() {
                if space.contains_tab(tab_id) {
                    space.set_active_tab(tab_id);
                }
            }
        }
    }
    
    // ========== Split View Methods ==========
    
    /// Split the active pane in the given direction
    pub fn split_active_pane(&mut self, direction: SplitDirection) -> bool {
        if let Some(pane_id) = self.active_pane {
            // Clone the current tab for the new pane, or use None
            let new_tab_id = self.active_tab;
            if self.layout.split_pane(pane_id, direction, new_tab_id) {
                // Focus the new pane (it's the second one after split)
                if let Some(panes) = self.layout.all_panes().last() {
                    self.active_pane = Some(panes.id);
                }
                return true;
            }
        }
        false
    }
    
    /// Split the active pane horizontally (left/right)
    pub fn split_horizontal(&mut self) -> bool {
        self.split_active_pane(SplitDirection::Horizontal)
    }
    
    /// Split the active pane vertically (top/bottom)
    pub fn split_vertical(&mut self) -> bool {
        self.split_active_pane(SplitDirection::Vertical)
    }
    
    /// Close the active pane (if there are multiple panes)
    pub fn close_active_pane(&mut self) -> bool {
        if self.layout.pane_count() <= 1 {
            return false; // Don't close the last pane
        }
        
        if let Some(pane_id) = self.active_pane {
            if self.layout.close_pane(pane_id) {
                // Focus the first remaining pane
                self.active_pane = Some(self.layout.first_pane().id);
                return true;
            }
        }
        false
    }
    
    /// Set the tab for the active pane
    pub fn set_active_pane_tab(&mut self, tab_id: TabId) -> bool {
        if let Some(pane_id) = self.active_pane {
            self.layout.set_pane_tab(pane_id, tab_id)
        } else {
            false
        }
    }
    
    /// Focus a specific pane
    pub fn focus_pane(&mut self, pane_id: PaneId) {
        if self.layout.find_pane(pane_id).is_some() {
            self.active_pane = Some(pane_id);
            
            // Also update active tab based on pane's tab
            if let Some(pane) = self.layout.find_pane(pane_id) {
                if let Some(tab_id) = pane.tab_id {
                    self.active_tab = Some(tab_id);
                }
            }
        }
    }
    
    /// Check if we're in split view
    pub fn is_split(&self) -> bool {
        !self.layout.is_single()
    }
    
    /// Get the number of panes
    pub fn pane_count(&self) -> usize {
        self.layout.pane_count()
    }
}

impl Default for BrowserState {
    fn default() -> Self {
        Self::new()
    }
}
