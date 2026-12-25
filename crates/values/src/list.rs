//! The lists of Delphi, whose elements are not fields.
//!
//! A list keeps a dynamic array that is longer than the list. What lies behind
//! the last element are old addresses, so the count decides.

use symbols::{ClassInfo, FieldInfo, FoundClasses, Shape, TypeId};

use crate::array::{Holds, Row};
use crate::declared::{CLASS, read_element, read_unit};
use crate::object::{Level, Object, has_size};
use crate::{Address, Life, Place, Program, Reason, read_address, read_class_name};

const GENERIC_UNIT: &str = "System.Generics.Collections";
const GENERIC_NAME: &str = "TList<";
/// All of them, whatever their elements are.
const ANY_GENERIC_NAME: &str = "TList<>";
/// The field with the array and the count, only in lists of Delphi.
const HELPER_NAME: &str = "FListHelper";
const PLAIN_UNIT: &str = "System.Classes";
const PLAIN_NAME: &str = "TList";
/// A plain list that takes only objects.
const OBJECTS_UNIT: &str = "System.Contnrs";
const OBJECTS_NAME: &str = "TObjectList";
const POINTER: TypeId = TypeId(0x403);
const POINTER_SIZE: u32 = 4;

pub(crate) struct List {
    pub row: Row,
    /// The type of elements that cannot be shown yet. Empty when unknown.
    pub strange: Option<String>,
}

/// Where a list keeps its parts.
struct Parts {
    items: Address,
    count: Address,
    /// A description of the array. A plain list has none.
    description: Option<Address>,
    holds: Holds,
}

impl Program<'_> {
    /// Nothing when the object is no list.
    pub(crate) fn find_list(
        &self,
        object: &Object,
        declared: TypeId,
    ) -> Option<Result<List, Reason>> {
        let parts = self.find_parts(object.at, &self.find_levels(object.at, declared))?;
        Some(self.read_list(object, &parts))
    }

    fn find_parts(&self, object: Address, levels: &[Level]) -> Option<Parts> {
        let is_generic = |level: &&Level| {
            // A list has classes of its own, `TList<TItem>.TEnumerator`.
            level.unit == GENERIC_UNIT
                && level.name.starts_with(GENERIC_NAME)
                && level.name.ends_with('>')
        };
        let is_plain = |level: &&Level| level.unit == PLAIN_UNIT && level.name == PLAIN_NAME;
        let list = levels
            .iter()
            .find(|level| is_generic(level) || is_plain(level))?;
        let fields = match &list.known {
            Some((_, info)) => info.fields.clone(),
            None if is_generic(&list) => self.find_common_fields(list.size)?,
            None => return None,
        };
        let find = |fields: &[FieldInfo], start: Address, name: &str| {
            let field = fields.iter().find(|field| field.name == name)?;
            Some(Place::new(
                Address(start.0.checked_add(field.offset)?),
                field.ty,
            ))
        };
        if is_plain(&list) {
            let is_of_objects =
                |level: &Level| level.unit == OBJECTS_UNIT && level.name == OBJECTS_NAME;
            return Some(Parts {
                items: find(&fields, object, "FList")?.at,
                count: find(&fields, object, "FCount")?.at,
                description: None,
                holds: match levels.iter().any(is_of_objects) {
                    true => Holds::Objects,
                    false => Holds::Anything,
                },
            });
        }
        let helper = find(&fields, object, HELPER_NAME)?;
        let inner = self.symbols.class(helper.ty)?.fields;
        Some(Parts {
            items: find(&inner, helper.at, "FItems")?.at,
            count: find(&inner, helper.at, "FCount")?.at,
            description: Some(find(&inner, helper.at, "FTypeInfo")?.at),
            holds: Holds::Declared,
        })
    }

    /// The fields of a generic list do not depend on its elements. That holds
    /// only when all known ones agree. Some programs write their names without the
    /// unit, then the helper tells them from lists of other libraries.
    fn find_common_fields(&self, size: u32) -> Option<Vec<FieldInfo>> {
        let has_helper =
            |info: &ClassInfo| info.fields.iter().any(|field| field.name == HELPER_NAME);
        let (lists, is_proven) = match self.symbols.find_classes(GENERIC_UNIT, ANY_GENERIC_NAME) {
            FoundClasses::InUnit(lists) => (lists, true),
            FoundClasses::ByName(lists) => (lists, false),
        };
        let infos = lists.iter().map(|ty| self.symbols.class(*ty));
        let mut infos = infos.filter(|info| is_proven || info.as_ref().is_some_and(has_helper));
        let first = infos.next()??;
        let layout = self.describe_layout(&first);
        let is_same = |other: Option<ClassInfo>| {
            other.is_some_and(|other| self.describe_layout(&other) == layout)
        };
        (has_size(&first, size) && infos.all(is_same)).then_some(first.fields)
    }

    /// Its size, its fields and the ones of its helper.
    fn describe_layout(&self, list: &ClassInfo) -> (u32, Vec<(String, u32)>) {
        let helper = list.fields.iter().find(|field| field.name == HELPER_NAME);
        let inner = helper.and_then(|field| self.symbols.class(field.ty));
        let inner = inner.map_or(Vec::new(), |inner| inner.fields);
        let fields = list.fields.iter().chain(&inner);
        let fields = fields.map(|field| (field.name.clone(), field.offset));
        (list.size, fields.collect())
    }

    fn read_list(&self, object: &Object, parts: &Parts) -> Result<List, Reason> {
        let count = read_address(self.memory, parts.count)?.0;
        let first = read_address(self.memory, parts.items)?;
        let (element, strange) = match parts.description {
            Some(description) => self.find_element_type(read_address(self.memory, description)?),
            None => (POINTER, None),
        };
        // Only the count is needed when the elements are not shown.
        let size = if strange.is_some() { 1 } else { POINTER_SIZE };
        let life = match first.0 {
            0 if count == 0 => Life::Allocated,
            0 => return Err(Reason::ImpossibleCount),
            _ => {
                let array = self.measure(first, size).map_err(|reason| match reason {
                    Reason::Freed(_) => Reason::FreedElements,
                    reason => reason,
                })?;
                if array.life == Life::Freed {
                    return Err(Reason::FreedElements);
                }
                if count > array.count {
                    return Err(Reason::ImpossibleCount);
                }
                array.life
            }
        };
        Ok(List {
            row: Row {
                first,
                element,
                stride: match strange {
                    None => Ok(POINTER_SIZE),
                    Some(_) => Err(Reason::UnsupportedType(element)),
                },
                low: 0,
                count,
                life: object.life.max(life),
                holds: parts.holds,
            },
            strange,
        })
    }

    /// The class of the elements, or the name of another type.
    fn find_element_type(&self, description: Address) -> (TypeId, Option<String>) {
        let Some(element) = read_element(self.memory, description) else {
            return (POINTER, Some(String::new()));
        };
        if element.kind != CLASS {
            return (POINTER, Some(element.name));
        }
        let unit = read_unit(self.memory, &element).unwrap_or_default();
        let known = match self.symbols.find_classes(&unit, &element.name) {
            FoundClasses::InUnit(found) => found.first().copied(),
            FoundClasses::ByName(_) => None,
        };
        // Every object says its class, so the ancestor of all is enough.
        match known.or_else(|| self.find_ancestor_of_all()) {
            Some(class) => (class, None),
            None => (POINTER, Some(element.name)),
        }
    }

    /// An element of a plain list may be anything. An object proves that it is
    /// one.
    pub(crate) fn recognize(&self, element: Place) -> Place {
        let object = match self.symbols.shape(element.ty) {
            Shape::Pointer => read_address(self.memory, element.at).ok(),
            _ => None,
        };
        let is_object = object.is_some_and(|at| read_class_name(self.memory, at).is_some());
        match self.find_ancestor_of_all().filter(|_| is_object) {
            Some(class) => Place::new(element.at, class),
            None => element,
        }
    }

    fn find_ancestor_of_all(&self) -> Option<TypeId> {
        match self.symbols.find_classes("System", "TObject") {
            FoundClasses::InUnit(found) | FoundClasses::ByName(found) => found.first().copied(),
        }
    }
}
