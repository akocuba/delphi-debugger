//! The TD32 debug information inside the executable.
//!
//! Layout, all numbers little-endian, positions counted from the `FB09` mark:
//! the word after the mark points to a directory, whose 12-byte entries name
//! the subsections. Every record is checked here, so lookups cannot fail.

mod types;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::time::Instant;

use crate::bytes::{Bytes, offset, to_count, to_size};
use crate::pe::Headers;
use crate::survey::{Place, Record, Survey, Table};
use crate::{
    ClassInfo, Damage, DebugInfoCounts, FieldInfo, Member, Rva, Shape, Storage, SymbolsError,
    TypeId,
};
pub(crate) use types::Source;
use types::{CLASS_RECORD, RECORD_RECORD};

const MARK: &[u8] = b"FB09";
/// Delphi leaves a short gap between the section start and the mark.
const MARK_SEARCH: usize = 4096;
const FIRST_STORED_TYPE: u32 = 0x1000;

/// Stands for the place of a type record that cannot be read. Only a survey goes
/// on after one.
const UNREADABLE: usize = usize::MAX;

const MODULE: u16 = 0x120;
const SYMBOLS: u16 = 0x125;
const LINES: u16 = 0x127;
const TYPES: u16 = 0x12b;
const NAMES: u16 = 0x130;

const END: u16 = 0x0006;
const REGISTER_VARIABLE: u16 = 0x0002;
const TYPE_OF_MODULE: u16 = 0x0004;
const FRAME_VARIABLE: u16 = 0x0200;
const LOCAL_DATA: u16 = 0x0201;
const GLOBAL_DATA: u16 = 0x0202;
const LOCAL_PROCEDURE: u16 = 0x0204;
const GLOBAL_PROCEDURE: u16 = 0x0205;
const BLOCK: u16 = 0x0207;
const REGISTER_RANGE: u16 = 0x0211;
const REGISTER_RANGE_PART: usize = 10;
/// Known records that carry nothing a debugger needs.
const IGNORED: [u16; 9] = [
    0x0001, 0x0005, 0x0024, 0x0025, 0x0026, 0x0027, 0x0208, 0x0230, 0x0000,
];

#[derive(Debug, Default)]
pub(crate) struct Tables {
    names: Vec<Range<usize>>,
    types: Vec<Shape>,
    /// Where every type is described.
    records: Vec<usize>,
    /// Also records, which have fields too.
    classes: HashMap<TypeId, Class>,
    /// By name in lower case, because the compiler changes the case of units.
    class_names: HashMap<String, Vec<TypeId>>,
    modules: HashMap<u16, NameId>,
    /// The modules that list a class among their types.
    class_modules: HashMap<TypeId, Vec<u16>>,
    /// Types with an unsupported shape. Most have no name.
    unsupported_names: HashMap<TypeId, NameId>,
    /// Sorted by address. Overlapping ones in a damaged file only make answers
    /// wrong, never unsafe.
    pub procedures: Vec<Procedure>,
    pub globals: Vec<Variable>,
    /// Whether variables of units are written with the name of the unit.
    pub has_units: bool,
    /// Sorted by address.
    pub lines: Vec<Line>,
    /// By module.
    pub lost_lines: BTreeMap<u16, Vec<LostLine>>,
    pub files: Vec<String>,
    pub register_ranges: usize,
    pub skipped_records: usize,
}

#[derive(Debug)]
pub(crate) struct Class {
    name: NameId,
    size: u32,
    /// Nothing when they are written in an unknown way.
    members: Option<Members>,
}

#[derive(Debug, Default)]
struct Members {
    parent: Option<TypeId>,
    fields: Vec<Field>,
    properties: Vec<Property>,
    methods: Vec<NameId>,
}

#[derive(Debug)]
struct Property {
    name: NameId,
    /// Its own record, not the type of its value.
    ty: TypeId,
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
    pub ty: TypeId,
    pub variables: Vec<Variable>,
    /// The start of the procedure it stands in. No procedure begins there when
    /// the file is damaged.
    pub outer: Option<Rva>,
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

/// An entry for a line whose address lies behind its section. Everything else in
/// it can be read.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LostLine {
    pub number: u32,
    pub file: usize,
    pub place: Place,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NameId(usize);

pub(crate) fn read_tables(file: Bytes, headers: &Headers) -> Result<Tables, SymbolsError> {
    let base = find_mark(file, headers).ok_or(SymbolsError::NoDebugInfo)?;
    let mut reader = Reader::new(file, headers, None);
    reader.read(base)?;
    let tables = reader.tables;
    if tables.lines.is_empty() {
        return Err(explain_no_lines(tables.lost_places().next()));
    }
    Ok(tables)
}

/// A program that has only lines without an address is damaged.
pub(crate) fn explain_no_lines(lost: Option<Place>) -> SymbolsError {
    lost.map_or(SymbolsError::NoDebugInfo, |lost| lost.damage.into())
}

/// Reads the tables like [`read_tables`], but goes on after a place that cannot
/// be used.
pub(crate) fn survey_tables(file: Bytes, headers: &Headers) -> Option<Survey> {
    let base = find_mark(file, headers)?;
    let survey = Survey {
        start: base,
        sections: headers.sections.len(),
        ..Survey::default()
    };
    let mut reader = Reader::new(file, headers, Some(survey));
    let read = reader.read(base);
    // Nothing is left to stop at, because every step below allows damage.
    reader.allow(read, None).ok()?;
    let tables = reader.tables;
    Some(Survey {
        names: tables.names.len(),
        types: tables.types.len(),
        modules: tables.modules.len(),
        procedures: tables.procedures.len(),
        files: tables.files.len(),
        lost_lines: tables.lost_places().collect(),
        usable: tables.count(),
        ..reader.survey?
    })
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

/// What surrounds a record in a table of symbols.
#[derive(Default)]
struct Scopes {
    /// Procedures and blocks around the current record. A block belongs to the
    /// procedure outside it. Nothing for a procedure that cannot be read.
    open: Vec<Option<usize>>,
    /// Where the record of a procedure stands in this table.
    starts: HashMap<u32, Rva>,
    /// The place of the record around every procedure of this table.
    outer: Vec<u32>,
}

struct Reader<'a> {
    file: Bytes<'a>,
    headers: &'a Headers,
    tables: Tables,
    /// Where every type is described.
    records: Vec<usize>,
    /// Collects the places that cannot be used. Without it the first one stops
    /// the reader.
    survey: Option<Survey>,
    /// The table being read.
    table: Option<Table>,
}

impl<'a> Reader<'a> {
    fn new(file: Bytes<'a>, headers: &'a Headers, survey: Option<Survey>) -> Self {
        Self {
            file,
            headers,
            tables: Tables::default(),
            records: Vec::new(),
            survey,
            table: None,
        }
    }

    fn read(&mut self, base: usize) -> Result<(), Damage> {
        let mut entries = Vec::new();
        let read = self.read_directory(base, &mut entries);
        self.allow(read, None)?;
        if let Some(survey) = &mut self.survey {
            entries.iter().for_each(|entry| survey.add_table(entry));
        }
        // Other tables refer to names and types by number.
        for kind in [NAMES, MODULE, TYPES, SYMBOLS, LINES] {
            let started = Instant::now();
            for entry in entries.iter().filter(|entry| entry.kind == kind) {
                self.table = Some(*entry);
                let read = match kind {
                    NAMES => self.read_names(entry),
                    MODULE => self.read_module(entry),
                    TYPES => self.read_types(entry),
                    SYMBOLS => self.read_symbols(entry),
                    _ => self.read_lines(entry),
                };
                self.allow(read, None)?;
            }
            if let Some(survey) = &mut self.survey {
                survey.add_time(kind, started.elapsed());
            }
        }
        self.table = None;
        let (file, tables) = (self.file, &mut self.tables);
        tables.records = std::mem::take(&mut self.records);
        tables.procedures.sort_by_key(|procedure| procedure.start);
        tables.lines.sort_by_key(|line| line.at);
        let mut globals = tables.globals.iter();
        let has_units = globals.any(|variable| tables.name(variable.name, file).starts_with('@'));
        tables.has_units = has_units;
        Ok(())
    }

    /// Nothing for a place that cannot be used, when a survey is made. Otherwise
    /// the damage stops the reader.
    fn allow<T>(
        &mut self,
        read: Result<T, Damage>,
        record: Option<usize>,
    ) -> Result<Option<T>, Damage> {
        let damage = match read {
            Ok(found) => return Ok(Some(found)),
            Err(damage) => damage,
        };
        let record = record.and_then(|at| self.describe_record(at).ok());
        let Some(survey) = &mut self.survey else {
            return Err(damage);
        };
        survey.add_place(Place {
            damage,
            table: self.table,
            record,
        });
        Ok(None)
    }

    fn describe_record(&self, at: usize) -> Result<Record, Damage> {
        Ok(Record {
            start: at,
            length: self.file.u16(at)?,
            kind: self.file.u16(offset(at, 1, 2)?)?,
        })
    }

    fn read_directory(&mut self, base: usize, entries: &mut Vec<Table>) -> Result<(), Damage> {
        let file = self.file;
        let mut block = file.size(offset(base, 1, 4)?)?;
        let mut previous = 0;
        while block != 0 {
            let at = offset(base, 1, block)?;
            if block <= previous {
                let damage = Damage::new(at, "directory blocks form a loop");
                return Err(damage.because(block, previous));
            }
            previous = block;
            let header = usize::from(file.u16(at)?);
            let width = usize::from(file.u16(offset(at, 1, 2)?)?);
            let count = file.size(offset(at, 1, 4)?)?;
            if width < 12 {
                let damage = Damage::new(at, "directory entries are too short");
                return Err(damage.because(width, 12));
            }
            let first = offset(at, 1, header)?;
            file.take(first, offset(0, count, width)?)?;
            for index in 0..count {
                let read = self.read_entry(base, offset(first, index, width)?);
                entries.extend(self.allow(read, None)?);
            }
            block = file.size(offset(at, 1, 8)?)?;
        }
        Ok(())
    }

    fn read_entry(&self, base: usize, at: usize) -> Result<Table, Damage> {
        let file = self.file;
        let start = offset(base, 1, file.size(offset(at, 1, 4)?)?)?;
        let length = file.size(offset(at, 1, 8)?)?;
        file.take(start, length)?;
        Ok(Table {
            kind: file.u16(at)?,
            module: file.u16(offset(at, 1, 2)?)?,
            start,
            end: offset(start, 1, length)?,
        })
    }

    /// A length byte, the text and a zero. Longer texts continue in 256-byte steps.
    fn read_names(&mut self, entry: &Table) -> Result<(), Damage> {
        let count = self.file.u32(entry.start)?;
        let mut at = offset(entry.start, 1, 4)?;
        for _ in 0..count {
            let start = offset(at, 1, 1)?;
            let mut end = offset(start, 1, usize::from(self.file.u8(at)?))?;
            while end < entry.end && self.file.u8(end)? != 0 {
                end = offset(end, 1, 256)?;
            }
            if end >= entry.end {
                return Err(
                    Damage::new(at, "a name reaches past its table").because(end, entry.end)
                );
            }
            if let Some(survey) = &mut self.survey
                && end.saturating_sub(start) > usize::from(u8::MAX)
            {
                survey.long_names = survey.long_names.saturating_add(1);
                survey.first_long_name.get_or_insert(at);
            }
            self.tables.names.push(start..end);
            at = offset(end, 1, 1)?;
        }
        Ok(())
    }

    fn read_module(&mut self, entry: &Table) -> Result<(), Damage> {
        let name = self.read_name_id(offset(entry.start, 1, 8)?)?;
        self.tables.modules.insert(entry.module, name);
        Ok(())
    }

    fn read_types(&mut self, entry: &Table) -> Result<(), Damage> {
        let count = self.file.size(offset(entry.start, 1, 4)?)?;
        let first = offset(entry.start, 1, 8)?;
        self.file.take(first, offset(0, count, 4)?)?;
        let mut records = Vec::with_capacity(count);
        for index in 0..count {
            let found = self.find_type_record(entry, offset(first, index, 4)?);
            records.push(self.allow(found, None)?.unwrap_or(UNREADABLE));
        }
        self.records = records;
        let numbered = self.records.iter().copied().zip(FIRST_STORED_TYPE..);
        let numbered: Vec<_> = numbered.collect();
        for (at, number) in &numbered {
            let shape = if *at == UNREADABLE {
                Shape::Unsupported
            } else {
                let shape = self.read_shape(*at, TypeId(*number));
                let shape = self.allow(shape, Some(*at))?;
                shape.unwrap_or(Shape::Unsupported)
            };
            self.tables.types.push(shape);
        }
        for (at, number) in numbered.into_iter().filter(|(at, _)| *at != UNREADABLE) {
            if [CLASS_RECORD, RECORD_RECORD].contains(&self.file.u16(offset(at, 1, 2)?)?) {
                let read = self.read_class(at, TypeId(number));
                self.allow(read, Some(at))?;
            }
        }
        self.tables.mark_interfaces(self.file);
        Ok(())
    }

    fn find_type_record(&self, entry: &Table, position: usize) -> Result<usize, Damage> {
        let at = offset(entry.start, 1, self.file.size(position)?)?;
        let length = usize::from(self.file.u16(at)?);
        self.file.take(at, offset(2, 1, length)?)?;
        if length < 2 {
            return Err(Damage::new(at, "a type record is too short").because(length, 2));
        }
        Ok(at)
    }

    fn read_symbols(&mut self, entry: &Table) -> Result<(), Damage> {
        let mut at = offset(entry.start, 1, 4)?;
        let mut scopes = Scopes::default();
        let first = self.tables.procedures.len();
        while offset(at, 1, 4)? <= entry.end {
            let length = usize::from(self.file.u16(at)?);
            if length < 2 {
                break;
            }
            let next = offset(at, 1, offset(2, 1, length)?)?;
            if next > entry.end {
                let damage = Damage::new(at, "a symbol reaches past its table");
                let read = Err(damage.because(next, entry.end));
                self.allow::<()>(read, Some(at))?;
                break;
            }
            let read = self.read_symbol(at, length, entry, &mut scopes);
            self.allow(read, Some(at))?;
            at = next;
        }
        let own = self.tables.procedures.iter_mut().skip(first);
        for (procedure, outer) in own.zip(scopes.outer) {
            let start = scopes.starts.get(&outer).copied();
            procedure.outer = (outer != 0).then_some(start.unwrap_or(Rva(u32::MAX)));
        }
        Ok(())
    }

    fn read_symbol(
        &mut self,
        at: usize,
        length: usize,
        entry: &Table,
        scopes: &mut Scopes,
    ) -> Result<(), Damage> {
        let data = offset(at, 1, 4)?;
        let open = &mut scopes.open;
        match self.file.u16(offset(at, 1, 2)?)? {
            LOCAL_PROCEDURE | GLOBAL_PROCEDURE => {
                // Its end closes it also when the rest cannot be read.
                open.push(None);
                let procedure = self.read_procedure(data, entry.module)?;
                scopes.outer.push(self.file.u32(data)?);
                if let Ok(place) = u32::try_from(at.saturating_sub(entry.start)) {
                    scopes.starts.insert(place, procedure.start);
                }
                if let Some(own) = open.last_mut() {
                    *own = Some(self.tables.procedures.len());
                }
                self.tables.procedures.push(procedure);
            }
            BLOCK => open.push(open.last().copied().flatten()),
            END => {
                open.pop();
            }
            FRAME_VARIABLE => {
                let storage = Storage::Frame(self.file.i32(data)?);
                self.add_local(open, data, 4, 8, storage, entry.module)?;
            }
            REGISTER_VARIABLE => {
                self.add_local(open, data, 0, 6, Storage::Register, entry.module)?;
            }
            LOCAL_DATA | GLOBAL_DATA => {
                let section = self.file.u16(offset(data, 1, 4)?)?;
                let rva = self.headers.to_rva(section, self.file.u32(data)?, data)?;
                let variable =
                    self.read_variable(data, 8, 12, Storage::Global(rva), entry.module)?;
                self.tables.globals.push(variable);
            }
            TYPE_OF_MODULE => {
                let ty = TypeId(self.file.u32(data)?);
                match self.tables.shape(ty) {
                    Shape::Class(class) => {
                        let modules = self.tables.class_modules.entry(class).or_default();
                        modules.push(entry.module);
                    }
                    Shape::Unsupported => {
                        // Without a name nothing else gets worse.
                        if let Ok(name) = offset(data, 1, 6).and_then(|at| self.read_name_id(at)) {
                            self.tables.unsupported_names.insert(ty, name);
                        }
                    }
                    _ => {}
                }
            }
            REGISTER_RANGE => self.read_register_range(open, data, length)?,
            kind if IGNORED.contains(&kind) => {}
            _ => self.tables.skipped_records = self.tables.skipped_records.saturating_add(1),
        }
        Ok(())
    }

    fn read_procedure(&self, data: usize, module: u16) -> Result<Procedure, Damage> {
        let section = self.file.u16(offset(data, 1, 28)?)?;
        let distance = self.file.u32(offset(data, 1, 24)?)?;
        let start = self.headers.to_rva(section, distance, data)?;
        let length = self.file.u32(offset(data, 1, 12)?)?;
        let frame_start = self.file.u32(offset(data, 1, 16)?)?;
        if start.0.checked_add(length).is_none() {
            let damage = Damage::new(data, "a procedure reaches past the program");
            return Err(damage.because(to_count(length), to_count(u32::MAX)));
        }
        if frame_start > length {
            let damage = Damage::new(data, "a frame begins behind its procedure");
            return Err(damage.because(to_count(frame_start), to_count(length)));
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
            // Number 0 for library code. A wrong number tells nothing later.
            ty: TypeId(self.file.u32(offset(data, 1, 32)?)?),
            variables: Vec::new(),
            outer: None,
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
        let count = usize::from(self.file.u16(data)?);
        let expected = offset(4, count, REGISTER_RANGE_PART)?;
        if length != expected {
            let damage = Damage::new(data, "a register range has a wrong length");
            return Err(damage.because(length, expected));
        }
        let owner = open.last().copied().flatten();
        let owner = owner.and_then(|index| self.tables.procedures.get(index));
        let limit = owner.map_or(0, |procedure| procedure.length);
        let reason = match owner {
            Some(_) => "a register range reaches past its procedure",
            None => "a register range outside every procedure",
        };
        for index in 0..count {
            let part = offset(offset(data, 1, 2)?, index, REGISTER_RANGE_PART)?;
            let start = self.file.u32(part)?;
            let end = start.saturating_add(self.file.u32(offset(part, 1, 4)?)?);
            // A saturated end may only equal the limit in a damaged file.
            if end > limit || end == u32::MAX {
                let damage = Damage::new(part, reason);
                return Err(damage.because(to_count(end), to_count(limit)));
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
        if let Some(index) = ty.checked_sub(FIRST_STORED_TYPE) {
            let (index, count) = (to_size(index, at)?, self.tables.types.len());
            if index >= count {
                let damage = Damage::new(at, "type number outside the table");
                return Err(damage.because(index, count));
            }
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
            let damage = Damage::new(at, "name number outside the table");
            return Err(damage.because(id, self.tables.names.len()));
        }
        Ok(NameId(id))
    }

    /// The number of files comes before the number of sections.
    fn read_lines(&mut self, entry: &Table) -> Result<(), Damage> {
        let files = usize::from(self.file.u16(entry.start)?);
        for index in 0..files {
            let read = self.read_lines_of_file(entry, index);
            self.allow(read, None)?;
        }
        Ok(())
    }

    fn read_lines_of_file(&mut self, entry: &Table, index: usize) -> Result<(), Damage> {
        let position = offset(offset(entry.start, 1, 4)?, index, 4)?;
        let at = offset(entry.start, 1, self.file.size(position)?)?;
        let parts = usize::from(self.file.u16(at)?);
        let name = self.read_name_id(offset(at, 1, 2)?)?;
        let file = self.add_file(name);
        for part in 0..parts {
            let position = self.file.size(offset(offset(at, 1, 6)?, part, 4)?)?;
            let read = self.read_line_part(offset(entry.start, 1, position)?, entry, file);
            self.allow(read, None)?;
        }
        Ok(())
    }

    fn read_line_part(&mut self, at: usize, entry: &Table, file: usize) -> Result<(), Damage> {
        let section = self.file.u16(at)?;
        let count = usize::from(self.file.u16(offset(at, 1, 2)?)?);
        let addresses = offset(at, 1, 4)?;
        let numbers = offset(addresses, count, 4)?;
        let end = offset(numbers, count, 2)?;
        if end > entry.end {
            let damage = Damage::new(at, "a line table reaches past its place");
            return Err(damage.because(end, entry.end));
        }
        for index in 0..count {
            let address = offset(addresses, index, 4)?;
            let distance = self.file.u32(address)?;
            let number = u32::from(self.file.u16(offset(numbers, index, 2)?)?);
            let section = self.headers.find_section(section, address)?;
            match section.to_rva(distance, address) {
                Ok(at) => self.tables.lines.push(Line { at, number, file }),
                Err(damage) => {
                    let place = Place {
                        damage,
                        table: Some(*entry),
                        record: None,
                    };
                    let lost = self.tables.lost_lines.entry(entry.module).or_default();
                    lost.push(LostLine {
                        number,
                        file,
                        place,
                    });
                }
            }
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
        match ty.0.checked_sub(FIRST_STORED_TYPE) {
            None => to_simple_shape(ty),
            Some(index) => usize::try_from(index)
                .ok()
                .and_then(|index| self.types.get(index))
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
        // A property that reads a part of a record adds a copy of that part. Its
        // name is a zero and whatever was in the memory of the compiler.
        let fields = fields.filter(|field| !field.name.starts_with('\0'));
        Some(ClassInfo {
            parent: members.parent,
            size: class.size,
            fields: fields.collect(),
        })
    }

    pub fn find_member(&self, ty: TypeId, wanted: &str, file: Bytes) -> Option<Member> {
        let members = self.classes.get(&ty)?.members.as_ref()?;
        let wanted = wanted.to_lowercase();
        let is_wanted = |name: NameId| self.name(name, file).to_lowercase() == wanted;
        let is_property = members.properties.iter().any(|own| is_wanted(own.name));
        let is_method = members.methods.iter().any(|name| is_wanted(*name));
        match (is_property, is_method) {
            (true, _) => Some(Member::Property),
            (_, true) => Some(Member::Method),
            _ => None,
        }
    }

    /// Nothing when the class itself has no such property, or when the record of the
    /// property makes no sense.
    pub fn find_source(&self, ty: TypeId, property: &str, file: Bytes) -> Option<Source> {
        let members = self.classes.get(&ty)?.members.as_ref()?;
        let wanted = property.to_lowercase();
        let mut properties = members.properties.iter();
        let own = properties.find(|own| self.name(own.name, file).to_lowercase() == wanted)?;
        self.read_source(own.ty, file)
    }

    pub fn find_classes(&self, name: &str) -> &[TypeId] {
        let found = self.class_names.get(&name.to_lowercase());
        found.map_or(&[], Vec::as_slice)
    }

    pub fn lost_places(&self) -> impl Iterator<Item = Place> {
        self.lost_lines.values().flatten().map(|lost| lost.place)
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

fn to_simple_shape(ty: TypeId) -> Shape {
    let integer = |bytes, is_signed| Shape::Integer { bytes, is_signed };
    match ty.0 {
        0x04 => Shape::Currency,
        0x10 => integer(1, true),
        0x20 => integer(1, false),
        0x30 => Shape::Boolean { bytes: 1 },
        0x40 => Shape::Single,
        0x41 => Shape::Double,
        0x42 => Shape::Extended,
        0x61 => Shape::AnsiChar,
        0x71 => Shape::Char,
        0x72 => integer(2, true),
        0x73 => integer(2, false),
        0x74 => integer(4, true),
        0x75 => integer(4, false),
        0x76 => integer(8, true),
        0x77 => integer(8, false),
        // `Pointer`, which says nothing about what it points at.
        0x403 => Shape::Pointer,
        _ => Shape::Unsupported,
    }
}
