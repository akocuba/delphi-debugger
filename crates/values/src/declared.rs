//! What the program itself says about its types.
//!
//! The debug information calls a date a `Double`. The program keeps the names of
//! the types of its fields, and there a date has its own.

use crate::{Address, Memory, read_address, read_array, read_before, read_short_text};

/// Before a class: the table of its fields.
const CLASS_FIELDS: u32 = 68;
/// The older part of the table: a number of entries, then one more pointer. In
/// each entry the offset and the class come before the name.
const OLD_ENTRIES: u32 = 6;
const OLD_ENTRY: u32 = 6;
/// The flags come first, then the type.
const FIELD_TYPE: u32 = 1;
const FIELD_OFFSET: u32 = 5;
const FIELD_NAME: u32 = 9;
/// More only in damaged memory.
const MOST_FIELDS: u16 = 4096;

const FLOAT: u8 = 4;
pub(crate) const CLASS: u8 = 7;
const DYNAMIC_ARRAY: u8 = 17;
/// Behind the name of a class: its table, its parent and the number of
/// properties. The name of the unit follows.
const UNIT_NAME: u32 = 10;

/// What a `Double` stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Declared {
    Number,
    DateTime,
    Date,
    Time,
}

/// A type as the program describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Description {
    pub kind: u8,
    pub name: String,
    /// The first byte behind the name.
    pub rest: Address,
}

pub(crate) fn read_description(memory: &dyn Memory, at: Address) -> Option<Description> {
    let [kind, length] = read_array(memory, at).ok()?;
    Some(Description {
        kind,
        name: read_short_text(memory, Address(at.0.checked_add(1)?))?,
        rest: Address(at.0.checked_add(2)?.checked_add(length.into())?),
    })
}

/// The unit in the description of a class.
pub(crate) fn read_unit(memory: &dyn Memory, class: &Description) -> Option<String> {
    read_short_text(memory, Address(class.rest.0.checked_add(UNIT_NAME)?))
}

/// The type of the elements in the description of a dynamic array, if they take
/// four bytes.
pub(crate) fn read_element(memory: &dyn Memory, array: Address) -> Option<Description> {
    let array = read_description(memory, array).filter(|array| array.kind == DYNAMIC_ARRAY)?;
    // The size, a type only for elements that need care, a number, the type.
    let link = read_address(memory, Address(array.rest.0.checked_add(12)?)).ok()?;
    read_description(memory, read_address(memory, link).ok()?)
}

/// The own fields of a class that hold a `Double`, by offset. Empty when the
/// program was built without such a table.
pub(crate) fn read_doubles(memory: &dyn Memory, class: Address) -> Vec<(u32, String, Declared)> {
    let mut found = Vec::new();
    // What was read before damage is still true.
    let _ = collect_doubles(memory, class, &mut found);
    found
}

fn collect_doubles(
    memory: &dyn Memory,
    class: Address,
    found: &mut Vec<(u32, String, Declared)>,
) -> Option<()> {
    let table = read_before(memory, class, CLASS_FIELDS).filter(|table| table.0 != 0)?;
    let mut at = table.0.checked_add(OLD_ENTRIES)?;
    for _ in 0..read_count(memory, table.0)? {
        at = skip_name(memory, at.checked_add(OLD_ENTRY)?)?;
    }
    let count = read_count(memory, at)?;
    at = at.checked_add(2)?;
    for _ in 0..count {
        let name_at = at.checked_add(FIELD_NAME)?;
        let link = read_address(memory, Address(at.checked_add(FIELD_TYPE)?)).ok()?;
        let offset = read_address(memory, Address(at.checked_add(FIELD_OFFSET)?)).ok()?;
        if let Some(declared) = read_declared(memory, link) {
            found.push((
                offset.0,
                read_short_text(memory, Address(name_at))?,
                declared,
            ));
        }
        // Attributes come last. Their length counts itself.
        at = skip_name(memory, name_at)?;
        at = at.checked_add(u16::from_le_bytes(read_array(memory, Address(at)).ok()?).into())?;
    }
    Some(())
}

fn read_count(memory: &dyn Memory, at: u32) -> Option<u16> {
    let count = u16::from_le_bytes(read_array(memory, Address(at)).ok()?);
    (count <= MOST_FIELDS).then_some(count)
}

fn skip_name(memory: &dyn Memory, at: u32) -> Option<u32> {
    let [length] = read_array(memory, Address(at)).ok()?;
    at.checked_add(1)?.checked_add(length.into())
}

fn read_declared(memory: &dyn Memory, link: Address) -> Option<Declared> {
    let ty = read_description(memory, read_address(memory, link).ok()?)?;
    match (ty.kind, ty.name.as_str()) {
        (FLOAT, "Double" | "Real") => Some(Declared::Number),
        (FLOAT, "TDateTime") => Some(Declared::DateTime),
        (FLOAT, "TDate") => Some(Declared::Date),
        (FLOAT, "TTime") => Some(Declared::Time),
        _ => None,
    }
}
