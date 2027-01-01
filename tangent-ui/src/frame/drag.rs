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

/// An incoming row occupies a new cell. An existing favourite first leaves
/// its old cell, so a forward move skips it when looking up the next tile.
pub(super) fn favorite_drop_anchor(
    tiles: &[crate::state::FavoriteTile],
    lifted: Option<&crate::state::SavedKey>,
    slot: usize,
) -> Option<InsertBefore> {
    use crate::state::FavoriteTile;

    let index = if let Some(key) = lifted {
        let from = tiles
            .iter()
            .position(|tile| matches!(tile, FavoriteTile::Saved(id) if id == key))?;
        let to = slot.min(tiles.len() - 1);
        if from == to {
            return None;
        }
        to + usize::from(from < to)
    } else {
        slot
    };
    match tiles.get(index) {
        Some(FavoriteTile::Saved(key)) => Some(InsertBefore::saved(Some(key))),
        Some(FavoriteTile::Live(_)) => None,
        None => Some(InsertBefore::APPEND),
    }
}

#[cfg(test)]
mod tests {
    use super::{favorite_drop_anchor, today_reorder_anchor};
    use crate::host_event::InsertBefore;
    use crate::state::{ProfileKey, TabKey};

    fn tab(id: u128) -> TabKey {
        TabKey::new(ProfileKey::new("Profile 1"), uuid::Uuid::from_u128(id))
    }

    /// The kit's append slot (one past the last tile) lands last, and is no
    /// move at all for the tile already there.
    #[test]
    fn a_favorite_dropped_past_the_end_appends() {
        use crate::state::{FavoriteTile, SavedTarget};
        let key = |id| {
            SavedTarget::new(
                ProfileKey::new("Profile 1"),
                uuid::Uuid::from_u128(9),
                uuid::Uuid::from_u128(id),
            )
            .key()
        };
        let tiles: Vec<_> = (1..=3).map(|id| FavoriteTile::Saved(key(id))).collect();
        assert_eq!(
            favorite_drop_anchor(&tiles, None, 1),
            Some(InsertBefore::saved(Some(&key(2))))
        );
        assert_eq!(
            favorite_drop_anchor(&tiles, Some(&key(1)), 1),
            Some(InsertBefore::saved(Some(&key(3))))
        );
        assert_eq!(
            favorite_drop_anchor(&tiles, Some(&key(1)), 3),
            Some(InsertBefore::APPEND)
        );
        assert_eq!(favorite_drop_anchor(&tiles, Some(&key(3)), 3), None);
        assert_eq!(
            favorite_drop_anchor(&tiles, Some(&key(3)), 0),
            Some(InsertBefore::saved(Some(&key(1))))
        );
        assert_eq!(favorite_drop_anchor(&tiles, Some(&key(2)), 1), None);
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
