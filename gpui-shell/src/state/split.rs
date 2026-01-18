// Split view layout management
#![allow(dead_code)]

use uuid::Uuid;
use serde::{Deserialize, Serialize};
use super::tab::TabId;

/// Unique identifier for a split pane
pub type PaneId = Uuid;

/// Direction of a split
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitDirection {
    Horizontal, // Left/Right
    Vertical,   // Top/Bottom
}

/// A single pane that displays a tab
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    pub tab_id: Option<TabId>,
}

impl Pane {
    pub fn new(tab_id: Option<TabId>) -> Self {
        Self {
            id: Uuid::new_v4(),
            tab_id,
        }
    }
}

/// Layout tree node
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SplitLayout {
    /// Single pane (leaf node)
    Pane(Pane),
    /// Split into two sub-layouts
    Split {
        direction: SplitDirection,
        /// First child (left or top)
        first: Box<SplitLayout>,
        /// Second child (right or bottom)
        second: Box<SplitLayout>,
        /// Ratio of first to total (0.0 to 1.0)
        ratio: f32,
    },
}

impl Default for SplitLayout {
    fn default() -> Self {
        SplitLayout::Pane(Pane::new(None))
    }
}

impl SplitLayout {
    /// Create a new single-pane layout
    pub fn single(tab_id: Option<TabId>) -> Self {
        SplitLayout::Pane(Pane::new(tab_id))
    }

    /// Split this layout at the given pane
    pub fn split_pane(&mut self, pane_id: PaneId, direction: SplitDirection, new_tab_id: Option<TabId>) -> bool {
        match self {
            SplitLayout::Pane(pane) if pane.id == pane_id => {
                let first = Box::new(SplitLayout::Pane(pane.clone()));
                let second = Box::new(SplitLayout::Pane(Pane::new(new_tab_id)));
                *self = SplitLayout::Split {
                    direction,
                    first,
                    second,
                    ratio: 0.5,
                };
                true
            }
            SplitLayout::Pane(_) => false,
            SplitLayout::Split { first, second, .. } => {
                first.split_pane(pane_id, direction, new_tab_id) ||
                second.split_pane(pane_id, direction, new_tab_id)
            }
        }
    }

    /// Close a pane and collapse the split if needed
    pub fn close_pane(&mut self, pane_id: PaneId) -> bool {
        match self {
            SplitLayout::Pane(pane) => pane.id == pane_id,
            SplitLayout::Split { first, second, .. } => {
                // Check if first child is the pane to close
                if let SplitLayout::Pane(pane) = first.as_ref() {
                    if pane.id == pane_id {
                        // Replace self with second
                        *self = *second.clone();
                        return true;
                    }
                }
                // Check if second child is the pane to close
                if let SplitLayout::Pane(pane) = second.as_ref() {
                    if pane.id == pane_id {
                        // Replace self with first
                        *self = *first.clone();
                        return true;
                    }
                }
                // Recurse
                first.close_pane(pane_id) || second.close_pane(pane_id)
            }
        }
    }

    /// Find a pane by ID
    pub fn find_pane(&self, pane_id: PaneId) -> Option<&Pane> {
        match self {
            SplitLayout::Pane(pane) if pane.id == pane_id => Some(pane),
            SplitLayout::Pane(_) => None,
            SplitLayout::Split { first, second, .. } => {
                first.find_pane(pane_id).or_else(|| second.find_pane(pane_id))
            }
        }
    }

    /// Find a pane by ID (mutable)
    pub fn find_pane_mut(&mut self, pane_id: PaneId) -> Option<&mut Pane> {
        match self {
            SplitLayout::Pane(pane) if pane.id == pane_id => Some(pane),
            SplitLayout::Pane(_) => None,
            SplitLayout::Split { first, second, .. } => {
                // Try first, then second (can't do both due to borrow checker)
                if first.find_pane(pane_id).is_some() {
                    first.find_pane_mut(pane_id)
                } else {
                    second.find_pane_mut(pane_id)
                }
            }
        }
    }

    /// Get the first pane (for focus)
    pub fn first_pane(&self) -> &Pane {
        match self {
            SplitLayout::Pane(pane) => pane,
            SplitLayout::Split { first, .. } => first.first_pane(),
        }
    }

    /// Get all panes in the layout
    pub fn all_panes(&self) -> Vec<&Pane> {
        match self {
            SplitLayout::Pane(pane) => vec![pane],
            SplitLayout::Split { first, second, .. } => {
                let mut panes = first.all_panes();
                panes.extend(second.all_panes());
                panes
            }
        }
    }

    /// Count the number of panes
    pub fn pane_count(&self) -> usize {
        match self {
            SplitLayout::Pane(_) => 1,
            SplitLayout::Split { first, second, .. } => {
                first.pane_count() + second.pane_count()
            }
        }
    }

    /// Check if layout is a single pane
    pub fn is_single(&self) -> bool {
        matches!(self, SplitLayout::Pane(_))
    }

    /// Set the tab for a pane
    pub fn set_pane_tab(&mut self, pane_id: PaneId, tab_id: TabId) -> bool {
        if let Some(pane) = self.find_pane_mut(pane_id) {
            pane.tab_id = Some(tab_id);
            true
        } else {
            false
        }
    }

    /// Update split ratio
    pub fn set_ratio(&mut self, ratio: f32) {
        if let SplitLayout::Split { ratio: r, .. } = self {
            *r = ratio.clamp(0.1, 0.9);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_single_pane() {
        let layout = SplitLayout::single(None);
        assert!(layout.is_single());
        assert_eq!(layout.pane_count(), 1);
    }

    #[test]
    fn test_split_pane() {
        let mut layout = SplitLayout::single(None);
        let pane_id = layout.first_pane().id;
        
        assert!(layout.split_pane(pane_id, SplitDirection::Horizontal, None));
        assert!(!layout.is_single());
        assert_eq!(layout.pane_count(), 2);
    }

    #[test]
    fn test_close_pane() {
        let mut layout = SplitLayout::single(None);
        let pane_id = layout.first_pane().id;
        
        // Split first
        layout.split_pane(pane_id, SplitDirection::Horizontal, None);
        assert_eq!(layout.pane_count(), 2);
        
        // Get the second pane ID
        let panes = layout.all_panes();
        let second_pane_id = panes[1].id;
        
        // Close it
        assert!(layout.close_pane(second_pane_id));
        assert!(layout.is_single());
        assert_eq!(layout.pane_count(), 1);
    }
}
