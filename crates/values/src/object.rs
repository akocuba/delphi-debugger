//! Fields of objects and the way to them.
//!
//! The object itself says which class it has. The debug information says where
//! the fields are. The two are joined by unit, name and size, because names
//! repeat: a wrong class would give wrong values that look right.

use symbols::{ClassInfo, FieldInfo, FoundClasses, Member, PropertySource, Shape, Symbols, TypeId};

use crate::array::Holds;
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
    /// Everything on the way that the source may mean in another way.
    pub doubts: Vec<Doubt>,
}

/// Why the source may mean something else than what was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// Another class of the same object has a field of the same name.
    SameField {
        /// The path of the field that was taken.
        path: String,
        class: String,
        /// False when the fields of the class are not known, so it only may
        /// have one.
        is_certain: bool,
    },
    /// The name means a property or a method, which hides the field.
    Hidden {
        path: String,
        class: String,
        member: Member,
    },
    /// The list does not say what it holds. The first bytes look like an object.
    Guessed { path: String },
}

/// A path that leads nowhere. What it says comes from the same memory as any
/// value, so it is as doubtful.
#[derive(Clone, Debug, PartialEq)]
pub struct Miss {
    pub why: PathError,
    /// The worst life of the objects on the way.
    pub reached: Life,
    pub doubts: Vec<Doubt>,
}

impl From<PathError> for Miss {
    fn from(why: PathError) -> Self {
        Self {
            why,
            reached: Life::Allocated,
            doubts: Vec::new(),
        }
    }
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
    /// The name means something, but no field.
    pub member: Option<Member>,
    /// Where the value of a property comes from. Nothing when that is not certain.
    pub source: Option<ValueSource>,
    /// The field behind a property with this name, by custom.
    pub similar: Option<String>,
    /// Classes whose fields are not known.
    pub unknown: Vec<String>,
}

/// Where the value of a property comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueSource {
    Field {
        name: String,
        /// The class with that field, and the one whose field of the same name a path
        /// leads to instead.
        hidden: Option<(String, String)>,
    },
    /// A method, which only the program can run.
    Method {
        name: String,
        /// The class whose method the property names. Nothing when no known class
        /// has it.
        class: Option<String>,
        /// The class of the object, or some between, may replace that method. The
        /// debug information does not say whether they do.
        replaced_in: Vec<String>,
    },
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
    pub fn walk(&self, start: Place, name: &str, steps: &[Step]) -> Result<Found, Miss> {
        let mut found = Found {
            place: start,
            path: name.to_owned(),
            reached: self.examine_reference(start),
            doubts: Vec::new(),
        };
        for step in steps {
            found = match step {
                Step::Field(name) => self.enter(&found, name),
                Step::Element(index) => self.pick(&found, index),
            }
            .map_err(|(why, life)| Miss {
                why,
                reached: found.reached.max(life),
                doubts: std::mem::take(&mut found.doubts),
            })?;
        }
        Ok(found)
    }

    /// An error comes with the life of what it was read from.
    fn enter(&self, before: &Found, name: &str) -> Result<Found, (PathError, Life)> {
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
            let value = self.show(before.place);
            let life = value.life();
            let why = PathError::NoObject {
                before: before.path.clone(),
                value: Box::new(value),
                name: name.to_owned(),
            };
            return Err((why, life));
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
        let mut members: Vec<_> = levels
            .iter()
            .enumerate()
            .filter_map(|(index, level)| {
                let member = self.symbols.find_member(level.known.as_ref()?.0, name)?;
                Some((index, level, member))
            })
            .collect();
        members.sort_by_key(|(index, ..)| *index < visible);
        let Some((taken, level, field)) = matching.first() else {
            let missing = MissingField {
                before: before.path.clone(),
                class: object.class,
                name: name.to_owned(),
                member: members.first().map(|(.., member)| *member),
                source: members
                    .first()
                    .and_then(|(index, ..)| self.find_value_source(&levels, *index, visible, name)),
                similar: levels.iter().find_map(|level| {
                    let fields = &level.known.as_ref()?.1.fields;
                    find_similar(fields, name)
                }),
                unknown: levels
                    .iter()
                    .filter(|level| level.known.is_none())
                    .map(|level| level.name.clone())
                    .collect(),
            };
            return Err((PathError::NoField(Box::new(missing)), object.life));
        };
        let path = format!("{}.{}", before.path, field.name);
        // Between the declared class and the taken one all are known, unless the
        // description of one of them does not fit.
        let is_seen = declared_at.is_some_and(|declared| *taken >= declared);
        let is_sure = declared_at.is_some_and(|declared| {
            let between = levels.get(declared..*taken).unwrap_or_default();
            *taken >= declared && between.iter().all(|level| level.known.is_some())
        });
        let others = matching.iter().skip(1).map(|(_, level, _)| (*level, true));
        let unknown = levels.iter().filter(|level| level.known.is_none());
        let unknown = unknown.filter(|_| !is_sure).map(|level| (level, false));
        // A name that the declared class sees means the member closest to it.
        // Without such a field nobody knows which class the source means.
        let hiding = members
            .iter()
            .find(|(index, ..)| !is_seen || (visible..*taken).contains(index));
        let mut doubts = before.doubts.clone();
        doubts.extend(hiding.map(|(_, level, member)| Doubt::Hidden {
            path: path.clone(),
            class: level.name.clone(),
            member: *member,
        }));
        doubts.extend(
            others
                .chain(unknown)
                .map(|(level, is_certain)| Doubt::SameField {
                    path: path.clone(),
                    class: level.name.clone(),
                    is_certain,
                }),
        );
        Ok(Found {
            place: self.place_field(object.at, field, &mut Doubles::of(level)),
            path,
            reached: before.reached.max(object.life),
            doubts,
        })
    }

    /// For a property of the class at `index`. The declared class is at `visible`.
    fn find_value_source(
        &self,
        levels: &[Level],
        index: usize,
        visible: usize,
        property: &str,
    ) -> Option<ValueSource> {
        let (ty, _) = levels.get(index)?.known.as_ref()?;
        let name = match self.symbols.find_source(*ty, property)? {
            PropertySource::Field(name, owner) => {
                return self.find_reachable(levels, visible, name, owner);
            }
            PropertySource::Method(name) => name,
        };
        let has_method = |level: &&Level| {
            let known = level.known.as_ref();
            known
                .is_some_and(|(ty, _)| self.symbols.find_member(*ty, &name) == Some(Member::Method))
        };
        let (descendants, own) = levels.split_at_checked(index)?;
        let find = |levels: &[Level]| {
            let levels = levels.iter().filter(has_method);
            levels.map(|level| level.name.clone()).collect::<Vec<_>>()
        };
        let (class, replaced_in) = (find(own).into_iter().next(), find(descendants));
        Some(ValueSource::Method {
            name,
            class,
            replaced_in,
        })
    }

    /// Whether a path with the name of this field leads to it.
    fn find_reachable(
        &self,
        levels: &[Level],
        visible: usize,
        name: String,
        owner: TypeId,
    ) -> Option<ValueSource> {
        let infos = levels.iter().enumerate();
        let mut having: Vec<_> = infos
            .filter_map(|(index, level)| {
                let (ty, info) = level.known.as_ref()?;
                let has_it = info.fields.iter().any(|field| is_same(&field.name, &name));
                has_it.then_some((index, *ty, &level.name))
            })
            .collect();
        having.sort_by_key(|(index, ..)| *index < visible);
        let (_, taken, other) = having.first()?;
        let (.., own) = having.iter().find(|(_, ty, _)| *ty == owner)?;
        let is_hidden = *taken != owner;
        Some(ValueSource::Field {
            hidden: is_hidden.then(|| ((*own).clone(), (*other).clone())),
            name,
        })
    }

    fn enter_record(
        &self,
        before: &Found,
        place: Place,
        name: &str,
    ) -> Result<Found, (PathError, Life)> {
        let record = self.symbols.type_name(place.ty).unwrap_or_default();
        let info = self.symbols.class(place.ty);
        let fields = info.as_ref().map_or(&[][..], |info| &info.fields);
        let Some(field) = fields.iter().find(|field| is_same(&field.name, name)) else {
            let missing = MissingField {
                before: before.path.clone(),
                class: record.clone(),
                name: name.to_owned(),
                member: self.symbols.find_member(place.ty, name),
                source: self
                    .symbols
                    .find_source(place.ty, name)
                    .map(|own| match own {
                        PropertySource::Field(name, _) => ValueSource::Field { name, hidden: None },
                        PropertySource::Method(name) => ValueSource::Method {
                            name,
                            class: self.symbols.type_name(place.ty),
                            replaced_in: Vec::new(),
                        },
                    }),
                similar: find_similar(fields, name),
                unknown: if info.is_none() {
                    vec![record]
                } else {
                    Vec::new()
                },
            };
            return Err((PathError::NoField(Box::new(missing)), Life::Allocated));
        };
        Ok(Found {
            place: Place::new(Address(place.at.0.wrapping_add(field.offset)), field.ty),
            path: format!("{}.{}", before.path, field.name),
            reached: before.reached,
            doubts: before.doubts.clone(),
        })
    }

    fn pick(&self, before: &Found, index: &str) -> Result<Found, (PathError, Life)> {
        let place = self.follow(before.place);
        let row = place.and_then(|place| self.find_row(place));
        let (Ok(place), Ok(Some(row))) = (place, row) else {
            let value = self.show(before.place);
            let life = value.life();
            let why = PathError::NoArray {
                before: before.path.clone(),
                value: Box::new(value),
            };
            return Err((why, life));
        };
        let number = match index.parse().ok() {
            Some(number) => Some(number),
            None => self.find_index(place, index),
        };
        match number.and_then(|number| self.find_element(&row, number)) {
            Some(Ok(place)) => {
                let path = format!("{}[{index}]", before.path);
                let mut doubts = before.doubts.clone();
                if row.holds == Holds::Anything && place.ty != row.element {
                    doubts.push(Doubt::Guessed { path: path.clone() });
                }
                Ok(Found {
                    place,
                    path,
                    reached: before.reached.max(row.life),
                    doubts,
                })
            }
            Some(Err(reason)) => {
                let why = PathError::NoArray {
                    before: format!("{}[{index}]", before.path),
                    value: Box::new(Value::Unknown(reason)),
                };
                Err((why, row.life))
            }
            None => {
                let why = PathError::NoElement {
                    before: before.path.clone(),
                    index: index.to_owned(),
                    low: row.low.into(),
                    count: row.count,
                };
                Err((why, row.life))
            }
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

/// The field behind a property, by custom.
fn find_similar(fields: &[FieldInfo], name: &str) -> Option<String> {
    let behind = format!("F{name}");
    let similar = fields.iter().find(|field| is_same(&field.name, &behind));
    similar.map(|field| field.name.clone())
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
