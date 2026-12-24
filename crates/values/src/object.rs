//! Fields of objects and the way to them.
//!
//! The object itself says which class it has. The debug information says where
//! the fields are. The two are joined by unit, name and size, because names
//! repeat: a wrong class would give wrong values that look right.

use symbols::{ClassInfo, FieldInfo, FoundClasses, Shape, Symbols, TypeId};

use crate::declared::{Declared, read_description, read_doubles, read_unit};
use crate::{
    Address, CLASS_PARENT, CLASS_SIZE, Life, MOST_ANCESTORS, Memory, Part, Place, Program, Reason,
    Value, read_address, read_before, read_name_of_class,
};

/// From the class pointer to the description a program keeps for itself.
const ROOT_CLASS: &str = "TObject";
const CLASS_DESCRIPTION: u32 = 72;
/// Delphi adds a hidden field at the end of every object, for `TMonitor`.
const HIDDEN_FIELD: u32 = 4;
const MOST_REFERENCES: usize = 4;
/// Deeper only in a damaged file.
const MOST_NESTED: usize = 16;

/// One step of a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    Field(&'a str),
    /// What stands between the brackets: a number or a name of an enumeration.
    Element(&'a str),
}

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

    /// Classes whose fields are not known, so there may be more of them.
    pub fn list_unknown(&self) -> Vec<&str> {
        let unknown = self.classes.iter().filter(|(_, count)| count.is_none());
        unknown.map(|(class, _)| class.as_str()).collect()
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
    /// Every place on the way where the name may mean another field.
    pub also_in: Vec<SameName>,
}

/// Another class of the same object with a field of the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SameName {
    /// The path of the field that was taken.
    pub path: String,
    pub class: String,
    /// False when the fields of the class are not known, so it only may have one.
    pub is_certain: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PathError {
    /// What stands before the name is no object and no record.
    NoObject {
        before: String,
        value: Box<Value>,
        name: String,
    },
    NoField(Box<MissingField>),
    /// What stands before the bracket is no array.
    NoArray {
        before: String,
        value: Box<Value>,
    },
    /// The array has no element with this number.
    NoElement {
        before: String,
        index: String,
        low: i64,
        count: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct MissingField {
    pub before: String,
    /// Of the object, or the name of the record.
    pub class: String,
    pub name: String,
    pub is_property: bool,
    /// The field behind a property with this name, by custom.
    pub similar: Option<String>,
    /// Classes whose fields are not known.
    pub unknown: Vec<String>,
}

/// An object with a class that makes sense.
pub(crate) struct Object {
    pub class: String,
    pub at: Address,
    pub life: Life,
}

/// One class of an object.
pub(crate) struct Level {
    pub name: String,
    pub unit: String,
    /// Where the class is in memory.
    class: Address,
    pub size: u32,
    pub known: Option<(TypeId, ClassInfo)>,
}

/// What the program says about the fields of one class, read when needed.
struct Doubles {
    class: Address,
    known: Option<Vec<(u32, String, Declared)>>,
}

impl Doubles {
    fn of(level: &Level) -> Self {
        Self {
            class: level.class,
            known: None,
        }
    }
}

struct RuntimeClass {
    at: Address,
    name: String,
    unit: String,
    size: u32,
}

impl Program<'_> {
    /// Goes from a variable through fields and elements.
    pub fn walk(&self, start: Place, name: &str, steps: &[Step]) -> Result<Found, PathError> {
        let mut found = Found {
            place: start,
            path: name.to_owned(),
            reached: self.examine_reference(start),
            also_in: Vec::new(),
        };
        for step in steps {
            found = match step {
                Step::Field(name) => self.enter(&found, name)?,
                Step::Element(index) => self.pick(&found, index)?,
            };
        }
        Ok(found)
    }

    fn enter(&self, before: &Found, name: &str) -> Result<Found, PathError> {
        let place = self.follow(before.place);
        let declared = place.map(|place| self.symbols.shape(place.ty));
        if let (Ok(place), Ok(Shape::Record { .. })) = (place, declared) {
            return self.enter_record(before, place, name);
        }
        let object = match (place, declared) {
            (Ok(place), Ok(Shape::Class(declared))) => {
                self.refer(place).map(|object| (object, declared))
            }
            _ => None,
        };
        let Some((object, declared)) = object else {
            return Err(PathError::NoObject {
                before: before.path.clone(),
                value: Box::new(self.show(before.place)),
                name: name.to_owned(),
            });
        };
        let levels = self.find_levels(object.at, declared);
        let is_wanted = |field: &&FieldInfo| is_same(&field.name, name);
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
        let declared_at = levels.iter().position(is_declared);
        let visible = declared_at.unwrap_or(0);
        matching.sort_by_key(|(index, ..)| *index < visible);
        let Some((taken, level, field)) = matching.first() else {
            let known: Vec<_> = levels
                .iter()
                .filter_map(|level| Some(&level.known.as_ref()?.1))
                .collect();
            let unknown = levels.iter().filter(|level| level.known.is_none());
            let unknown = unknown.map(|level| level.name.clone()).collect();
            return Err(miss_field(before, object.class, name, &known, unknown));
        };
        let path = format!("{}.{}", before.path, field.name);
        // Between the declared class and the taken one all are known, unless the
        // description of one of them does not fit.
        let is_sure = declared_at.is_some_and(|declared| {
            let between = levels.get(declared..*taken).unwrap_or_default();
            *taken >= declared && between.iter().all(|level| level.known.is_some())
        });
        let others = matching.iter().skip(1).map(|(_, level, _)| (*level, true));
        let unknown = levels.iter().filter(|level| level.known.is_none());
        let unknown = unknown.filter(|_| !is_sure).map(|level| (level, false));
        let mut also_in = before.also_in.clone();
        also_in.extend(others.chain(unknown).map(|(level, is_certain)| SameName {
            path: path.clone(),
            class: level.name.clone(),
            is_certain,
        }));
        Ok(Found {
            place: self.place_field(object.at, field, &mut Doubles::of(level)),
            path,
            reached: before.reached.max(object.life),
            also_in,
        })
    }

    fn enter_record(&self, before: &Found, place: Place, name: &str) -> Result<Found, PathError> {
        let record = self.symbols.type_name(place.ty).unwrap_or_default();
        let Some(info) = self.symbols.class(place.ty) else {
            let unknown = vec![record.clone()];
            return Err(miss_field(before, record, name, &[], unknown));
        };
        let Some(field) = info.fields.iter().find(|field| is_same(&field.name, name)) else {
            return Err(miss_field(before, record, name, &[&info], Vec::new()));
        };
        Ok(Found {
            place: Place::new(Address(place.at.0.wrapping_add(field.offset)), field.ty),
            path: format!("{}.{}", before.path, field.name),
            reached: before.reached,
            also_in: before.also_in.clone(),
        })
    }

    fn pick(&self, before: &Found, index: &str) -> Result<Found, PathError> {
        let place = self.follow(before.place);
        let row = place.and_then(|place| self.find_row(place));
        let (Ok(place), Ok(Some(row))) = (place, row) else {
            return Err(PathError::NoArray {
                before: before.path.clone(),
                value: Box::new(self.show(before.place)),
            });
        };
        let number = match index.parse().ok() {
            Some(number) => Some(number),
            None => self.find_index(place, index),
        };
        match number.and_then(|number| self.find_element(&row, number)) {
            Some(Ok(place)) => Ok(Found {
                place,
                path: format!("{}[{index}]", before.path),
                reached: before.reached.max(row.life),
                also_in: before.also_in.clone(),
            }),
            Some(Err(reason)) => Err(PathError::NoArray {
                before: format!("{}[{index}]", before.path),
                value: Box::new(Value::Unknown(reason)),
            }),
            None => Err(PathError::NoElement {
                before: before.path.clone(),
                index: index.to_owned(),
                low: row.low.into(),
                count: row.count,
            }),
        }
    }

    /// The number behind a name such as `knCard`.
    fn find_index(&self, array: Place, name: &str) -> Option<i64> {
        let Shape::Array { index, .. } = self.symbols.shape(array.ty) else {
            return None;
        };
        let Shape::Enumeration { ty, .. } = self.symbols.shape(index) else {
            return None;
        };
        let names = self.symbols.enumeration(ty)?.values;
        let found = names.into_iter().find(|(own, _)| is_same(own, name));
        found.map(|(_, number)| number)
    }

    pub(crate) fn show_record(&self, place: Place, part: Part) -> Value {
        let info = self.symbols.class(place.ty);
        let count = info.as_ref().map_or(0, |info| info.fields.len());
        let skipped = usize::try_from(part.from).unwrap_or(usize::MAX);
        let most = usize::try_from(part.elements).unwrap_or(usize::MAX);
        let fields = info.map(|info| {
            let shown = info.fields.into_iter().skip(skipped).take(most);
            let shown = shown.map(|field| {
                let at = Address(place.at.0.wrapping_add(field.offset));
                let place = Place::new(at, field.ty);
                (field.name, self.show_part(place, Part::NESTED))
            });
            shown.collect()
        });
        Value::Record {
            name: self.symbols.type_name(place.ty).unwrap_or_default(),
            fields,
            count,
        }
    }

    /// At most `most` fields of the object the place refers to, own ones first.
    /// Nothing when there is no object.
    pub fn list_fields(&self, place: Place, from: usize, most: usize) -> Option<Fields> {
        let place = self.follow(place).ok()?;
        let Shape::Class(declared) = self.symbols.shape(place.ty) else {
            return None;
        };
        let object = self.refer(place)?;
        if self.find_list(&object, declared).is_some() {
            return None;
        }
        let levels = self.find_levels(object.at, declared);
        let all = levels.iter().flat_map(|level| {
            let own = level.known.iter().flat_map(|(_, info)| &info.fields);
            own.map(move |field| (level, field))
        });
        let mut doubles: Option<Doubles> = None;
        let mut shown = Vec::new();
        for (level, field) in all.skip(from).take(most) {
            let doubles = match &mut doubles {
                Some(doubles) if doubles.class == level.class => doubles,
                other => other.insert(Doubles::of(level)),
            };
            shown.push(Field {
                class: level.name.clone(),
                name: field.name.clone(),
                value: self.show(self.place_field(object.at, field, doubles)),
            });
        }
        let count = |level: Level| (level.name, level.known.map(|(_, info)| info.fields.len()));
        Some(Fields {
            shown,
            from,
            classes: levels.into_iter().map(count).collect(),
        })
    }

    fn refer(&self, place: Place) -> Option<Object> {
        let at = read_address(self.memory, place.at).ok()?;
        self.find_object(at).ok()?
    }

    /// Only a `Double` may be something else than the debug information says.
    fn place_field(&self, object: Address, field: &FieldInfo, doubles: &mut Doubles) -> Place {
        let mut place = Place::new(Address(object.0.wrapping_add(field.offset)), field.ty);
        if self.symbols.shape(field.ty) == Shape::Double {
            let class = doubles.class;
            let known = doubles
                .known
                .get_or_insert_with(|| read_doubles(self.memory, class));
            let own = known
                .iter()
                .find(|(offset, name, _)| (*offset, name) == (field.offset, &field.name));
            place.declared = own.map(|(.., declared)| *declared);
        }
        place
    }

    /// The variable itself instead of a parameter that refers to it.
    pub(crate) fn follow(&self, mut place: Place) -> Result<Place, Reason> {
        for _ in 0..MOST_REFERENCES {
            let Shape::Reference(ty) = self.symbols.shape(place.ty) else {
                return Ok(place);
            };
            place = Place::new(read_address(self.memory, place.at)?, ty);
        }
        Err(Reason::UnsupportedType(place.ty))
    }

    /// The class of an object and its ancestors, except those without a name.
    pub(crate) fn find_levels(&self, object: Address, declared: TypeId) -> Vec<Level> {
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
                unit: class.unit,
                class: class.at,
                size: class.size,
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
            // Every class descends from `TObject`, so that one proves nothing.
            FoundClasses::ByName(found) => {
                let is_root = self.symbols.type_name(declared).as_deref() == Some(ROOT_CLASS);
                let own = found
                    .iter()
                    .filter(|ty| **ty == declared || !is_root && self.descends(**ty, declared));
                own.filter_map(accept).collect()
            }
        };
        let is_same = |other: &(TypeId, ClassInfo)| {
            let first = &fitting.first().map(|(_, info)| &info.fields);
            first.is_some_and(|fields| {
                fields.len() == other.1.fields.len()
                    && fields.iter().zip(&other.1.fields).all(|(a, b)| {
                        (&a.name, a.offset) == (&b.name, b.offset)
                            && is_same_kind(self.symbols, a.ty, b.ty, 0)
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
        has_size(&info, class.size).then_some((ty, info))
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

/// `size` is the one in memory.
pub(crate) fn has_size(info: &ClassInfo, size: u32) -> bool {
    info.size.checked_add(HIDDEN_FIELD) == Some(size)
}

/// Whether a value of both types is shown in the same way. Every unit may have
/// its own copy of a type.
fn is_same_kind(symbols: &Symbols, left: TypeId, right: TypeId, depth: usize) -> bool {
    if left == right {
        return true;
    }
    let is_same = |a, b| depth < MOST_NESTED && is_same_kind(symbols, a, b, depth + 1);
    match (symbols.shape(left), symbols.shape(right)) {
        (Shape::Class(_), Shape::Class(_)) => true,
        // Both are shown as a type that cannot be read.
        (Shape::Unsupported, Shape::Unsupported) => true,
        (Shape::Unsupported | Shape::Reference(_), _) => false,
        (
            Shape::Enumeration { ty: a, bytes },
            Shape::Enumeration {
                ty: b,
                bytes: other,
            },
        ) => bytes == other && symbols.enumeration(a) == symbols.enumeration(b),
        (Shape::Record { bytes }, Shape::Record { bytes: other }) => {
            let (Some(a), Some(b)) = (symbols.class(left), symbols.class(right)) else {
                return false;
            };
            bytes == other
                && a.fields.len() == b.fields.len()
                && a.fields
                    .iter()
                    .zip(&b.fields)
                    .all(|(a, b)| (&a.name, a.offset) == (&b.name, b.offset) && is_same(a.ty, b.ty))
        }
        (Shape::DynamicArray { element: a }, Shape::DynamicArray { element: b }) => is_same(a, b),
        (
            Shape::Array {
                element: a,
                index: c,
                low,
                count,
                stride,
            },
            Shape::Array {
                element: b,
                index: d,
                low: other_low,
                count: other_count,
                stride: other_stride,
            },
        ) => {
            (low, count, stride) == (other_low, other_count, other_stride)
                && is_same(a, b)
                && (c == d || symbols.shape(c) == symbols.shape(d) || is_same(c, d))
        }
        (
            Shape::Set {
                element: a,
                first_byte,
                bytes,
            },
            Shape::Set {
                element: b,
                first_byte: other_first,
                bytes: other,
            },
        ) => (first_byte, bytes) == (other_first, other) && is_same(a, b),
        (a, b) => a == b,
    }
}

fn miss_field(
    before: &Found,
    class: String,
    name: &str,
    known: &[&ClassInfo],
    unknown: Vec<String>,
) -> PathError {
    let mut fields = known.iter().flat_map(|info| &info.fields);
    let mut properties = known.iter().flat_map(|info| &info.properties);
    let behind = format!("F{name}");
    let similar = fields.find(|field| is_same(&field.name, &behind));
    PathError::NoField(Box::new(MissingField {
        before: before.path.clone(),
        class,
        name: name.to_owned(),
        is_property: properties.any(|own| is_same(own, name)),
        similar: similar.map(|field| field.name.clone()),
        unknown,
    }))
}

/// Pascal does not tell capital letters from small ones.
fn is_same(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// Classes in memory, from the one of the object to `TObject`.
fn read_ancestry(memory: &dyn Memory, object: Address) -> Vec<RuntimeClass> {
    let mut classes: Vec<RuntimeClass> = Vec::new();
    let mut next = read_address(memory, object).ok();
    while let Some(class) = next.filter(|class| class.0 != 0) {
        let Some(found) = read_class(memory, class) else {
            break;
        };
        // A class has everything that its parent has.
        if classes.last().is_some_and(|child| found.size > child.size) {
            break;
        }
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
        read_unit(memory, &read_description(memory, description)?)
    };
    Some(RuntimeClass {
        at: class,
        name: read_name_of_class(memory, class)?,
        // Not every class has a description.
        unit: unit().unwrap_or_default(),
        size: read_before(memory, class, CLASS_SIZE)?.0,
    })
}
