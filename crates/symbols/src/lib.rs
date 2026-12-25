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
mod survey;
mod td32;

use bytes::Bytes;
use td32::Tables;

pub use lookup::{
    CodePlace, FoundClasses, InClass, InnerConstant, LineError, NearLine, Nearby, ProcedureInfo,
    Scope, StopPlace, VariableInfo,
};
pub use pe::ExeIdentity;
pub use survey::{Group, Place, Record, Survey, Table, TableTotal};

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

/// What the place of a variable holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passing {
    Direct,
    /// The address of the value, though the debug information gives the type of
    /// the value itself.
    ByAddress,
    /// Nothing proves which of the two it is.
    Unclear,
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
    /// Ten bytes with more digits than a `Double` holds.
    Extended,
    /// Zero is false. One byte, except types made for Windows.
    Boolean {
        bytes: u8,
    },
    /// One UTF-16 unit.
    Char,
    /// One byte of an older encoding.
    AnsiChar,
    /// A reference to UTF-16 text, `string` in Delphi.
    Text,
    /// A reference to text of bytes. The text says which encoding it has.
    AnsiText,
    /// The type with the names, also for a part of its values. An enumeration
    /// made for Windows may take more bytes, the others are zero.
    Enumeration {
        ty: TypeId,
        bytes: u8,
    },
    /// One bit for every possible element. Bytes that never have any are left
    /// out, so the first kept one may not start at zero.
    Set {
        element: TypeId,
        first_byte: u16,
        bytes: u16,
    },
    /// Fields in place. [`Symbols::class`] describes them.
    Record {
        bytes: u32,
    },
    /// Elements in place, from `low` on, `stride` bytes apart.
    Array {
        element: TypeId,
        index: TypeId,
        low: i32,
        count: u32,
        stride: u32,
    },
    /// A reference to elements. Their number is in memory.
    DynamicArray {
        element: TypeId,
    },
    /// A parameter that takes arrays of any length. The length travels apart, and
    /// the debug information does not say where.
    OpenArray,
    /// An address written as such in the source.
    Pointer,
    /// A reference to an object. The declared class, not the actual one.
    Class(TypeId),
    /// A reference to a part of an object that nothing describes.
    Interface,
    /// The address of a variable of another type, a `var` parameter.
    Reference(TypeId),
    Unsupported,
}

/// A class without the fields of its ancestors, or a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassInfo {
    pub parent: Option<TypeId>,
    /// How many bytes its fields take, together with those of ancestors.
    pub size: u32,
    /// In the order of the source.
    pub fields: Vec<FieldInfo>,
}

/// What a name in a class may mean besides a field. Its value would come from
/// code of the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Member {
    Property,
    Method,
}

/// Where the value of a property comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertySource {
    /// A method with this name. Only the program can run it.
    Method(String),
    /// Its name and the class that has it, which may be an ancestor.
    Field(String, TypeId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldInfo {
    pub name: String,
    /// Distance from the start of the object.
    pub offset: u32,
    pub ty: TypeId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Enumeration {
    pub name: String,
    /// In the order of the source. Several names may mean one number.
    pub values: Vec<(String, i64)>,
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
    pub checked: Option<Checked>,
}

/// The number that was refused and the one it was compared with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    pub value: usize,
    pub limit: usize,
}

impl Damage {
    pub(crate) fn new(offset: usize, reason: &'static str) -> Self {
        Self {
            offset,
            reason,
            checked: None,
        }
    }

    pub(crate) fn because(self, value: usize, limit: usize) -> Self {
        Self {
            checked: Some(Checked { value, limit }),
            ..self
        }
    }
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

    /// Entries for lines that are left out, because their address lies behind the
    /// section.
    pub fn lost_lines(&self) -> Vec<Place> {
        self.tables.lost_places().collect()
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
    /// Nothing when the debug information was not found.
    pub survey: Option<Survey>,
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
pub fn inspect(image: &[u8]) -> Inspection {
    let file = Bytes::new(image);
    let headers = match pe::read_headers(file) {
        Ok(headers) => headers,
        Err(error) => {
            return Inspection {
                debug_info: Err(error),
                packages: None,
                survey: None,
            };
        }
    };
    let survey = td32::survey_tables(file, &headers);
    Inspection {
        debug_info: match &survey {
            None => Err(SymbolsError::NoDebugInfo),
            Some(survey) => match survey.first() {
                Some(damage) => Err(damage.into()),
                None if survey.usable.lines == 0 => {
                    Err(td32::explain_no_lines(survey.lost_lines.first().copied()))
                }
                None => Ok(survey.usable),
            },
        },
        packages: pe::count_packages(file, &headers).ok(),
        survey,
    }
}
