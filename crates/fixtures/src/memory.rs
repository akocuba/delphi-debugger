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

    pub fn put_pieces(&mut self, other: &Self) {
        self.bytes.extend(&other.bytes);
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

    /// A class with everything a program keeps about it. Takes 0x200 bytes on both
    /// sides of `at`. The unit may be empty, then the class has no description.
    pub fn put_class(&mut self, at: u32, unit: &str, name: &str, size: u32, parent: u32) {
        self.put_object(at + 0x1f0, at, name);
        self.put_word(at - 52, size);
        self.put_word(at - 48, if parent == 0 { 0 } else { at - 0x100 });
        self.put_word(at - 0x100, parent);
        self.put_word(at - 72, if unit.is_empty() { 0 } else { at + 0x140 });
        let mut description = vec![7];
        description.extend(short(name));
        description.extend([0; 10]);
        description.extend(short(unit));
        self.put(at + 0x140, &description);
    }

    /// The types of its fields that a program keeps for a class: name, offset and
    /// the name of a type of floating numbers. Takes 0x200 bytes from `at` on.
    pub fn put_field_types(&mut self, class: u32, at: u32, fields: &[(&str, u32, &str)]) {
        self.put_word(class - 68, at);
        // One entry of the older part, which has other numbers.
        let mut table = vec![1, 0, 9, 9, 9, 9, 0xee, 0xee, 0xee, 0xee, 1, 0];
        table.extend(short("Edit1"));
        table.extend(&fields.len().to_le_bytes()[..2]);
        let types = (at + 0x100..).step_by(0x20);
        for ((name, offset, ty), place) in fields.iter().zip(types) {
            self.put_word(place, place + 4);
            self.put(place + 4, &[4]);
            self.put(place + 5, &short(ty));
            table.push(2);
            table.extend(place.to_le_bytes());
            table.extend(offset.to_le_bytes());
            table.extend(short(name));
            // An attribute of three bytes.
            table.extend([5, 0, 0xee, 0xee, 0xee]);
        }
        self.put(at, &table);
    }

    /// What a program says about `array of`. `element` is the description of the
    /// type of its elements. A class has one 0x140 bytes behind it.
    pub fn put_array_type(&mut self, at: u32, element: u32) {
        let mut description = vec![17];
        description.extend(short("TArray"));
        for word in [4, 0, 0, at + 0x40] {
            description.extend(u32::to_le_bytes(word));
        }
        self.put(at, &description);
        self.put_word(at + 0x40, element);
    }

    /// The characters of a `string` start at `at`.
    pub fn put_text(&mut self, at: u32, references: i32, text: &str) {
        let units: Vec<_> = text.encode_utf16().collect();
        self.put(at - 12, &[0xb0, 0x04, 2, 0]);
        self.put(at - 8, &references.to_le_bytes());
        self.put(at - 4, &units.len().to_le_bytes()[..4]);
        for (place, unit) in (at..).step_by(2).zip(units.iter().chain(&[0])) {
            self.put(place, &unit.to_le_bytes());
        }
    }

    /// The first element of an `array of` starts at `at`.
    pub fn put_array(&mut self, at: u32, references: i32, count: u32, elements: &[u8]) {
        self.put(at - 8, &references.to_le_bytes());
        self.put_word(at - 4, count);
        self.put(at, elements);
    }

    /// The characters of an `AnsiString` start at `at`.
    pub fn put_ansi_text(&mut self, at: u32, encoding: u16, text: &[u8]) {
        self.put(at - 12, &encoding.to_le_bytes());
        self.put(at - 10, &[1, 0, 1, 0, 0, 0]);
        self.put(at - 4, &text.len().to_le_bytes()[..4]);
        self.put(at, text);
        self.put(at + u32::try_from(text.len()).unwrap_or(0), &[0]);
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

    /// `None` when any byte is missing, also behind the last address.
    pub fn get(&self, at: u32, length: usize) -> Option<Vec<u8>> {
        let last = at.checked_add(u32::try_from(length.saturating_sub(1)).ok()?)?;
        let mut stored = self.bytes.range(at..);
        (at..=last)
            .take(length)
            .map(|at| stored.next().filter(|(place, _)| **place == at))
            .map(|found| found.map(|(_, byte)| *byte))
            .collect()
    }
}

/// A text as the program file keeps it, its length first.
fn short(text: &str) -> Vec<u8> {
    let mut bytes = text.len().to_le_bytes()[..1].to_vec();
    bytes.extend(text.as_bytes());
    bytes
}
