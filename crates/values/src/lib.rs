//! What bytes in a Delphi program mean.
//!
//! Only reads. A value that cannot be trusted becomes [`Value::Unknown`] with a
//! reason, never a zero or `nil`.

use symbols::{Shape, Symbols, TypeId};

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

/// Something in memory together with its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub at: Address,
    pub ty: TypeId,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i32),
    Double(f64),
    /// An object with the class it really has, which may descend from the
    /// declared one.
    Object {
        class: String,
        at: Address,
    },
    Nil,
    Unknown(Reason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Unreadable(Address),
    /// The reference does not lead to an object, for example after `Free`.
    NotAnObject(Address),
    UnsupportedType(TypeId),
    /// The procedure has no frame at this point.
    NoFrame,
    InRegister,
}

/// Distances from the class pointer of an object, Win32.
const CLASS_SELF: u32 = 88;
const CLASS_NAME: u32 = 56;
const CLASS_PARENT: u32 = 48;

/// The class that has a message, and where an object keeps it.
const EXCEPTION: &str = "Exception";
const MESSAGE: u32 = 4;
/// Deeper only in damaged memory.
const MOST_ANCESTORS: usize = 64;
const MOST_CHARACTERS: u32 = 200;

pub fn show(memory: &dyn Memory, symbols: &Symbols, place: Place) -> Value {
    let read = match symbols.shape(place.ty) {
        Shape::Integer => {
            read_array(memory, place.at).map(|b| Value::Integer(i32::from_le_bytes(b)))
        }
        Shape::Double => read_array(memory, place.at).map(|b| Value::Double(f64::from_le_bytes(b))),
        Shape::Class(_) => read_address(memory, place.at).map(|at| show_object(memory, at)),
        Shape::Unsupported => return Value::Unknown(Reason::UnsupportedType(place.ty)),
    };
    read.unwrap_or_else(|Unreadable(at)| Value::Unknown(Reason::Unreadable(at)))
}

fn show_object(memory: &dyn Memory, at: Address) -> Value {
    if at.0 == 0 {
        return Value::Nil;
    }
    match read_class_name(memory, at) {
        Some(class) => Value::Object { class, at },
        None => Value::Unknown(Reason::NotAnObject(at)),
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
    let units = bytes.as_chunks::<2>().0.iter();
    let units: Vec<_> = units.map(|unit| u16::from_le_bytes(*unit)).collect();
    let mut text = String::from_utf16_lossy(&units);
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
    let [length] = read_array(memory, name).ok()?;
    let mut text = vec![0; usize::from(length)];
    memory
        .read(Address(name.0.checked_add(1)?), &mut text)
        .ok()?;
    String::from_utf8(text).ok().filter(|text| !text.is_empty())
}

fn read_address(memory: &dyn Memory, at: Address) -> Result<Address, Unreadable> {
    read_array(memory, at).map(|bytes| Address(u32::from_le_bytes(bytes)))
}

fn read_array<const N: usize>(memory: &dyn Memory, at: Address) -> Result<[u8; N], Unreadable> {
    let mut bytes = [0; N];
    memory.read(at, &mut bytes)?;
    Ok(bytes)
}
