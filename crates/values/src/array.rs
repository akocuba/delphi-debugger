//! Arrays, and the elements a path may name.

use symbols::{Shape, TypeId};

use crate::{Address, Life, Part, Place, Program, Reason, Value, heap, read_address, read_array};

/// Before the first element of a dynamic array: the number of references and
/// the number of elements.
const ARRAY_HEADER: u32 = 8;
/// From here on the number of references is something else: a text has its
/// encoding there and an object the address of its class.
const TOO_MANY_REFERENCES: i32 = 0x1_0000;
/// An enumeration made for Windows may take more bytes than the debug
/// information says.
const LARGEST_ENUMERATION: u32 = 4;

/// Elements next to each other.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    pub first: Address,
    pub element: TypeId,
    /// Nothing when it is not known how large an element is.
    pub stride: Option<u32>,
    /// The number of the first element in the source.
    pub low: i32,
    pub count: u32,
    pub life: Life,
}

impl Row {
    pub fn find(&self, index: i64) -> Option<Result<Place, Reason>> {
        let skipped = index.checked_sub(self.low.into())?;
        let skipped = u32::try_from(skipped).ok()?;
        (skipped < self.count).then(|| {
            let distance = self.stride.and_then(|stride| stride.checked_mul(skipped));
            let at = distance.and_then(|distance| self.first.0.checked_add(distance));
            Ok(Place {
                at: Address(at.ok_or(Reason::UnsupportedType(self.element))?),
                ty: self.element,
            })
        })
    }
}

impl Program<'_> {
    pub(crate) fn show_row(&self, row: &Row, part: Part) -> Value {
        let is_long = matches!(
            self.symbols.shape(row.element),
            Shape::Class(_)
                | Shape::Record { .. }
                | Shape::Array { .. }
                | Shape::DynamicArray { .. }
        );
        let most = match (row.stride, is_long) {
            (None, _) => 0,
            (_, true) => part.long_elements,
            (_, false) => part.elements,
        };
        let from = part.from.min(row.count);
        let shown = from..row.count.min(from.saturating_add(most));
        let elements = shown.map(|skipped| {
            let index = i64::from(row.low).saturating_add(skipped.into());
            match row.find(index) {
                Some(Ok(place)) => self.show_part(place, Part::NESTED),
                _ => Value::Unknown(Reason::UnsupportedType(row.element)),
            }
        });
        Value::Array {
            elements: elements.collect(),
            from: part.from,
            low: row.low,
            count: row.count,
            life: row.life,
        }
    }

    /// The elements of an array, in place or behind a reference. Nothing without
    /// any.
    pub(crate) fn find_row(&self, place: Place) -> Result<Option<Row>, Reason> {
        match self.symbols.shape(place.ty) {
            Shape::Array {
                element,
                low,
                count,
                stride,
                ..
            } => Ok(Some(Row {
                first: place.at,
                element,
                stride: Some(stride),
                low,
                count,
                life: Life::Allocated,
            })),
            Shape::DynamicArray { element } => {
                let at = read_address(self.memory, place.at)?;
                match at.0 {
                    0 => Ok(None),
                    _ => self.examine_row(at, element).map(Some),
                }
            }
            _ => Err(Reason::UnsupportedType(place.ty)),
        }
    }

    fn examine_row(&self, at: Address, element: TypeId) -> Result<Row, Reason> {
        let Some(start) = at.0.checked_sub(ARRAY_HEADER).map(Address) else {
            return Err(Reason::NotArray(at));
        };
        let block = heap::examine(self.memory, &self.image(), start);
        let wrong = match block.life {
            Life::Freed => Reason::Freed(at),
            _ => Reason::NotArray(at),
        };
        let [a, b, c, d, e, f, g, h] = read_array(self.memory, start)?;
        let references = i32::from_le_bytes([a, b, c, d]);
        let count = u32::from_le_bytes([e, f, g, h]);
        let size = self.symbols.size(element).filter(|size| *size > 0);
        let end = count
            .checked_mul(size.unwrap_or(1))
            .and_then(|bytes| at.0.checked_add(bytes));
        // An array that belongs to the program file has -1 references.
        let is_plausible = (-1..TOO_MANY_REFERENCES).contains(&references);
        let Some(end) = end.filter(|_| count > 0 && is_plausible) else {
            return Err(wrong);
        };
        let fits = match block.life {
            Life::Allocated => end - start.0 <= block.room,
            _ => read_array::<1>(self.memory, Address(end - 1)).is_ok(),
        };
        if !fits {
            return Err(wrong);
        }
        let is_enumeration = matches!(self.symbols.shape(element), Shape::Enumeration { .. });
        // Only a block without room for larger elements proves how large they are.
        let could_be_larger = is_enumeration
            && count > 1
            && size.is_some_and(|size| size < LARGEST_ENUMERATION)
            && (block.life != Life::Allocated
                || count.saturating_mul(LARGEST_ENUMERATION) + ARRAY_HEADER <= block.room);
        Ok(Row {
            first: at,
            element,
            stride: size.filter(|_| !could_be_larger),
            low: 0,
            count,
            life: match references {
                0 => Life::Freed,
                _ => block.life,
            },
        })
    }
}
