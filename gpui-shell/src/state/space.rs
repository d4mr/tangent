#![allow(dead_code)]

use uuid::Uuid;
use serde::{Deserialize, Serialize};
use super::tab::TabId;
use rand::seq::SliceRandom;

pub type SpaceId = Uuid;

/// Icon for a space - can be an emoji or a system icon
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SpaceIcon {
    /// An emoji character
    Emoji(String),
    /// A system SF Symbol name (macOS)
    Symbol(String),
}

impl Default for SpaceIcon {
    fn default() -> Self {
        SpaceIcon::Emoji("🌐".to_string())
    }
}

impl SpaceIcon {
    /// Generate a random emoji icon from a curated list
    pub fn random() -> Self {
        // Curated list of emojis good for workspace icons
        const SPACE_EMOJIS: &[&str] = &[
            // Nature & Places
            "🌍", "🌎", "🌏", "🌐", "🏔️", "🌋", "🏕️", "🏖️", "🏜️", "🏝️",
            // Objects & Symbols  
            "💼", "📁", "📂", "📚", "📖", "📝", "✏️", "🖊️", "🔬", "🔭",
            "💡", "🎯", "🎨", "🎬", "🎮", "🎵", "🎸", "🎹", "🏆", "🥇",
            // Tech & Science
            "💻", "🖥️", "📱", "⌨️", "🔧", "⚙️", "🛠️", "🔩", "💾", "📀",
            // Abstract & Shapes
            "⭐", "🌟", "✨", "💫", "🔥", "⚡", "❄️", "🌈", "☀️", "🌙",
            // Plants & Animals
            "🌱", "🌿", "🍀", "🌸", "🌺", "🌻", "🌴", "🌵", "🐱", "🐶",
            "🦋", "🐝", "🦉", "🦊", "🐺", "🦁", "🐯", "🐻", "🐼", "🐨",
            // Food (fun)
            "☕", "🍵", "🧋", "🍺", "🍷", "🍕", "🍔", "🌮", "🍜", "🍣",
            // Hearts & Emotions
            "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍", "💖", "💝",
            // Misc fun
            "🚀", "🛸", "🎈", "🎁", "🎀", "🏠", "🏢", "🏰", "🗼", "🗽",
        ];
        
        let emoji = SPACE_EMOJIS
            .choose(&mut rand::thread_rng())
            .unwrap_or(&"🌐");
        
        SpaceIcon::Emoji(emoji.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Space {
    pub id: SpaceId,
    pub name: String,
    pub icon: SpaceIcon,
    /// Tab IDs in this space (in order)
    pub tab_ids: Vec<TabId>,
    /// Currently active tab within this space
    pub active_tab: Option<TabId>,
}

impl Space {
    /// Create a new space with given name
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            icon: SpaceIcon::default(),
            tab_ids: Vec::new(),
            active_tab: None,
        }
    }

    /// Create a new space with custom icon
    pub fn with_icon(name: impl Into<String>, icon: SpaceIcon) -> Self {
        let mut space = Self::new(name);
        space.icon = icon;
        space
    }

    /// Add a tab to this space
    pub fn add_tab(&mut self, tab_id: TabId) {
        if !self.tab_ids.contains(&tab_id) {
            self.tab_ids.push(tab_id);
            // Set as active if this is the first tab
            if self.active_tab.is_none() {
                self.active_tab = Some(tab_id);
            }
        }
    }

    /// Remove a tab from this space
    pub fn remove_tab(&mut self, tab_id: TabId) {
        self.tab_ids.retain(|id| *id != tab_id);
        
        // Update active tab if removed
        if self.active_tab == Some(tab_id) {
            self.active_tab = self.tab_ids.last().copied();
        }
    }

    /// Check if this space contains a tab
    pub fn contains_tab(&self, tab_id: TabId) -> bool {
        self.tab_ids.contains(&tab_id)
    }

    /// Get the number of tabs in this space
    pub fn tab_count(&self) -> usize {
        self.tab_ids.len()
    }

    /// Reorder a tab within this space
    pub fn reorder_tab(&mut self, tab_id: TabId, new_index: usize) {
        if let Some(current_index) = self.tab_ids.iter().position(|id| *id == tab_id) {
            self.tab_ids.remove(current_index);
            let insert_index = new_index.min(self.tab_ids.len());
            self.tab_ids.insert(insert_index, tab_id);
        }
    }

    /// Set the active tab
    pub fn set_active_tab(&mut self, tab_id: TabId) {
        if self.tab_ids.contains(&tab_id) {
            self.active_tab = Some(tab_id);
        }
    }
}

/// Default spaces that are created for new users
pub fn default_spaces() -> Vec<Space> {
    vec![
        Space::with_icon("Personal", SpaceIcon::Emoji("🏠".to_string())),
        Space::with_icon("Work", SpaceIcon::Emoji("💼".to_string())),
        Space::with_icon("Research", SpaceIcon::Emoji("📚".to_string())),
    ]
}
