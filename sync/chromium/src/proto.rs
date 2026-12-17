//! Just enough of the protobuf format to read and change Chromium's messages without their definitions. Unknown fields survive.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD as BASE64;

#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    Number(u64),
    Bytes(Vec<u8>),
    Eight([u8; 8]),
    Four([u8; 4]),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message(Vec<(u32, Field)>);

impl Message {
    pub fn read(mut from: &[u8]) -> Option<Message> {
        let mut fields = Vec::new();
        while !from.is_empty() {
            let tag = number(&mut from)?;
            let field = match tag & 7 {
                0 => Field::Number(number(&mut from)?),
                1 => Field::Eight(*from.split_first_chunk()?.0),
                2 => {
                    let length = usize::try_from(number(&mut from)?).ok()?;
                    Field::Bytes(from.get(..length)?.to_vec())
                }
                5 => Field::Four(*from.split_first_chunk()?.0),
                _ => return None,
            };
            from = match &field {
                Field::Number(_) => from,
                Field::Eight(_) => &from[8..],
                Field::Bytes(b) => &from[b.len()..],
                Field::Four(_) => &from[4..],
            };
            fields.push((u32::try_from(tag >> 3).ok().filter(|n| *n != 0)?, field));
        }
        Some(Message(fields))
    }

    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (n, field) in &self.0 {
            let mut tag = |kind: u64| put_number(&mut out, u64::from(*n) << 3 | kind);
            match field {
                Field::Number(v) => {
                    tag(0);
                    put_number(&mut out, *v);
                }
                Field::Eight(b) => {
                    tag(1);
                    out.extend(b);
                }
                Field::Bytes(b) => {
                    tag(2);
                    put_number(&mut out, b.len() as u64);
                    out.extend(b);
                }
                Field::Four(b) => {
                    tag(5);
                    out.extend(b);
                }
            }
        }
        out
    }

    pub fn from_base64(text: &str) -> Option<Message> {
        Message::read(&BASE64.decode(text).ok()?)
    }

    pub fn to_base64(&self) -> String {
        BASE64.encode(self.write())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Like everyone who reads protobuf, this takes the last one if there are several.
    fn last(&self, n: u32) -> Option<&Field> {
        self.0.iter().rev().find(|f| f.0 == n).map(|f| &f.1)
    }

    pub fn number(&self, n: u32) -> Option<i64> {
        if let Some(Field::Number(v)) = self.last(n) { Some(*v as i64) } else { None }
    }

    pub fn bytes(&self, n: u32) -> Option<&[u8]> {
        if let Some(Field::Bytes(b)) = self.last(n) { Some(b) } else { None }
    }

    /// Without empty ones, because Chromium writes those for what isn't there.
    pub fn text(&self, n: u32) -> Option<&str> {
        self.bytes(n).and_then(|b| std::str::from_utf8(b).ok()).filter(|t| !t.is_empty())
    }

    pub fn message(&self, n: u32) -> Option<Message> {
        Message::read(self.bytes(n)?)
    }

    pub fn strings(&self, n: u32) -> Option<Vec<String>> {
        self.0.iter().filter(|(m, _)| *m == n).map(|(_, field)| {
            let Field::Bytes(b) = field else { return None };
            String::from_utf8(b.clone()).ok()
        }).collect()
    }

    pub fn messages(&self, n: u32) -> Vec<Message> {
        self.0.iter().filter_map(|f| if let (m, Field::Bytes(b)) = f { (*m == n).then(|| Message::read(b))? } else { None }).collect()
    }

    pub fn numbers(&self, n: u32) -> Vec<i64> {
        let mut all = Vec::new();
        for (_, field) in self.0.iter().filter(|f| f.0 == n) {
            match field {
                Field::Number(v) => all.push(*v as i64),
                Field::Bytes(packed) => {
                    let mut from = &packed[..];
                    while let Some(v) = number(&mut from) {
                        all.push(v as i64);
                    }
                }
                _ => {}
            }
        }
        all
    }

    pub fn remove(&mut self, fields: &[u32]) {
        self.0.retain(|f| !fields.contains(&f.0));
    }

    pub fn add(&mut self, n: u32, field: impl Into<Field>) {
        self.0.push((n, field.into()));
    }

    pub fn set(&mut self, n: u32, field: impl Into<Field>) {
        self.remove(&[n]);
        self.add(n, field);
    }
}

impl From<&str> for Field {
    fn from(text: &str) -> Field {
        Field::Bytes(text.as_bytes().to_vec())
    }
}

impl From<Vec<u8>> for Field {
    fn from(bytes: Vec<u8>) -> Field {
        Field::Bytes(bytes)
    }
}

impl From<i64> for Field {
    fn from(number: i64) -> Field {
        Field::Number(number as u64)
    }
}

impl From<bool> for Field {
    fn from(yes: bool) -> Field {
        Field::Number(yes.into())
    }
}

impl From<Message> for Field {
    fn from(message: Message) -> Field {
        Field::Bytes(message.write())
    }
}

fn number(from: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (byte, rest) = from.split_first()?;
        *from = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn put_number(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_survives_including_what_is_unknown() {
        let mut m = Message::default();
        m.add(1, "a");
        m.add(963_985, -5);
        m.add(3, Field::Eight([1; 8]));
        m.add(1, "ü");
        m.add(4, Field::Four([2; 4]));
        let back = Message::read(&m.write()).unwrap();
        assert_eq!(back, m);
        assert_eq!((back.text(1), back.number(963_985)), (Some("ü"), Some(-5)));
        // 08 96 01 is the example in protobuf's own documentation: field 1 is 150.
        assert_eq!(Message::read(&[0x08, 0x96, 0x01]).unwrap().number(1), Some(150));
    }

    #[test]
    fn broken_messages_are_refused() {
        let mut m = Message::default();
        m.add(1, "some text");
        let good = m.write();
        assert!((1..good.len()).all(|n| Message::read(&good[..n]).is_none()));
        assert!(Message::read(&[0xff; 11]).is_none() && Message::read(&[0x03]).is_none() && Message::read(&[0x00, 0x01]).is_none());
    }
}
