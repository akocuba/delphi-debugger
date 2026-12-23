//! The TD32 debug information inside the executable.
//!
//! Layout, all numbers little-endian, positions counted from the `FB09` mark:
//! the word after the mark points to a directory, whose 12-byte entries name
//! the subsections. Every record is checked here, so lookups cannot fail.

use std::collections::HashSet;
use std::ops::Range;

use crate::bytes::{Bytes, offset, to_size};
use crate::names::is_temporary;
use crate::pe::Headers;
use crate::{Damage, DebugInfoCounts, Rva, Shape, Storage, SymbolsError, TypeId};

const MARK: &[u8] = b"FB09";
/// Delphi leaves a short gap between the section start and the mark.
const MARK_SEARCH: usize = 4096;
const FIRST_STORED_TYPE: u32 = 0x1000;

const SYMBOLS: u16 = 0x125;
const LINES: u16 = 0x127;
const TYPES: u16 = 0x12b;
const NAMES: u16 = 0x130;

const END: u16 = 0x0006;
const REGISTER_VARIABLE: u16 = 0x0002;
const FRAME_VARIABLE: u16 = 0x0200;
const LOCAL_DATA: u16 = 0x0201;
const GLOBAL_DATA: u16 = 0x0202;
const LOCAL_PROCEDURE: u16 = 0x0204;
const GLOBAL_PROCEDURE: u16 = 0x0205;
const BLOCK: u16 = 0x0207;
/// Known records that carry nothing a debugger needs.
const IGNORED: [u16; 10] = [
    0x0001, 0x0004, 0x0005, 0x0024, 0x0025, 0x0026, 0x0027, 0x0208, 0x0230, 0x0000,
];

const INTEGER: u32 = 0x74;
const DOUBLE: u32 = 0x41;
const POINTER_RECORD: u16 = 0x0002;
const CLASS_RECORD: u16 = 0x0004;

#[derive(Debug, Default)]
pub(crate) struct Tables {
    names: Vec<Range<usize>>,
    types: Vec<Shape>,
    /// Sorted by address. Overlapping ones in a damaged file only make answers
    /// wrong, never unsafe.
    pub procedures: Vec<Procedure>,
    pub globals: Vec<Variable>,
    /// Sorted by address.
    pub lines: Vec<Line>,
    pub files: Vec<String>,
    pub skipped_records: usize,
}

#[derive(Debug)]
pub(crate) struct Procedure {
    pub start: Rva,
    pub length: u32,
    /// Distance to the first instruction with a complete frame, 0 without one.
    pub frame_start: u32,
    /// Distance the compiler gives for the end of the body. It is often too
    /// small, sometimes even inside an instruction.
    pub frame_end: u32,
    pub module: u16,
    pub name: NameId,
    pub variables: Vec<Variable>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Variable {
    pub module: u16,
    pub name: NameId,
    pub ty: TypeId,
    pub storage: Storage,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    pub at: Rva,
    pub number: u32,
    pub file: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NameId(usize);

struct Entry {
    kind: u16,
    module: u16,
    start: usize,
    end: usize,
}

pub(crate) fn read_tables(file: Bytes, headers: &Headers) -> Result<Tables, SymbolsError> {
    let base = find_mark(file, headers).ok_or(SymbolsError::NoDebugInfo)?;
    let entries = read_directory(file, base)?;
    let mut reader = Reader {
        file,
        headers,
        tables: Tables::default(),
    };
    // Other tables refer to names and types by number.
    for kind in [NAMES, TYPES, SYMBOLS, LINES] {
        for entry in entries.iter().filter(|entry| entry.kind == kind) {
            match kind {
                NAMES => reader.read_names(entry)?,
                TYPES => reader.read_types(entry)?,
                SYMBOLS => reader.read_symbols(entry)?,
                _ => reader.read_lines(entry)?,
            }
        }
    }
    let mut tables = reader.tables;
    tables.procedures.sort_by_key(|procedure| procedure.start);
    tables.lines.sort_by_key(|line| line.at);
    if tables.lines.is_empty() {
        return Err(SymbolsError::NoDebugInfo);
    }
    Ok(tables)
}

fn find_mark(file: Bytes, headers: &Headers) -> Option<usize> {
    let in_section = headers.sections.iter().find(|s| s.is_debug).and_then(|s| {
        let length = s.end.checked_sub(s.start)?.min(MARK_SEARCH);
        let found = file.take(s.start, length).ok()?;
        let distance = found.windows(MARK.len()).position(|bytes| bytes == MARK)?;
        s.start.checked_add(distance)
    });
    in_section.or_else(|| find_appended_mark(file))
}

/// Without a section the file ends with the mark and the distance back to it.
fn find_appended_mark(file: Bytes) -> Option<usize> {
    let trailer = file.len().checked_sub(8)?;
    if file.take(trailer, 4).ok()? != MARK {
        return None;
    }
    let start = file
        .len()
        .checked_sub(file.size(trailer.checked_add(4)?).ok()?)?;
    (file.take(start, 4).ok()? == MARK).then_some(start)
}

fn read_directory(file: Bytes, base: usize) -> Result<Vec<Entry>, Damage> {
    let mut entries = Vec::new();
    let mut block = file.size(offset(base, 1, 4)?)?;
    let mut previous = 0;
    while block != 0 {
        let at = offset(base, 1, block)?;
        if block <= previous {
            return Err(Damage {
                offset: at,
                reason: "directory blocks form a loop",
            });
        }
        previous = block;
        let header = usize::from(file.u16(at)?);
        let width = usize::from(file.u16(offset(at, 1, 2)?)?);
        let count = file.size(offset(at, 1, 4)?)?;
        if width < 12 {
            return Err(Damage {
                offset: at,
                reason: "directory entries are too short",
            });
        }
        let first = offset(at, 1, header)?;
        file.take(first, offset(0, count, width)?)?;
        for index in 0..count {
            entries.push(read_entry(file, base, offset(first, index, width)?)?);
        }
        block = file.size(offset(at, 1, 8)?)?;
    }
    Ok(entries)
}

fn read_entry(file: Bytes, base: usize, at: usize) -> Result<Entry, Damage> {
    let start = offset(base, 1, file.size(offset(at, 1, 4)?)?)?;
    let length = file.size(offset(at, 1, 8)?)?;
    file.take(start, length)?;
    Ok(Entry {
        kind: file.u16(at)?,
        module: file.u16(offset(at, 1, 2)?)?,
        start,
        end: offset(start, 1, length)?,
    })
}

struct Reader<'a> {
    file: Bytes<'a>,
    headers: &'a Headers,
    tables: Tables,
}

impl Reader<'_> {
    /// A length byte, the text and a zero. Longer texts continue in 256-byte steps.
    fn read_names(&mut self, entry: &Entry) -> Result<(), Damage> {
        let count = self.file.u32(entry.start)?;
        let mut at = offset(entry.start, 1, 4)?;
        for _ in 0..count {
            let start = offset(at, 1, 1)?;
            let mut end = offset(start, 1, usize::from(self.file.u8(at)?))?;
            while end < entry.end && self.file.u8(end)? != 0 {
                end = offset(end, 1, 256)?;
            }
            if end >= entry.end {
                return Err(Damage {
                    offset: at,
                    reason: "a name reaches past its table",
                });
            }
            self.tables.names.push(start..end);
            at = offset(end, 1, 1)?;
        }
        Ok(())
    }

    fn read_types(&mut self, entry: &Entry) -> Result<(), Damage> {
        let count = self.file.size(offset(entry.start, 1, 4)?)?;
        let first = offset(entry.start, 1, 8)?;
        self.file.take(first, offset(0, count, 4)?)?;
        let records = (0..count)
            .map(|index| {
                let position = self.file.size(offset(first, index, 4)?)?;
                let at = offset(entry.start, 1, position)?;
                let length = usize::from(self.file.u16(at)?);
                self.file.take(at, offset(2, 1, length)?)?;
                if length < 2 {
                    return Err(Damage {
                        offset: at,
                        reason: "a type record is too short",
                    });
                }
                Ok(at)
            })
            .collect::<Result<Vec<_>, _>>()?;
        for at in &records {
            let shape = self.read_shape(*at, &records)?;
            self.tables.types.push(shape);
        }
        Ok(())
    }

    /// Only a pointer to a class matters today. Everything else is unsupported.
    fn read_shape(&self, at: usize, records: &[usize]) -> Result<Shape, Damage> {
        if self.file.u16(offset(at, 1, 2)?)? != POINTER_RECORD {
            return Ok(Shape::Unsupported);
        }
        let target = self.file.u32(offset(at, 1, 6)?)?;
        let Some(index) = target.checked_sub(FIRST_STORED_TYPE) else {
            return Ok(Shape::Unsupported);
        };
        let class = *records.get(to_size(index, at)?).ok_or(Damage {
            offset: at,
            reason: "type number outside the table",
        })?;
        if self.file.u16(offset(class, 1, 2)?)? != CLASS_RECORD {
            return Ok(Shape::Unsupported);
        }
        let name = self.read_name_id(offset(class, 1, 24)?)?;
        Ok(Shape::Class(crate::names::make_readable(
            &self.tables.name(name, self.file),
        )))
    }

    fn read_symbols(&mut self, entry: &Entry) -> Result<(), Damage> {
        let mut at = offset(entry.start, 1, 4)?;
        // Procedures and blocks around the current record. A block belongs to
        // the procedure outside it.
        let mut open: Vec<Option<usize>> = Vec::new();
        while offset(at, 1, 4)? <= entry.end {
            let length = usize::from(self.file.u16(at)?);
            if length < 2 {
                break;
            }
            let next = offset(at, 1, offset(2, 1, length)?)?;
            if next > entry.end {
                return Err(Damage {
                    offset: at,
                    reason: "a symbol reaches past its table",
                });
            }
            let data = offset(at, 1, 4)?;
            match self.file.u16(offset(at, 1, 2)?)? {
                LOCAL_PROCEDURE | GLOBAL_PROCEDURE => {
                    let procedure = self.read_procedure(data, entry.module)?;
                    open.push(Some(self.tables.procedures.len()));
                    self.tables.procedures.push(procedure);
                }
                BLOCK => open.push(open.last().copied().flatten()),
                END => {
                    open.pop();
                }
                FRAME_VARIABLE => {
                    let storage = Storage::Frame(self.file.i32(data)?);
                    self.add_local(&open, data, 4, 8, storage, entry.module)?;
                }
                REGISTER_VARIABLE => {
                    self.add_local(&open, data, 0, 6, Storage::Register, entry.module)?;
                }
                LOCAL_DATA | GLOBAL_DATA => {
                    let section = self.file.u16(offset(data, 1, 4)?)?;
                    let rva = self.headers.to_rva(section, self.file.u32(data)?, data)?;
                    let variable =
                        self.read_variable(data, 8, 12, Storage::Global(rva), entry.module)?;
                    self.tables.globals.push(variable);
                }
                kind if IGNORED.contains(&kind) => {}
                _ => self.tables.skipped_records = self.tables.skipped_records.saturating_add(1),
            }
            at = next;
        }
        Ok(())
    }

    fn read_procedure(&self, data: usize, module: u16) -> Result<Procedure, Damage> {
        let section = self.file.u16(offset(data, 1, 28)?)?;
        let distance = self.file.u32(offset(data, 1, 24)?)?;
        let start = self.headers.to_rva(section, distance, data)?;
        let length = self.file.u32(offset(data, 1, 12)?)?;
        let frame_start = self.file.u32(offset(data, 1, 16)?)?;
        if start.0.checked_add(length).is_none() || frame_start > length {
            return Err(Damage {
                offset: data,
                reason: "a procedure reaches past the program",
            });
        }
        Ok(Procedure {
            start,
            length,
            // Behind the last instruction there is no place with a frame.
            frame_start: if frame_start == length {
                0
            } else {
                frame_start
            },
            frame_end: self.file.u32(offset(data, 1, 20)?)?,
            module,
            name: self.read_name_id(offset(data, 1, 36)?)?,
            variables: Vec::new(),
        })
    }

    fn add_local(
        &mut self,
        open: &[Option<usize>],
        data: usize,
        ty: usize,
        name: usize,
        storage: Storage,
        module: u16,
    ) -> Result<(), Damage> {
        let variable = self.read_variable(data, ty, name, storage, module)?;
        let owner = open.last().copied().flatten();
        if let Some(owner) = owner.and_then(|index| self.tables.procedures.get_mut(index)) {
            owner.variables.push(variable);
        }
        Ok(())
    }

    fn read_variable(
        &self,
        data: usize,
        ty: usize,
        name: usize,
        storage: Storage,
        module: u16,
    ) -> Result<Variable, Damage> {
        let at = offset(data, 1, ty)?;
        let ty = self.file.u32(at)?;
        if let Some(index) = ty.checked_sub(FIRST_STORED_TYPE)
            && to_size(index, at)? >= self.tables.types.len()
        {
            return Err(Damage {
                offset: at,
                reason: "type number outside the table",
            });
        }
        Ok(Variable {
            module,
            name: self.read_name_id(offset(data, 1, name)?)?,
            ty: TypeId(ty),
            storage,
        })
    }

    /// Names are numbered from 1. Zero means no name.
    fn read_name_id(&self, at: usize) -> Result<NameId, Damage> {
        let id = self.file.size(at)?;
        if id > self.tables.names.len() {
            return Err(Damage {
                offset: at,
                reason: "name number outside the table",
            });
        }
        Ok(NameId(id))
    }

    /// The number of files comes before the number of sections.
    fn read_lines(&mut self, entry: &Entry) -> Result<(), Damage> {
        let files = usize::from(self.file.u16(entry.start)?);
        for index in 0..files {
            let position = self
                .file
                .size(offset(offset(entry.start, 1, 4)?, index, 4)?)?;
            let at = offset(entry.start, 1, position)?;
            let parts = usize::from(self.file.u16(at)?);
            let name = self.read_name_id(offset(at, 1, 2)?)?;
            let file = self.add_file(name);
            for part in 0..parts {
                let position = self.file.size(offset(offset(at, 1, 6)?, part, 4)?)?;
                self.read_line_part(offset(entry.start, 1, position)?, entry, file)?;
            }
        }
        Ok(())
    }

    fn read_line_part(&mut self, at: usize, entry: &Entry, file: usize) -> Result<(), Damage> {
        let section = self.file.u16(at)?;
        let count = usize::from(self.file.u16(offset(at, 1, 2)?)?);
        let addresses = offset(at, 1, 4)?;
        let numbers = offset(addresses, count, 4)?;
        if offset(numbers, count, 2)? > entry.end {
            return Err(Damage {
                offset: at,
                reason: "a line table reaches past its place",
            });
        }
        for index in 0..count {
            let address = offset(addresses, index, 4)?;
            let distance = self.file.u32(address)?;
            self.tables.lines.push(Line {
                at: self.headers.to_rva(section, distance, address)?,
                number: u32::from(self.file.u16(offset(numbers, index, 2)?)?),
                file,
            });
        }
        Ok(())
    }

    fn add_file(&mut self, name: NameId) -> usize {
        let name = self.tables.name(name, self.file);
        let known = self.tables.files.iter().position(|file| *file == name);
        known.unwrap_or_else(|| {
            self.tables.files.push(name);
            self.tables.files.len().saturating_sub(1)
        })
    }
}

impl Tables {
    pub fn name(&self, id: NameId, file: Bytes) -> String {
        let range = id.0.checked_sub(1).and_then(|index| self.names.get(index));
        range
            .and_then(|range| file.take(range.start, range.len()).ok())
            .map(|text| String::from_utf8_lossy(text).into_owned())
            .unwrap_or_default()
    }

    pub fn shape(&self, ty: TypeId) -> Shape {
        match ty.0 {
            INTEGER => Shape::Integer,
            DOUBLE => Shape::Double,
            stored => stored
                .checked_sub(FIRST_STORED_TYPE)
                .and_then(|index| self.types.get(usize::try_from(index).ok()?))
                .cloned()
                .unwrap_or(Shape::Unsupported),
        }
    }

    pub fn count(&self) -> DebugInfoCounts {
        let mut counts = DebugInfoCounts {
            lines: self.lines.len(),
            skipped_records: self.skipped_records,
            ..DebugInfoCounts::default()
        };
        let starts: HashSet<Rva> = self.lines.iter().map(|line| line.at).collect();
        for procedure in &self.procedures {
            if !starts.contains(&procedure.start) {
                continue;
            }
            counts.procedures_with_lines = counts.procedures_with_lines.saturating_add(1);
            if procedure.frame_start == 0 {
                counts.procedures_without_frame = counts.procedures_without_frame.saturating_add(1);
            }
            for variable in &procedure.variables {
                counts.variables = counts.variables.saturating_add(1);
                if variable.storage == Storage::Register {
                    counts.register_variables = counts.register_variables.saturating_add(1);
                }
            }
        }
        counts
    }
}

/// Splits the names a user wrote from the ones the compiler added.
pub(crate) fn hide_temporaries(names: Vec<(String, Variable)>) -> (Vec<(String, Variable)>, usize) {
    let total = names.len();
    let visible: Vec<_> = names
        .into_iter()
        .filter(|(name, _)| !is_temporary(name))
        .collect();
    let hidden = total.saturating_sub(visible.len());
    (visible, hidden)
}
