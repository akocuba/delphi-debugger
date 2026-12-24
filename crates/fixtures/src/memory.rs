//! Program memory made of a few separate pieces.

use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct MemoryPieces {
    bytes: BTreeMap<u32, u8>,
}

impl MemoryPieces {
    pub fn put(&mut self, at: u32, data: &[u8]) {
        self.bytes.extend((at..).zip(data.iter().copied()));
    }

    pub fn put_word(&mut self, at: u32, value: u32) {
        self.put(at, &value.to_le_bytes());
    }

    pub fn word(&self, at: u32) -> u32 {
        let bytes = self.get(at, 4).and_then(|bytes| bytes.try_into().ok());
        bytes.map_or(0, u32::from_le_bytes)
    }

    /// Nobody can read these bytes any more.
    pub fn remove(&mut self, at: u32, length: u32) {
        self.bytes
            .retain(|place, _| !(at..at + length).contains(place));
    }

    /// An object of a class whose table ends at `class`.
    pub fn put_object(&mut self, at: u32, class: u32, name: &str) {
        let text = class + 0x100;
        self.put_word(at, class);
        self.put_word(class - 88, class);
        self.put_word(class - 56, text);
        self.put_word(class - 52, 8);
        self.put(text, &name.len().to_le_bytes()[..1]);
        self.put(text + 1, name.as_bytes());
    }

    /// An exception object of a class right below `Exception`.
    pub fn put_exception(&mut self, at: u32, class: &str, message: &str) {
        let (own, base) = (at + 0x1000, at + 0x2000);
        let (link, text) = (at + 0x3000, at + 0x3100);
        self.put_object(at, own, class);
        self.put_object(at + 8, base, "Exception");
        self.put_word(own - 48, link);
        self.put_word(link, base);
        self.put_word(at + 4, text);
        let units: Vec<_> = message.encode_utf16().collect();
        self.put(text - 4, &units.len().to_le_bytes()[..4]);
        for (place, unit) in (text..).step_by(2).zip(units) {
            self.put(place, &unit.to_le_bytes());
        }
    }

    /// `None` when any byte is missing.
    pub fn get(&self, at: u32, length: usize) -> Option<Vec<u8>> {
        let mut stored = self.bytes.range(at..);
        (at..)
            .take(length)
            .map(|at| stored.next().filter(|(place, _)| **place == at))
            .map(|found| found.map(|(_, byte)| *byte))
            .collect()
    }
}
