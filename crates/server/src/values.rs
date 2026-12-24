//! How variables, objects and texts look in an answer, in Polish.
//!
//! Every value fits in one row. Whatever is left out is counted, and the answer
//! says how to ask for it.

use std::fmt::Write;

use session::{
    Detail, Fields, LONG_TEXT, Life, MOST_FIELDS, Named, NotFound, PathError, Reason, Seen, Text,
    Value, Variables,
};

use crate::text::describe_refusal;

/// A unit may have thousands of variables, an agent cannot read that many.
const MOST_VARIABLES: usize = 100;
const UNCONFIRMED: &str = ", nie potwierdzono, że ta pamięć jest nadal zajęta";
/// Units of UTF-16 that would break a row or change how it looks.
const INVISIBLE: [u16; 2] = [0x2028, 0x2029];

pub fn describe_variables(variables: &Variables) -> String {
    let mut text = String::new();
    let locals = variables.locals.len().min(MOST_VARIABLES);
    let globals = variables.globals.len().min(MOST_VARIABLES - locals);
    let lists = [
        ("Zmienne lokalne", &variables.locals[..locals]),
        ("Zmienne modułu", &variables.globals[..globals]),
    ];
    let values = lists.iter().flat_map(|(_, list)| list.iter());
    let is_shared = is_doubt_shared(values.map(|variable| &variable.value));
    for (title, list) in lists {
        if !list.is_empty() {
            let _ = writeln!(text, "{title}:");
        }
        for Named { name, value } in list {
            let _ = writeln!(text, "  {name} = {}", describe_value(value, is_shared));
        }
    }
    if text.is_empty() {
        text.push_str("Brak zmiennych.\n");
    }
    if is_shared {
        text.push_str(SHARED_DOUBT);
    }
    let left = variables.locals.len() + variables.globals.len() - locals - globals;
    if left > 0 {
        let _ = writeln!(
            text,
            "Pokazano {MOST_VARIABLES} zmiennych, pominięto {left}. Podaj name, aby zobaczyć \
             konkretną."
        );
    }
    if variables.hidden_temporaries > 0 {
        let hidden = variables.hidden_temporaries;
        let _ = writeln!(text, "Pominięte zmienne pomocnicze kompilatora: {hidden}.");
    }
    text.trim_end().to_owned()
}

/// With a leading line break. An example with a real name needs no explanation.
pub fn suggest_object(variables: &Variables, frame: usize) -> String {
    let all = variables.locals.iter().chain(&variables.globals);
    let shown = all.take(MOST_VARIABLES);
    let object = { shown }.find(|variable| matches!(variable.value, Value::Object { .. }));
    object.map_or(String::new(), |variable| {
        format!("\nPola obiektu: {}", write_call(&variable.name, frame, 0))
    })
}

const SHARED_DOUBT: &str =
    "Nie potwierdzono, że pamięć obiektów i tekstów z tej odpowiedzi jest nadal zajęta.\n";

/// With another memory manager nothing can be confirmed. One sentence then says
/// it better than every row.
fn is_doubt_shared<'a>(values: impl Iterator<Item = &'a Value>) -> bool {
    let (mut unconfirmed, mut objects, mut allocated_objects, mut allocated) = (0, 0, 0, 0);
    for value in values {
        let (life, is_object) = match value {
            Value::Object { life, .. } => (*life, true),
            Value::Text(text) if text.length > 0 => (text.life, false),
            _ => continue,
        };
        objects += usize::from(is_object);
        unconfirmed += usize::from(life == Life::Unconfirmed);
        allocated += usize::from(life == Life::Allocated);
        allocated_objects += usize::from(is_object && life == Life::Allocated);
    }
    // A text from the program file is confirmed whatever the manager is.
    let confirmed = match objects {
        0 => allocated,
        _ => allocated_objects,
    };
    unconfirmed > 1 && confirmed == 0
}

/// One value that somebody asked for by name.
pub fn describe_detail(detail: &Detail, frame: usize, from: u32) -> Result<String, String> {
    let mut parts = Vec::new();
    for found in &detail.found {
        parts.push(match found {
            Ok(seen) => describe_seen(seen, frame, from)?,
            // Another variable of this name may still have an answer.
            Err(error) if detail.found.len() > 1 => describe_path_error(error, frame),
            Err(error) => return Err(describe_path_error(error, frame)),
        });
    }
    if detail.found.len() > 1 {
        parts.push(
            "Kilka bloków ma zmienną o tej nazwie. Nie wiadomo, która teraz obowiązuje.".to_owned(),
        );
    }
    if detail.is_self_unknown {
        parts.push(
            "To zmienna modułu. Nie udało się sprawdzić, czy Self nie ma pola o tej nazwie, a \
             wtedy w kodzie obowiązuje pole."
                .to_owned(),
        );
    }
    Ok(parts.join("\n"))
}

fn describe_seen(seen: &Seen, frame: usize, from: u32) -> Result<String, String> {
    let path = &seen.path;
    let mut text = match (&seen.value, &seen.fields) {
        (value @ Value::Object { .. }, Some(fields)) => describe_object(path, value, fields, frame),
        (Value::Text(text), _) if from > 0 && from >= text.length => {
            format!("{path}: tekst ma {} znaków.", text.length)
        }
        (value @ Value::Text(text), _) => {
            let mut row = format!("{path} = {}", describe_value(value, false));
            let next = from.saturating_add(LONG_TEXT);
            if next < text.length {
                let _ = write!(row, "\nDalej: {}", write_call(path, frame, next));
            }
            row
        }
        _ if from > 0 => {
            return Err(format!(
                "{path} nie jest tekstem ani obiektem, więc from nic nie znaczy. Powtórz bez from."
            ));
        }
        (value, _) => format!("{path} = {}", describe_value(value, false)),
    };
    let doubt = match seen.reached {
        Life::Allocated => None,
        Life::Unconfirmed => Some("nie potwierdzono, że pamięć tego obiektu jest nadal zajęta"),
        Life::Freed => Some("pamięć tego obiektu jest już zwolniona, wartość może być stara"),
    };
    if let (Some(doubt), Some((object, _))) = (doubt, path.rsplit_once('.')) {
        let _ = write!(text, "\nUwaga, {object}: {doubt}.");
    }
    if let Some(class) = &seen.also_in {
        let _ = write!(
            text,
            "\nPole o tej nazwie ma w tym obiekcie też klasa {class}."
        );
    }
    Ok(text)
}

fn describe_object(path: &str, value: &Value, fields: &Fields, frame: usize) -> String {
    let count = fields.count();
    if fields.from > 0 && fields.from >= count {
        return format!("{path}: obiekt ma {count} pól.");
    }
    let own = fields
        .classes
        .iter()
        .filter_map(|(class, count)| match count {
            Some(0) => None,
            Some(count) => Some(format!("{class} {count}")),
            None => Some(format!("{class} nieznane")),
        });
    let own = own.collect::<Vec<_>>().join(", ");
    let is_shared = is_doubt_shared(fields.shown.iter().map(|field| &field.value));
    let mut text = format!("{path} = {}", describe_value(value, false));
    let _ = match own.as_str() {
        "" => write!(text, ", bez pól"),
        _ => write!(text, ", pól {count}: {own}"),
    };
    let mut class = fields.classes.first().map(|(class, _)| class);
    for field in &fields.shown {
        if class != Some(&field.class) {
            class = Some(&field.class);
            let _ = write!(text, "\n  z {}:", field.class);
        }
        let row = describe_value(&field.value, is_shared);
        let _ = write!(text, "\n  {} = {row}", field.name);
        if is_same_object(value, &field.value) {
            text.push_str(", ten sam obiekt");
        }
    }
    if is_shared {
        let _ = write!(text, "\n{}", SHARED_DOUBT.trim_end());
    }
    let shown = fields.from + fields.shown.len();
    if fields.from > 0 || shown < count {
        let _ = write!(
            text,
            "\nPokazano pola {}–{shown} z {count}.",
            fields.from + 1
        );
    }
    if shown < count {
        let next = u32::try_from(fields.from + MOST_FIELDS).unwrap_or(u32::MAX);
        let _ = write!(text, " Dalej: {}", write_call(path, frame, next));
    }
    let unknown = fields.classes.iter().filter(|(_, count)| count.is_none());
    let unknown: Vec<_> = unknown.map(|(class, _)| class.as_str()).collect();
    if !unknown.is_empty() {
        let _ = write!(text, "\n{}", describe_unknown_classes(&unknown));
    }
    text
}

fn is_same_object(left: &Value, right: &Value) -> bool {
    matches!((left, right), (Value::Object { at: a, .. }, Value::Object { at: b, .. }) if a == b)
}

fn describe_unknown_classes(classes: &[&str]) -> String {
    format!(
        "Nieznane pola klas: {}. Program nie ma ich opisu albo nie wiadomo, który opis jest \
         właściwy.",
        classes.join(", ")
    )
}

/// The call of this tool that shows more.
fn write_call(path: &str, frame: usize, from: u32) -> String {
    let mut call = format!("variables(name: \"{path}\"");
    if frame != 1 {
        let _ = write!(call, ", frame: {frame}");
    }
    if from > 0 {
        let _ = write!(call, ", from: {from}");
    }
    call + ")"
}

pub fn describe_not_found(error: &NotFound, frame: usize) -> String {
    match error {
        NotFound::Refused(refused) => describe_refusal(refused),
        NotFound::NoPath => "Podaj w name nazwę zmiennej albo ścieżkę przez pola, np. \
             Item.FPrice, najwyżej 20 nazw."
            .to_owned(),
        NotFound::Element => "Elementów tablic i list debugger jeszcze nie odczytuje.".to_owned(),
        NotFound::Variable { name, in_self } => {
            let mut text = format!("Nie ma tu zmiennej {name}.");
            match in_self {
                None => {}
                Some(error @ PathError::NoField(_)) => {
                    let _ = write!(text, " {}", describe_path_error(error, frame));
                }
                Some(PathError::NoObject { value, .. }) => {
                    let _ = write!(
                        text,
                        " Pól Self nie sprawdzono: Self = {}.",
                        describe_value(value, false)
                    );
                }
            }
            text
        }
    }
}

fn describe_path_error(error: &PathError, frame: usize) -> String {
    match error {
        PathError::NoObject {
            before,
            value: Value::Nil,
            name,
        } => format!("{before} jest nil, nie ma pola {name}."),
        PathError::NoObject {
            before,
            value: value @ Value::Unknown(_),
            name,
        } => format!(
            "Nie można odczytać pola {name}: {before} = {}.",
            describe_value(value, false)
        ),
        PathError::NoObject { before, name, .. } => {
            format!("{before} nie jest obiektem, nie ma pola {name}.")
        }
        PathError::NoField(missing) => {
            let mut text = match missing.is_property {
                true => format!(
                    "{} to właściwość, debugger odczytuje tylko pola.",
                    missing.name
                ),
                false => format!("{} nie ma pola {}.", missing.class, missing.name),
            };
            if let Some(similar) = &missing.similar {
                let _ = write!(
                    text,
                    " Jest pole {similar}: {}",
                    write_call(&format!("{}.{similar}", missing.before), frame, 0)
                );
            }
            if !missing.unknown.is_empty() {
                let unknown: Vec<_> = missing.unknown.iter().map(String::as_str).collect();
                let _ = write!(text, " {}", describe_unknown_classes(&unknown));
            }
            text
        }
    }
}

fn describe_value(value: &Value, is_doubt_shared: bool) -> String {
    let describe_life = |life| match life {
        Life::Allocated => "",
        Life::Unconfirmed if is_doubt_shared => "",
        Life::Unconfirmed => UNCONFIRMED,
        Life::Freed => ", pamięć już zwolniona, wartości mogą być stare",
    };
    match value {
        Value::Integer(number) => number.to_string(),
        Value::Currency(number) => describe_currency(*number),
        // All digits, because a rounding error may be what the user looks for.
        Value::Single(number) => describe_float(format!("{number:?}")),
        Value::Double(number) => describe_float(format!("{number:?}")),
        Value::Boolean(0) => "False".to_owned(),
        Value::Boolean(1) => "True".to_owned(),
        Value::Boolean(other) => format!("True (w pamięci {other})"),
        Value::Char(unit) => quote(&[*unit], false),
        Value::Text(text) => format!("{}{}", describe_text(text), describe_life(text.life)),
        Value::Object { class, at, life } => {
            format!("obiekt {class} (${:08X}){}", at.0, describe_life(*life))
        }
        Value::Nil => "nil".to_owned(),
        Value::Unknown(reason) => format!("nieznana: {}", describe_reason(*reason)),
    }
}

/// Always four places, because the difference may be in the last one.
fn describe_currency(number: i64) -> String {
    let sign = if number < 0 { "-" } else { "" };
    let (whole, part) = (
        number.unsigned_abs() / 10_000,
        number.unsigned_abs() % 10_000,
    );
    format!("{sign}{whole}.{part:04}")
}

fn describe_float(number: String) -> String {
    number.replace("inf", "Infinity")
}

fn describe_text(text: &Text) -> String {
    let shown = u32::try_from(text.units.len()).unwrap_or(u32::MAX);
    let end = text.from.saturating_add(shown);
    let quoted = quote(&text.units, end < text.length);
    match (text.from, shown) {
        (0, shown) if shown == text.length => quoted,
        (0, shown) => format!("{quoted} (pokazano {shown} z {} znaków)", text.length),
        (from, _) => format!("{quoted} (znaki {}–{end} z {})", from + 1, text.length),
    }
}

/// Writes a text as Pascal does: `'line'#13#10'it''s'`. So it stays in one row,
/// and nothing in it looks like a part of the answer.
fn quote(units: &[u16], is_cut: bool) -> String {
    let mut text = String::new();
    let mut is_open = false;
    let mut write = |text: &mut String, character: Result<char, u32>| match character {
        Ok(character) => {
            if !is_open {
                text.push('\'');
            }
            is_open = true;
            text.push(character);
            if character == '\'' {
                text.push('\'');
            }
        }
        Err(number) => {
            if is_open {
                text.push('\'');
            }
            is_open = false;
            let _ = write!(text, "#{number}");
        }
    };
    for decoded in char::decode_utf16(units.iter().copied()) {
        write(
            &mut text,
            match decoded {
                Ok(character) if is_visible(character) => Ok(character),
                Ok(character) => Err(u32::from(character)),
                // Half of a character.
                Err(error) => Err(u32::from(error.unpaired_surrogate())),
            },
        );
    }
    if is_cut {
        write(&mut text, Ok('…'));
    }
    match (text.is_empty(), is_open) {
        (true, _) => "''".to_owned(),
        (_, true) => text + "'",
        _ => text,
    }
}

fn is_visible(character: char) -> bool {
    let is_separator = |unit: &u16| u32::from(*unit) == u32::from(character);
    !character.is_control() && !INVISIBLE.iter().any(is_separator)
}

fn describe_reason(reason: Reason) -> String {
    match reason {
        Reason::Unreadable(at) => format!("nie można odczytać pamięci ${:08X}", at.0),
        Reason::NotAnObject(at) => {
            format!(
                "pod adresem ${:08X} nie ma obiektu, może już zwolniony",
                at.0
            )
        }
        Reason::NotText(at) => format!("pod adresem ${:08X} nie ma tekstu", at.0),
        Reason::Freed(at) => format!("pamięć ${:08X} już zwolniona", at.0),
        Reason::UnsupportedType(ty) => {
            format!("ten typ nie jest jeszcze obsługiwany, numer ${:X}", ty.0)
        }
        Reason::NoFrame => "nie wiadomo, gdzie na stosie są teraz zmienne tej procedury".to_owned(),
        Reason::InRegister => "zmienna w rejestrze, wyłącz optymalizację".to_owned(),
    }
}

#[cfg(test)]
mod tests;
