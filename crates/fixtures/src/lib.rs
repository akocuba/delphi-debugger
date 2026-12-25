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
mod types;

pub use types::METHOD;

pub use build::{sample_client, sample_exe, sample_exe_with};
pub use heap::DelphiHeap;
pub use memory::MemoryPieces;
pub use sample::{SAMPLE_CLASS, SAMPLE_FILE, SampleLines, add_debug_info};

pub const INTEGER: u32 = 0x74;
pub const DOUBLE: u32 = 0x41;
pub const CURRENCY: u32 = 0x04;
pub const EXTENDED: u32 = 0x42;

/// Debug information of one unit, or of several after [`DebugInfo::next_unit`].
pub struct DebugInfo {
    names: Vec<String>,
    types: Vec<Vec<u8>>,
    symbols: Vec<u8>,
    unit: Option<u32>,
    lines: Vec<LineEntry>,
    file: u32,
    /// The tables of the units before this one.
    finished: Vec<(u16, u16, Vec<u8>)>,
    module: u16,
    /// Where procedures with a frame begin in the code section, and the code that
    /// follows the frame.
    frames: Vec<(u32, Vec<u8>)>,
}

struct LineEntry {
    file: u32,
    section: u16,
    distance: u32,
    number: u16,
}

/// Before the first symbol.
const SIGNATURE: u32 = 4;
/// Where a program from [`DebugInfo::build_exe`] expects to be loaded.
const IMAGE_BASE: u32 = 0x40_0000;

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
            unit: None,
            lines: Vec::new(),
            file: 0,
            finished: Vec::new(),
            module: 1,
            frames: Vec::new(),
        };
        info.file = info.name(file);
        info
    }

    /// Returns the place of its record for [`Self::nested_procedure`].
    pub fn procedure(&mut self, procedure: &Procedure) -> u32 {
        let place = u32::try_from(self.symbols.len()).unwrap_or(u32::MAX);
        if procedure.section == 1 && procedure.frame_start > 0 {
            self.frames.push((procedure.distance, Vec::new()));
        }
        self.procedure_without_frame(procedure);
        place + SIGNATURE
    }

    /// A procedure of a type made by [`Self::routine`]. The code follows the
    /// instructions that build the frame.
    pub fn procedure_with_code(&mut self, procedure: &Procedure, ty: u32, code: &[u8]) {
        self.put_code(procedure, code);
        self.add_procedure(procedure, ty);
    }

    /// For a procedure that is already there.
    pub fn put_code(&mut self, procedure: &Procedure, code: &[u8]) {
        self.frames.push((procedure.distance, code.to_vec()));
    }

    /// A procedure inside the one whose record stands at `outer`.
    pub fn nested_procedure(&mut self, procedure: &Procedure, outer: u32) -> u32 {
        let place = self.procedure(procedure) - SIGNATURE;
        let link = usize::try_from(place).unwrap_or(usize::MAX) + 4;
        self.symbols[link..link + 4].copy_from_slice(&outer.to_le_bytes());
        place + SIGNATURE
    }

    /// Optimized code keeps the numbers of the frame in the debug information
    /// also when it builds none.
    pub fn procedure_without_frame(&mut self, procedure: &Procedure) {
        self.add_procedure(procedure, 0);
    }

    fn add_procedure(&mut self, procedure: &Procedure, ty: u32) {
        let name = self.name(procedure.name);
        let mut data = vec![0; 12];
        data.extend(procedure.length.to_le_bytes());
        data.extend(procedure.frame_start.to_le_bytes());
        data.extend(procedure.frame_end.to_le_bytes());
        data.extend(procedure.distance.to_le_bytes());
        data.extend(u32::from(procedure.section).to_le_bytes());
        data.extend(ty.to_le_bytes());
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
        for (start, code) in &self.frames {
            let at = 0x200 + usize::try_from(*start).unwrap_or(usize::MAX);
            exe[at..at + 3].copy_from_slice(&[0x55, 0x8b, 0xec]);
            exe[at + 3..at + 3 + code.len()].copy_from_slice(code);
        }
        exe.extend(self.build());
        exe
    }

    /// The address that code uses for a place in the data section.
    pub fn address_of_data(distance: u32) -> [u8; 4] {
        (IMAGE_BASE + 0x2000 + distance).to_le_bytes()
    }

    pub fn global(&mut self, name: &str, section: u16, distance: u32, ty: u32) {
        let name = self.name(name);
        self.symbol(0x201, &words(&[distance, u32::from(section), ty, name]));
    }

    /// The name of the unit everything belongs to.
    pub fn unit(&mut self, name: &str) {
        self.unit = Some(self.name(name));
    }

    /// Lists a type among the ones of the unit.
    pub fn type_of_unit(&mut self, name: &str, ty: u32) {
        let name = self.name(name).to_le_bytes();
        let data = [&ty.to_le_bytes()[..], &[4, 0], &name, &[0; 4]];
        self.symbol(4, &data.concat());
    }

    pub fn line(&mut self, section: u16, distance: u32, number: u16) {
        self.lines.push(LineEntry {
            file: self.file,
            section,
            distance,
            number,
        });
    }

    /// Gives a line an address behind its section, as some programs have.
    pub fn lose_line(&mut self, number: u16) {
        let lost = self.lines.iter_mut().filter(|line| line.number == number);
        lost.for_each(|line| line.distance = u32::MAX / 2);
    }

    /// The lines that follow come from another file, as the ones of generic code
    /// from a library do.
    pub fn next_file(&mut self, file: &str) {
        self.file = self.name(file);
    }

    /// Everything that follows belongs to another unit with its own file.
    pub fn next_unit(&mut self, name: &str, file: &str) {
        self.finish_unit();
        self.module += 1;
        self.unit(name);
        self.next_file(file);
    }

    fn finish_unit(&mut self) {
        let tables = self.build_unit();
        self.finished.extend(tables);
        self.unit = None;
        self.symbols.clear();
        self.lines.clear();
    }

    fn build_unit(&self) -> Vec<(u16, u16, Vec<u8>)> {
        let unit = self.unit.map(|name| words(&[0, 0, name, 0, 0]));
        let mut tables = Vec::new();
        tables.extend(unit.map(|data| (0x120, self.module, data)));
        tables.push((0x125, self.module, self.build_symbols()));
        tables.push((0x127, self.module, self.build_lines()));
        tables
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
        let shared = [
            (0x12b_u16, 0_u16, self.build_types()),
            (0x130, 0, self.build_names()),
        ];
        let own = self.build_unit();
        let parts: Vec<_> = self.finished.iter().chain(&own).chain(&shared).collect();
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

    /// One part for every run of lines in the same file and section.
    fn build_lines(&self) -> Vec<u8> {
        let mut files: Vec<u32> = self.lines.iter().map(|line| line.file).collect();
        files.dedup();
        if files.is_empty() {
            files.push(self.file);
        }
        let mut data = vec![];
        data.extend(half(files.len()));
        data.extend([0; 2]);
        let first = 4 + 4 * count(&files);
        let mut blocks = Vec::new();
        for file in &files {
            data.extend((first + count(&blocks)).to_le_bytes());
            let start = first + count(&blocks);
            blocks.extend(self.build_file(*file, start));
        }
        data.extend(blocks);
        data
    }

    fn build_file(&self, file: u32, start: u32) -> Vec<u8> {
        let own: Vec<_> = self.lines.iter().filter(|line| line.file == file).collect();
        let parts: Vec<_> = own.chunk_by(|a, b| a.section == b.section).collect();
        let mut data = half(parts.len()).to_vec();
        data.extend(file.to_le_bytes());
        let mut blocks = Vec::new();
        for lines in &parts {
            data.extend((start + 6 + 4 * count(&parts) + count(&blocks)).to_le_bytes());
            blocks.extend(lines[0].section.to_le_bytes());
            blocks.extend(half(lines.len()));
            blocks.extend(lines.iter().flat_map(|line| line.distance.to_le_bytes()));
            blocks.extend(lines.iter().flat_map(|line| line.number.to_le_bytes()));
        }
        data.extend(blocks);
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

fn half(number: usize) -> [u8; 2] {
    u16::try_from(number).unwrap_or(u16::MAX).to_le_bytes()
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
    put32(&mut exe, 0x40 + 52, IMAGE_BASE);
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
