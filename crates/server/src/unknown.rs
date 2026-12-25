//! Counts values the agent asked for and did not get, by reason. Tells what the
//! debugger should learn next, without a name, a type or an address.

use std::collections::BTreeMap;

use session::{Detail, Miss, PathError, Reason, Value, Variables};

#[derive(Default)]
pub struct UnknownValues(BTreeMap<&'static str, u32>);

impl UnknownValues {
    pub fn add_variables(&mut self, variables: &Variables) {
        let groups = [&variables.locals, &variables.constants, &variables.globals];
        for variable in groups.into_iter().flatten() {
            self.add(&variable.value);
        }
    }

    pub fn add_detail(&mut self, detail: &Detail) {
        for found in &detail.found {
            match found {
                Ok(seen) => {
                    self.add(&seen.value);
                    let fields = seen.fields.iter().flat_map(|fields| &fields.shown);
                    fields.for_each(|field| self.add(&field.value));
                }
                // The way ends at the value.
                Err(Miss {
                    why: PathError::NoObject { value, .. } | PathError::NoArray { value, .. },
                    ..
                }) => self.add(value),
                Err(_) => {}
            }
        }
    }

    pub fn describe(&self) -> String {
        let total: u32 = self.0.values().sum();
        let mut reasons: Vec<_> = self.0.iter().collect();
        reasons.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
        let reasons: Vec<_> = reasons
            .iter()
            .map(|(reason, count)| format!("{reason} {count}"))
            .collect();
        match reasons.as_slice() {
            [] => "Wartości nieznane: 0".to_owned(),
            reasons => format!("Wartości nieznane: {total}, w tym: {}", reasons.join(", ")),
        }
    }

    fn add(&mut self, value: &Value) {
        match value {
            Value::Unknown(reason) => self.count(name_reason(*reason)),
            Value::Record { fields, .. } => {
                let fields = fields.iter().flatten();
                fields.for_each(|(_, value)| self.add(value));
            }
            Value::Array { elements, .. } => elements.iter().for_each(|value| self.add(value)),
            Value::List {
                elements, strange, ..
            } => {
                if strange.is_some() {
                    self.count("elementy listy nieobsługiwanego typu");
                }
                elements.iter().for_each(|value| self.add(value));
            }
            _ => {}
        }
    }

    fn count(&mut self, reason: &'static str) {
        *self.0.entry(reason).or_default() += 1;
    }
}

fn name_reason(reason: Reason) -> &'static str {
    match reason {
        Reason::Unreadable(_) => "pamięć nie do odczytania",
        Reason::NotAnObject(_) => "pod adresem nie ma obiektu",
        Reason::NotText(_) => "pod adresem nie ma tekstu",
        Reason::NotArray(_) => "pod adresem nie ma tablicy",
        Reason::Freed(_) | Reason::FreedElements => "pamięć zwolniona",
        Reason::ImpossibleCount => "niemożliwa liczba elementów",
        Reason::UnsupportedType(_) => "typ nieobsługiwany",
        Reason::Interface(_) => "interfejs",
        Reason::UnclearElements => "nieznany rozmiar elementu",
        Reason::NoFrame => "procedura bez gotowej ramki",
        Reason::InRegister => "zmienna w rejestrze",
        Reason::UnclearParameter => "parametr albo jego adres",
        Reason::UnknownLength => "nieznana długość array of",
    }
}

#[cfg(test)]
mod tests {
    use session::{Address, CodePlace, Life, Named, TypeId};

    use super::*;

    fn name(value: Value) -> Named {
        Named {
            name: "Secret".to_owned(),
            value,
            reached: Life::Allocated,
        }
    }

    #[test]
    fn counts_reasons_without_anything_from_the_program() {
        let mut unknown = UnknownValues::default();
        assert_eq!(unknown.describe(), "Wartości nieznane: 0");
        let strange = Value::Unknown(Reason::UnsupportedType(TypeId(0x1234)));
        let list = Value::List {
            class: "TSecretList".to_owned(),
            at: Address(0x5000),
            elements: Vec::new(),
            count: 2,
            life: Life::Allocated,
            strange: Some("TSecret".to_owned()),
            is_guessed: false,
        };
        let record = Value::Record {
            name: "TSecret".to_owned(),
            fields: Some(vec![
                ("FSecret".to_owned(), strange.clone()),
                ("FCount".to_owned(), Value::Integer(5)),
            ]),
            count: 2,
        };
        unknown.add_variables(&Variables {
            place: CodePlace {
                procedure: "Secret.Run".to_owned(),
                file: "Secret.pas".to_owned(),
                line: 1,
                lost_lines: 0,
            },
            is_certain: true,
            locals: vec![name(strange), name(record)],
            constants: vec![name(Value::Unknown(Reason::Freed(Address(0x5000))))],
            globals: vec![name(list), name(Value::Nil)],
            hidden_temporaries: 0,
            doubts: Vec::new(),
        });
        assert_eq!(
            unknown.describe(),
            "Wartości nieznane: 4, w tym: typ nieobsługiwany 2, \
             elementy listy nieobsługiwanego typu 1, pamięć zwolniona 1"
        );
    }
}
