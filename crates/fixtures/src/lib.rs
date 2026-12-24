//! Builds debug information and small executables for tests.
//!
//! The layout is written here independently of the reader, so a test compares
//! two descriptions of the format. Real Delphi files confirm it separately.

// Only tests use this crate, and a test should stop at a broken fixture.
#![allow(clippy::panic)]

mod build;
mod heap;
mod memory;
mod sample;

pub use build::{sample_client, sample_exe};
pub use heap::DelphiHeap;
pub use memory::MemoryPieces;
pub use sample::{SAMPLE_CLASS, SAMPLE_FILE, SampleLines, add_debug_info};

pub const INTEGER: u32 = 0x74;
pub const DOUBLE: u32 = 0x41;
pub const CURRENCY: u32 = 0x04;
pub const EXTENDED: u32 = 0x42;

/// Debug information of one unit.
pub struct DebugInfo {
    names: Vec<String>,
    types: Vec<Vec<u8>>,
    symbols: Vec<u8>,
    lines: Vec<(u16, u32, u16)>,
    file: u32,
    /// Where procedures with a frame begin in the code section.
    frames: Vec<u32>,
}

pub struct Procedure<'a> {
    pub name: &'a str,
    pub section: u16,
    pub distance: u32,
    pub length: u32,
    pub frame_start: u32,
    pub frame_end: u32,
    /// Name, distance from the frame address, type.
    pub locals: &'a [(&'a str, i32, u32)],
    /// Name and type.
    pub registers: &'a [(&'a str, u32)],
}

impl DebugInfo {
    pub fn new(file: &str) -> Self {
        let mut info = Self {
            names: Vec::new(),
            types: Vec::new(),
            symbols: Vec::new(),
            lines: Vec::new(),
            file: 0,
            frames: Vec::new(),
        };
        info.file = info.name(file);
        info
    }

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
        size: u16,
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
        let mut data = record(4);
        data.extend(
            (2 + u32::from(parent.is_some()) + count(fields))
                .to_le_bytes()
                .iter()
                .take(2),
        );
        data.extend(list.to_le_bytes());
        data.extend([0; 14]);
        data.extend(name.to_le_bytes());
        data.extend(size.to_le_bytes());
        self.add_type(data);
        self.pointer(class, 0x002a)
    }

    /// The type of `string`.
    pub fn text(&mut self) -> u32 {
        self.add_type(vec![0x3a, 0, 0, 0, 0, 0])
    }

    /// The type a property has among the fields of its class.
    pub fn property(&mut self, target: u32) -> u32 {
        let mut data = record(0x35);
        data.extend(target.to_le_bytes());
        data.extend([6, 0, 0, 0, 0, 0, 0, 0, 0, 0x80]);
        data.extend([0; 8]);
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

    pub fn procedure(&mut self, procedure: &Procedure) {
        if procedure.section == 1 && procedure.frame_start > 0 {
            self.frames.push(procedure.distance);
        }
        self.procedure_without_frame(procedure);
    }

    /// Optimized code keeps the numbers of the frame in the debug information
    /// also when it builds none.
    pub fn procedure_without_frame(&mut self, procedure: &Procedure) {
        let name = self.name(procedure.name);
        let mut data = vec![0; 12];
        data.extend(procedure.length.to_le_bytes());
        data.extend(procedure.frame_start.to_le_bytes());
        data.extend(procedure.frame_end.to_le_bytes());
        data.extend(procedure.distance.to_le_bytes());
        data.extend(u32::from(procedure.section).to_le_bytes());
        data.extend(0_u32.to_le_bytes());
        data.extend(name.to_le_bytes());
        self.symbol(0x205, &data);
        for (name, distance, ty) in procedure.locals {
            let name = self.name(name);
            self.symbol(0x200, &words(&[distance.cast_unsigned(), *ty, name]));
        }
        for (name, ty) in procedure.registers {
            let name = self.name(name);
            let mut data = ty.to_le_bytes().to_vec();
            data.extend([17, 0]);
            data.extend(name.to_le_bytes());
            self.symbol(0x002, &data);
            self.symbol(0x211, &[1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 17, 0]);
        }
        self.symbol(0x006, &[]);
    }

    /// A program with this debug information. Procedures with a frame begin with
    /// the instructions that build it.
    pub fn build_exe(&self) -> Vec<u8> {
        let mut exe = build_empty_exe();
        for start in &self.frames {
            let at = 0x200 + usize::try_from(*start).unwrap_or(usize::MAX);
            exe[at..at + 3].copy_from_slice(&[0x55, 0x8b, 0xec]);
        }
        exe.extend(self.build());
        exe
    }

    pub fn global(&mut self, name: &str, section: u16, distance: u32, ty: u32) {
        let name = self.name(name);
        self.symbol(0x201, &words(&[distance, u32::from(section), ty, name]));
    }

    pub fn line(&mut self, section: u16, distance: u32, number: u16) {
        self.lines.push((section, distance, number));
    }

    /// Adds a record of any kind, also one the reader does not know.
    pub fn symbol(&mut self, kind: u16, data: &[u8]) {
        let length = u16::try_from(data.len() + 2).unwrap_or(u16::MAX);
        self.symbols.extend(length.to_le_bytes());
        self.symbols.extend(kind.to_le_bytes());
        self.symbols.extend(data);
    }

    /// The complete block with its trailer, ready to follow a program.
    pub fn build(&self) -> Vec<u8> {
        let parts = [
            (0x125_u16, 1_u16, self.build_symbols()),
            (0x127, 1, self.build_lines()),
            (0x12b, 0, self.build_types()),
            (0x130, 0, self.build_names()),
        ];
        let mut block = b"FB09".to_vec();
        block.extend([0; 4]);
        let mut directory = Vec::new();
        for (kind, module, data) in &parts {
            directory.extend(kind.to_le_bytes());
            directory.extend(module.to_le_bytes());
            directory.extend(words(&[count(&block), count(data)]));
            block.extend(data);
        }
        let position = count(&block).to_le_bytes();
        block.splice(4..8, position);
        block.extend([16, 0, 12, 0]);
        block.extend(words(&[count(&parts), 0, 0]));
        block.extend(directory);
        block.extend(b"FB09");
        block.extend((count(&block) + 4).to_le_bytes());
        block
    }

    fn name(&mut self, name: &str) -> u32 {
        self.names.push(name.to_owned());
        count(&self.names)
    }

    fn add_type(&mut self, data: Vec<u8>) -> u32 {
        self.types.push(data);
        0x0fff + count(&self.types)
    }

    fn build_symbols(&self) -> Vec<u8> {
        let mut data = vec![1, 0, 0, 0];
        data.extend(&self.symbols);
        data
    }

    /// One file with one part per section.
    fn build_lines(&self) -> Vec<u8> {
        let mut sections: Vec<u16> = self.lines.iter().map(|line| line.0).collect();
        sections.dedup();
        let mut data = vec![1, 0];
        data.extend(count(&sections).to_le_bytes().iter().take(2));
        data.extend(8_u32.to_le_bytes());
        data.extend(count(&sections).to_le_bytes().iter().take(2));
        data.extend(self.file.to_le_bytes());
        let mut parts = Vec::new();
        for section in &sections {
            data.extend((8 + 6 + 4 * count(&sections) + count(&parts)).to_le_bytes());
            let lines = || self.lines.iter().filter(|line| line.0 == *section);
            parts.extend(section.to_le_bytes());
            parts.extend(
                u16::try_from(lines().count())
                    .unwrap_or(u16::MAX)
                    .to_le_bytes(),
            );
            parts.extend(lines().flat_map(|line| line.1.to_le_bytes()));
            parts.extend(lines().flat_map(|line| line.2.to_le_bytes()));
        }
        data.extend(parts);
        data
    }

    fn build_types(&self) -> Vec<u8> {
        let mut data = words(&[1, count(&self.types)]);
        let mut records = Vec::new();
        for record in &self.types {
            data.extend((8 + 4 * count(&self.types) + count(&records)).to_le_bytes());
            records.extend(
                u16::try_from(record.len())
                    .unwrap_or(u16::MAX)
                    .to_le_bytes(),
            );
            records.extend(record);
        }
        data.extend(records);
        data
    }

    fn build_names(&self) -> Vec<u8> {
        let mut data = count(&self.names).to_le_bytes().to_vec();
        for name in &self.names {
            data.push(name.len().to_le_bytes()[0]);
            data.extend(name.bytes());
            data.push(0);
        }
        data
    }
}

/// Headers of a Win32 program with one empty code section at 0x1000 and one
/// data section at 0x2000, both 0x1000 bytes long in memory.
pub fn build_empty_exe() -> Vec<u8> {
    let mut exe = vec![0; 0x400];
    exe[..2].copy_from_slice(b"MZ");
    exe[0x3c] = 0x40;
    exe[0x40..0x44].copy_from_slice(b"PE\0\0");
    put16(&mut exe, 0x44, 0x14c);
    put16(&mut exe, 0x46, 2);
    put32(&mut exe, 0x48, 1_600_000_000);
    put16(&mut exe, 0x54, 0xe0);
    put16(&mut exe, 0x58, 0x10b);
    put32(&mut exe, 0x40 + 80, 0x3000);
    for (at, name, rva, start) in [
        (0x138, b".text", 0x1000, 0x200),
        (0x160, b".data", 0x2000, 0x300),
    ] {
        exe[at..at + 5].copy_from_slice(name);
        put32(&mut exe, at + 8, 0x1000);
        put32(&mut exe, at + 12, rva);
        put32(&mut exe, at + 16, 0x100);
        put32(&mut exe, at + 20, start);
    }
    exe
}

fn record(kind: u16) -> Vec<u8> {
    kind.to_le_bytes().to_vec()
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn count<T>(items: &[T]) -> u32 {
    u32::try_from(items.len()).unwrap_or(u32::MAX)
}

fn put16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
