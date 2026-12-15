//! Chromium's `UniquePosition` and the protocol's `order` (section 8.1). Both are sorted byte by byte, and one is the other in hex.
//!
//! Chromium wants at least 28 bytes, and its own always have that many. An `order` from elsewhere is usually shorter, so it's
//! filled up with zeros and the item's ID, which also decides between equal ones as the protocol does.

use crate::proto::Message;

const LEAST: usize = 28;
const MOST: usize = 4096;

/// The bytes of a `sync_pb.UniquePosition`.
pub fn read(position: &Message) -> Option<Vec<u8>> {
    let bytes = match position.bytes(4) {
        Some(compressed) => uncompress(compressed)?,
        None => position.bytes(1)?.to_vec(),
    };
    (bytes.len() >= LEAST && bytes.last() != Some(&0)).then_some(bytes)
}

pub fn write(bytes: Vec<u8>) -> Message {
    let mut m = Message::default();
    m.add(1, bytes);
    m
}

pub fn from_order(order: &str, name: &str) -> Vec<u8> {
    let digits = |text: &str| -> Vec<u8> { text.chars().filter_map(|c| Some(c.to_digit(16)? as u8)).collect() };
    let pack = |digits: Vec<u8>| -> Vec<u8> { digits.chunks(2).map(|d| d[0] << 4 | d.get(1).unwrap_or(&0)).collect() };
    let mut bytes = pack(digits(order));
    bytes.truncate(MOST);
    if bytes.len() < LEAST || bytes.last() == Some(&0) {
        let mut id = pack(digits(name));
        id.resize(16, 0);
        bytes.extend([0; 12]);
        bytes.extend(id);
        let last = bytes.last_mut().expect("just added");
        *last = (*last).max(1);
    }
    bytes
}

pub fn to_order(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().flat_map(|b| [b >> 4, b & 15]).map(|d| char::from_digit(d.into(), 16).expect("below 16")).collect();
    hex.trim_end_matches('0').into()
}

/// Runs of at least four equal bytes are the byte four times and the length, which is inverted if a higher byte follows.
fn uncompress(from: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (blocks, rest) = from.as_chunks::<8>();
    for block in blocks {
        let (run, length) = block.split_at(4);
        if run.iter().all(|b| *b == run[0]) {
            let length = u32::from_be_bytes(length.try_into().expect("four bytes"));
            let length = if length >> 31 == 1 { !length } else { length } as usize;
            if out.len() + length > MOST {
                return None;
            }
            out.resize(out.len() + length, run[0]);
        } else {
            out.extend(block);
        }
    }
    out.extend(rest);
    (out.len() <= MOST).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As in Chromium's unique_position.cc.
    fn compress(from: &[u8]) -> Vec<u8> {
        let (mut out, mut i) = (Vec::new(), 0);
        while i < from.len() {
            let run = from[i..].iter().take_while(|b| **b == from[i]).count();
            if run >= 4 {
                out.extend([from[i]; 4]);
                let higher = from.get(i + run).is_some_and(|next| *next > from[i]);
                out.extend(if higher { !(run as u32) } else { run as u32 }.to_be_bytes());
                i += run;
            } else {
                let n = 8.min(from.len() - i);
                out.extend(&from[i..i + n]);
                i += n;
            }
        }
        out
    }

    #[test]
    fn positions_survive_the_way_there_and_back() {
        let id = "3f2a9c1e-7b40-4d5e-9a31-c0de15f00d42";
        for order in ["4", "48", "8", "ff1", "0000000000000001", "777777777777777777777777777777777777777777777777777777777777777779"] {
            let bytes = from_order(order, id);
            let compressed = { let mut m = Message::default(); m.add(4, compress(&bytes)); m };
            assert_eq!(read(&compressed), Some(bytes.clone()), "{order}");
            assert_eq!(read(&write(bytes.clone())), Some(bytes.clone()));
            assert_eq!(from_order(&to_order(&bytes), "other"), bytes, "a position from Chromium comes back unchanged");
        }
    }

    #[test]
    fn the_order_stays_the_same() {
        let mut orders = ["", "1", "10f", "1f", "48", "4801", "49", "5", "f", "ff"];
        orders.sort();
        let bytes: Vec<_> = orders.iter().map(|o| from_order(o, "ffffffff-ffff-ffff-ffff-ffffffffffff")).collect();
        assert!(bytes.is_sorted_by(|a, b| a < b));
        // Equal ones are sorted by name.
        assert!(from_order("48", "3f2a9c1e-7b40-4d5e-9a31-c0de15f00d42") < from_order("48", "3f2a9c1e-7b40-4d5e-9a31-c0de15f00d43"));
    }

    #[test]
    fn nothing_odd_gets_through() {
        assert!(read(&Message::default()).is_none());
        assert!(read(&write(vec![1; 27])).is_none() && read(&write(vec![0; 28])).is_none());
        let huge = { let mut m = Message::default(); m.add(4, [5, 5, 5, 5, 0x7f, 0xff, 0xff, 0xff].to_vec()); m };
        assert!(read(&huge).is_none());
        for order in ["", "zz", "0", "é", &"1".repeat(9000)] {
            assert!(read(&write(from_order(order, "no id"))).is_some(), "{order:.9}");
        }
    }
}
