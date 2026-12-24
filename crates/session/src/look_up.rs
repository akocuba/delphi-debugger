//! Finding a value by the name the source uses for it.

use symbols::{CodePlace, VariableInfo};
use values::{Fields, Life, PathError, Value};

use crate::{Debuggee, OwnCall, Refused, Session};

pub const MOST_FIELDS: usize = 100;
/// Characters of a text that somebody asked for by name.
pub const LONG_TEXT: u32 = 2000;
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
    /// Another class of the same object with a field of the same name.
    pub also_in: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NotFound {
    Refused(Refused),
    /// No dots and names, or too many of them.
    NoPath,
    /// Elements of arrays and lists are not supported yet.
    Element,
    Variable {
        name: String,
        /// What `Self` says about the name, if there is one.
        in_self: Option<PathError>,
    },
}

impl From<Refused> for NotFound {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl<D: Debuggee> Session<D> {
    /// Finds `Item.FPrice` as the source would: first a local variable, then a
    /// field of `Self`, then a variable of the unit. Skips `from` characters of a
    /// text or fields of an object.
    pub fn look_up(&self, frame: usize, path: &str, from: u32) -> Result<Detail, NotFound> {
        let call = self.find_call(frame)?;
        if path.contains('[') {
            return Err(NotFound::Element);
        }
        let names: Vec<_> = path.split('.').map(str::trim).collect();
        if names.len() > MOST_NAMES || names.contains(&"") {
            return Err(NotFound::NoPath);
        }
        let (name, fields) = names.split_first().ok_or(NotFound::NoPath)?;
        let is_wanted = |variable: &&VariableInfo| is_same(&variable.name, name);
        let see = |variable| self.see(&call, variable, fields, from);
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
            match self.see(&call, own, &names[..1], 0) {
                Ok(_) => found.push(self.see(&call, own, &names, from)),
                Err(error) => in_self = Some(error),
            }
        }
        let mut is_self_unknown = false;
        if found.is_empty() {
            found.extend(call.scope.globals.iter().filter(is_wanted).map(see));
            is_self_unknown = in_self.as_ref().is_some_and(|error| match error {
                PathError::NoObject { .. } => true,
                PathError::NoField(missing) => !missing.unknown.is_empty(),
            });
        }
        if found.is_empty() {
            return Err(NotFound::Variable {
                name: (*name).to_owned(),
                in_self,
            });
        }
        Ok(Detail {
            place: call.place,
            is_certain: call.is_certain,
            found,
            is_self_unknown,
        })
    }

    fn see(
        &self,
        call: &OwnCall,
        variable: &VariableInfo,
        fields: &[&str],
        from: u32,
    ) -> Result<Seen, PathError> {
        let start = match (self.find_place(variable, call.frame), fields.first()) {
            (Ok(place), _) => place,
            (Err(reason), None) => {
                return Ok(Seen {
                    path: variable.name.clone(),
                    value: Value::Unknown(reason),
                    fields: None,
                    reached: Life::Allocated,
                    also_in: None,
                });
            }
            (Err(reason), Some(field)) => {
                return Err(PathError::NoObject {
                    before: variable.name.clone(),
                    value: Value::Unknown(reason),
                    name: (*field).to_owned(),
                });
            }
        };
        let program = self.program();
        let found = program.walk(start, &variable.name, fields)?;
        let skipped = usize::try_from(from).unwrap_or(usize::MAX);
        Ok(Seen {
            value: program.show_part(found.place, from, LONG_TEXT),
            fields: program.list_fields(found.place, skipped, MOST_FIELDS),
            path: found.path,
            reached: found.reached,
            also_in: found.also_in,
        })
    }
}

/// Pascal does not tell capital letters from small ones.
fn is_same(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}
