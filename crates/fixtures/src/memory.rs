//! Program memory made of a few separate pieces.

use std::collections::BTreeMap;

#[derive(Default)]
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

    /// An object of a class whose table ends at `class`.
    pub fn put_object(&mut self, at: u32, class: u32, name: &str) {
        let text = class + 0x100;
        self.put_word(at, class);
        self.put_word(class - 88, class);
        self.put_word(class - 56, text);
        self.put(text, &name.len().to_le_bytes()[..1]);
        self.put(text + 1, name.as_bytes());
    }

    /// `None` when any byte is missing.
    pub fn get(&self, at: u32, length: usize) -> Option<Vec<u8>> {
        (at..)
            .take(length)
            .map(|at| self.bytes.get(&at).copied())
            .collect()
    }
}
