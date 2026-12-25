//! What bytes in a Delphi program mean.
//!
//! Only reads. A value that cannot be trusted becomes [`Value::Unknown`] with a
//! reason, never a zero or `nil`.

mod array;
mod declared;
mod heap;
mod list;
mod number;
mod object;
mod text;

use std::ops::Range;

use symbols::{Enumeration, Shape, Symbols, TypeId};

pub use declared::Declared;
pub use heap::Life;
pub use object::{Doubt, Field, Fields, Found, Miss, MissingField, PathError, Step, ValueSource};
pub use text::Text;

use array::Holds;
use object::Object;

/// Address in the memory of the debugged program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable(pub Address);

pub trait Memory {
    /// Fills the whole buffer or fails.
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable>;

    /// The first address behind the piece of memory that Windows gave out in one
    /// go around this place. A stack is one such piece from here to its top.
    fn find_end(&self, at: Address) -> Result<Address, Unreadable>;
}

/// A loaded program: its memory, what its file says, and where it was loaded.
#[derive(Clone, Copy)]
pub struct Program<'a> {
    pub memory: &'a dyn Memory,
    pub symbols: &'a Symbols,
    pub base: Address,
    /// The frame of the procedure whose variables are read. Whatever its
    /// parameters refer to on the stack lies above and lives.
    pub frame: Option<Address>,
}

/// Something in memory together with its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub at: Address,
    pub ty: TypeId,
    /// What the program says about a `Double`. Nothing for most places.
    pub declared: Option<Declared>,
}

impl Place {
    pub const fn new(at: Address, ty: TypeId) -> Self {
        Self {
            at,
            ty,
            declared: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i128),
    /// Ten-thousandths.
    Currency(i64),
    Single(f32),
    /// The debug information does not tell a number from a date.
    Double(f64),
    Declared {
        number: f64,
        as_type: Declared,
    },
    Extended {
        value: f64,
        /// More digits are in memory.
        is_rounded: bool,
    },
    /// Zero is false. Anything else is true, though only 1 is usual.
    Boolean(u8),
    Char(u16),
    /// The encoding is not written anywhere, so only ASCII is certain.
    AnsiChar(u8),
    Text(Text),
    Enumeration {
        number: i64,
        /// Nothing when the names cannot be read.
        of: Option<Enumeration>,
    },
    Set {
        /// Numbers of the elements in it.
        present: Vec<u32>,
        of: Elements,
    },
    Record {
        name: String,
        /// Nothing when they are not known.
        fields: Option<Vec<(String, Value)>>,
        /// How many fields it has.
        count: usize,
    },
    /// Without elements for a dynamic array that is `nil`.
    Array {
        elements: Vec<Value>,
        /// How many come before the read ones.
        from: u32,
        /// The number of the first element in the source.
        low: i32,
        count: u32,
        life: Life,
    },
    /// An address written as such in the source.
    Pointer(Address),
    /// An object with the class it really has, which may descend from the
    /// declared one.
    Object {
        class: String,
        at: Address,
        life: Life,
    },
    /// An object with elements.
    List {
        class: String,
        at: Address,
        elements: Vec<Value>,
        count: u32,
        /// The worst of the list and its array.
        life: Life,
        /// The type of elements that cannot be shown yet. Empty when unknown.
        strange: Option<String>,
        /// The list does not say what it holds, so what looks like an object may
        /// be something else.
        is_guessed: bool,
    },
    Nil,
    Unknown(Reason),
}

/// What the numbers in a set stand for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Elements {
    Named(Enumeration),
    Characters,
    Numbers,
}

/// How much of a long value to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// Characters or elements to skip.
    pub from: u32,
    pub characters: u32,
    pub elements: u32,
    /// The same for objects, records and arrays inside an array.
    pub long_elements: u32,
}

impl Part {
    /// One short row.
    pub const BRIEF: Self = Self {
        from: 0,
        characters: 200,
        elements: 10,
        long_elements: 0,
    };
    /// For a value inside another one.
    const NESTED: Self = Self {
        from: 0,
        characters: 50,
        elements: 0,
        long_elements: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Unreadable(Address),
    /// The reference does not lead to an object.
    NotAnObject(Address),
    /// The reference does not lead to a text.
    NotText(Address),
    /// The reference does not lead to an array.
    NotArray(Address),
    /// The memory is given back and something else is written there.
    Freed(Address),
    /// A list whose array is given back.
    FreedElements,
    /// A list that says it has more elements than its array.
    ImpossibleCount,
    UnsupportedType(TypeId),
    /// It refers to a part of an object that nothing describes.
    Interface(Address),
    /// Nothing proves how large the elements are.
    UnclearElements,
    /// The procedure has no frame at this point.
    NoFrame,
    InRegister,
    /// Nothing proves whether the place has a parameter or its address.
    UnclearParameter,
    /// The length of an open array is not in the debug information.
    UnknownLength,
}

impl From<Unreadable> for Reason {
    fn from(Unreadable(at): Unreadable) -> Self {
        Self::Unreadable(at)
    }
}

/// Distances from the class pointer of an object, Win32.
const CLASS_SELF: u32 = 88;
const CLASS_NAME: u32 = 56;
/// How many bytes an object of the class takes.
const CLASS_SIZE: u32 = 52;
const CLASS_PARENT: u32 = 48;

/// The class that has a message, and where an object keeps it.
const EXCEPTION: &str = "Exception";
const MESSAGE: u32 = 4;
/// Deeper only in damaged memory.
const MOST_ANCESTORS: usize = 64;
const MOST_CHARACTERS: u32 = 200;
/// A set has at most 256 elements.
const MOST_SET_BYTES: u16 = 32;

impl Value {
    /// Whether the memory it was read from still belongs to somebody.
    pub fn life(&self) -> Life {
        match self {
            Self::Text(text) => text.life,
            Self::Array { life, .. } | Self::Object { life, .. } | Self::List { life, .. } => *life,
            _ => Life::Allocated,
        }
    }
}

impl Program<'_> {
    /// Only the class of an object.
    pub fn show(&self, place: Place) -> Value {
        self.show_part(place, Part::BRIEF)
    }

    /// The part matters for texts, records and arrays.
    pub fn show_part(&self, place: Place, part: Part) -> Value {
        let shown = self.follow(place).and_then(|place| self.read(place, part));
        shown.unwrap_or_else(Value::Unknown)
    }

    /// The place of a parameter whose own place has the address, and whether that
    /// place still belongs to somebody.
    pub fn follow_address(&self, place: Place) -> Result<(Place, Life), Reason> {
        let at = read_address(self.memory, place.at)?;
        Ok((Place { at, ..place }, self.examine_target(at)))
    }

    /// Whether the variable behind a `var` parameter still belongs to somebody.
    pub fn examine_reference(&self, place: Place) -> Life {
        let is_reference = matches!(self.symbols.shape(place.ty), Shape::Reference(_));
        match self.follow(place) {
            Ok(target) if is_reference => self.examine_target(target.at),
            _ => Life::Allocated,
        }
    }

    /// Anywhere else a parameter may refer to the middle of a block, and an old
    /// address may by chance be the beginning of a new one.
    fn examine_target(&self, at: Address) -> Life {
        let is_on_stack = self.frame.is_some_and(|frame| {
            at > frame && self.memory.find_end(frame).is_ok_and(|end| at < end)
        });
        match is_on_stack || self.image().contains(&at.0) {
            true => Life::Allocated,
            false => Life::Unconfirmed,
        }
    }

    fn read(&self, place: Place, part: Part) -> Result<Value, Reason> {
        let (memory, at) = (self.memory, place.at);
        Ok(match self.symbols.shape(place.ty) {
            Shape::Integer { bytes, is_signed } => {
                Value::Integer(read_integer(memory, at, bytes, is_signed)?)
            }
            Shape::Currency => Value::Currency(i64::from_le_bytes(read_array(memory, at)?)),
            Shape::Single => Value::Single(f32::from_le_bytes(read_array(memory, at)?)),
            Shape::Double => {
                let number = f64::from_le_bytes(read_array(memory, at)?);
                match place.declared {
                    Some(as_type) => Value::Declared { number, as_type },
                    None => Value::Double(number),
                }
            }
            Shape::Extended => {
                let (value, is_rounded) = number::round_extended(read_array(memory, at)?);
                Value::Extended { value, is_rounded }
            }
            Shape::Boolean { bytes: 1 } => {
                Value::Boolean(u8::from_le_bytes(read_array(memory, at)?))
            }
            // Windows uses any number but zero for true.
            Shape::Boolean { bytes } => {
                Value::Boolean(u8::from(read_integer(memory, at, bytes, false)? != 0))
            }
            Shape::Char => Value::Char(u16::from_le_bytes(read_array(memory, at)?)),
            Shape::AnsiChar => Value::AnsiChar(u8::from_le_bytes(read_array(memory, at)?)),
            Shape::Text => return self.show_text(read_address(memory, at)?, false, part),
            Shape::AnsiText => return self.show_text(read_address(memory, at)?, true, part),
            Shape::Enumeration { ty, bytes } => {
                let number = read_integer(memory, at, bytes, false)?;
                self.show_enumeration(ty, bytes, i64::try_from(number).unwrap_or(i64::MAX))
            }
            Shape::Set {
                element,
                first_byte,
                bytes,
            } => self.show_set(at, element, first_byte, bytes)?,
            Shape::Record { .. } => self.show_record(place, part),
            Shape::Array { .. } | Shape::DynamicArray { .. } => match self.find_row(place)? {
                Some(row) => self.show_row(&row, part),
                None => Value::Array {
                    elements: Vec::new(),
                    from: part.from,
                    low: 0,
                    count: 0,
                    life: Life::Allocated,
                },
            },
            Shape::Pointer => match read_address(memory, at)? {
                Address(0) => Value::Nil,
                at => Value::Pointer(at),
            },
            Shape::Interface => match read_address(memory, at)? {
                Address(0) => Value::Nil,
                at => return Err(Reason::Interface(at)),
            },
            Shape::OpenArray => return Err(Reason::UnknownLength),
            Shape::Class(declared) => {
                self.show_object(read_address(memory, at)?, declared, part)?
            }
            Shape::Reference(_) | Shape::Unsupported => {
                return Err(Reason::UnsupportedType(place.ty));
            }
        })
    }

    fn show_enumeration(&self, ty: TypeId, bytes: u8, number: i64) -> Value {
        let mut of = self.symbols.enumeration(ty);
        // The type may have negative numbers, memory has only bits.
        let mask = (1_i64 << (8 * u32::from(bytes.min(4)))) - 1;
        let names = of.iter_mut().flat_map(|of| &of.values);
        let own = { names }.find(|(_, own)| own & mask == number);
        Value::Enumeration {
            number: own.map_or(number, |(_, own)| *own),
            of,
        }
    }

    fn show_set(
        &self,
        at: Address,
        element: TypeId,
        first_byte: u16,
        bytes: u16,
    ) -> Result<Value, Reason> {
        let mut bits = vec![0; usize::from(bytes.min(MOST_SET_BYTES))];
        self.memory.read(at, &mut bits)?;
        let first = 8 * u32::from(first_byte);
        let numbers = bits
            .iter()
            .flat_map(|byte| (0..8).map(move |bit| byte >> bit & 1 == 1))
            .zip(first..);
        Ok(Value::Set {
            present: numbers
                .filter_map(|(is_in, number)| is_in.then_some(number))
                .collect(),
            of: match self.symbols.shape(element) {
                Shape::Enumeration { ty, .. } => match self.symbols.enumeration(ty) {
                    Some(names) => Elements::Named(names),
                    None => Elements::Numbers,
                },
                Shape::AnsiChar | Shape::Char => Elements::Characters,
                _ => Elements::Numbers,
            },
        })
    }

    fn show_object(&self, at: Address, declared: TypeId, part: Part) -> Result<Value, Reason> {
        let Some(object) = self.find_object(at)? else {
            return Ok(Value::Nil);
        };
        Ok(match self.find_list(&object, declared) {
            Some(list) => {
                let list = list?;
                Value::List {
                    class: object.class,
                    at,
                    elements: self.show_elements(&list.row, part),
                    count: list.row.count,
                    life: list.row.life,
                    strange: list.strange,
                    is_guessed: list.row.holds == Holds::Anything,
                }
            }
            None => Value::Object {
                class: object.class,
                at,
                life: object.life,
            },
        })
    }

    /// Nothing for `nil`.
    fn find_object(&self, at: Address) -> Result<Option<Object>, Reason> {
        if at.0 == 0 {
            return Ok(None);
        }
        match read_class_name(self.memory, at) {
            Some(class) => Ok(Some(Object {
                class,
                at,
                life: self.examine_object(at),
            })),
            None => Err(match heap::examine(self.memory, &self.image(), at).life {
                Life::Freed => Reason::Freed(at),
                _ => Reason::NotAnObject(at),
            }),
        }
    }

    /// An object that would not fit in its block belongs to somebody else.
    fn examine_object(&self, at: Address) -> Life {
        let block = heap::examine(self.memory, &self.image(), at);
        let size = read_address(self.memory, at)
            .and_then(|class| read_address(self.memory, Address(class.0.wrapping_sub(CLASS_SIZE))));
        match size {
            Ok(size) if block.life == Life::Allocated && size.0 > block.room => Life::Unconfirmed,
            Err(_) if block.life == Life::Allocated => Life::Unconfirmed,
            _ => block.life,
        }
    }

    fn image(&self) -> Range<u32> {
        let size = self.symbols.identity().image_size;
        self.base.0..self.base.0.saturating_add(size)
    }
}

/// The message of an exception object, at most 200 characters. Objects of other
/// classes have none.
pub fn read_message(memory: &dyn Memory, object: Address) -> Option<String> {
    let mut class = read_address(memory, object).ok()?;
    let mut ancestors = 0;
    while read_name_of_class(memory, class)? != EXCEPTION {
        ancestors += 1;
        if ancestors == MOST_ANCESTORS {
            return None;
        }
        // The parent may live in another module, so there is one more step.
        let link = read_address(memory, Address(class.0.checked_sub(CLASS_PARENT)?)).ok()?;
        class = read_address(memory, link).ok()?;
    }
    let text = read_address(memory, Address(object.0.checked_add(MESSAGE)?)).ok()?;
    match text.0 {
        0 => Some(String::new()),
        _ => read_text(memory, text),
    }
}

/// A `UnicodeString` has its length right before the first character.
fn read_text(memory: &dyn Memory, at: Address) -> Option<String> {
    let length = read_address(memory, Address(at.0.checked_sub(4)?)).ok()?.0;
    let mut bytes = vec![0; 2 * length.min(MOST_CHARACTERS) as usize];
    memory.read(at, &mut bytes).ok()?;
    let mut text = String::from_utf16_lossy(&to_units(&bytes));
    if length > MOST_CHARACTERS {
        text.push('…');
    }
    Some(text)
}

/// An object starts with a pointer to its class.
pub fn read_class_name(memory: &dyn Memory, object: Address) -> Option<String> {
    read_name_of_class(memory, read_address(memory, object).ok()?)
}

/// A class has a pointer to itself. That check rejects nearly every stray
/// pointer.
fn read_name_of_class(memory: &dyn Memory, class: Address) -> Option<String> {
    let own_address = Address(class.0.checked_sub(CLASS_SELF)?);
    if read_address(memory, own_address).ok()? != class {
        return None;
    }
    let name = read_address(memory, Address(class.0.checked_sub(CLASS_NAME)?)).ok()?;
    read_short_text(memory, name)
}

/// A name inside the program: its length in one byte, then the text.
fn read_short_text(memory: &dyn Memory, at: Address) -> Option<String> {
    let [length] = read_array(memory, at).ok()?;
    let mut text = vec![0; usize::from(length)];
    memory.read(Address(at.0.checked_add(1)?), &mut text).ok()?;
    String::from_utf8(text).ok().filter(|text| !text.is_empty())
}

fn read_integer(
    memory: &dyn Memory,
    at: Address,
    bytes: u8,
    is_signed: bool,
) -> Result<i128, Unreadable> {
    let mut number = [0; 16];
    let (own, rest) = number.split_at_mut(usize::from(bytes.min(8)));
    memory.read(at, own)?;
    if is_signed && own.last().is_some_and(|last| *last >= 0x80) {
        rest.fill(0xff);
    }
    Ok(i128::from_le_bytes(number))
}

fn to_units(bytes: &[u8]) -> Vec<u16> {
    let units = bytes.as_chunks::<2>().0.iter();
    units.map(|unit| u16::from_le_bytes(*unit)).collect()
}

/// A number in front of a class.
fn read_before(memory: &dyn Memory, class: Address, distance: u32) -> Option<Address> {
    read_address(memory, Address(class.0.checked_sub(distance)?)).ok()
}

fn read_address(memory: &dyn Memory, at: Address) -> Result<Address, Unreadable> {
    read_array(memory, at).map(|bytes| Address(u32::from_le_bytes(bytes)))
}

fn read_array<const N: usize>(memory: &dyn Memory, at: Address) -> Result<[u8; N], Unreadable> {
    let mut bytes = [0; N];
    memory.read(at, &mut bytes)?;
    Ok(bytes)
}
