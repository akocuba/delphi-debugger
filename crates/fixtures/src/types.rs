//! Records of types.

use crate::{DebugInfo, count, record, words};

/// Stands for the type of a member that is a method.
pub const METHOD: u32 = u32::MAX;

impl DebugInfo {
    /// Adds a class without fields and returns the type of a variable that
    /// refers to it.
    pub fn class(&mut self, name: &str) -> u32 {
        self.class_with(name, None, 4, &[])
    }

    /// Fields are name, distance and type. The parent is what this function
    /// returned for it. A field of the type 0 refers to an object of the class
    /// itself.
    pub fn class_with(
        &mut self,
        name: &str,
        parent: Option<u32>,
        size: u32,
        fields: &[(&str, u16, u32)],
    ) -> u32 {
        self.type_with_fields(4, name, parent, size, fields)
    }

    /// The type of a record in place.
    pub fn record_with(&mut self, name: &str, size: u32, fields: &[(&str, u16, u32)]) -> u32 {
        self.type_with_fields(5, name, None, size, fields) - 1
    }

    fn type_with_fields(
        &mut self,
        kind: u16,
        name: &str,
        parent: Option<u32>,
        size: u32,
        fields: &[(&str, u16, u32)],
    ) -> u32 {
        let list = 0x1000 + count(&self.types);
        let (class, pointer) = (list + 1, list + 2);
        let mut members = record(0x204);
        members.extend(0x40a_u16.to_le_bytes());
        members.extend([0; 6]);
        if let Some(parent) = parent {
            members.extend(0x400_u16.to_le_bytes());
            // A variable refers to the record right before its own.
            members.extend((parent - 1).to_le_bytes());
            members.extend([3, 0, 0, 0, 0xf2, 0xf1]);
        }
        for (name, offset, ty) in fields {
            if *ty == METHOD {
                members.extend([0x08, 0x04, 1, 0, 0, 0, 0, 0]);
                members.extend(self.name(name).to_le_bytes());
                continue;
            }
            let ty = if *ty == 0 { pointer } else { *ty };
            members.extend(0x406_u16.to_le_bytes());
            members.extend(ty.to_le_bytes());
            members.extend([1, 0]);
            members.extend(self.name(name).to_le_bytes());
            members.extend([0; 4]);
            members.extend(offset.to_le_bytes());
            members.extend([0xf2, 0xf1]);
        }
        // A method.
        members.extend([0x08, 0x04, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        self.add_type(members);
        let name = self.name(name);
        let mut data = record(kind);
        data.extend(
            (2 + u32::from(parent.is_some()) + count(fields))
                .to_le_bytes()
                .iter()
                .take(2),
        );
        data.extend(list.to_le_bytes());
        data.extend([0; 14]);
        data.extend(name.to_le_bytes());
        data.extend(leaf(size.into()));
        self.add_type(data);
        self.pointer(class, 0x002a)
    }

    /// A type of some other kind, without anything it says.
    pub fn other_type(&mut self, kind: u16) -> u32 {
        self.add_type(record(kind))
    }

    /// The type of `string`.
    pub fn text(&mut self) -> u32 {
        self.add_type(vec![0x3a, 0, 0, 0, 0, 0])
    }

    /// The type a property has among the fields of its class. Where its value comes
    /// from is damaged.
    pub fn property(&mut self, target: u32) -> u32 {
        self.property_from(target, 6, 0)
    }

    /// A property whose value a method computes. Delphi writes the class in front,
    /// `@Shop@TItem@GetPrice`.
    pub fn property_by(&mut self, target: u32, getter: &str) -> u32 {
        let getter = self.name(getter);
        self.property_from(target, 2, getter)
    }

    /// A property that reads the field at this distance from the start of the object.
    pub fn property_of(&mut self, target: u32, field: u32) -> u32 {
        self.property_from(target, 0, field)
    }

    fn property_from(&mut self, target: u32, flags: u16, read: u32) -> u32 {
        let mut data = record(0x35);
        data.extend(target.to_le_bytes());
        data.extend(flags.to_le_bytes());
        data.extend([0, 0, 0, 0, 0, 0, 0, 0x80]);
        data.extend(read.to_le_bytes());
        data.extend([0; 4]);
        self.add_type(data)
    }

    /// The type of a `var` parameter.
    pub fn reference(&mut self, target: u32) -> u32 {
        self.pointer(target, 0x002a)
    }

    /// The type of a pointer written in the source.
    pub fn visible_pointer(&mut self, target: u32) -> u32 {
        self.pointer(target, 0x000a)
    }

    fn pointer(&mut self, target: u32, flags: u16) -> u32 {
        let mut data = record(2);
        data.extend(flags.to_le_bytes());
        data.extend(target.to_le_bytes());
        self.add_type(data)
    }

    /// The type of `AnsiString`.
    pub fn ansi_text(&mut self) -> u32 {
        self.add_type(vec![0x36, 0, 0, 0, 0, 0])
    }

    /// `base` is the simple type that holds the numbers.
    pub fn enumeration(&mut self, name: &str, base: u32, values: &[(&str, u16)]) -> u32 {
        let mut list = record(0x204);
        for (name, number) in values {
            list.extend([3, 4, 0, 0]);
            list.extend(self.name(name).to_le_bytes());
            list.extend([0; 4]);
            list.extend(leaf(i64::from(*number)));
            list.extend([0xf2, 0xf1]);
        }
        let list = self.add_type(list);
        let mut data = record(7);
        data.extend(&count(values).to_le_bytes()[..2]);
        data.extend(words(&[base, list, 0]));
        data.extend(self.name(name).to_le_bytes());
        self.add_type(data)
    }

    pub fn set(&mut self, element: u32, first_byte: u16, bytes: u16) -> u32 {
        let mut data = record(0x30);
        data.extend(words(&[element, 0]));
        data.extend(first_byte.to_le_bytes());
        data.extend(bytes.to_le_bytes());
        self.add_type(data)
    }

    pub fn range(&mut self, name: &str, base: u32, low: i64, high: i64, bytes: u16) -> u32 {
        let mut data = record(0x31);
        data.extend(base.to_le_bytes());
        data.extend(self.name(name).to_le_bytes());
        data.extend(leaf(low));
        data.extend(leaf(high));
        data.extend(bytes.to_le_bytes());
        self.add_type(data)
    }

    /// An array in place. `size` counts bytes.
    pub fn array(&mut self, element: u32, index: u32, size: i64, count: i64) -> u32 {
        let mut data = record(0x32);
        data.extend(words(&[element, index, 0]));
        data.extend(leaf(size));
        data.extend(leaf(count));
        self.add_type(data)
    }

    /// `array of` in a variable.
    pub fn dynamic_array(&mut self, element: u32) -> u32 {
        let elements = self.array(element, 0x74, -1, -1);
        self.pointer(elements, 0x000a)
    }

    /// `array of` in a parameter.
    pub fn open_array(&mut self, element: u32) -> u32 {
        let elements = self.array(element, 0x74, -1, -1);
        self.pointer(elements, 0x002a)
    }

    /// The type of a procedure with these parameters.
    pub fn routine(&mut self, parameters: &[u32]) -> u32 {
        let mut list = record(0x201);
        list.extend(&count(parameters).to_le_bytes()[..2]);
        list.extend(words(parameters));
        let list = self.add_type(list);
        let mut data = record(8);
        data.extend([0x03, 0, 0, 0, 0x0c, 0]);
        data.extend(&count(parameters).to_le_bytes()[..2]);
        data.extend(list.to_le_bytes());
        self.add_type(data)
    }
}

/// A small number stands for itself.
fn leaf(number: i64) -> Vec<u8> {
    match u16::try_from(number) {
        Ok(small) if small < 0x8000 => small.to_le_bytes().to_vec(),
        _ => [&[0x03, 0x80], &number.to_le_bytes()[..4]].concat(),
    }
}
