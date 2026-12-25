//! What the records of types mean.
//!
//! A type has a number. Small numbers mean simple types, larger ones count
//! records. A record begins with its length and its kind.

use super::{
    Class, FIRST_STORED_TYPE, Field, Members, NameId, Property, Reader, Tables, UNREADABLE,
    to_simple_shape,
};
use crate::bytes::{Bytes, offset, to_size};
use crate::names::make_readable;
use crate::{Damage, Enumeration, Shape, TypeId};

const POINTER_RECORD: u16 = 0x0002;
pub(super) const CLASS_RECORD: u16 = 0x0004;
pub(super) const RECORD_RECORD: u16 = 0x0005;
const ENUMERATION_RECORD: u16 = 0x0007;
const ROUTINE_RECORD: u16 = 0x0008;
const METHOD_RECORD: u16 = 0x0009;
const SET_RECORD: u16 = 0x0030;
const RANGE_RECORD: u16 = 0x0031;
const ARRAY_RECORD: u16 = 0x0032;
const PROPERTY_RECORD: u16 = 0x0035;
const ANSI_TEXT_RECORD: u16 = 0x0036;
const TEXT_RECORD: u16 = 0x003a;
/// Set in pointers the source does not show: objects and `var` parameters.
const HIDDEN_POINTER: u16 = 0x0020;

/// Set in a property whose value comes from a method. The record then has the name
/// of the method in place of the distance of a field.
const READ_BY_METHOD: u16 = 0x0002;

const PARAMETER_LIST: u16 = 0x0201;
const FIELD_LIST: u16 = 0x0204;
const BASE: u16 = 0x0400;
const ENUMERATION_VALUE: u16 = 0x0403;
const FIELD: u16 = 0x0406;
const CLASS_FIELD: u16 = 0x0407;
const METHOD: u16 = 0x0408;
const CLASS_POINTER: u16 = 0x040a;
/// A smaller number stands for itself. Others say how the real one is written.
const FIRST_LONG_NUMBER: u16 = 0x8000;
/// The length of an array that is only known while the program runs.
/// The ancestor of every interface. Every class comes from `TObject` instead.
const ROOT_INTERFACE: &str = "IInterface";
/// More only in a damaged file.
const MOST_ANCESTORS: usize = 64;
const NO_LENGTH: i64 = -1;
/// A range may be cut from another range.
const MOST_RANGES: usize = 4;
/// Ranges of numbers that mean yes and no.
const LONG_BOOLEANS: [&str; 3] = ["ByteBool", "WordBool", "LongBool"];

impl Reader<'_> {
    pub(super) fn read_shape(&self, at: usize, ty: TypeId) -> Result<Shape, Damage> {
        let element = || self.read_type(offset(at, 1, 4)?);
        Ok(match self.file.u16(offset(at, 1, 2)?)? {
            TEXT_RECORD => Shape::Text,
            ANSI_TEXT_RECORD => Shape::AnsiText,
            POINTER_RECORD => return self.read_pointer(at),
            // Only behind a pointer or as the element of a list.
            CLASS_RECORD => Shape::Class(ty),
            RECORD_RECORD => match read_size(self.file, at)? {
                Some(bytes) => Shape::Record { bytes },
                None => Shape::Unsupported,
            },
            ENUMERATION_RECORD => self.shape_enumeration(at, ty)?,
            SET_RECORD => Shape::Set {
                element: element()?,
                first_byte: self.file.u16(offset(at, 1, 12)?)?,
                bytes: self.file.u16(offset(at, 1, 14)?)?,
            },
            RANGE_RECORD => self.shape_range(at)?,
            ARRAY_RECORD => self.shape_array(at)?,
            _ => Shape::Unsupported,
        })
    }

    fn read_pointer(&self, at: usize) -> Result<Shape, Damage> {
        let is_hidden = self.file.u16(offset(at, 1, 4)?)? & HIDDEN_POINTER != 0;
        let target = self.read_type(offset(at, 1, 6)?)?;
        let record = self.find_record(target)?;
        let kind = record.map(|record| self.file.u16(offset(record, 1, 2)?));
        Ok(match (is_hidden, kind.transpose()?, record) {
            (true, Some(CLASS_RECORD), _) => Shape::Class(target),
            (true, ..) => Shape::Reference(target),
            (false, Some(ARRAY_RECORD), Some(record))
                if self.shape_array(record)? == Shape::OpenArray =>
            {
                Shape::DynamicArray {
                    element: self.read_type(offset(record, 1, 4)?)?,
                }
            }
            (false, ..) => Shape::Pointer,
        })
    }

    fn shape_enumeration(&self, at: usize, ty: TypeId) -> Result<Shape, Damage> {
        let base = to_simple_shape(self.read_type(offset(at, 1, 6)?)?);
        Ok(match base {
            Shape::Integer { bytes, .. } => Shape::Enumeration { ty, bytes },
            _ => Shape::Unsupported,
        })
    }

    /// The numbers of a range do not matter here, only how large they are.
    fn shape_range(&self, at: usize) -> Result<Shape, Damage> {
        let name = self
            .tables
            .name(self.read_name_id(offset(at, 1, 8)?)?, self.file);
        let (Some((low, next)), base) = (
            read_number(self.file, offset(at, 1, 12)?)?,
            self.find_range_base(at)?,
        ) else {
            return Ok(Shape::Unsupported);
        };
        let Some((_, next)) = read_number(self.file, next)? else {
            return Ok(Shape::Unsupported);
        };
        let Some(bytes) = to_power_of_two(self.file.u16(next)?) else {
            return Ok(Shape::Unsupported);
        };
        let name = name.rsplit('@').next().unwrap_or_default();
        Ok(match base {
            Shape::Enumeration { ty, .. } => Shape::Enumeration { ty, bytes },
            Shape::Integer { .. } if LONG_BOOLEANS.contains(&name) => Shape::Boolean { bytes },
            Shape::Integer { .. } => Shape::Integer {
                bytes,
                is_signed: low < 0,
            },
            shape @ (Shape::Char | Shape::AnsiChar | Shape::Boolean { .. }) => shape,
            _ => Shape::Unsupported,
        })
    }

    /// What the numbers of a range count.
    fn find_range_base(&self, mut at: usize) -> Result<Shape, Damage> {
        for _ in 0..MOST_RANGES {
            let base = self.read_type(offset(at, 1, 4)?)?;
            let Some(record) = self.find_record(base)? else {
                return Ok(to_simple_shape(base));
            };
            match self.file.u16(offset(record, 1, 2)?)? {
                RANGE_RECORD => at = record,
                ENUMERATION_RECORD => return self.shape_enumeration(record, base),
                _ => break,
            }
        }
        Ok(Shape::Unsupported)
    }

    fn shape_array(&self, at: usize) -> Result<Shape, Damage> {
        let element = self.read_type(offset(at, 1, 4)?)?;
        let index = self.read_type(offset(at, 1, 8)?)?;
        let Some((size, next)) = read_number(self.file, offset(at, 1, 16)?)? else {
            return Ok(Shape::Unsupported);
        };
        let Some((count, _)) = read_number(self.file, next)? else {
            return Ok(Shape::Unsupported);
        };
        if (size, count) == (NO_LENGTH, NO_LENGTH) {
            return Ok(Shape::OpenArray);
        }
        let low = self.find_first_index(index, count)?;
        let (Some(low), Ok(size), Ok(count)) = (low, u32::try_from(size), u32::try_from(count))
        else {
            return Ok(Shape::Unsupported);
        };
        let stride = size.checked_div(count).unwrap_or(0);
        if stride == 0 || stride.checked_mul(count) != Some(size) {
            return Ok(Shape::Unsupported);
        }
        Ok(Shape::Array {
            element,
            index,
            low,
            count,
            stride,
        })
    }

    /// Nothing when the type of the index does not have as many values as the
    /// array has elements.
    fn find_first_index(&self, index: TypeId, count: i64) -> Result<Option<i32>, Damage> {
        let (low, high) = match self.find_record(index)? {
            Some(record) => match self.file.u16(offset(record, 1, 2)?)? {
                RANGE_RECORD => {
                    let low = read_number(self.file, offset(record, 1, 12)?)?;
                    let Some((low, next)) = low else {
                        return Ok(None);
                    };
                    let high = read_number(self.file, next)?;
                    (low, high.map_or(low, |(high, _)| high))
                }
                ENUMERATION_RECORD => {
                    let values = read_enumeration(self.file, &self.records, record)?;
                    let numbers = || values.iter().flatten().map(|(_, number)| *number);
                    match (numbers().min(), numbers().max()) {
                        (Some(low), Some(high)) => (low, high),
                        _ => return Ok(None),
                    }
                }
                _ => return Ok(None),
            },
            // A range from zero to half of a signed type is written as that type.
            None => match (index.0, count) {
                (0x10, 128) | (0x72, 0x8000) => (0, count.saturating_sub(1)),
                (0x10, _) => (i8::MIN.into(), i8::MAX.into()),
                (0x72, _) => (i16::MIN.into(), i16::MAX.into()),
                (0x20 | 0x61, _) => (0, u8::MAX.into()),
                (0x71 | 0x73, _) => (0, u16::MAX.into()),
                (0x30, _) => (0, 1),
                _ => return Ok(None),
            },
        };
        let is_whole = high.checked_sub(low).and_then(|last| last.checked_add(1)) == Some(count);
        Ok(i32::try_from(low).ok().filter(|_| is_whole))
    }

    /// The number of a type that exists.
    fn read_type(&self, at: usize) -> Result<TypeId, Damage> {
        let ty = TypeId(self.file.u32(at)?);
        find_record(&self.records, ty, at)?;
        Ok(ty)
    }

    /// Where a type is described. Nothing for the simple ones.
    fn find_record(&self, ty: TypeId) -> Result<Option<usize>, Damage> {
        find_record(&self.records, ty, 0)
    }

    /// Also a record. A class whose fields cannot be read is not a reason to refuse the file.
    pub(super) fn read_class(&mut self, at: usize, ty: TypeId) -> Result<(), Damage> {
        let count = self.file.u16(offset(at, 1, 4)?)?;
        let list = TypeId(self.file.u32(offset(at, 1, 6)?)?);
        let name = self.read_name_id(offset(at, 1, 24)?)?;
        let size = read_size(self.file, at)?;
        let members = match find_record(&self.records, list, at)? {
            Some(list) => self.read_members(list, count)?,
            None => (count == 0).then(Members::default),
        };
        // Without the size nothing proves that an object is one of this class.
        let members = members.filter(|_| size.is_some());
        if members.is_none() {
            self.tables.skipped_records = self.tables.skipped_records.saturating_add(1);
        }
        let class = Class {
            name,
            size: size.unwrap_or(0),
            members,
        };
        if self.file.u16(offset(at, 1, 2)?)? == CLASS_RECORD {
            let name = self.tables.name(name, self.file);
            let generic = strip_arguments(&name);
            let own = unmangle(&name).unwrap_or(name);
            for name in generic.into_iter().chain([own]) {
                let known = self.tables.class_names.entry(name.to_lowercase());
                known.or_default().push(ty);
            }
        }
        self.tables.classes.insert(ty, class);
        Ok(())
    }

    /// The base class and the fields. Nothing unless exactly `count` members of
    /// known kinds fill the list.
    fn read_members(&self, list: usize, count: u16) -> Result<Option<Members>, Damage> {
        let end = offset(list, 1, offset(2, 1, usize::from(self.file.u16(list)?))?)?;
        if self.file.u16(offset(list, 1, 2)?)? != FIELD_LIST {
            return Ok(None);
        }
        let mut at = offset(list, 1, 4)?;
        let mut parent = None;
        let (mut fields, mut properties, mut methods) = (Vec::new(), Vec::new(), Vec::new());
        let mut found = 0_u16;
        while at < end {
            if let Some(filling) = read_filling(self.file, at)? {
                at = offset(at, 1, filling)?;
                continue;
            }
            let kind = self.file.u16(at)?;
            let length = match kind {
                BASE => 10,
                FIELD => 18,
                CLASS_FIELD => 16,
                METHOD => 12,
                CLASS_POINTER => 8,
                _ => return Ok(None),
            };
            // The last filling may be missing.
            if offset(at, 1, length)? > offset(end, 1, 2)? {
                return Ok(None);
            }
            if kind == BASE {
                let base = TypeId(self.file.u32(offset(at, 1, 2)?)?);
                parent = find_record(&self.records, base, at)?.map(|_| base);
            }
            if kind == METHOD {
                methods.push(self.read_name_id(offset(at, 1, 8)?)?);
            }
            if kind == FIELD {
                let distance = self.file.u16(offset(at, 1, 16)?)?;
                if distance >= FIRST_LONG_NUMBER {
                    return Ok(None);
                }
                let ty = TypeId(self.file.u32(offset(at, 1, 2)?)?);
                let name = self.read_name_id(offset(at, 1, 8)?)?;
                let record = find_record(&self.records, ty, at)?;
                let kind = record.map(|record| self.file.u16(offset(record, 1, 2)?));
                // Properties stand among fields, but have no place in the object.
                if kind.transpose()? == Some(PROPERTY_RECORD) {
                    properties.push(Property { name, ty });
                } else {
                    fields.push(Field {
                        name,
                        offset: distance,
                        ty,
                    });
                }
            }
            found = found.saturating_add(1);
            at = offset(at, 1, length)?;
        }
        Ok((found == count).then_some(Members {
            parent,
            fields,
            properties,
            methods,
        }))
    }
}

/// Where the record of a property says its value comes from.
pub enum Source {
    Method(String),
    /// The distance from the start of the object, and the type of the property.
    Field(u32, TypeId),
}

impl Tables {
    pub fn describe_unsupported(&self, ty: TypeId, file: Bytes) -> (Option<String>, Option<u16>) {
        let name = self.unsupported_names.get(&ty);
        let name = name.map(|name| make_readable(&self.name(*name, file)));
        let record = find_record(&self.records, ty, 0).ok().flatten();
        let kind = record.and_then(|record| file.u16(offset(record, 1, 2).ok()?).ok());
        (name, kind)
    }

    pub(super) fn read_source(&self, property: TypeId, file: Bytes) -> Option<Source> {
        let record = find_record(&self.records, property, 0).ok()??;
        let ty = TypeId(file.u32(offset(record, 1, 4).ok()?).ok()?);
        let flags = file.u16(offset(record, 1, 8).ok()?).ok()?;
        let read = offset(record, 1, 18).ok()?;
        if flags & READ_BY_METHOD == 0 {
            return Some(Source::Field(file.u32(read).ok()?, ty));
        }
        // With the class in front, `TItem@GetPrice`.
        let method = shorten(&self.name(NameId(file.size(read).ok()?), file));
        (!method.is_empty()).then_some(Source::Method(method))
    }

    /// The names and numbers of an enumeration in the order of the source.
    pub fn enumeration(&self, ty: TypeId, file: Bytes) -> Option<Enumeration> {
        let record = find_record(&self.records, ty, 0).ok()??;
        if file.u16(offset(record, 1, 2).ok()?).ok()? != ENUMERATION_RECORD {
            return None;
        }
        let name = NameId(file.size(offset(record, 1, 18).ok()?).ok()?);
        let values = read_enumeration(file, &self.records, record).ok()??;
        let values = values.into_iter();
        Some(Enumeration {
            name: shorten(&self.name(name, file)),
            values: values
                .map(|(name, number)| (self.name(name, file), number))
                .collect(),
        })
    }

    /// An interface is described as a class. Its address leads into the middle of
    /// an object, where nothing of a class can be found.
    pub(super) fn mark_interfaces(&mut self, file: Bytes) {
        let is_interface = |shape: &Shape| {
            let Shape::Class(mut ty) = *shape else {
                return false;
            };
            for _ in 0..MOST_ANCESTORS {
                let members = self.classes.get(&ty).and_then(|own| own.members.as_ref());
                match members.and_then(|members| members.parent) {
                    Some(parent) => ty = parent,
                    None => break,
                }
            }
            self.type_name(ty, file).as_deref() == Some(ROOT_INTERFACE)
        };
        let found: Vec<_> = self.types.iter().map(is_interface).collect();
        for (shape, is_interface) in self.types.iter_mut().zip(found) {
            if is_interface {
                *shape = Shape::Interface;
            }
        }
    }

    /// The units that list a class. Nothing for a class made from a generic one,
    /// which is listed wherever it is used.
    pub fn units_of(&self, ty: TypeId, file: Bytes) -> Vec<String> {
        let name = self
            .classes
            .get(&ty)
            .map(|class| self.name(class.name, file));
        if name.is_none_or(|name| name.contains('%')) {
            return Vec::new();
        }
        let modules = self.class_modules.get(&ty).into_iter().flatten();
        modules
            .filter_map(|module| self.modules.get(module))
            .map(|name| self.name(*name, file))
            .collect()
    }

    /// The types of the parameters of a procedure, hidden ones included, `Self`
    /// not. Nothing when they are written in an unknown way.
    pub fn parameters(&self, ty: TypeId, file: Bytes) -> Option<Vec<TypeId>> {
        self.read_parameters(ty, file).ok()?
    }

    fn read_parameters(&self, ty: TypeId, file: Bytes) -> Result<Option<Vec<TypeId>>, Damage> {
        let Some(record) = find_record(&self.records, ty, 0)? else {
            return Ok(None);
        };
        let list = match file.u16(offset(record, 1, 2)?)? {
            ROUTINE_RECORD => 12,
            METHOD_RECORD => 20,
            _ => return Ok(None),
        };
        let list = TypeId(file.u32(offset(record, 1, list)?)?);
        let Some(list) = find_record(&self.records, list, record)? else {
            return Ok(None);
        };
        if file.u16(offset(list, 1, 2)?)? != PARAMETER_LIST {
            return Ok(None);
        }
        let count = usize::from(file.u16(offset(list, 1, 4)?)?);
        let first = offset(list, 1, 6)?;
        let types = (0..count).map(|index| Ok(TypeId(file.u32(offset(first, index, 4)?)?)));
        types.collect::<Result<_, _>>().map(Some)
    }

    pub fn type_name(&self, ty: TypeId, file: Bytes) -> Option<String> {
        let class = self.classes.get(&ty)?;
        Some(shorten(&self.name(class.name, file)))
    }
}

/// `@Shop@TKind` is `TKind` for somebody who reads its unit.
fn shorten(name: &str) -> String {
    name.rsplit('@').next().unwrap_or_default().to_owned()
}

fn find_record(records: &[usize], ty: TypeId, at: usize) -> Result<Option<usize>, Damage> {
    let Some(index) = ty.0.checked_sub(FIRST_STORED_TYPE) else {
        return Ok(None);
    };
    let index = to_size(index, at)?;
    match records.get(index) {
        Some(&UNREADABLE) => Err(Damage::new(at, "a type whose record cannot be read")),
        Some(record) => Ok(Some(*record)),
        None => Err(Damage::new(at, "type number outside the table").because(index, records.len())),
    }
}

/// How many bytes a class or a record takes.
fn read_size(file: Bytes, record: usize) -> Result<Option<u32>, Damage> {
    let size = read_number(file, offset(record, 1, 28)?)?;
    Ok(size.and_then(|(size, _)| u32::try_from(size).ok()))
}

/// Nothing unless the list has as many values as the enumeration says.
fn read_enumeration(
    file: Bytes,
    records: &[usize],
    at: usize,
) -> Result<Option<Vec<(NameId, i64)>>, Damage> {
    let count = usize::from(file.u16(offset(at, 1, 4)?)?);
    let list = TypeId(file.u32(offset(at, 1, 10)?)?);
    let Some(list) = find_record(records, list, at)? else {
        return Ok(None);
    };
    let end = offset(list, 1, offset(2, 1, usize::from(file.u16(list)?))?)?;
    if file.u16(offset(list, 1, 2)?)? != FIELD_LIST {
        return Ok(None);
    }
    let mut at = offset(list, 1, 4)?;
    let mut values = Vec::new();
    while at < end {
        if let Some(filling) = read_filling(file, at)? {
            at = offset(at, 1, filling)?;
            continue;
        }
        if file.u16(at)? != ENUMERATION_VALUE {
            return Ok(None);
        }
        let name = NameId(file.size(offset(at, 1, 4)?)?);
        let Some((number, next)) = read_number(file, offset(at, 1, 12)?)? else {
            return Ok(None);
        };
        values.push((name, number));
        at = next;
    }
    Ok((values.len() == count).then_some(values))
}

/// Filling between members says how long it is.
fn read_filling(file: Bytes, at: usize) -> Result<Option<usize>, Damage> {
    let first = file.u8(at)?;
    Ok((first >= 0xf0).then(|| usize::from(first & 0x0f).max(1)))
}

/// A number and the place behind it.
fn read_number(file: Bytes, at: usize) -> Result<Option<(i64, usize)>, Damage> {
    let kind = file.u16(at)?;
    if kind < FIRST_LONG_NUMBER {
        return Ok(Some((i64::from(kind), offset(at, 1, 2)?)));
    }
    let bytes = match kind {
        0x8000 => 1,
        0x8001 | 0x8002 => 2,
        0x8003 | 0x8004 => 4,
        _ => return Ok(None),
    };
    let data = file.take(offset(at, 1, 2)?, bytes)?;
    let is_signed = matches!(kind, 0x8000 | 0x8001 | 0x8003);
    let is_negative = is_signed && data.last().is_some_and(|last| *last >= 0x80);
    let mut number = [if is_negative { 0xff } else { 0 }; 8];
    for (to, from) in number.iter_mut().zip(data) {
        *to = *from;
    }
    let next = offset(at, 1, offset(2, 1, bytes)?)?;
    Ok(Some((i64::from_le_bytes(number), next)))
}

fn to_power_of_two(bytes: u16) -> Option<u8> {
    let bytes = u8::try_from(bytes).ok()?;
    [1, 2, 4, 8].contains(&bytes).then_some(bytes)
}

/// `TList<>` for `%TList__1$i%`.
fn strip_arguments(name: &str) -> Option<String> {
    let (before, generic) = name.split_once('%')?;
    let (inside, after) = generic.rsplit_once('%')?;
    let (own, _) = inside.split_once('$')?.0.rsplit_once("__")?;
    Some(format!("{before}{own}<>{after}"))
}

/// `TList<Unit1@TItem>` for `%TList__1$p11Unit1@TItem%`, as the running program
/// calls it. Nothing for a name without type arguments or with one that is not a
/// name itself.
fn unmangle(name: &str) -> Option<String> {
    let (before, generic) = name.split_once('%')?;
    let (inside, after) = generic.rsplit_once('%')?;
    let (own, mut arguments) = inside.split_once('$')?;
    let (own, _) = own.rsplit_once("__")?;
    let mut names = Vec::new();
    while !arguments.is_empty() {
        arguments = arguments.trim_start_matches(['$', 'p']);
        let digits = arguments.find(|letter: char| !letter.is_ascii_digit())?;
        let (length, rest) = arguments.split_at(digits);
        let argument = rest.get(..length.parse().ok()?)?;
        names.push(match argument.contains('%') {
            true => unmangle(argument)?,
            false => argument.to_owned(),
        });
        arguments = rest.get(argument.len()..)?;
    }
    Some(format!("{before}{own}<{}>{after}", names.join(",")))
}

#[cfg(test)]
mod tests {
    use super::{strip_arguments, unmangle};

    #[test]
    fn names_of_generic_classes_are_written_as_in_the_program() {
        for (mangled, name) in [
            (
                "@Lists@%TList__1$p10Unit1@TOne%",
                "@Lists@TList<Unit1@TOne>",
            ),
            ("%TPair__2$p10Unit1@TOne$3Two%", "TPair<Unit1@TOne,Two>"),
            (
                "@Lists@%TList__1$p31@Lists@%TList__1$p10Unit1@TOne%%",
                "@Lists@TList<@Lists@TList<Unit1@TOne>>",
            ),
            (
                "@Lists@%TList__1$p10Unit1@TOne%@TEnumerator",
                "@Lists@TList<Unit1@TOne>@TEnumerator",
            ),
        ] {
            assert_eq!(unmangle(mangled).as_deref(), Some(name), "{mangled}");
        }
        for other in [
            "@Unit1@TOne",
            "%",
            "%%",
            "%T__1$i%",
            "%T__1$p99Short%",
            "%T$p1A%",
        ] {
            assert_eq!(unmangle(other), None, "{other}");
        }
        let generic = strip_arguments("@Lists@%TList__1$i%");
        assert_eq!(generic.as_deref(), Some("@Lists@TList<>"));
    }
}
