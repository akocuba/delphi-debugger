//! Questions about lines, addresses and variables.

use std::borrow::Borrow;
use std::ops::{Range, RangeInclusive};

use crate::bytes::Bytes;
use crate::names::{is_temporary, make_readable};
use crate::td32::{Line, Procedure, Source, Variable};
use crate::{
    ClassInfo, Enumeration, Member, Passing, PropertySource, Rva, Shape, Storage, Symbols, TypeId,
};

/// More only in a damaged file.
const MOST_ANCESTORS: usize = 64;
const MOST_DIMENSIONS: usize = 16;
const MOST_NESTED: usize = 16;
/// `push ebp; mov ebp, esp`
const BUILD_FRAME: [u8; 3] = [0x55, 0x8b, 0xec];
/// How much code at the start of a procedure may deal with its parameters.
const ENTRY_CODE: usize = 160;
const STORE_REGISTER: u8 = 0x89;
const LOAD_REGISTER: u8 = 0x8b;
const TAKE_ADDRESS: u8 = 0x8d;
/// The register that says where to copy to.
const DESTINATION: u8 = 7;
/// Up to this size a record is copied through registers.
const SMALL_RECORD: u32 = 8;

/// Where a breakpoint can really stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopPlace {
    pub at: Rva,
    /// Differs from the requested line when that line only builds the frame.
    pub line: u32,
    /// The byte the file has there. No relocation changes the first byte of an
    /// instruction.
    pub code: u8,
    /// See [`CodePlace::lost_lines`].
    pub lost_lines: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineError {
    UnknownFile,
    NoCode(Nearby),
    /// The line has code, but its address cannot be used.
    Lost(Nearby),
}

/// The nearest lines of the file where a breakpoint can stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby {
    pub before: Option<NearLine>,
    pub after: Option<NearLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NearLine {
    pub line: u32,
    /// The first one, when several have code of this line.
    pub procedure: String,
    pub places: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodePlace {
    pub procedure: String,
    pub file: String,
    pub line: u32,
    /// How many lines of the same unit have an address that cannot be used. This
    /// code may belong to one of them instead.
    pub lost_lines: usize,
}

/// What is known about any procedure, also one from a library without lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcedureInfo {
    pub name: String,
    pub start: Rva,
    /// Its first instructions build a frame. False does not prove that it has
    /// none, only that nobody should count on one.
    pub builds_frame: bool,
    /// See [`CodePlace::lost_lines`]. Without them a procedure that has no line may
    /// still have a source.
    pub lost_lines: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableInfo {
    pub name: String,
    pub ty: TypeId,
    pub storage: Storage,
    pub passing: Passing,
}

/// Variables that can be named at one address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// False while the procedure builds or removes its frame, or never has one.
    /// Local variables cannot be read then.
    pub frame_ready: bool,
    pub locals: Vec<VariableInfo>,
    /// Typed constants from inside a procedure whose address stands in the code of
    /// this one. The debug information does not say where they belong.
    pub constants: Vec<VariableInfo>,
    /// Variables of the unit the procedure belongs to.
    pub globals: Vec<VariableInfo>,
    pub hidden_temporaries: usize,
    /// The start of the procedure this one stands inside. It can use the variables
    /// of that one too. No scope is there when the file is damaged.
    pub outer: Option<Rva>,
}

/// What a name means in a class or its ancestors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InClass {
    Field,
    /// A property or a method, and the class that has it.
    Member(String, Member),
    Nothing,
    /// Some of the classes cannot be read.
    Unknown,
}

/// A typed constant from inside a procedure of the unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InnerConstant {
    pub variable: VariableInfo,
    /// Procedures with its address in their code.
    pub users: Vec<String>,
    /// The procedure that was asked about may see it: nobody is known to use it, or
    /// a user stands inside the same outermost procedure.
    pub may_be_seen: bool,
}

/// Addresses that mean a variable, and those of its neighbors, which prove nothing.
struct Proof {
    own: Range<u32>,
    rivals: Vec<Range<u32>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoundClasses {
    InUnit(Vec<TypeId>),
    /// The unit is not written, so it may be the class of another one.
    ByName(Vec<TypeId>),
}

impl Symbols {
    /// Finds the first instruction of a line in every procedure that contains it.
    /// Ask [`Symbols::count_lost`] whether some are missing.
    pub fn find_line(&self, file: &str, line: u32) -> Result<Vec<StopPlace>, LineError> {
        let is_known = self
            .tables
            .files
            .iter()
            .any(|name| is_same_file(name, file));
        if !is_known {
            return Err(LineError::UnknownFile);
        }
        let is_wanted = |entry: &&Line| self.is_in_file(entry.file, file);
        let mut in_file: Vec<&Line> = self.tables.lines.iter().filter(is_wanted).collect();
        // Stable, so the entries of one line stay sorted by address.
        in_file.sort_by_key(|entry| entry.number);
        let start = in_file.partition_point(|entry| entry.number < line);
        let end = in_file.partition_point(|entry| entry.number <= line);
        let part = |range| in_file.get(range).unwrap_or_default();
        let found = self.find_stops(part(start..end));
        if !found.is_empty() {
            return Ok(found);
        }
        let mut before = part(0..start).chunk_by(is_same_line).rev();
        let mut after = part(end..in_file.len()).chunk_by(is_same_line);
        let nearest = Nearby {
            before: before.find_map(|entries| self.describe_near(entries)),
            after: after.find_map(|entries| self.describe_near(entries)),
        };
        Err(match self.count_lost(file, line) {
            0 => LineError::NoCode(nearest),
            _ => LineError::Lost(nearest),
        })
    }

    /// How many times the line has code at an address that cannot be used.
    pub fn count_lost(&self, file: &str, line: u32) -> usize {
        let lost = self.tables.lost_lines.values().flatten();
        lost.filter(|lost| lost.number == line && self.is_in_file(lost.file, file))
            .count()
    }

    /// Where the entries of one line can stop, once per procedure.
    fn find_stops(&self, entries: &[&Line]) -> Vec<StopPlace> {
        let mut found: Vec<(Rva, StopPlace)> = Vec::new();
        for entry in entries {
            // The end of a unit is written as a line too, behind its last
            // procedure.
            let Some(procedure) = self.procedure_at(entry.at) else {
                continue;
            };
            if found.iter().all(|(start, _)| *start != procedure.start) {
                let place = self.skip_entry(procedure, entry);
                found.extend(place.map(|place| (procedure.start, place)));
            }
        }
        found.into_iter().map(|(_, place)| place).collect()
    }

    fn describe_near(&self, entries: &[&Line]) -> Option<NearLine> {
        let found = self.find_stops(entries);
        Some(NearLine {
            line: entries.first()?.number,
            procedure: self.name_procedure(self.procedure_at(found.first()?.at)?),
            places: found.len(),
        })
    }

    fn is_in_file(&self, id: usize, file: &str) -> bool {
        let name = self.tables.files.get(id);
        name.is_some_and(|name| is_same_file(name, file))
    }

    /// Where to stop in a procedure that begins here. Nothing without source.
    pub fn enter_procedure(&self, start: Rva) -> Option<StopPlace> {
        let procedure = self.procedure_at(start).filter(|p| p.start == start)?;
        self.skip_entry(procedure, self.line_at(procedure, start)?)
    }

    /// Every place in the procedure where the code of a line begins. One line may
    /// have several.
    pub fn find_line_starts(&self, procedure: Rva) -> Vec<StopPlace> {
        let Some(procedure) = self.procedure_at(procedure) else {
            return Vec::new();
        };
        let is_own = |line: &&Line| {
            let distance = line.at.0.checked_sub(procedure.start.0);
            distance.is_some_and(|distance| distance < procedure.length)
        };
        let own = self.tables.lines.iter().filter(is_own);
        own.filter_map(|line| {
            Some(StopPlace {
                at: line.at,
                line: line.number,
                code: self.code_at(line.at)?,
                lost_lines: self.count_lost_around(procedure),
            })
        })
        .collect()
    }

    /// Whether the code of a line begins here. A jump may lead behind that place.
    pub fn starts_line(&self, at: Rva) -> bool {
        self.tables
            .lines
            .binary_search_by_key(&at, |line| line.at)
            .is_ok()
    }

    /// The source line of an instruction.
    pub fn locate(&self, at: Rva) -> Option<CodePlace> {
        let procedure = self.procedure_at(at)?;
        let line = self.line_at(procedure, at)?;
        Some(CodePlace {
            procedure: self.name_procedure(procedure),
            file: self.tables.files.get(line.file)?.clone(),
            line: line.number,
            lost_lines: self.count_lost_around(procedure),
        })
    }

    pub fn describe_procedure(&self, at: Rva) -> Option<ProcedureInfo> {
        let procedure = self.procedure_at(at)?;
        Some(ProcedureInfo {
            name: self.name_procedure(procedure),
            start: procedure.start,
            builds_frame: self.starts_with(procedure.start, &BUILD_FRAME),
            lost_lines: self.count_lost_around(procedure),
        })
    }

    /// Whether the frame of the procedure exists here. The same as
    /// [`Scope::frame_ready`] without describing any variable.
    pub fn is_frame_ready(&self, at: Rva) -> bool {
        self.procedure_at(at).is_some_and(|procedure| {
            let distance = at.0.checked_sub(procedure.start.0);
            distance.is_some_and(|distance| self.has_frame(procedure, distance))
        })
    }

    pub fn scope_at(&self, at: Rva) -> Option<Scope> {
        let procedure = self.procedure_at(at)?;
        let distance = at.0.checked_sub(procedure.start.0)?;
        let globals = self.tables.globals.iter();
        let globals = globals.filter(|variable| variable.module == procedure.module);
        let (globals, constants): (Vec<_>, Vec<_>) =
            globals.partition(|variable| self.belongs_to_unit(variable));
        let (locals, hidden_locals) = self.describe(&procedure.variables, short_name, |index| {
            self.find_passing(procedure, index)
        });
        let constants = constants.into_iter();
        let used: Vec<_> = constants
            .filter(|own| self.uses(procedure, &self.find_proof(own)))
            .collect();
        let (globals, hidden_globals) =
            self.describe(&globals, short_global_name, |_| Passing::Direct);
        Some(Scope {
            frame_ready: self.has_frame(procedure, distance),
            locals,
            constants: self.describe(&used, short_name, |_| Passing::Direct).0,
            globals,
            hidden_temporaries: hidden_locals.saturating_add(hidden_globals),
            outer: procedure.outer,
        })
    }

    /// Constants with this name inside procedures of the same unit, except those
    /// that the procedure at `at` uses itself.
    pub fn find_inner_constants(&self, at: Rva, name: &str) -> Vec<InnerConstant> {
        let Some(own) = self.procedure_at(at) else {
            return Vec::new();
        };
        let wanted = name.to_lowercase();
        let is_wanted = |variable: &&Variable| {
            let name = || self.tables.name(variable.name, Bytes::new(&self.image));
            variable.module == own.module
                && !self.belongs_to_unit(variable)
                && short_name(&name()).to_lowercase() == wanted
                && !self.uses(own, &self.find_proof(variable))
        };
        let found = self.tables.globals.iter().filter(is_wanted);
        let outermost = self.find_outermost(own);
        let describe = |variable: &Variable| {
            let proof = self.find_proof(variable);
            let mut described = self
                .describe(&[variable], short_name, |_| Passing::Direct)
                .0;
            let procedures = self.tables.procedures.iter();
            let users = procedures.filter(|p| p.module == own.module && self.uses(p, &proof));
            let users: Vec<_> = users.collect();
            let is_near = |user: &&Procedure| {
                let other = self.find_outermost(user);
                other.is_none() || outermost.is_none() || other == outermost
            };
            Some(InnerConstant {
                variable: described.pop()?,
                may_be_seen: users.is_empty() || users.iter().any(is_near),
                users: users.iter().map(|user| self.name_procedure(user)).collect(),
            })
        };
        found.filter_map(describe).collect()
    }

    /// The compiler marks a variable of a unit with the name of the unit or with
    /// `_`. A constant inside a procedure has no mark.
    fn belongs_to_unit(&self, variable: &Variable) -> bool {
        let mark = if self.tables.has_units { '@' } else { '_' };
        let name = self.tables.name(variable.name, Bytes::new(&self.image));
        name.starts_with(mark)
    }

    /// What an address in the code has to be to prove that the code uses the variable.
    fn find_proof(&self, variable: &Variable) -> Proof {
        let own = self.find_addresses(variable);
        let others = self.tables.globals.iter();
        let others = others.filter(|other| other.storage != variable.storage);
        let others = others.map(|other| self.find_addresses(other));
        let rivals = others.filter(|other| other.start < own.end && own.start < other.end);
        Proof {
            rivals: rivals.collect(),
            own,
        }
    }

    /// The addresses in code that may mean the variable. Code counts elements from
    /// the number 0, also when the first one is number 1, so for such an array they
    /// begin in what lies before it.
    fn find_addresses(&self, variable: &Variable) -> Range<u32> {
        let Storage::Global(at) = variable.storage else {
            return 0..0;
        };
        let start = self.headers.image_base.saturating_add(at.0);
        let size = self.size(variable.ty).unwrap_or(1).max(1);
        let before = self.measure_missing_elements(variable.ty);
        start.saturating_sub(before)..start.saturating_add(size)
    }

    fn uses(&self, procedure: &Procedure, proof: &Proof) -> bool {
        let code = self.code_from(procedure.start);
        let length = usize::try_from(procedure.length).unwrap_or(code.len());
        let code = code.get(..length).unwrap_or(code);
        code.windows(4).any(|word| {
            let word = word.try_into().map(u32::from_le_bytes).unwrap_or_default();
            proof.own.contains(&word) && !proof.rivals.iter().any(|other| other.contains(&word))
        })
    }

    /// The procedure around all the others that this one stands inside. Nothing when
    /// the file is damaged.
    fn find_outermost(&self, procedure: &Procedure) -> Option<Rva> {
        let mut procedure = procedure;
        for _ in 0..MOST_NESTED {
            match procedure.outer {
                Some(outer) => procedure = self.procedure_at(outer)?,
                None => return Some(procedure.start),
            }
        }
        None
    }

    /// How far before an array its element number 0 would be.
    fn measure_missing_elements(&self, mut ty: TypeId) -> u32 {
        let mut distance = 0_u32;
        for _ in 0..MOST_DIMENSIONS {
            let Shape::Array {
                element,
                low,
                stride,
                ..
            } = self.shape(ty)
            else {
                break;
            };
            let low = u32::try_from(low).unwrap_or(0);
            distance = distance.saturating_add(low.saturating_mul(stride));
            ty = element;
        }
        distance
    }

    fn name_procedure(&self, procedure: &Procedure) -> String {
        make_readable(&self.tables.name(procedure.name, Bytes::new(&self.image)))
    }

    pub fn shape(&self, ty: TypeId) -> Shape {
        self.tables.shape(ty)
    }

    /// For a type that [`Self::shape`] calls unsupported: its name, if the program
    /// lists one, and the kind of its record. A simple type has none.
    pub fn describe_unsupported(&self, ty: TypeId) -> (Option<String>, Option<u16>) {
        self.tables
            .describe_unsupported(ty, Bytes::new(&self.image))
    }

    /// How many bytes a value takes. Nothing when it is not known.
    pub fn size(&self, ty: TypeId) -> Option<u32> {
        Some(match self.shape(ty) {
            Shape::Integer { bytes, .. }
            | Shape::Boolean { bytes }
            | Shape::Enumeration { bytes, .. } => bytes.into(),
            Shape::AnsiChar => 1,
            Shape::Char => 2,
            Shape::Currency | Shape::Double => 8,
            Shape::Extended => 10,
            Shape::Set { bytes, .. } => bytes.into(),
            Shape::Record { bytes } => bytes,
            Shape::Array { count, stride, .. } => count.checked_mul(stride)?,
            Shape::Single
            | Shape::Text
            | Shape::AnsiText
            | Shape::Class(_)
            | Shape::Interface
            | Shape::Reference(_)
            | Shape::DynamicArray { .. }
            | Shape::Pointer => 4,
            Shape::OpenArray | Shape::Unsupported => return None,
        })
    }

    /// Nothing when the type is no enumeration or its names cannot be read.
    pub fn enumeration(&self, ty: TypeId) -> Option<Enumeration> {
        self.tables.enumeration(ty, Bytes::new(&self.image))
    }

    /// The name of a class or a record, without its unit.
    pub fn type_name(&self, ty: TypeId) -> Option<String> {
        self.tables.type_name(ty, Bytes::new(&self.image))
    }

    /// Nothing when the type is no class or its fields cannot be read.
    pub fn class(&self, ty: TypeId) -> Option<ClassInfo> {
        self.tables.class(ty, Bytes::new(&self.image))
    }

    /// What the source means by this name inside a method of the class.
    pub fn find_in_class(&self, ty: TypeId, name: &str) -> InClass {
        let wanted = name.to_lowercase();
        let mut next = Some(ty);
        for _ in 0..MOST_ANCESTORS {
            let Some(ty) = next else {
                return InClass::Nothing;
            };
            let Some(info) = self.class(ty) else {
                return InClass::Unknown;
            };
            if info.fields.iter().any(|f| f.name.to_lowercase() == wanted) {
                return InClass::Field;
            }
            if let Some(member) = self.find_member(ty, name) {
                let class = self.type_name(ty).unwrap_or_default();
                return InClass::Member(class, member);
            }
            next = info.parent;
        }
        InClass::Unknown
    }

    /// Whether the name means something in the class itself that is no field.
    /// Ancestors are not asked.
    pub fn find_member(&self, ty: TypeId, name: &str) -> Option<Member> {
        let file = Bytes::new(&self.image);
        self.tables.find_member(ty, name, file)
    }

    /// Where the value of a property of the class itself comes from. Nothing when
    /// that is not certain.
    pub fn find_source(&self, ty: TypeId, property: &str) -> Option<PropertySource> {
        let file = Bytes::new(&self.image);
        let (distance, of) = match self.tables.find_source(ty, property, file)? {
            Source::Method(name) => return Some(PropertySource::Method(name)),
            // A record may begin with a field, but a property that is only written has
            // the same zero.
            Source::Field(0, _) => return None,
            Source::Field(distance, of) => (distance, of),
        };
        let mut next = Some(ty);
        for _ in 0..MOST_ANCESTORS {
            let ty = next?;
            let info = self.class(ty)?;
            // A property may also read a part of a record, which begins where the
            // record does. The type tells them apart.
            let mut fields = info.fields.iter().filter(|own| own.offset == distance);
            if let Some(field) = fields.next() {
                let is_only = fields.next().is_none() && field.ty == of;
                return is_only.then(|| PropertySource::Field(field.name.clone(), ty));
            }
            next = info.parent;
        }
        None
    }

    /// Every class with this name. The compiler writes the unit into the name of a
    /// class only in some programs and never for a class of an implementation
    /// section. Then the unit that lists the class may still tell it. A class of
    /// another unit is left out.
    pub fn find_classes(&self, unit: &str, class: &str) -> FoundClasses {
        let path = format!("{unit}.{class}").replace('.', "@");
        let found = self.tables.find_classes(&format!("@{path}"));
        if !found.is_empty() {
            return FoundClasses::InUnit(found.to_vec());
        }
        let file = Bytes::new(&self.image);
        let (mut proven, mut open) = (Vec::new(), Vec::new());
        for ty in self.tables.find_classes(class) {
            let units = self.tables.units_of(*ty, file);
            if units.iter().any(|own| own.eq_ignore_ascii_case(unit)) {
                proven.push(*ty);
            } else if units.is_empty() || unit.is_empty() {
                open.push(*ty);
            }
        }
        match proven.is_empty() {
            true => FoundClasses::ByName(open),
            false => FoundClasses::InUnit(proven),
        }
    }

    fn starts_with(&self, at: Rva, code: &[u8]) -> bool {
        self.code_from(at).starts_with(code)
    }

    fn code_at(&self, at: Rva) -> Option<u8> {
        let position = self.headers.to_position(at.0).ok()?;
        self.image.get(position).copied()
    }

    fn procedure_at(&self, at: Rva) -> Option<&Procedure> {
        let procedures = &self.tables.procedures;
        let after = procedures.partition_point(|procedure| procedure.start <= at);
        let procedure = procedures.get(after.checked_sub(1)?)?;
        let distance = at.0.checked_sub(procedure.start.0)?;
        (distance < procedure.length).then_some(procedure)
    }

    /// The frame still exists where the last line, usually `end`, begins. What
    /// follows removes it at a point the debug information does not give.
    fn has_frame(&self, procedure: &Procedure, distance: u32) -> bool {
        let last = Rva(procedure
            .start
            .0
            .saturating_add(procedure.length.saturating_sub(1)));
        let last_line = self.line_at(procedure, last);
        let last_line = last_line.map_or(0, |line| line.at.0.saturating_sub(procedure.start.0));
        // Optimized code has a start of the frame even where it builds none, and
        // counts variables from the top of the stack.
        procedure.frame_start > 0
            && self.starts_with(procedure.start, &BUILD_FRAME)
            && distance >= procedure.frame_start
            && distance <= procedure.frame_end.max(last_line)
    }

    fn line_at(&self, procedure: &Procedure, at: Rva) -> Option<&Line> {
        let after = self.tables.lines.partition_point(|line| line.at <= at);
        let line = self.tables.lines.get(after.checked_sub(1)?)?;
        (line.at >= procedure.start).then_some(line)
    }

    /// The line of `begin` starts before the frame exists. The frame address
    /// still belongs to the caller there, so variables would be wrong.
    fn skip_entry(&self, procedure: &Procedure, entry: &Line) -> Option<StopPlace> {
        let ready = procedure.start.0.saturating_add(procedure.frame_start);
        let at = Rva(entry.at.0.max(ready));
        let line = self.line_at(procedure, at).unwrap_or(entry);
        Some(StopPlace {
            at,
            line: line.number,
            code: self.code_at(at)?,
            lost_lines: self.count_lost_around(procedure),
        })
    }

    /// Nothing tells which procedure of its unit a lost line belongs to.
    fn count_lost_around(&self, procedure: &Procedure) -> usize {
        let lost = self.tables.lost_lines.get(&procedure.module);
        lost.map_or(0, Vec::len)
    }

    fn describe(
        &self,
        variables: &[impl Borrow<Variable>],
        shorten: impl Fn(&str) -> String,
        find_passing: impl Fn(usize) -> Passing,
    ) -> (Vec<VariableInfo>, usize) {
        let named = variables.iter().enumerate().map(|(index, variable)| {
            let variable = variable.borrow();
            let stored = self.tables.name(variable.name, Bytes::new(&self.image));
            VariableInfo {
                name: shorten(&stored),
                ty: variable.ty,
                storage: variable.storage,
                passing: find_passing(index),
            }
        });
        let visible: Vec<_> = named.filter(|named| !is_temporary(&named.name)).collect();
        let hidden = variables.len().saturating_sub(visible.len());
        (visible, hidden)
    }

    /// Delphi passes most records as an address, and the debug information
    /// describes both the address and a copy as the record itself. A wrong guess
    /// gives values that look right, so only code or the place may prove it:
    /// the start of a procedure stores an address from a register, or copies the
    /// record into its frame, and an address leaves no room for a record.
    fn find_passing(&self, procedure: &Procedure, index: usize) -> Passing {
        let variables = &procedure.variables;
        let Some(variable) = variables.get(index) else {
            return Passing::Unclear;
        };
        let size = match self.shape(variable.ty) {
            Shape::Record { .. } | Shape::Array { .. } | Shape::Set { .. } => {
                self.size(variable.ty)
            }
            _ => return Passing::Direct,
        };
        let (Storage::Frame(distance), Some(size)) = (variable.storage, size) else {
            return Passing::Direct;
        };
        // These fit in a register.
        if [1, 2, 4].contains(&size) || !self.is_parameter(procedure, index) {
            return Passing::Direct;
        }
        let end = i64::from(distance).saturating_add(size.into());
        let is_inside = |other: &Variable| match other.storage {
            Storage::Frame(other) => distance < other && i64::from(other) < end,
            _ => false,
        };
        let has_no_room = distance < 0 && end > 0 || variables.iter().any(is_inside);
        if distance > 0 {
            return match has_no_room {
                true => Passing::ByAddress,
                false => Passing::Unclear,
            };
        }
        let code = self.code_from(procedure.start);
        let length = usize::try_from(procedure.length).unwrap_or(ENTRY_CODE);
        let code = code.get(..length.min(ENTRY_CODE)).unwrap_or(code);
        let stored = find_frame_access(code, STORE_REGISTER, 0..=DESTINATION, distance);
        // A copy this small goes through a register, so a stored register alone
        // proves nothing.
        if size <= SMALL_RECORD {
            return match (stored, has_no_room) {
                (_, true) => Passing::ByAddress,
                (Some(stored), false) if is_loaded_before(code, stored) => Passing::Direct,
                _ => Passing::Unclear,
            };
        }
        let copied = find_frame_access(code, TAKE_ADDRESS, DESTINATION..=DESTINATION, distance);
        match (stored, copied, has_no_room) {
            (Some(_), None, _) | (None, None, true) => Passing::ByAddress,
            (None, Some(_), false) => Passing::Direct,
            // The copy may change before anything else happens.
            (Some(stored), Some(copied), false) if copied < stored => Passing::Direct,
            _ => Passing::Unclear,
        }
    }

    /// Parameters come first and in order, but some of them have no name. So a
    /// local variable may pass for a parameter of the same type, never the other
    /// way round.
    fn is_parameter(&self, procedure: &Procedure, index: usize) -> bool {
        let file = Bytes::new(&self.image);
        let Some(parameters) = self.tables.parameters(procedure.ty, file) else {
            return true;
        };
        let variables = &procedure.variables;
        let Some(ty) = variables.get(index).map(|variable| variable.ty) else {
            return true;
        };
        let before = variables.iter().take(index).filter(|v| v.ty == ty).count();
        before < parameters.iter().filter(|own| **own == ty).count()
    }

    fn code_from(&self, at: Rva) -> &[u8] {
        let position = self.headers.to_position(at.0).ok();
        position
            .and_then(|start| self.image.get(start..))
            .unwrap_or_default()
    }
}

/// The first instruction of this kind that works on a place in the frame.
fn find_frame_access(
    code: &[u8],
    instruction: u8,
    registers: RangeInclusive<u8>,
    distance: i32,
) -> Option<usize> {
    let near = i8::try_from(distance).map(i8::to_le_bytes).ok();
    let far = distance.to_le_bytes();
    let mut starts = 0..code.len();
    starts.find(|start| {
        let [first, operand, rest @ ..] = code.get(*start..).unwrap_or_default() else {
            return false;
        };
        let is_for = |mode: u8| registers.clone().any(|r| *operand == mode | r << 3);
        *first == instruction
            && (near.is_some_and(|near| is_for(0x45) && rest.starts_with(&near))
                || is_for(0x85) && rest.starts_with(&far))
    })
}

/// Whether the register stored at `at` was filled right before from where another
/// register points, like in `mov ecx,[eax]` and `mov [ebp-8],ecx`.
fn is_loaded_before(code: &[u8], at: usize) -> bool {
    let before = at.checked_sub(2).and_then(|start| code.get(start..));
    let Some([LOAD_REGISTER, from, _, stored, ..]) = before else {
        return false;
    };
    // Numbers 4 and 5 stand for other kinds of places.
    from >> 6 == 0 && ![4, 5].contains(&(from & 7)) && from >> 3 & 7 == stored >> 3 & 7
}

/// `@Main@Total` is `Total` inside its own unit.
fn short_name(stored: &str) -> String {
    let readable = make_readable(stored);
    match readable.rsplit_once('.') {
        Some((_, name)) => name.to_owned(),
        None => readable,
    }
}

/// Without names of units the compiler puts `_` before a variable of a unit.
fn short_global_name(stored: &str) -> String {
    short_name(stored.strip_prefix('_').unwrap_or(stored))
}

fn is_same_line(a: &&Line, b: &&Line) -> bool {
    a.number == b.number
}

fn is_same_file(a: &str, b: &str) -> bool {
    file_name(a).eq_ignore_ascii_case(file_name(b))
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}
