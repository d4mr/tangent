//! The one PNG-to-[`Bitmap`] cache for the Secant chrome's icons and
//! thumbnails.
//!
//! A row's favicon is asked for on every build, so the common path is one
//! pointer lookup. A host push makes a new `Arc` even for the bytes a tab
//! already shows, and many tabs share a site's icon, so a new `Arc` is matched
//! by content before anything decodes: a bitmap keeps its id, and with it its
//! place in the renderer's atlas.
//!
//! The cache cannot grow with history. Images the window's state still holds
//! are bounded by that state. Of the rest it keeps the most recently used, up
//! to [`RETIRED_KEPT`] images and [`RETIRED_BYTES`] of pixels, so a favicon
//! that flickers away and back is not decoded twice.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use secant::prelude::Bitmap;

use crate::state::Png;
use crate::ui_types::PngImage;

/// How many decoded images no live state holds are kept for a quick return.
const RETIRED_KEPT: usize = 64;
/// The pixels those may hold: Library thumbnails come through here too.
const RETIRED_BYTES: usize = 16 * 1024 * 1024;
/// The identity table's first sweep for dead `Arc`s.
const FIRST_SWEEP: usize = 256;

struct Decoded {
    /// A holder of these bytes: a live one whenever any row still shows them.
    png: Png,
    bitmap: Option<Bitmap>,
    hash: u64,
    used: u64,
}

impl Decoded {
    fn is_retired(&self) -> bool {
        Arc::strong_count(&self.png) == 1
    }

    fn pixel_bytes(&self) -> usize {
        self.bitmap
            .as_ref()
            .map_or(0, |bitmap| bitmap.pixels().len())
    }

    fn touch(&mut self, png: &Png, now: u64) -> Option<Bitmap> {
        self.used = now;
        if self.is_retired() {
            self.png = png.clone();
        }
        self.bitmap.clone()
    }
}

#[derive(Default)]
struct Cache {
    /// `Arc` address to slot. The `Weak` pins the allocation, so an address
    /// cannot be reused by a different PNG while its entry stands.
    by_identity: HashMap<usize, (Weak<PngImage>, u64)>,
    by_hash: HashMap<u64, u64>,
    decoded: HashMap<u64, Decoded>,
    clock: u64,
    next_slot: u64,
    sweep_at: usize,
    #[cfg(test)]
    decodes: usize,
}

impl Cache {
    fn bitmap(&mut self, png: &Png) -> Option<Bitmap> {
        self.clock += 1;
        let identity = Arc::as_ptr(png) as usize;
        if let Some((_, slot)) = self.by_identity.get(&identity)
            && let Some(decoded) = self.decoded.get_mut(slot)
        {
            return decoded.touch(png, self.clock);
        }
        let (slot, bitmap) = self.by_bytes(png);
        if self.by_identity.len() >= self.sweep_at.max(FIRST_SWEEP) {
            self.by_identity
                .retain(|_, (held, _)| held.strong_count() > 0);
            self.sweep_at = self.by_identity.len() * 2;
        }
        self.by_identity
            .insert(identity, (Arc::downgrade(png), slot));
        bitmap
    }

    fn by_bytes(&mut self, png: &Png) -> (u64, Option<Bitmap>) {
        let mut hasher = DefaultHasher::new();
        png.bytes().hash(&mut hasher);
        let hash = hasher.finish();
        if let Some(&slot) = self.by_hash.get(&hash)
            && let Some(decoded) = self.decoded.get_mut(&slot)
            && decoded.png.bytes() == png.bytes()
        {
            return (slot, decoded.touch(png, self.clock));
        }
        #[cfg(test)]
        {
            self.decodes += 1;
        }
        // A bad image is remembered too: it falls back to the globe without
        // being decoded, and logged, on every build.
        let bitmap = Bitmap::from_png(png.bytes())
            .map_err(|error| log::warn!("favicon did not decode: {error}"))
            .ok();
        let slot = self.next_slot;
        self.next_slot += 1;
        self.by_hash.insert(hash, slot);
        self.decoded.insert(
            slot,
            Decoded {
                png: png.clone(),
                bitmap: bitmap.clone(),
                hash,
                used: self.clock,
            },
        );
        self.evict_retired(RETIRED_KEPT, RETIRED_BYTES);
        (slot, bitmap)
    }

    /// Drops the least recently used retired images past either budget.
    fn evict_retired(&mut self, keep: usize, max_bytes: usize) {
        let mut retired: Vec<(u64, u64, usize)> = self
            .decoded
            .iter()
            .filter(|(_, decoded)| decoded.is_retired())
            .map(|(slot, decoded)| (decoded.used, *slot, decoded.pixel_bytes()))
            .collect();
        let mut count = retired.len();
        let mut bytes: usize = retired.iter().map(|&(_, _, size)| size).sum();
        if count <= keep && bytes <= max_bytes {
            return;
        }
        retired.sort_unstable();
        for (_, slot, size) in retired {
            if count <= keep && bytes <= max_bytes {
                break;
            }
            if let Some(gone) = self.decoded.remove(&slot)
                && self.by_hash.get(&gone.hash) == Some(&slot)
            {
                self.by_hash.remove(&gone.hash);
            }
            count -= 1;
            bytes -= size;
        }
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// The decoded bitmap for `png`; `None` (the kit's fallback glyph) when the
/// bytes are not a PNG Secant can read.
pub(crate) fn bitmap(png: &Png) -> Option<Bitmap> {
    CACHE.with(|cache| cache.borrow_mut().bitmap(png))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::frame) const VALID: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tangent-chromium/branding/theme/default_200_percent/tangent/product_logo_16.png"
    ));

    fn png(bytes: &[u8]) -> Png {
        Arc::new(PngImage::from_bytes(bytes.to_vec()))
    }

    fn numbered(index: u32) -> Png {
        let mut bytes = b"not a png ".to_vec();
        bytes.extend_from_slice(&index.to_be_bytes());
        png(&bytes)
    }

    #[test]
    fn one_png_decodes_once() {
        let mut cache = Cache::default();
        let icon = png(VALID);
        let first = cache.bitmap(&icon).expect("the product logo decodes");
        for _ in 0..10 {
            assert_eq!(cache.bitmap(&icon).expect("still decoded").id(), first.id());
        }
        assert_eq!(cache.decodes, 1);
    }

    #[test]
    fn the_same_bytes_in_a_new_arc_share_the_bitmap() {
        let mut cache = Cache::default();
        let (a, b) = (png(VALID), png(VALID));
        assert!(!Arc::ptr_eq(&a, &b));
        let first = cache.bitmap(&a).expect("decodes");
        assert_eq!(cache.bitmap(&b).expect("decodes").id(), first.id());
        assert_eq!(cache.decodes, 1);
    }

    #[test]
    fn a_favicon_replaced_by_its_own_bytes_keeps_its_bitmap() {
        let mut cache = Cache::default();
        let first = cache.bitmap(&png(VALID)).expect("decodes");
        // The first `Arc` is gone; the host pushed the same icon again.
        assert_eq!(cache.bitmap(&png(VALID)).expect("decodes").id(), first.id());
        assert_eq!(cache.decodes, 1);
    }

    #[test]
    fn bad_bytes_fall_back_and_are_not_retried() {
        let mut cache = Cache::default();
        for bytes in [
            &b"not a png"[..],
            &VALID[..VALID.len() / 2],
            &[0x89, b'P', b'N', b'G'],
        ] {
            let bad = png(bytes);
            assert!(cache.bitmap(&bad).is_none());
            assert!(cache.bitmap(&bad).is_none());
        }
        assert_eq!(cache.decodes, 3);
    }

    #[test]
    fn retired_entries_are_bounded_and_live_ones_survive() {
        let mut cache = Cache::default();
        let live = png(VALID);
        let held = cache.bitmap(&live).expect("decodes");
        for index in 0..(RETIRED_KEPT * 3) as u32 {
            assert!(cache.bitmap(&numbered(index)).is_none());
        }
        // The retired allowance, the live icon, and the last insert, which
        // its caller still held when the sweep ran.
        assert!(
            cache.decoded.len() <= RETIRED_KEPT + 2,
            "{} entries",
            cache.decoded.len()
        );
        let decodes = cache.decodes;
        assert_eq!(cache.bitmap(&live).expect("still cached").id(), held.id());
        assert_eq!(cache.decodes, decodes, "a live favicon is never evicted");
    }

    #[test]
    fn retired_pixels_stay_inside_the_byte_budget() {
        let mut cache = Cache::default();
        for slot in 0..3u64 {
            let bitmap = Bitmap::from_rgba(100, 100, vec![255; 40_000]).expect("a valid bitmap");
            let holder = numbered(slot as u32);
            cache.decoded.insert(
                slot,
                Decoded {
                    png: holder,
                    bitmap: Some(bitmap),
                    hash: slot,
                    used: slot,
                },
            );
            cache.by_hash.insert(slot, slot);
        }
        cache.evict_retired(RETIRED_KEPT, 50_000);
        assert_eq!(
            cache.decoded.keys().copied().collect::<Vec<_>>(),
            vec![2],
            "the newest stays"
        );
        assert_eq!(cache.by_hash.len(), 1);
    }

    #[test]
    fn a_second_holder_keeps_shared_bytes_live() {
        let mut cache = Cache::default();
        let first = png(VALID);
        let second = png(VALID);
        let held = cache.bitmap(&first).expect("decodes");
        cache.bitmap(&second);
        drop(first);
        // The next build sees the surviving holder and adopts it.
        cache.bitmap(&second);
        cache.evict_retired(0, 0);
        assert_eq!(cache.bitmap(&second).expect("still cached").id(), held.id());
        assert_eq!(cache.decodes, 1);
    }

    #[test]
    fn the_identity_table_sheds_dead_arcs() {
        let mut cache = Cache::default();
        for index in 0..(FIRST_SWEEP * 4) as u32 {
            cache.bitmap(&numbered(index));
        }
        assert!(
            cache.by_identity.len() <= FIRST_SWEEP + 1,
            "{} entries",
            cache.by_identity.len()
        );
    }
}
