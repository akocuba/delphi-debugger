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

/// An object starts with a pointer to its class, and a class with a pointer to
/// itself. That check rejects nearly every stray pointer.
fn read_class_name(memory: &dyn Memory, object: Address) -> Option<String> {
    let class = read_address(memory, object).ok()?;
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
