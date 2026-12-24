//! Questions about lines, addresses and variables.

use crate::bytes::Bytes;
use crate::names::make_readable;
use crate::td32::{Line, Procedure, Variable, hide_temporaries};
use crate::{ClassInfo, Rva, Shape, Storage, Symbols, TypeId};

/// `push ebp; mov ebp, esp`
const BUILD_FRAME: [u8; 3] = [0x55, 0x8b, 0xec];

/// Where a breakpoint can really stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopPlace {
    pub at: Rva,
    /// Differs from the requested line when that line only builds the frame.
    pub line: u32,
    /// The byte the file has there. No relocation changes the first byte of an
    /// instruction.
    pub code: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineError {
    UnknownFile,
    NoCode {
        before: Option<u32>,
        after: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodePlace {
    pub procedure: String,
    pub file: String,
    pub line: u32,
}

/// What is known about any procedure, also one from a library without lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcedureInfo {
    pub name: String,
    pub start: Rva,
    /// Its first instructions build a frame. False does not prove that it has
    /// none, only that nobody should count on one.
    pub builds_frame: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableInfo {
    pub name: String,
    pub ty: TypeId,
    pub storage: Storage,
}

/// Variables that can be named at one address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// False while the procedure builds or removes its frame, or never has one.
    /// Local variables cannot be read then.
    pub frame_ready: bool,
    pub locals: Vec<VariableInfo>,
    /// Variables of the unit the procedure belongs to.
    pub globals: Vec<VariableInfo>,
    pub hidden_temporaries: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoundClasses<'a> {
    InUnit(&'a [TypeId]),
    /// The unit is not written, so it may be the class of another one.
    ByName(&'a [TypeId]),
}

impl Symbols {
    /// Finds the first instruction of a line in every procedure that contains it.
    pub fn find_line(&self, file: &str, line: u32) -> Result<Vec<StopPlace>, LineError> {
        let wanted = file_name(file);
        let is_wanted = |entry: &&Line| {
            self.tables
                .files
                .get(entry.file)
                .is_some_and(|name| file_name(name).eq_ignore_ascii_case(wanted))
        };
        let in_file: Vec<&Line> = self.tables.lines.iter().filter(is_wanted).collect();
        if in_file.is_empty() {
            return Err(LineError::UnknownFile);
        }
        let mut found: Vec<(Rva, StopPlace)> = Vec::new();
        for entry in in_file.iter().filter(|entry| entry.number == line) {
            // Some records point at data behind the last procedure of a unit.
            let Some(procedure) = self.procedure_at(entry.at) else {
                continue;
            };
            if found.iter().all(|(start, _)| *start != procedure.start) {
                let place = self.skip_entry(procedure, entry);
                found.extend(place.map(|place| (procedure.start, place)));
            }
        }
        if found.is_empty() {
            let numbers = || in_file.iter().map(|entry| entry.number);
            return Err(LineError::NoCode {
                before: numbers().filter(|number| *number < line).max(),
                after: numbers().filter(|number| *number > line).min(),
            });
        }
        Ok(found.into_iter().map(|(_, place)| place).collect())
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
            })
        })
        .collect()
    }

    /// The source line of an instruction.
    pub fn locate(&self, at: Rva) -> Option<CodePlace> {
        let procedure = self.procedure_at(at)?;
        let line = self.line_at(procedure, at)?;
        Some(CodePlace {
            procedure: make_readable(&self.tables.name(procedure.name, Bytes::new(&self.image))),
            file: self.tables.files.get(line.file)?.clone(),
            line: line.number,
        })
    }

    pub fn describe_procedure(&self, at: Rva) -> Option<ProcedureInfo> {
        let procedure = self.procedure_at(at)?;
        Some(ProcedureInfo {
            name: make_readable(&self.tables.name(procedure.name, Bytes::new(&self.image))),
            start: procedure.start,
            builds_frame: self.starts_with(procedure.start, &BUILD_FRAME),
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
        let (locals, hidden_locals) = self.describe(procedure.variables.iter(), short_name);
        let name_global = match self.tables.has_units {
            true => short_name,
            false => short_global_name,
        };
        let (globals, hidden_globals) = self.describe(globals, name_global);
        Some(Scope {
            frame_ready: self.has_frame(procedure, distance),
            locals,
            globals,
            hidden_temporaries: hidden_locals.saturating_add(hidden_globals),
        })
    }

    pub fn shape(&self, ty: TypeId) -> Shape {
        self.tables.shape(ty)
    }

    /// Nothing when the type is no class or its fields cannot be read.
    pub fn class(&self, ty: TypeId) -> Option<ClassInfo> {
        self.tables.class(ty, Bytes::new(&self.image))
    }

    /// Every class with this name. The compiler writes the unit of a class only
    /// in some programs and never for a class of an implementation section, so
    /// several may share a name without one.
    pub fn find_classes(&self, unit: &str, class: &str) -> FoundClasses<'_> {
        let path = format!("{unit}.{class}").replace('.', "@");
        match self.tables.find_classes(&format!("@{path}")) {
            [] => FoundClasses::ByName(self.tables.find_classes(class)),
            found => FoundClasses::InUnit(found),
        }
    }

    fn starts_with(&self, at: Rva, code: &[u8]) -> bool {
        let position = self.headers.to_position(at.0).ok();
        let found = position.and_then(|start| self.image.get(start..));
        found.is_some_and(|found| found.starts_with(code))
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
        })
    }

    fn describe<'a>(
        &self,
        variables: impl Iterator<Item = &'a Variable>,
        shorten: impl Fn(&str) -> String,
    ) -> (Vec<VariableInfo>, usize) {
        let named = variables
            .map(|variable| {
                let stored = self.tables.name(variable.name, Bytes::new(&self.image));
                (shorten(&stored), *variable)
            })
            .collect();
        let (visible, hidden) = hide_temporaries(named);
        let visible = visible
            .into_iter()
            .map(|(name, variable)| VariableInfo {
                name,
                ty: variable.ty,
                storage: variable.storage,
            })
            .collect();
        (visible, hidden)
    }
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

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}
