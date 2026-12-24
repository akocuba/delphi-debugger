//! Finding a value by the name the source uses for it.

use symbols::{CodePlace, VariableInfo};
use values::{Fields, Life, Part, PathError, SameName, Step, Value};

use crate::{Debuggee, OwnCall, Refused, Session};

pub const MOST_FIELDS: usize = 100;
/// Characters of a text that somebody asked for by name.
pub const LONG_TEXT: u32 = 2000;
/// The same for elements of an array and fields of a record.
pub const MOST_ELEMENTS: u32 = 100;
/// A longer path is a mistake, not a question.
const MOST_NAMES: usize = 20;
const SELF: &str = "Self";

/// Values with one name, seen from one call.
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub place: CodePlace,
    /// Whether the call was found for certain, see [`crate::Call::is_certain`].
    pub is_certain: bool,
    /// Several when variables of separate blocks share a name.
    pub found: Vec<Result<Seen, PathError>>,
    /// The name belongs to a variable of the unit, but `Self` could not be
    /// searched, and its field would hide that variable.
    pub is_self_unknown: bool,
    /// The name belongs to a variable of the unit, but the procedure stands inside
    /// another one, whose variable or `Self` would hide it.
    pub is_nested: bool,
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
    /// Every place on the way where the name may mean another field.
    pub also_in: Vec<SameName>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NotFound {
    Refused(Refused),
    /// Not a path, or one with too many steps.
    NoPath,
    Variable {
        name: String,
        /// What `Self` says about the name, if there is one.
        in_self: Option<PathError>,
        /// The procedure stands inside another one, which may have the variable.
        is_nested: bool,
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
        let is_wanted = |variable: &&VariableInfo| is_same(&variable.name, name);
        let see = |variable| self.see(&call, variable, rest, from);
        let mut found: Vec<_> = call
            .scope
            .locals
            .iter()
            .filter(is_wanted)
            .map(see)
            .collect();
        let mut in_self = None;
        if found.is_empty()
            && let Some(own) = call.scope.locals.iter().find(|v| is_same(&v.name, SELF))
        {
            match self.see(&call, own, &steps[..1], 0) {
                Ok(_) => found.push(self.see(&call, own, &steps, from)),
                Err(error) => in_self = Some(error),
            }
        }
        let mut is_self_unknown = false;
        let mut is_nested = false;
        if found.is_empty() {
            is_nested = call.scope.is_nested;
            found.extend(call.scope.globals.iter().filter(is_wanted).map(see));
            is_self_unknown = in_self.as_ref().is_some_and(|error| match error {
                PathError::NoObject { .. } => true,
                PathError::NoField(missing) => !missing.unknown.is_empty(),
                PathError::NoArray { .. } | PathError::NoElement { .. } => false,
            });
        }
        if found.is_empty() {
            return Err(NotFound::Variable {
                name: (*name).to_owned(),
                in_self,
                is_nested,
            });
        }
        Ok(Detail {
            place: call.place,
            is_certain: call.is_certain,
            found,
            is_self_unknown,
            is_nested,
        })
    }

    fn see(
        &self,
        call: &OwnCall,
        variable: &VariableInfo,
        steps: &[Step],
        from: u32,
    ) -> Result<Seen, PathError> {
        let (start, life) = match (self.find_place(variable, call.frame), steps.first()) {
            (Ok(found), _) => found,
            (Err(reason), None) => {
                return Ok(Seen {
                    path: variable.name.clone(),
                    value: Value::Unknown(reason),
                    fields: None,
                    reached: Life::Allocated,
                    also_in: Vec::new(),
                });
            }
            (Err(reason), Some(Step::Field(field))) => {
                return Err(PathError::NoObject {
                    before: variable.name.clone(),
                    value: Box::new(Value::Unknown(reason)),
                    name: (*field).to_owned(),
                });
            }
            (Err(reason), Some(Step::Element(_))) => {
                return Err(PathError::NoArray {
                    before: variable.name.clone(),
                    value: Box::new(Value::Unknown(reason)),
                });
            }
        };
        let program = self.program(call.frame);
        let found = program.walk(start, &variable.name, steps)?;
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
            also_in: found.also_in,
        })
    }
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
