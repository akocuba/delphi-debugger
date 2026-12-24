//! Finding a value by the name the source uses for it.

use symbols::{CodePlace, InClass, Rva, Shape, VariableInfo};
use values::{Doubt, Fields, Life, Miss, Part, PathError, Step, Value};

use crate::{Debuggee, OwnCall, Refused, Session};

pub const MOST_FIELDS: usize = 100;
/// Characters of a text that somebody asked for by name.
pub const LONG_TEXT: u32 = 2000;
/// The same for elements of an array and fields of a record.
pub const MOST_ELEMENTS: u32 = 100;
/// A longer path is a mistake, not a question.
const MOST_NAMES: usize = 20;
const SELF: &str = "Self";
/// More only in a damaged file.
const MOST_NESTED: usize = 16;

/// Values with one name, seen from one call.
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub place: CodePlace,
    /// Whether the call was found for certain, see [`crate::Call::is_certain`].
    pub is_certain: bool,
    /// Several when variables of separate blocks share a name.
    pub found: Vec<Result<Seen, Miss>>,
    /// Why the source may mean something else by the name.
    pub doubts: Vec<NameDoubt>,
}

/// Something that would hide what was found, and that was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameDoubt {
    /// `Self` of the same procedure.
    InSelf {
        meaning: InClass,
        /// The field behind a property, by custom.
        similar: Option<String>,
    },
    Outer(Outer),
    /// The value is a typed constant from inside some procedure. Its address in the
    /// code speaks for this one, but the name has another meaning too.
    ConstantByCode,
    /// Some procedure of the unit has a typed constant with this name, and nothing
    /// tells which one.
    MaybeConstant,
}

/// The procedure around this one has the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outer {
    /// Nothing when the debug information is damaged.
    pub procedure: Option<String>,
    pub holder: Holder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Variable,
    InSelf(InClass),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    /// The whole path, also when only its end was given.
    pub path: String,
    pub value: Value,
    /// Only for an object.
    pub fields: Option<Fields>,
    /// The worst life of the objects on the way.
    pub reached: Life,
    /// Everything on the way that the source may mean in another way.
    pub doubts: Vec<Doubt>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NotFound {
    Refused(Refused),
    /// Not a path, or one with too many steps.
    NoPath,
    Variable {
        name: String,
        /// What `Self` says about the name, if there is one.
        in_self: Option<Box<Miss>>,
        /// The procedure around this one may have it.
        outer: Option<Outer>,
        /// Other procedures of the unit that have a typed constant with this name.
        users: Vec<String>,
    },
}

impl From<Refused> for NotFound {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl<D: Debuggee> Session<D> {
    /// Finds `Item.FPrice` or `Items[2]` as the source would: first a local
    /// variable, then a field of `Self`, then a variable of the unit. Skips `from`
    /// characters, elements or fields of a long value.
    pub fn look_up(&self, frame: usize, path: &str, from: u32) -> Result<Detail, NotFound> {
        let call = self.find_call(frame)?;
        let steps = split_path(path).ok_or(NotFound::NoPath)?;
        let [Step::Field(name), rest @ ..] = &steps[..] else {
            return Err(NotFound::NoPath);
        };
        let find = |variables: &[VariableInfo]| {
            let named = variables.iter().filter(|own| is_same(&own.name, name));
            named
                .map(|own| self.see(&call, own, rest, from))
                .collect::<Vec<_>>()
        };
        let (mut found, mut doubts) = (find(&call.scope.locals), Vec::new());
        if found.is_empty() {
            let own = find_self(&call.scope.locals);
            let meaning = own.map(|own| self.find_in_self(own, name));
            let is_in_self = meaning.as_ref().is_some_and(|own| *own != InClass::Nothing);
            let outer = self.search_outer(call.scope.outer, name);
            let globals = find(&call.scope.globals);
            let elsewhere = self.symbols.find_inner_constants(call.at, name);
            let (lost, used): (Vec<_>, Vec<_>) =
                elsewhere.into_iter().partition(|own| own.may_be_seen);
            let lost: Vec<_> = lost.into_iter().map(|own| own.variable).collect();
            let has_other =
                is_in_self || outer.is_some() || !globals.is_empty() || !lost.is_empty();
            let mut in_self = None;

            found = find(&call.scope.constants);
            if !found.is_empty() {
                doubts.extend(has_other.then_some(NameDoubt::ConstantByCode));
            } else {
                // A field of a descendant is not what a method of its ancestor means.
                if let Some(own) = own.filter(|_| is_in_self || globals.is_empty()) {
                    match self.see(&call, own, &steps[..1], 0) {
                        Ok(_) => found.push(self.see(&call, own, &steps, from)),
                        Err(miss) => in_self = Some(miss),
                    }
                }
                if found.is_empty() {
                    found = globals;
                    doubts.extend(meaning.filter(|_| is_in_self).map(|meaning| {
                        let similar = in_self.as_ref().and_then(|miss| match &miss.why {
                            PathError::NoField(missing) => missing.similar.clone(),
                            _ => None,
                        });
                        NameDoubt::InSelf { meaning, similar }
                    }));
                }
                if found.is_empty() {
                    found = find(&lost);
                }
                doubts.extend(outer.clone().map(NameDoubt::Outer));
                doubts.extend((!lost.is_empty()).then_some(NameDoubt::MaybeConstant));
            }
            if found.is_empty() {
                return Err(NotFound::Variable {
                    name: (*name).to_owned(),
                    in_self: in_self.map(Box::new),
                    outer,
                    users: used.into_iter().flat_map(|own| own.users).collect(),
                });
            }
        }
        Ok(Detail {
            place: call.place,
            is_certain: call.is_certain,
            found,
            doubts,
        })
    }

    /// Only the declared class matters, because the source knows no other.
    fn find_in_self(&self, own: &VariableInfo, name: &str) -> InClass {
        match self.symbols.shape(own.ty) {
            Shape::Class(class) => self.symbols.find_in_class(class, name),
            _ => InClass::Unknown,
        }
    }

    /// The closest procedure around this one where the name means something.
    fn search_outer(&self, mut next: Option<Rva>, name: &str) -> Option<Outer> {
        for _ in 0..MOST_NESTED {
            let start = next?;
            let Some(scope) = self.symbols.scope_at(start) else {
                break;
            };
            let holder = match find_self(&scope.locals) {
                _ if scope.locals.iter().any(|own| is_same(&own.name, name)) => Holder::Variable,
                Some(own) => Holder::InSelf(self.find_in_self(own, name)),
                None => Holder::InSelf(InClass::Nothing),
            };
            if holder != Holder::InSelf(InClass::Nothing) {
                let procedure = self.symbols.describe_procedure(start);
                return Some(Outer {
                    procedure: procedure.map(|procedure| procedure.name),
                    holder,
                });
            }
            next = scope.outer;
        }
        Some(Outer {
            procedure: None,
            holder: Holder::InSelf(InClass::Unknown),
        })
    }

    fn see(
        &self,
        call: &OwnCall,
        variable: &VariableInfo,
        steps: &[Step],
        from: u32,
    ) -> Result<Seen, Miss> {
        let (start, life) = match (self.find_place(variable, call.frame), steps.first()) {
            (Ok(found), _) => found,
            (Err(reason), None) => {
                return Ok(Seen {
                    path: variable.name.clone(),
                    value: Value::Unknown(reason),
                    fields: None,
                    reached: Life::Allocated,
                    doubts: Vec::new(),
                });
            }
            (Err(reason), Some(Step::Field(field))) => {
                return Err(PathError::NoObject {
                    before: variable.name.clone(),
                    value: Box::new(Value::Unknown(reason)),
                    name: (*field).to_owned(),
                }
                .into());
            }
            (Err(reason), Some(Step::Element(_))) => {
                return Err(PathError::NoArray {
                    before: variable.name.clone(),
                    value: Box::new(Value::Unknown(reason)),
                }
                .into());
            }
        };
        let program = self.program(call.frame);
        let found = program.walk(start, &variable.name, steps);
        let found = found.map_err(|miss| Miss {
            reached: miss.reached.max(life),
            ..miss
        })?;
        let skipped = usize::try_from(from).unwrap_or(usize::MAX);
        let part = Part {
            from,
            characters: LONG_TEXT,
            elements: MOST_ELEMENTS,
            long_elements: MOST_ELEMENTS,
        };
        Ok(Seen {
            value: program.show_part(found.place, part),
            fields: program.list_fields(found.place, skipped, MOST_FIELDS),
            path: found.path,
            reached: found.reached.max(life),
            doubts: found.doubts,
        })
    }
}

fn find_self(variables: &[VariableInfo]) -> Option<&VariableInfo> {
    variables.iter().find(|own| is_same(&own.name, SELF))
}

/// `Item.FNext` or `Table[1, 2]`, which means the same as `Table[1][2]`.
fn split_path(path: &str) -> Option<Vec<Step<'_>>> {
    let mut steps = Vec::new();
    for part in path.split('.') {
        let (name, mut rest) = match part.find('[') {
            Some(bracket) => part.split_at(bracket),
            None => (part, ""),
        };
        if name.contains(']') {
            return None;
        }
        steps.push(Step::Field(name.trim()));
        while !rest.trim().is_empty() {
            let (inside, after) = rest.trim().strip_prefix('[')?.split_once(']')?;
            steps.extend(inside.split(',').map(|index| Step::Element(index.trim())));
            rest = after;
        }
    }
    let is_empty = |step: &Step| matches!(step, Step::Field("") | Step::Element(""));
    (steps.len() <= MOST_NAMES && !steps.iter().any(is_empty)).then_some(steps)
}

/// Pascal does not tell capital letters from small ones.
fn is_same(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{Step, split_path};

    #[test]
    fn indexes_may_share_brackets() {
        let expected = [
            Step::Field("Table"),
            Step::Element("knCard"),
            Step::Element("-2"),
            Step::Field("FName"),
        ];
        for path in ["Table[knCard][-2].FName", "Table [ knCard , -2 ] . FName"] {
            assert_eq!(split_path(path).as_deref(), Some(&expected[..]), "{path}");
        }
    }
}
