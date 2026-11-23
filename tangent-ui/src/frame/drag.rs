//! What a Today drop asks the host for. The gesture itself is Secant's.

use crate::host_event::InsertBefore;

/// The Today reorder a drop at insertion `slot` asks for: in front of the row
/// the slot precedes, or after the last row. `None` when the dragged row (at
/// `cur`) lands back where it was. The anchor is the row's identity, never
/// its position.
pub(super) fn today_reorder_anchor(
    rows: &[crate::state::TabKey],
    cur: usize,
    slot: usize,
) -> Option<InsertBefore> {
    if slot == cur || slot == cur + 1 {
        return None;
    }
    Some(InsertBefore::tab(rows.get(slot)))
}

#[cfg(test)]
mod tests {
    use super::today_reorder_anchor;
    use crate::host_event::InsertBefore;
    use crate::state::{ProfileKey, TabKey};

    fn tab(id: u128) -> TabKey {
        TabKey::new(ProfileKey::new("Profile 1"), uuid::Uuid::from_u128(id))
    }

    // A drop names the row it lands in front of, never the host model index of
    // a row at a position: an index points at another tab as soon as the host
    // model changes before the event runs.
    #[test]
    fn a_today_reorder_names_the_row_it_lands_in_front_of() {
        let rows = [tab(1), tab(2), tab(3)];
        // Forward: dragging 1 into the gap before 3 lands it in front of 3.
        assert_eq!(
            today_reorder_anchor(&rows, 0, 2),
            Some(InsertBefore::tab(Some(&tab(3))))
        );
        // Backward: dragging 3 to the top lands it in front of 1.
        assert_eq!(
            today_reorder_anchor(&rows, 2, 0),
            Some(InsertBefore::tab(Some(&tab(1))))
        );
        // Past the last row appends.
        assert_eq!(
            today_reorder_anchor(&rows, 0, 3),
            Some(InsertBefore::APPEND)
        );
        // Either gap beside itself is no move at all.
        assert_eq!(today_reorder_anchor(&rows, 1, 1), None);
        assert_eq!(today_reorder_anchor(&rows, 1, 2), None);
    }

    
    

}
