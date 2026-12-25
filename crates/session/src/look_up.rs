//! Finding a value by the name the source uses for it.

use std::collections::HashSet;

use symbols::{CodePlace, InClass, Shape, VariableInfo};
use values::{Doubt, Fields, Found, Life, Miss, Part, PathError, Step, Value, ValueSource};

use crate::{Debuggee, OwnCall, Refused, Session};

/// A unit may have thousands of variables, nobody can read that many.
pub const MOST_VARIABLES: usize = 100;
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

/// What a path means, before any value is read.
struct Meaning<'a> {
    /// Variables and the way on from them.
    found: Vec<(VariableInfo, &'a [Step<'a>])>,
    doubts: Vec<NameDoubt>,
}

/// Something that would hide what was found, and that was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameDoubt {
    /// `Self` of the same procedure.
    InSelf {
        meaning: InClass,
        /// Where the value of a property comes from.
        source: Option<ValueSource>,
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
    /// Several blocks have it. Only for a list of variables, because [`Detail`] has
    /// all of them.
    SeveralBlocks,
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
        let Meaning { found, doubts } = self.find_meaning(&call, &steps)?;
        let found = found.into_iter();
        let found = found.map(|(own, steps)| self.see(&call, &own, steps, from));
        let found = found.collect();
        Ok(Detail {
            place: call.place,
            is_certain: call.is_certain,
            found,
            doubts,
        })
    }

    /// What asking for each of these names would add to its value.
    pub(crate) fn find_name_doubts(
        &self,
        call: &OwnCall,
        names: impl Iterator<Item = String>,
    ) -> Vec<(String, NameDoubt)> {
        let has = |variables: &[VariableInfo], name: &str| {
            variables.iter().any(|own| is_same(&own.name, name))
        };
        let mut known = HashSet::new();
        let mut all = Vec::new();
        for name in names.filter(|name| known.insert(name.to_lowercase())) {
            let steps = [Step::Field(&name)];
            let meaning = self.find_meaning(call, &steps);
            let Ok(Meaning { found, mut doubts }) = meaning else {
                continue;
            };
            if found.len() > 1 {
                doubts.push(NameDoubt::SeveralBlocks);
            }
            // Asking for the name shows the field instead of the listed variable.
            let is_listed_global = !has(&call.scope.locals, &name)
                && !has(&call.scope.constants, &name)
                && !doubts
                    .iter()
                    .any(|own| matches!(own, NameDoubt::InSelf { .. }));
            if is_listed_global && let Some(own) = find_self(&call.scope.locals) {
                let meaning = self.find_in_self(own, &name);
                doubts.extend((meaning != InClass::Nothing).then_some(NameDoubt::InSelf {
                    meaning,
                    source: None,
                    similar: None,
                }));
            }
            all.extend(doubts.into_iter().map(|doubt| (name.clone(), doubt)));
        }
        all
    }

    fn find_meaning<'a>(
        &self,
        call: &OwnCall,
        steps: &'a [Step<'a>],
    ) -> Result<Meaning<'a>, NotFound> {
        let [Step::Field(name), rest @ ..] = steps else {
            return Err(NotFound::NoPath);
        };
        let find = |variables: &[VariableInfo]| {
            let named = variables.iter().filter(|own| is_same(&own.name, name));
            named.map(|own| (own.clone(), rest)).collect::<Vec<_>>()
        };
        let (mut found, mut doubts) = (find(&call.scope.locals), Vec::new());
        if found.is_empty() {
            let own = find_self(&call.scope.locals);
            let meaning = own.map(|own| self.find_in_self(own, name));
            let is_in_self = meaning.as_ref().is_some_and(|own| *own != InClass::Nothing);
            let outer = self.search_outer(call, name);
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
                    match self.go_along(call, own, &steps[..1]) {
                        Ok(_) => found.push((own.clone(), steps)),
                        Err(miss) => in_self = Some(miss),
                    }
                }
                if found.is_empty() {
                    found = globals;
                    doubts.extend(meaning.filter(|_| is_in_self).map(|meaning| {
                        let missing = in_self.as_ref().and_then(|miss| match &miss.why {
                            PathError::NoField(missing) => Some(missing),
                            _ => None,
                        });
                        NameDoubt::InSelf {
                            meaning,
                            // A class nobody knows may replace a getter.
                            source: missing
                                .filter(|own| own.unknown.is_empty())
                                .and_then(|own| own.source.clone()),
                            similar: missing.and_then(|own| own.similar.clone()),
                        }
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
        Ok(Meaning { found, doubts })
    }

    /// Only the declared class matters, because the source knows no other.
    fn find_in_self(&self, own: &VariableInfo, name: &str) -> InClass {
        match self.symbols.shape(own.ty) {
            Shape::Class(class) => self.symbols.find_in_class(class, name),
            _ => InClass::Unknown,
        }
    }

    /// The closest procedure around this one where the name means something.
    fn search_outer(&self, call: &OwnCall, name: &str) -> Option<Outer> {
        let around = call.outer.get_or_init(|| {
            let (mut found, mut next) = (Vec::new(), call.scope.outer);
            while let Some(start) = next.filter(|_| found.len() < MOST_NESTED) {
                let Some(scope) = self.symbols.scope_at(start) else {
                    break;
                };
                next = scope.outer;
                found.push((start, scope));
            }
            found
        });
        for (start, scope) in around {
            let holder = match find_self(&scope.locals) {
                _ if scope.locals.iter().any(|own| is_same(&own.name, name)) => Holder::Variable,
                Some(own) => Holder::InSelf(self.find_in_self(own, name)),
                None => Holder::InSelf(InClass::Nothing),
            };
            if holder != Holder::InSelf(InClass::Nothing) {
                let procedure = self.symbols.describe_procedure(*start);
                return Some(Outer {
                    procedure: procedure.map(|procedure| procedure.name),
                    holder,
                });
            }
        }
        // Nothing when the outermost one was reached.
        around
            .last()
            .map_or(call.scope.outer, |(_, scope)| scope.outer)?;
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
        if steps.is_empty()
            && let Err(reason) = self.find_place(variable, call.frame)
        {
            return Ok(Seen {
                path: variable.name.clone(),
                value: Value::Unknown(reason),
                fields: None,
                reached: Life::Allocated,
                doubts: Vec::new(),
            });
        }
        let found = self.go_along(call, variable, steps)?;
        let program = self.program(call.frame);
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
            reached: found.reached,
            doubts: found.doubts,
        })
    }

    /// Follows the steps without reading what lies at their end.
    fn go_along(
        &self,
        call: &OwnCall,
        variable: &VariableInfo,
        steps: &[Step],
    ) -> Result<Found, Miss> {
        let (start, life) = match (self.find_place(variable, call.frame), steps.first()) {
            (Ok(found), _) => found,
            (Err(reason), Some(Step::Field(field))) => {
                return Err(PathError::NoObject {
                    before: variable.name.clone(),
                    value: Box::new(Value::Unknown(reason)),
                    name: (*field).to_owned(),
                }
                .into());
            }
            (Err(reason), _) => {
                return Err(PathError::NoArray {
                    before: variable.name.clone(),
                    value: Box::new(Value::Unknown(reason)),
                }
                .into());
            }
        };
        let found = self.program(call.frame).walk(start, &variable.name, steps);
        match found {
            Ok(found) => Ok(Found {
                reached: found.reached.max(life),
                ..found
            }),
            Err(miss) => Err(Miss {
                reached: miss.reached.max(life),
                ..miss
            }),
        }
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
