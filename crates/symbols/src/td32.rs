//! The TD32 debug information inside the executable.
//!
//! Layout, all numbers little-endian, positions counted from the `FB09` mark:
//! the word after the mark points to a directory, whose 12-byte entries name
//! the subsections. Every record is checked here, so lookups cannot fail.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::bytes::{Bytes, offset, to_size};
use crate::names::is_temporary;
use crate::pe::Headers;
use crate::{
    ClassInfo, Damage, DebugInfoCounts, FieldInfo, Rva, Shape, Storage, SymbolsError, TypeId,
};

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
const REGISTER_RANGE: u16 = 0x0211;
const REGISTER_RANGE_PART: usize = 10;
/// Known records that carry nothing a debugger needs.
const IGNORED: [u16; 10] = [
    0x0001, 0x0004, 0x0005, 0x0024, 0x0025, 0x0026, 0x0027, 0x0208, 0x0230, 0x0000,
];

const POINTER_RECORD: u16 = 0x0002;
const CLASS_RECORD: u16 = 0x0004;
const PROPERTY_RECORD: u16 = 0x0035;
const TEXT_RECORD: u16 = 0x003a;
/// Set in pointers the source does not show: objects and `var` parameters.
const HIDDEN_POINTER: u16 = 0x0020;

const FIELD_LIST: u16 = 0x0204;
const BASE: u16 = 0x0400;
const FIELD: u16 = 0x0406;
const CLASS_FIELD: u16 = 0x0407;
const METHOD: u16 = 0x0408;
const CLASS_POINTER: u16 = 0x040a;
/// Larger distances would be written in another way.
const FIRST_LONG_NUMBER: u16 = 0x8000;

#[derive(Debug, Default)]
pub(crate) struct Tables {
    names: Vec<Range<usize>>,
    types: Vec<Shape>,
    classes: HashMap<TypeId, Class>,
    /// By name in lower case, because the compiler changes the case of units.
    class_names: HashMap<String, Vec<TypeId>>,
    /// Sorted by address. Overlapping ones in a damaged file only make answers
    /// wrong, never unsafe.
    pub procedures: Vec<Procedure>,
    pub globals: Vec<Variable>,
    /// Whether variables of units are written with the name of the unit.
    pub has_units: bool,
    /// Sorted by address.
    pub lines: Vec<Line>,
    pub files: Vec<String>,
    pub register_ranges: usize,
    pub skipped_records: usize,
}

#[derive(Debug)]
pub(crate) struct Class {
    size: u16,
    /// Nothing when they are written in an unknown way.
    members: Option<Members>,
}

#[derive(Debug, Default)]
struct Members {
    parent: Option<TypeId>,
    fields: Vec<Field>,
    properties: Vec<NameId>,
}

#[derive(Debug)]
struct Field {
    name: NameId,
    offset: u16,
    ty: TypeId,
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
    let mut globals = tables.globals.iter();
    let has_units = globals.any(|variable| tables.name(variable.name, file).starts_with('@'));
    tables.has_units = has_units;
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
        for (at, number) in records.iter().zip(FIRST_STORED_TYPE..) {
            if self.file.u16(offset(*at, 1, 2)?)? == CLASS_RECORD {
                self.read_class(*at, TypeId(number), &records)?;
            }
        }
        Ok(())
    }

    fn read_shape(&self, at: usize, records: &[usize]) -> Result<Shape, Damage> {
        let kind = self.file.u16(offset(at, 1, 2)?)?;
        if kind == TEXT_RECORD {
            return Ok(Shape::Text);
        }
        if kind != POINTER_RECORD || self.file.u16(offset(at, 1, 4)?)? & HIDDEN_POINTER == 0 {
            return Ok(Shape::Unsupported);
        }
        let target = TypeId(self.file.u32(offset(at, 1, 6)?)?);
        Ok(match self.find_record(target, records, at)? {
            Some(record) if self.file.u16(offset(record, 1, 2)?)? == CLASS_RECORD => {
                Shape::Class(target)
            }
            _ => Shape::Reference(target),
        })
    }

    /// Where a type is described. Nothing for the simple ones.
    fn find_record(
        &self,
        ty: TypeId,
        records: &[usize],
        at: usize,
    ) -> Result<Option<usize>, Damage> {
        let Some(index) = ty.0.checked_sub(FIRST_STORED_TYPE) else {
            return Ok(None);
        };
        let record = records.get(to_size(index, at)?).ok_or(Damage {
            offset: at,
            reason: "type number outside the table",
        })?;
        Ok(Some(*record))
    }

    /// A class whose fields cannot be read is not a reason to refuse the file.
    fn read_class(&mut self, at: usize, ty: TypeId, records: &[usize]) -> Result<(), Damage> {
        let count = self.file.u16(offset(at, 1, 4)?)?;
        let list = TypeId(self.file.u32(offset(at, 1, 6)?)?);
        let name = self.read_name_id(offset(at, 1, 24)?)?;
        let size = self.file.u16(offset(at, 1, 28)?)?;
        let members = match self.find_record(list, records, at)? {
            Some(list) => self.read_members(list, count, records)?,
            None => (count == 0).then(Members::default),
        };
        if members.is_none() {
            self.tables.skipped_records = self.tables.skipped_records.saturating_add(1);
        }
        let class = Class { size, members };
        let name = self.tables.name(name, self.file).to_lowercase();
        self.tables.class_names.entry(name).or_default().push(ty);
        self.tables.classes.insert(ty, class);
        Ok(())
    }

    /// The base class and the fields. Nothing unless exactly `count` members of
    /// known kinds fill the list.
    fn read_members(
        &self,
        list: usize,
        count: u16,
        records: &[usize],
    ) -> Result<Option<Members>, Damage> {
        let end = offset(list, 1, offset(2, 1, usize::from(self.file.u16(list)?))?)?;
        if self.file.u16(offset(list, 1, 2)?)? != FIELD_LIST {
            return Ok(None);
        }
        let mut at = offset(list, 1, 4)?;
        let mut parent = None;
        let (mut fields, mut properties) = (Vec::new(), Vec::new());
        let mut found = 0_u16;
        while at < end {
            // Filling between members says how long it is.
            let first = self.file.u8(at)?;
            if first >= 0xf0 {
                at = offset(at, 1, usize::from(first & 0x0f).max(1))?;
                continue;
            }
            let kind = self.file.u16(at)?;
            let length = match kind {
                BASE => 10,
                FIELD => 18,
                CLASS_FIELD => 16,
                METHOD => 12,
                CLASS_POINTER => 8,
                _ => return Ok(None),
            };
            // The last filling may be missing.
            if offset(at, 1, length)? > offset(end, 1, 2)? {
                return Ok(None);
            }
            if kind == BASE {
                let base = TypeId(self.file.u32(offset(at, 1, 2)?)?);
                parent = self.find_record(base, records, at)?.map(|_| base);
            }
            if kind == FIELD {
                let distance = self.file.u16(offset(at, 1, 16)?)?;
                if distance >= FIRST_LONG_NUMBER {
                    return Ok(None);
                }
                let ty = TypeId(self.file.u32(offset(at, 1, 2)?)?);
                let name = self.read_name_id(offset(at, 1, 8)?)?;
                let record = self.find_record(ty, records, at)?;
                let kind = record.map(|record| self.file.u16(offset(record, 1, 2)?));
                // Properties stand among fields, but have no place in the object.
                if kind.transpose()? == Some(PROPERTY_RECORD) {
                    properties.push(name);
                } else {
                    fields.push(Field {
                        name,
                        offset: distance,
                        ty,
                    });
                }
            }
            found = found.saturating_add(1);
            at = offset(at, 1, length)?;
        }
        Ok((found == count).then_some(Members {
            parent,
            fields,
            properties,
        }))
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
                REGISTER_RANGE => self.read_register_range(&open, data, length)?,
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

    /// How many ranges, and for each its start, length and register. They must
    /// lie inside the procedure.
    fn read_register_range(
        &mut self,
        open: &[Option<usize>],
        data: usize,
        length: usize,
    ) -> Result<(), Damage> {
        let damage = Damage {
            offset: data,
            reason: "a register range has a wrong length",
        };
        let count = usize::from(self.file.u16(data)?);
        if length != offset(4, count, REGISTER_RANGE_PART)? {
            return Err(damage);
        }
        let owner = open.last().copied().flatten();
        let owner = owner.and_then(|index| self.tables.procedures.get(index));
        let limit = owner.map_or(0, |procedure| procedure.length);
        for index in 0..count {
            let part = offset(offset(data, 1, 2)?, index, REGISTER_RANGE_PART)?;
            let start = self.file.u32(part)?;
            let end = start.checked_add(self.file.u32(offset(part, 1, 4)?)?);
            if end.is_none_or(|end| end > limit) {
                return Err(damage);
            }
        }
        self.tables.register_ranges = self.tables.register_ranges.saturating_add(1);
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
        let integer = |bytes, is_signed| Shape::Integer { bytes, is_signed };
        match ty.0 {
            0x04 => Shape::Currency,
            0x20 => integer(1, false),
            0x30 => Shape::Boolean,
            0x40 => Shape::Single,
            0x41 => Shape::Double,
            0x71 => Shape::Char,
            0x72 => integer(2, true),
            0x73 => integer(2, false),
            0x74 => integer(4, true),
            0x75 => integer(4, false),
            0x76 => integer(8, true),
            0x77 => integer(8, false),
            stored => stored
                .checked_sub(FIRST_STORED_TYPE)
                .and_then(|index| self.types.get(usize::try_from(index).ok()?))
                .copied()
                .unwrap_or(Shape::Unsupported),
        }
    }

    /// Nothing when the type is no class or its fields cannot be read.
    pub fn class(&self, ty: TypeId, file: Bytes) -> Option<ClassInfo> {
        let class = self.classes.get(&ty)?;
        let members = class.members.as_ref()?;
        let fields = members.fields.iter().map(|field| FieldInfo {
            name: self.name(field.name, file),
            offset: u32::from(field.offset),
            ty: field.ty,
        });
        let properties = members.properties.iter();
        Some(ClassInfo {
            parent: members.parent,
            size: u32::from(class.size),
            fields: fields.collect(),
            properties: properties.map(|name| self.name(*name, file)).collect(),
        })
    }

    pub fn find_classes(&self, name: &str) -> &[TypeId] {
        let found = self.class_names.get(&name.to_lowercase());
        found.map_or(&[], Vec::as_slice)
    }

    pub fn count(&self) -> DebugInfoCounts {
        let mut counts = DebugInfoCounts {
            lines: self.lines.len(),
            register_ranges: self.register_ranges,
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
