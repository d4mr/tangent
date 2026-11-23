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

/// The favourites-grid reorder a drop on cell `slot` asks for. The slot is a
/// place-at index into the tiles without the dragged one, so the row lands in
/// front of the tile there. A slot past the end (the kit's append) lands last.
/// `None` when it lands where it was.
pub(super) fn favorite_reorder_anchor(
    tiles: &[crate::state::FavoriteTile],
    dragged: &crate::state::SavedKey,
    slot: usize,
) -> Option<InsertBefore> {
    let cur = tiles.iter().position(
        |tile| matches!(tile, crate::state::FavoriteTile::Saved(key) if key == dragged),
    )?;
    let slot = slot.min(tiles.len() - 1);
    if slot == cur {
        return None;
    }
    let anchor = tiles
        .iter()
        .enumerate()
        .filter(|(ix, _)| *ix != cur)
        .skip(slot)
        .find_map(|(_, tile)| match tile {
            crate::state::FavoriteTile::Saved(anchor) => Some(anchor),
            crate::state::FavoriteTile::Live(_) => None,
        });
    Some(InsertBefore::saved(anchor))
}

#[cfg(test)]
mod tests {
    use super::{favorite_reorder_anchor, today_reorder_anchor};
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
        let key = |id| SavedTarget::new(ProfileKey::new("Profile 1"), uuid::Uuid::from_u128(9), uuid::Uuid::from_u128(id)).key();
        let tiles: Vec<_> = (1..=3).map(|id| FavoriteTile::Saved(key(id))).collect();
        assert_eq!(favorite_reorder_anchor(&tiles, &key(1), 3), Some(InsertBefore::APPEND));
        assert_eq!(favorite_reorder_anchor(&tiles, &key(3), 3), None);
        assert_eq!(favorite_reorder_anchor(&tiles, &key(3), 0), Some(InsertBefore::saved(Some(&key(1)))));
        assert_eq!(favorite_reorder_anchor(&tiles, &key(2), 1), None);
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
