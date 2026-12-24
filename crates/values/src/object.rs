//! Fields of objects and the way to them.
//!
//! The object itself says which class it has. The debug information says where
//! the fields are. The two are joined by unit, name and size, because names
//! repeat: a wrong class would give wrong values that look right.

use symbols::{ClassInfo, FieldInfo, FoundClasses, Shape, TypeId};

use crate::{
    Address, CLASS_PARENT, CLASS_SIZE, Life, MOST_ANCESTORS, Memory, Place, Program, Reason, Value,
    read_address, read_array, read_name_of_class, read_short_text,
};

/// From the class pointer to the description a program keeps for itself.
const CLASS_DESCRIPTION: u32 = 72;
/// Behind the name of a class: its table, its parent and the number of
/// properties. The name of the unit follows.
const UNIT_NAME: u32 = 10;
/// Delphi adds a hidden field at the end of every object, for `TMonitor`.
const HIDDEN_FIELD: u32 = 4;
const MOST_REFERENCES: usize = 4;

/// Some fields of one object.
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    /// The class of the object, then its ancestors, with the number of their own
    /// fields. Nothing where the debug information does not tell for certain.
    pub classes: Vec<(String, Option<usize>)>,
    /// How many fields come before the shown ones.
    pub from: usize,
    pub shown: Vec<Field>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The class that has the field.
    pub class: String,
    pub name: String,
    pub value: Value,
}

impl Fields {
    pub fn count(&self) -> usize {
        self.classes.iter().filter_map(|class| class.1).sum()
    }
}

/// Where a path leads.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub place: Place,
    /// With the names as they are in the source.
    pub path: String,
    /// The worst life of the objects on the way.
    pub reached: Life,
    /// Another class of the same object with a field of the same name.
    pub also_in: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PathError {
    /// What stands before the name is no object with fields.
    NoObject {
        before: String,
        value: Value,
        name: String,
    },
    NoField(Box<MissingField>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MissingField {
    pub before: String,
    pub class: String,
    pub name: String,
    pub is_property: bool,
    /// The field behind a property with this name, by custom.
    pub similar: Option<String>,
    /// Classes whose fields are not known.
    pub unknown: Vec<String>,
}

/// One class of an object.
struct Level {
    name: String,
    known: Option<(TypeId, ClassInfo)>,
}

struct RuntimeClass {
    name: String,
    unit: String,
    size: u32,
}

impl Program<'_> {
    /// Goes from a variable through fields of objects.
    pub fn walk(&self, start: Place, name: &str, fields: &[&str]) -> Result<Found, PathError> {
        let mut found = Found {
            place: start,
            path: name.to_owned(),
            reached: Life::Allocated,
            also_in: None,
        };
        for field in fields {
            found = self.enter(&found, field)?;
        }
        Ok(found)
    }

    fn enter(&self, before: &Found, name: &str) -> Result<Found, PathError> {
        let value = self.show(before.place);
        let declared = self
            .follow(before.place)
            .map(|place| self.symbols.shape(place.ty));
        let (Value::Object { class, at, life }, Ok(Shape::Class(declared))) = (&value, declared)
        else {
            return Err(PathError::NoObject {
                before: before.path.clone(),
                value,
                name: name.to_owned(),
            });
        };
        let levels = self.find_levels(*at, declared);
        let is_wanted = |field: &&FieldInfo| field.name.to_lowercase() == name.to_lowercase();
        let mut matching: Vec<_> = levels
            .iter()
            .enumerate()
            .filter_map(|(index, level)| {
                let field = level.known.as_ref()?.1.fields.iter().find(is_wanted)?;
                Some((index, level, field))
            })
            .collect();
        // The source means the field its declared class can see.
        let is_declared = |level: &Level| level.known.as_ref().is_some_and(|k| k.0 == declared);
        let visible = levels.iter().position(is_declared).unwrap_or(0);
        matching.sort_by_key(|(index, ..)| *index < visible);
        let Some((_, _, field)) = matching.first() else {
            let known = || levels.iter().filter_map(|level| level.known.as_ref());
            let mut all = known().flat_map(|(_, info)| &info.fields);
            let mut properties = known().flat_map(|(_, info)| &info.properties);
            let behind = format!("f{}", name.to_lowercase());
            let similar = all.find(|field| field.name.to_lowercase() == behind);
            let unknown = levels.iter().filter(|level| level.known.is_none());
            return Err(PathError::NoField(Box::new(MissingField {
                before: before.path.clone(),
                class: class.clone(),
                name: name.to_owned(),
                is_property: properties.any(|own| own.to_lowercase() == name.to_lowercase()),
                similar: similar.map(|field| field.name.clone()),
                unknown: unknown.map(|level| level.name.clone()).collect(),
            })));
        };
        Ok(Found {
            place: Place {
                at: Address(at.0.wrapping_add(field.offset)),
                ty: field.ty,
            },
            path: format!("{}.{}", before.path, field.name),
            reached: before.reached.max(*life),
            also_in: matching.get(1).map(|(_, level, _)| level.name.clone()),
        })
    }

    /// At most `most` fields of the object the place refers to, own ones first.
    /// Nothing when there is no object.
    pub fn list_fields(&self, place: Place, from: usize, most: usize) -> Option<Fields> {
        let place = self.follow(place).ok()?;
        let Shape::Class(declared) = self.symbols.shape(place.ty) else {
            return None;
        };
        let Value::Object { at, .. } = self.show(place) else {
            return None;
        };
        let levels = self.find_levels(at, declared);
        let all = levels.iter().flat_map(|level| {
            let own = level.known.iter().flat_map(|(_, info)| &info.fields);
            own.map(|field| (&level.name, field))
        });
        let shown = all.skip(from).take(most).map(|(class, field)| Field {
            class: class.clone(),
            name: field.name.clone(),
            value: self.show(Place {
                at: Address(at.0.wrapping_add(field.offset)),
                ty: field.ty,
            }),
        });
        let shown = shown.collect();
        let count = |level: Level| (level.name, level.known.map(|(_, info)| info.fields.len()));
        Some(Fields {
            shown,
            from,
            classes: levels.into_iter().map(count).collect(),
        })
    }

    /// The variable itself instead of a parameter that refers to it.
    pub(crate) fn follow(&self, mut place: Place) -> Result<Place, Reason> {
        for _ in 0..MOST_REFERENCES {
            let Shape::Reference(ty) = self.symbols.shape(place.ty) else {
                return Ok(place);
            };
            place = Place {
                at: read_address(self.memory, place.at)?,
                ty,
            };
        }
        Err(Reason::UnsupportedType(place.ty))
    }

    /// The class of an object and its ancestors, except those without a name.
    fn find_levels(&self, object: Address, declared: TypeId) -> Vec<Level> {
        let mut levels = Vec::new();
        let mut parent = None;
        for class in read_ancestry(self.memory, object) {
            let known = match parent.take() {
                Some(ty) => self.accept(ty, &class),
                None => self.find_class(&class, declared),
            };
            parent = known.as_ref().and_then(|(_, info)| info.parent);
            levels.push(Level {
                name: class.name,
                known,
            });
        }
        levels
    }

    fn find_class(&self, class: &RuntimeClass, declared: TypeId) -> Option<(TypeId, ClassInfo)> {
        let accept = |ty: &TypeId| self.accept(*ty, class);
        let fitting: Vec<_> = match self.symbols.find_classes(&class.unit, &class.name) {
            FoundClasses::InUnit(found) => found.iter().filter_map(accept).collect(),
            // Without the unit only the declared class proves whose name it is.
            FoundClasses::ByName(found) => {
                let own = found.iter().filter(|ty| self.descends(**ty, declared));
                own.filter_map(accept).collect()
            }
        };
        let is_same = |other: &(TypeId, ClassInfo)| {
            let first = &fitting.first().map(|(_, info)| &info.fields);
            first.is_some_and(|fields| {
                fields.len() == other.1.fields.len()
                    && fields.iter().zip(&other.1.fields).all(|(a, b)| {
                        (&a.name, a.offset) == (&b.name, b.offset)
                            && (a.ty == b.ty || is_same_kind(self, a.ty, b.ty))
                    })
            })
        };
        match fitting.iter().all(is_same) {
            true => fitting.into_iter().next(),
            false => None,
        }
    }

    /// The description of a class, if it is as large as the class in memory.
    fn accept(&self, ty: TypeId, class: &RuntimeClass) -> Option<(TypeId, ClassInfo)> {
        let info = self.symbols.class(ty)?;
        (info.size.checked_add(HIDDEN_FIELD) == Some(class.size)).then_some((ty, info))
    }

    fn descends(&self, ty: TypeId, ancestor: TypeId) -> bool {
        let mut next = Some(ty);
        for _ in 0..MOST_ANCESTORS {
            match next {
                Some(ty) if ty == ancestor => return true,
                Some(ty) => next = self.symbols.class(ty).and_then(|info| info.parent),
                None => return false,
            }
        }
        false
    }
}

fn is_same_kind(program: &Program, a: TypeId, b: TypeId) -> bool {
    match (program.symbols.shape(a), program.symbols.shape(b)) {
        (Shape::Class(_), Shape::Class(_)) => true,
        (Shape::Unsupported | Shape::Reference(_), _) => false,
        (a, b) => a == b,
    }
}

/// Classes in memory, from the one of the object to `TObject`.
fn read_ancestry(memory: &dyn Memory, object: Address) -> Vec<RuntimeClass> {
    let mut classes = Vec::new();
    let mut next = read_address(memory, object).ok();
    while let Some(class) = next.filter(|class| class.0 != 0) {
        let Some(found) = read_class(memory, class) else {
            break;
        };
        classes.push(found);
        if classes.len() == MOST_ANCESTORS {
            break;
        }
        // The parent may live in another module, so there is one more step.
        let link = read_before(memory, class, CLASS_PARENT);
        next = link.and_then(|link| read_address(memory, link).ok());
    }
    classes
}

fn read_class(memory: &dyn Memory, class: Address) -> Option<RuntimeClass> {
    let unit = || {
        let description = read_before(memory, class, CLASS_DESCRIPTION)?;
        let [_, length] = read_array(memory, description).ok()?;
        let name_end = description.0.checked_add(2 + u32::from(length))?;
        read_short_text(memory, Address(name_end.checked_add(UNIT_NAME)?))
    };
    Some(RuntimeClass {
        name: read_name_of_class(memory, class)?,
        // Not every class has a description.
        unit: unit().unwrap_or_default(),
        size: read_before(memory, class, CLASS_SIZE)?.0,
    })
}

fn read_before(memory: &dyn Memory, class: Address, distance: u32) -> Option<Address> {
    read_address(memory, Address(class.0.checked_sub(distance)?)).ok()
}
