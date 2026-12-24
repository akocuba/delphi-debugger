//! What bytes in a Delphi program mean.
//!
//! Only reads. A value that cannot be trusted becomes [`Value::Unknown`] with a
//! reason, never a zero or `nil`.

mod heap;
mod object;

use std::ops::Range;

use symbols::{Shape, Symbols, TypeId};

pub use heap::Life;
pub use object::{Field, Fields, Found, MissingField, PathError};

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
}

/// Something in memory together with its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub at: Address,
    pub ty: TypeId,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i128),
    /// Ten-thousandths.
    Currency(i64),
    Single(f32),
    Double(f64),
    /// Zero is false. Anything else is true, though only 1 is usual.
    Boolean(u8),
    Char(u16),
    Text(Text),
    /// An object with the class it really has, which may descend from the
    /// declared one.
    Object {
        class: String,
        at: Address,
        life: Life,
    },
    Nil,
    Unknown(Reason),
}

/// A part of a text. Lengths count UTF-16 units, as `Length` in Delphi does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub units: Vec<u16>,
    /// How many units come before the read ones.
    pub from: u32,
    pub length: u32,
    pub life: Life,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Unreadable(Address),
    /// The reference does not lead to an object.
    NotAnObject(Address),
    /// The reference does not lead to a text.
    NotText(Address),
    /// The memory is given back and something else is written there.
    Freed(Address),
    UnsupportedType(TypeId),
    /// The procedure has no frame at this point.
    NoFrame,
    InRegister,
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

/// Before the first character of a text: its encoding, the size of a character,
/// the number of references and the length.
const TEXT_HEADER: u32 = 12;
const UTF_16: u16 = 1200;

impl Program<'_> {
    /// At most 200 characters of a text and only the class of an object.
    pub fn show(&self, place: Place) -> Value {
        self.show_part(place, 0, MOST_CHARACTERS)
    }

    /// Another part of a long text. Other values are the same for every part.
    pub fn show_part(&self, place: Place, from: u32, most: u32) -> Value {
        let shown = self
            .follow(place)
            .and_then(|place| self.read(place, from, most));
        shown.unwrap_or_else(Value::Unknown)
    }

    fn read(&self, place: Place, from: u32, most: u32) -> Result<Value, Reason> {
        let (memory, at) = (self.memory, place.at);
        Ok(match self.symbols.shape(place.ty) {
            Shape::Integer { bytes, is_signed } => {
                Value::Integer(read_integer(memory, at, bytes, is_signed)?)
            }
            Shape::Currency => Value::Currency(i64::from_le_bytes(read_array(memory, at)?)),
            Shape::Single => Value::Single(f32::from_le_bytes(read_array(memory, at)?)),
            Shape::Double => Value::Double(f64::from_le_bytes(read_array(memory, at)?)),
            Shape::Boolean => Value::Boolean(u8::from_le_bytes(read_array(memory, at)?)),
            Shape::Char => Value::Char(u16::from_le_bytes(read_array(memory, at)?)),
            Shape::Text => return self.show_text(read_address(memory, at)?, from, most),
            Shape::Class(_) => self.show_object(read_address(memory, at)?),
            Shape::Reference(_) | Shape::Unsupported => {
                return Err(Reason::UnsupportedType(place.ty));
            }
        })
    }

    /// Every number before the text has to make sense, also its final zero.
    fn show_text(&self, at: Address, from: u32, most: u32) -> Result<Value, Reason> {
        if at.0 == 0 {
            return Ok(Value::Text(Text {
                units: Vec::new(),
                from,
                length: 0,
                life: Life::Allocated,
            }));
        }
        let Some(start) = at.0.checked_sub(TEXT_HEADER).map(Address) else {
            return Err(Reason::NotText(at));
        };
        let block = heap::examine(self.memory, &self.image(), start);
        let wrong = match block.life {
            Life::Freed => Reason::Freed(at),
            _ => Reason::NotText(at),
        };
        let header: [u8; TEXT_HEADER as usize] = read_array(self.memory, start)?;
        let [encoding, _, size, _, a, b, c, d, e, f, g, h] = header;
        let encoding = u16::from_le_bytes([encoding, header[1]]);
        let size = u16::from_le_bytes([size, header[3]]);
        let references = i32::from_le_bytes([a, b, c, d]);
        let length = u32::from_le_bytes([e, f, g, h]);
        let end = length
            .checked_mul(2)
            .and_then(|bytes| at.0.checked_add(bytes))
            .and_then(|end| Some((end, end.checked_add(2)?)));
        let Some((zero, end)) = end.filter(|_| (encoding, size) == (UTF_16, 2) && length > 0)
        else {
            return Err(wrong);
        };
        let fits = block.life != Life::Allocated || end - start.0 <= block.room;
        if !fits || read_array(self.memory, Address(zero)) != Ok([0; 2]) {
            return Err(wrong);
        }
        let first = from.min(length);
        let mut bytes = vec![0; 2 * (length - first).min(most) as usize];
        self.memory.read(Address(at.0 + 2 * first), &mut bytes)?;
        Ok(Value::Text(Text {
            units: to_units(&bytes),
            from,
            length,
            // Without references Delphi gives the memory back.
            life: match references {
                0 => Life::Freed,
                _ => block.life,
            },
        }))
    }

    fn show_object(&self, at: Address) -> Value {
        if at.0 == 0 {
            return Value::Nil;
        }
        match read_class_name(self.memory, at) {
            Some(class) => Value::Object {
                class,
                at,
                life: self.examine_object(at),
            },
            None => Value::Unknown(match heap::examine(self.memory, &self.image(), at).life {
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

fn read_address(memory: &dyn Memory, at: Address) -> Result<Address, Unreadable> {
    read_array(memory, at).map(|bytes| Address(u32::from_le_bytes(bytes)))
}

fn read_array<const N: usize>(memory: &dyn Memory, at: Address) -> Result<[u8; N], Unreadable> {
    let mut bytes = [0; N];
    memory.read(at, &mut bytes)?;
    Ok(bytes)
}
