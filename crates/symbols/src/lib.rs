//! What a Win32 executable built by Delphi says about its own source.
//!
//! The whole file is checked in [`Symbols::read`]. Afterwards no question can
//! fail because of the file format.

#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod bytes;
mod lookup;
mod names;
mod pe;
mod td32;

use bytes::Bytes;
use td32::Tables;

pub use lookup::{
    CodePlace, FoundClasses, LineError, ProcedureInfo, Scope, StopPlace, VariableInfo,
};
pub use pe::ExeIdentity;

/// Address relative to the start of the loaded program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rva(pub u32);

/// Number of a type inside one executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub u32);

/// Where a variable lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    /// Distance from the frame address of its procedure.
    Frame(i32),
    Global(Rva),
    /// Optimized code. The value cannot be read reliably.
    Register,
}

/// Memory layout of a type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Integer {
        bytes: u8,
        is_signed: bool,
    },
    /// Eight bytes, a whole number of ten-thousandths.
    Currency,
    Single,
    Double,
    Boolean,
    /// One UTF-16 unit.
    Char,
    /// A reference to UTF-16 text, `string` in Delphi.
    Text,
    /// A reference to an object. The declared class, not the actual one.
    Class(TypeId),
    /// The address of a variable of another type, a `var` parameter.
    Reference(TypeId),
    Unsupported,
}

/// A class without the fields of its ancestors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassInfo {
    pub parent: Option<TypeId>,
    /// How many bytes its fields take, together with those of ancestors.
    pub size: u32,
    /// In the order of the source.
    pub fields: Vec<FieldInfo>,
    /// Names only. Reading a property may run code of the program.
    pub properties: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldInfo {
    pub name: String,
    /// Distance from the start of the object.
    pub offset: u32,
    pub ty: TypeId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolsError {
    NotWin32Program,
    NoDebugInfo,
    Damaged(Damage),
}

/// The first inconsistency found in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    pub offset: usize,
    pub reason: &'static str,
}

impl From<Damage> for SymbolsError {
    fn from(damage: Damage) -> Self {
        Self::Damaged(damage)
    }
}

/// Lines, procedures, variables and types of one executable.
#[derive(Debug)]
pub struct Symbols {
    image: Vec<u8>,
    headers: pe::Headers,
    tables: Tables,
}

impl Symbols {
    /// Checks the whole file and indexes it.
    pub fn read(image: Vec<u8>) -> Result<Self, SymbolsError> {
        let bytes = Bytes::new(&image);
        let headers = pe::read_headers(bytes)?;
        let tables = td32::read_tables(bytes, &headers)?;
        Ok(Self {
            headers,
            image,
            tables,
        })
    }

    /// Tells two builds of the same program apart.
    pub fn identity(&self) -> ExeIdentity {
        self.headers.identity
    }

    /// Records of an unknown kind that were skipped, and classes whose fields
    /// are written in an unknown way.
    pub fn skipped_records(&self) -> usize {
        self.tables.skipped_records
    }

    /// Records that say where in a procedure a variable is in a register.
    pub fn register_ranges(&self) -> usize {
        self.tables.register_ranges
    }
}

/// Yes, no and counts about an executable, without any name taken from it.
#[derive(Debug, PartialEq, Eq)]
pub struct Inspection {
    pub debug_info: Result<DebugInfoCounts, SymbolsError>,
    /// Imported run-time packages, `None` when the file has no readable headers.
    pub packages: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DebugInfoCounts {
    pub lines: usize,
    pub procedures_with_lines: usize,
    pub procedures_without_frame: usize,
    pub variables: usize,
    pub register_variables: usize,
    pub register_ranges: usize,
    pub skipped_records: usize,
}

impl DebugInfoCounts {
    /// Unoptimized code keeps variables on the stack and gives most procedures
    /// a frame. Unit initialization and one-line procedures often lack it.
    pub fn looks_optimized(&self) -> bool {
        self.register_variables > 0
            || self.procedures_without_frame.saturating_mul(2) > self.procedures_with_lines
    }
}

/// Examines a file that may have no debug information at all.
pub fn inspect(image: Vec<u8>) -> Inspection {
    let packages = pe::read_headers(Bytes::new(&image))
        .and_then(|headers| Ok(pe::count_packages(Bytes::new(&image), &headers)?))
        .ok();
    Inspection {
        debug_info: Symbols::read(image).map(|symbols| symbols.tables.count()),
        packages,
    }
}
