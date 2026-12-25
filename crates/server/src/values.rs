//! How variables, objects and texts look in an answer, in Polish.
//!
//! Every value fits in one row. Whatever is left out is counted, and the answer
//! says how to ask for it.

pub mod dates;

use std::fmt::Write;

use session::{
    Detail, Doubt, Elements, Enumeration, Fields, Holder, InClass, LONG_TEXT, Life, MOST_ELEMENTS,
    MOST_FIELDS, MOST_VARIABLES, Member, Miss, NameDoubt, NotFound, Outer, PathError, Reason, Seen,
    Text, Value, ValueSource, Variables,
};

use crate::text::describe_refusal;

/// A shorter run of numbers in a set is written one by one.
const SHORTEST_RANGE: usize = 3;
const UNCONFIRMED: &str = ", nie potwierdzono, że ta pamięć jest nadal zajęta";
/// For a parameter that refers to a variable of somebody else.
const OUTSIDE_STACK: &str =
    " (parametr prowadzi poza stos, nie potwierdzono, że ta pamięć jest nadal zajęta)";
const GUESSED: &str =
    "ta lista nie podaje typu elementów, obiekt rozpoznano tylko po początku jego pamięci.";
/// Units of UTF-16 that would break a row or change how it looks.
const INVISIBLE: [u16; 2] = [0x2028, 0x2029];
const UNREADABLE: u16 = 0xfffd;
/// Where a character may take several bytes.
const UTF_8: u16 = 65001;

pub fn describe_variables(variables: &Variables, frame: usize) -> String {
    let mut text = String::new();
    let locals = variables.locals.len().min(MOST_VARIABLES);
    let constants = variables.constants.len().min(MOST_VARIABLES - locals);
    let left = MOST_VARIABLES - locals - constants;
    let globals = variables.globals.len().min(left);
    let lists = [
        ("Zmienne lokalne", &variables.locals[..locals]),
        (
            "Stałe z typem z wnętrza procedur, użyte w kodzie tej procedury",
            &variables.constants[..constants],
        ),
        ("Zmienne modułu", &variables.globals[..globals]),
    ];
    let values = lists.iter().flat_map(|(_, list)| list.iter());
    let is_shared = is_doubt_shared(values.map(|variable| &variable.value));
    for (title, list) in lists {
        if !list.is_empty() {
            let _ = writeln!(text, "{title}:");
        }
        for variable in list {
            let value = describe_value(&variable.value, is_shared);
            let doubt = match variable.reached {
                Life::Allocated => "",
                _ => OUTSIDE_STACK,
            };
            let _ = writeln!(text, "  {} = {value}{doubt}", variable.name);
        }
    }
    if text.is_empty() {
        text.push_str("Brak zmiennych.\n");
    }
    text += &describe_name_doubts(&variables.doubts, frame);
    if is_shared {
        text.push_str(SHARED_DOUBT);
    }
    let all = variables.locals.len() + variables.constants.len() + variables.globals.len();
    let left = all - locals - constants - globals;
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
    let all = variables.locals.iter().chain(&variables.constants);
    let shown = all.chain(&variables.globals).take(MOST_VARIABLES);
    let object = { shown }.find(|variable| matches!(variable.value, Value::Object { .. }));
    object.map_or(String::new(), |variable| {
        format!("\nPola obiektu: {}", write_call(&variable.name, frame, 0))
    })
}

const SHARED_DOUBT: &str =
    "Nie potwierdzono, że pamięć obiektów, tekstów i tablic z tej odpowiedzi jest nadal zajęta.\n";

/// With another memory manager nothing can be confirmed. One sentence then says
/// it better than every row.
fn is_doubt_shared<'a>(values: impl Iterator<Item = &'a Value>) -> bool {
    let (mut unconfirmed, mut objects, mut allocated_objects, mut allocated) = (0, 0, 0, 0);
    let mut left: Vec<_> = values.collect();
    while let Some(value) = left.pop() {
        let (life, is_object) = match value {
            Value::Array { elements, life, .. } => {
                left.extend(elements);
                // An array in place says nothing about the manager.
                match life {
                    Life::Allocated => continue,
                    life => (*life, false),
                }
            }
            Value::Record { fields, .. } => {
                left.extend(fields.iter().flatten().map(|(_, value)| value));
                continue;
            }
            Value::Object { life, .. } => (*life, true),
            Value::List { elements, life, .. } => {
                left.extend(elements);
                (*life, true)
            }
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
            Ok(seen) => match describe_seen(seen, frame, from) {
                Err(refusal) if detail.found.len() > 1 => refusal,
                described => described?,
            },
            // Another variable of this name may still have an answer.
            Err(miss) if detail.found.len() > 1 => describe_miss(miss, frame),
            Err(miss) => {
                let doubts = detail
                    .doubts
                    .iter()
                    .map(|own| format!("Uwaga: {}", describe_name_doubt(own, frame)));
                let miss = std::iter::once(describe_miss(miss, frame));
                return Err(miss.chain(doubts).collect::<Vec<_>>().join("\n"));
            }
        });
    }
    if detail.found.len() > 1 {
        parts.push(
            "Kilka bloków ma zmienną o tej nazwie. Nie wiadomo, która teraz obowiązuje.".to_owned(),
        );
    }
    let doubts = detail.doubts.iter();
    parts.extend(doubts.map(|own| format!("Uwaga: {}", describe_name_doubt(own, frame))));
    Ok(parts.join("\n"))
}

fn describe_name_doubt(doubt: &NameDoubt, frame: usize) -> String {
    match doubt {
        NameDoubt::InSelf {
            meaning,
            source,
            similar,
        } => {
            let mut text = match meaning {
                InClass::Unknown => "nie udało się sprawdzić, czy Self ma coś o tej nazwie. \
                     Wtedy w kodzie obowiązuje Self, a nie to, co pokazano."
                    .to_owned(),
                _ => format!(
                    "w kodzie tej metody nazwa znaczy {}, a nie to, co pokazano.",
                    describe_meaning(meaning)
                ),
            };
            let is_property = matches!(meaning, InClass::Member(_, Member::Property));
            match (source, similar) {
                (Some(source), similar) if is_property => {
                    text += " To właściwość, ";
                    text += &describe_source(source, "która", "Self", similar, frame);
                }
                (_, Some(similar)) if !is_property => {
                    text += &suggest_field("Self", similar, frame);
                }
                _ => {}
            }
            text
        }
        NameDoubt::Outer(outer) => format!("{} Pokazano co innego.", describe_outer(outer)),
        NameDoubt::ConstantByCode => "to stała z typem z wnętrza procedury. Tę samą nazwę ma \
             tu też coś innego. Stałą wybrano, bo kod tej procedury zawiera jej adres."
            .to_owned(),
        NameDoubt::MaybeConstant => "stała z typem o tej nazwie jest wewnątrz którejś \
             procedury tego modułu, nie wiadomo której."
            .to_owned(),
        NameDoubt::SeveralBlocks => {
            "kilka bloków ma zmienną o tej nazwie, nie wiadomo, która teraz obowiązuje.".to_owned()
        }
    }
}

/// For names in a list, where a constant stands beside what has the same name.
fn describe_listed_doubt(doubt: &NameDoubt, frame: usize) -> String {
    match doubt {
        NameDoubt::ConstantByCode => "stała z typem z wnętrza procedury i coś innego mają tę samą \
             nazwę. Kod tej procedury zawiera adres stałej."
            .to_owned(),
        NameDoubt::MaybeConstant => {
            "w kodzie ta nazwa może znaczyć stałą z typem z wnętrza procedury.".to_owned()
        }
        doubt => describe_name_doubt(doubt, frame),
    }
}

/// Every remark once, with all the names it is about.
fn describe_name_doubts(doubts: &[(String, NameDoubt)], frame: usize) -> String {
    let mut remarks: Vec<(String, Vec<&str>)> = Vec::new();
    for (name, doubt) in doubts {
        let remark = describe_listed_doubt(doubt, frame);
        match remarks.iter_mut().find(|(known, _)| *known == remark) {
            Some((_, names)) => names.push(name),
            None => remarks.push((remark, vec![name])),
        }
    }
    let rows = remarks.iter();
    let rows = rows.map(|(remark, names)| format!("Uwaga, {}: {remark}\n", names.join(", ")));
    rows.collect()
}

/// What a name means in a class, for the middle of a sentence.
fn describe_meaning(meaning: &InClass) -> String {
    match meaning {
        InClass::Member(class, Member::Property) => format!("właściwość klasy {class}"),
        InClass::Member(class, Member::Method) => format!("metodę klasy {class}"),
        _ => "pole Self".to_owned(),
    }
}

fn describe_outer(outer: &Outer) -> String {
    let procedure = outer.procedure.as_deref();
    let procedure = procedure.map_or(String::new(), |name| format!(" {name}"));
    match &outer.holder {
        Holder::InSelf(InClass::Unknown) => format!(
            "nie udało się sprawdzić, czy ta nazwa znaczy coś w procedurze zewnętrznej{procedure}. \
             Wtedy w kodzie obowiązuje tamto."
        ),
        holder => {
            let meaning = match holder {
                Holder::Variable => "zmienną".to_owned(),
                Holder::InSelf(meaning) => describe_meaning(meaning),
            };
            format!(
                "w kodzie ta nazwa znaczy {meaning} z procedury zewnętrznej{procedure}. Podaj numer \
                 tej procedury ze stosu w frame."
            )
        }
    }
}

fn describe_seen(seen: &Seen, frame: usize, from: u32) -> Result<String, String> {
    let path = &seen.path;
    let mut text = match (&seen.value, &seen.fields) {
        (value @ Value::Object { .. }, Some(fields)) => describe_object(path, value, fields, frame),
        (Value::Text(text), _) if from > 0 && from >= text.length => {
            let life = describe_life(text.life, false);
            format!("{path}: tekst ma {} znaków{life}.", text.length)
        }
        (value @ Value::Record { .. }, _) => describe_record(path, value, frame, from),
        (value @ (Value::Array { .. } | Value::List { .. }), _) => {
            describe_array(path, value, frame, from)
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
                "{path} to jedna wartość, więc from nic nie znaczy. Powtórz bez from."
            ));
        }
        (value, _) => format!("{path} = {}", describe_value(value, false)),
    };
    if let Some(end) = path
        .rfind(['.', '['])
        .filter(|_| seen.reached != Life::Allocated)
    {
        let (holder, last) = path.split_at(end);
        let kind = if last.starts_with('[') {
            "tej tablicy"
        } else {
            "tego obiektu"
        };
        let _ = match seen.reached {
            Life::Freed => write!(
                text,
                "\nUwaga, {holder}: pamięć {kind} jest już zwolniona, wartość może być stara."
            ),
            _ => write!(
                text,
                "\nUwaga, {holder}: nie potwierdzono, że pamięć {kind} jest nadal zajęta."
            ),
        };
    }
    if seen.reached != Life::Allocated && !path.contains(['.', '[']) {
        let _ = write!(text, "\nUwaga, {path}:{OUTSIDE_STACK}.");
    }
    text += &describe_doubts(&seen.doubts);
    Ok(text)
}

/// Each with a leading line break.
fn describe_doubts(doubts: &[Doubt]) -> String {
    let doubts = doubts.iter().map(|doubt| match doubt {
        Doubt::SameField {
            path,
            class,
            is_certain: true,
        } => format!("\nUwaga, {path}: pole o tej nazwie ma w tym obiekcie też klasa {class}."),
        Doubt::SameField { path, class, .. } => format!(
            "\nUwaga, {path}: pole o tej nazwie może mieć też klasa {class}, jej pola są nieznane. \
             Wtedy w kodzie może chodzić o tamto pole."
        ),
        Doubt::Hidden {
            path,
            class,
            member,
        } => {
            let member = match member {
                Member::Property => "właściwość",
                Member::Method => "metodę",
            };
            format!(
                "\nUwaga, {path}: w kodzie ta nazwa może znaczyć {member} klasy {class}, a pokazano \
                 pole innej klasy tego obiektu."
            )
        }
        Doubt::Guessed { path } => format!("\nUwaga, {path}: {GUESSED}"),
    });
    doubts.collect()
}

/// Fields of a record in rows.
fn describe_record(path: &str, value: &Value, frame: usize, from: u32) -> String {
    let Value::Record {
        name,
        fields: Some(fields),
        count,
        ..
    } = value
    else {
        return format!("{path} = {}", describe_value(value, false));
    };
    let skipped = usize::try_from(from).unwrap_or(usize::MAX);
    let word = count_fields(*count);
    if skipped > 0 && skipped >= *count {
        return format!("{path}: rekord ma {count} {word}.");
    }
    let is_shared = is_doubt_shared(fields.iter().map(|(_, value)| value));
    let mut text = format!("{path} = rekord {name}, {count} {word}");
    for (name, value) in fields {
        let _ = write!(text, "\n  {name} = {}", describe_value(value, is_shared));
    }
    if is_shared {
        let _ = write!(text, "\n{}", SHARED_DOUBT.trim_end());
    }
    let shown = skipped + fields.len();
    if skipped > 0 || shown < *count {
        let _ = write!(text, "\nPokazano pola {}–{shown} z {count}.", skipped + 1);
    }
    if shown < *count {
        let next = from.saturating_add(MOST_ELEMENTS);
        let _ = write!(text, " Dalej: {}", write_call(path, frame, next));
    }
    text
}

/// Elements of an array or a list. Numbers in one row, anything longer in rows of
/// its own.
fn describe_array(path: &str, value: &Value, frame: usize, from: u32) -> String {
    let (elements, low, count, life, is_list) = match value {
        Value::Array {
            elements,
            low,
            count,
            life,
            ..
        } => (elements, *low, count, life, false),
        Value::List {
            elements,
            count,
            life,
            ..
        } => (elements, 0, count, life, true),
        _ => return String::new(),
    };
    if from > 0 && from >= *count {
        let kind = if is_list { "lista" } else { "tablica" };
        let life = describe_life(*life, false);
        return format!(
            "{path}: {kind} ma {count} {}{life}.",
            count_elements(*count)
        );
    }
    let is_long = |value: &Value| {
        matches!(
            value,
            Value::Object { .. }
                | Value::List { .. }
                | Value::Record { .. }
                | Value::Array { .. }
                | Value::Text(_)
        )
    };
    let head = match is_list {
        true => describe_list(value, false),
        false => format!(
            "tablica, {count} {}{}",
            count_elements(*count),
            describe_life(*life, false)
        ),
    };
    let first = i64::from(low) + i64::from(from);
    let shown = u32::try_from(elements.len()).unwrap_or(u32::MAX);
    let is_shared = is_doubt_shared(elements.iter());
    let mut text = match is_list || elements.iter().any(is_long) {
        true => {
            let mut text = format!("{path} = {head}");
            for (index, value) in (first..).zip(elements) {
                let _ = write!(text, "\n  [{index}] {}", describe_value(value, is_shared));
            }
            text
        }
        false => format!("{path} = {}", describe_value(value, is_shared)),
    };
    let is_object = |own: &Value| matches!(own, Value::Object { .. } | Value::List { .. });
    if let Value::List {
        is_guessed: true, ..
    } = value
        && elements.iter().any(is_object)
    {
        let _ = write!(text, "\nUwaga, {path}: {GUESSED}");
    }
    if is_shared {
        let _ = write!(text, "\n{}", SHARED_DOUBT.trim_end());
    }
    if shown > 0 && (from > 0 || shown < *count) {
        let last = first + i64::from(shown) - 1;
        let _ = write!(text, "\nPokazano elementy [{first}]–[{last}] z {count}.");
    }
    let next = from.saturating_add(shown);
    if shown > 0 && next < *count {
        let _ = write!(text, " Dalej: {}", write_call(path, frame, next));
    }
    text
}

fn describe_object(path: &str, value: &Value, fields: &Fields, frame: usize) -> String {
    let count = fields.count();
    if fields.from > 0 && fields.from >= count {
        let mut text = format!("{path}: obiekt ma {count} {}.", count_fields(count));
        let unknown = fields.list_unknown();
        if !unknown.is_empty() {
            let _ = write!(text, " {}", describe_unknown_classes(&unknown));
        }
        return text;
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
    let unknown = fields.list_unknown();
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
        NotFound::NoPath => "Podaj w name nazwę zmiennej albo ścieżkę, np. Item.FPrice lub \
             Items[2].FPrice, najwyżej 20 kroków."
            .to_owned(),
        NotFound::Variable {
            name,
            in_self,
            outer,
            users,
        } => {
            let mut text = format!("Nie ma tu zmiennej {name}.");
            let users = users.join(", ");
            if !users.is_empty() {
                let _ = write!(
                    text,
                    " Stała z typem o tej nazwie jest w innej procedurze, używa jej: {users}."
                );
            }
            if let Some(outer) = outer {
                let _ = write!(text, " Uwaga: {}", describe_outer(outer));
            }
            match in_self {
                None => text,
                Some(miss) => match &miss.why {
                    PathError::NoField(_) | PathError::NoElement { .. } => {
                        format!("{text} {}", describe_miss(miss, frame))
                    }
                    PathError::NoArray { value, .. } | PathError::NoObject { value, .. } => {
                        format!(
                            "{text} Pól Self nie sprawdzono: Self = {}.",
                            describe_value(value, false)
                        )
                    }
                },
            }
        }
    }
}

/// The answer comes from the same memory as any value, so it says the same about
/// that memory.
fn describe_miss(miss: &Miss, frame: usize) -> String {
    let mut text = describe_path_error(&miss.why, frame);
    text += match miss.reached {
        Life::Allocated => "",
        Life::Unconfirmed => {
            "\nUwaga: nie potwierdzono, że pamięć, z której to odczytano, jest nadal zajęta."
        }
        Life::Freed => {
            "\nUwaga: pamięć, z której to odczytano, jest już zwolniona, odpowiedź może być \
             nieaktualna."
        }
    };
    text + &describe_doubts(&miss.doubts)
}

/// With a leading space.
fn suggest_field(before: &str, field: &str, frame: usize) -> String {
    let call = write_call(&format!("{before}.{field}"), frame, 0);
    format!(" Jest pole {field}: {call}")
}

/// Goes on after a comma. `which` begins what is said about a property with a field.
fn describe_source(
    source: &ValueSource,
    which: &str,
    before: &str,
    similar: &Option<String>,
    frame: usize,
) -> String {
    let write_field = |field: &str| write_call(&format!("{before}.{field}"), frame, 0);
    let (name, class, replaced_in) = match source {
        ValueSource::Field { name, hidden: None } => {
            return format!("{which} czyta pole {name}: {}", write_field(name));
        }
        ValueSource::Field {
            name,
            hidden: Some((class, other)),
        } => {
            return format!(
                "{which} czyta pole {name} klasy {class}. Ścieżka {before}.{name} prowadzi do pola \
                 klasy {other}, które może mieć inną wartość. Oba pola pokazuje {}",
                write_call(before, frame, 0)
            );
        }
        ValueSource::Method {
            name,
            class,
            replaced_in,
        } => (name, class, replaced_in),
    };
    let class = class
        .as_ref()
        .map_or(String::new(), |own| format!("{own}."));
    let mut text = format!("jej wartość liczy {class}{name}");
    if !replaced_in.is_empty() {
        let others = replaced_in.iter().map(|other| format!("{other}.{name}"));
        let others: Vec<_> = others.collect();
        let _ = write!(
            text,
            " albo, gdy to metoda wirtualna, {}",
            others.join(" lub ")
        );
    }
    text += ". Debugger jej nie uruchamia.";
    if let Some(field) = similar {
        let call = write_field(field);
        let _ = write!(text, " Pole {field} może mieć inną wartość: {call}");
    }
    text
}

fn describe_path_error(error: &PathError, frame: usize) -> String {
    match error {
        PathError::NoObject {
            before,
            value,
            name,
        } => match &**value {
            Value::Nil => format!("{before} jest nil, nie ma pola {name}."),
            value @ Value::Unknown(_) => format!(
                "Nie można odczytać pola {name}: {before} = {}.",
                describe_value(value, false)
            ),
            _ => format!("{before} nie jest obiektem ani rekordem, nie ma pola {name}."),
        },
        PathError::NoArray { before, value } => match &**value {
            Value::Nil | Value::Array { .. } => format!("{before} jest nil, nie ma elementów."),
            value @ Value::Unknown(_) => format!(
                "Nie można odczytać elementu: {before} = {}.",
                describe_value(value, false)
            ),
            value @ Value::List { .. } => {
                format!(
                    "Nie można odczytać elementu: {before} = {}.",
                    describe_value(value, false)
                )
            }
            _ => format!("{before} nie jest tablicą ani listą, nie ma elementów."),
        },
        PathError::NoElement {
            before, count: 0, ..
        } => format!("{before} nie ma elementów."),
        PathError::NoElement {
            before,
            index,
            low,
            count,
        } => {
            let high = low + i64::from(*count) - 1;
            format!("{before} nie ma elementu [{index}]. Ma elementy {low}–{high}.")
        }
        PathError::NoField(missing) => {
            let mut text = match missing.member {
                Some(Member::Property) if missing.source.is_some() => String::new(),
                Some(member) => format!(
                    "{} to {}, debugger odczytuje tylko pola.",
                    missing.name,
                    match member {
                        Member::Property => "właściwość",
                        Member::Method => "metoda",
                    }
                ),
                None if missing.unknown.is_empty() => {
                    format!("{} nie ma pola {}.", missing.class, missing.name)
                }
                None => format!("Nie znaleziono pola {} w znanych klasach.", missing.name),
            };
            match (&missing.source, &missing.similar) {
                (Some(source), similar) => {
                    let _ = write!(text, "{} to właściwość, ", missing.name);
                    text += &describe_source(source, "która", &missing.before, similar, frame);
                }
                // Nothing says that a property has the value of this field.
                (None, Some(_)) if missing.member == Some(Member::Property) => {}
                (None, Some(similar)) => {
                    text += &suggest_field(&missing.before, similar, frame);
                }
                (None, None) => {}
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
    match value {
        Value::Integer(number) => number.to_string(),
        Value::Currency(number) => describe_currency(*number),
        // All digits, because a rounding error may be what the user looks for.
        Value::Single(number) => describe_float(format!("{number:?}")),
        Value::Double(number) => {
            let mut text = describe_float(format!("{number:?}"));
            if let Some(date) = dates::guess(*number) {
                let _ = write!(text, " (jako data: {date})");
            }
            text
        }
        Value::Declared { number, as_type } => dates::describe_declared(*number, *as_type)
            .unwrap_or_else(|| describe_float(format!("{number:?}"))),
        Value::Extended {
            value,
            is_rounded: true,
        } if value.is_infinite() => "liczba poza zakresem Double".to_owned(),
        Value::Extended { value, is_rounded } => {
            let mut text = describe_float(format!("{value:?}"));
            if *is_rounded {
                text.push_str(" (zaokrąglone do Double)");
            }
            text
        }
        Value::Boolean(0) => "False".to_owned(),
        Value::Boolean(1) => "True".to_owned(),
        Value::Boolean(other) => format!("True (w pamięci {other})"),
        Value::Char(unit) => quote(&[*unit], false),
        Value::AnsiChar(byte) if byte.is_ascii() => quote(&[u16::from(*byte)], false),
        Value::AnsiChar(byte) => format!("#{byte}"),
        Value::Enumeration { number, of } => describe_enumeration(*number, of.as_ref()),
        Value::Set { present, of } => describe_set(present, of),
        Value::Record { .. } => describe_short_record(value, is_doubt_shared),
        Value::Array { .. } => describe_short_array(value, is_doubt_shared),
        Value::Pointer(at) => format!("wskaźnik ${:08X}", at.0),
        Value::Text(text) => format!(
            "{}{}",
            describe_text(text),
            describe_life(text.life, is_doubt_shared)
        ),
        Value::Object { class, at, life } => {
            format!(
                "obiekt {} (${:08X}){}",
                shorten_class(class),
                at.0,
                describe_life(*life, is_doubt_shared)
            )
        }
        Value::List { .. } => describe_list(value, is_doubt_shared),
        Value::Nil => "nil".to_owned(),
        Value::Unknown(reason) => format!("nieznana: {}", describe_reason(*reason)),
    }
}

fn describe_list(value: &Value, is_doubt_shared: bool) -> String {
    let Value::List {
        class,
        count,
        life,
        strange,
        ..
    } = value
    else {
        return String::new();
    };
    let mut text = format!("lista {}, elementów {count}", shorten_class(class));
    match strange.as_deref() {
        None => {}
        Some("") => text.push_str(", elementy nieznanego typu"),
        Some(strange) => {
            let _ = write!(text, ", elementy typu {strange} jeszcze nieobsługiwane");
        }
    }
    text + describe_life(*life, is_doubt_shared)
}

/// `TList<TItem>` for `TList<Unit1.TItem>`.
fn shorten_class(class: &str) -> String {
    let parts = class.split_inclusive(['<', ',', '>']);
    parts
        .map(
            |part| match part.trim_end_matches(['<', ',', '>']).rfind('.') {
                // A class inside another one keeps its point.
                None | Some(0) => part,
                Some(point) => &part[point + 1..],
            },
        )
        .collect()
}

fn describe_life(life: Life, is_doubt_shared: bool) -> &'static str {
    match life {
        Life::Allocated => "",
        Life::Unconfirmed if is_doubt_shared => "",
        Life::Unconfirmed => UNCONFIRMED,
        Life::Freed => ", pamięć już zwolniona, wartości mogą być stare",
    }
}

fn describe_enumeration(number: i64, of: Option<&Enumeration>) -> String {
    let Some(of) = of else {
        return format!("{number} (nazwy wartości nieznane)");
    };
    if let Some(name) = find_name(of, number) {
        return format!("{name} ({number})");
    }
    let numbers = || of.values.iter().map(|(_, number)| *number);
    let (low, high) = (numbers().min(), numbers().max());
    match low.zip(high) {
        Some((low, high)) if !(low..=high).contains(&number) => {
            format!("{number}, poza zakresem {} ({low}–{high})", of.name)
        }
        _ => format!("{number}, {} nie ma takiej wartości", of.name),
    }
}

fn find_name(of: &Enumeration, number: i64) -> Option<&str> {
    let found = of.values.iter().find(|(_, own)| *own == number);
    found.map(|(name, _)| name.as_str())
}

/// As the source writes it. Numbers without a name stand apart.
fn describe_set(present: &[u32], of: &Elements) -> String {
    let Elements::Named(names) = of else {
        let describe = |number: u32| match (of, u8::try_from(number)) {
            (Elements::Characters, Ok(byte)) => describe_value(&Value::AnsiChar(byte), false),
            _ => number.to_string(),
        };
        let runs = present.chunk_by(|left, right| left + 1 == *right);
        let runs = runs.flat_map(|run| match run {
            [first, .., last] if run.len() >= SHORTEST_RANGE => {
                vec![format!("{}..{}", describe(*first), describe(*last))]
            }
            _ => run.iter().map(|number| describe(*number)).collect(),
        });
        return format!("[{}]", runs.collect::<Vec<_>>().join(", "));
    };
    let (mut known, mut strange) = (Vec::new(), Vec::new());
    for number in present {
        match find_name(names, i64::from(*number)) {
            Some(name) => known.push(name),
            None => strange.push(number.to_string()),
        }
    }
    let known = format!("[{}]", known.join(", "));
    match strange.is_empty() {
        true => known,
        false => format!(
            "{known} i numery spoza {}: {}",
            names.name,
            strange.join(", ")
        ),
    }
}

fn describe_short_record(value: &Value, is_doubt_shared: bool) -> String {
    let Value::Record {
        name,
        fields,
        count,
        ..
    } = value
    else {
        return String::new();
    };
    let Some(fields) = fields else {
        return format!("rekord {name}, pola nieznane");
    };
    if fields.is_empty() {
        return format!("rekord {name}, {count} {}", count_fields(*count));
    }
    let shown = fields
        .iter()
        .map(|(name, value)| format!("{name}: {}", describe_value(value, is_doubt_shared)));
    let mut text = format!("({})", shown.collect::<Vec<_>>().join("; "));
    let left = count - fields.len();
    if left > 0 {
        let _ = write!(text, " i jeszcze {left} {}", count_fields(left));
    }
    text
}

fn describe_short_array(value: &Value, is_doubt_shared: bool) -> String {
    let Value::Array {
        elements,
        from,
        low,
        count,
        life,
    } = value
    else {
        return String::new();
    };
    if *count == 0 {
        return "nil (pusta)".to_owned();
    }
    let mut text = match elements.is_empty() {
        true => format!("tablica, {count} {}", count_elements(*count)),
        false => {
            let shown = elements
                .iter()
                .map(|value| describe_value(value, is_doubt_shared));
            format!("[{}]", shown.collect::<Vec<_>>().join(", "))
        }
    };
    let shown = u32::try_from(elements.len()).unwrap_or(u32::MAX);
    if shown > 0 && *from == 0 && shown < *count {
        let _ = write!(text, " (pokazano {shown} z {count} elementów)");
    }
    if *low != 0 {
        let high = i64::from(*low) + i64::from(*count) - 1;
        let _ = write!(text, ", elementy {low}–{high}");
    }
    text + describe_life(*life, is_doubt_shared)
}

fn count_fields(count: usize) -> &'static str {
    match (count, count % 10, count % 100) {
        (1, ..) => "pole",
        (_, 2..=4, 0..=11 | 15..) => "pola",
        _ => "pól",
    }
}

fn count_elements(count: u32) -> &'static str {
    match (count, count % 10, count % 100) {
        (1, ..) => "element",
        (_, 2..=4, 0..=11 | 15..) => "elementy",
        _ => "elementów",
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
    let shown = text.read;
    let end = text.from.saturating_add(shown);
    let mut quoted = quote(&text.units, end < text.length);
    if let Some(page) = text.code_page.filter(|_| text.units.contains(&UNREADABLE)) {
        let _ = write!(quoted, " (strona kodowa {page}, znaki � nieodczytane)");
    }
    let (many, some) = match text.code_page {
        Some(UTF_8) => ("bajtów", "bajty"),
        _ => ("znaków", "znaki"),
    };
    match (text.from, shown) {
        (0, shown) if shown == text.length => quoted,
        (0, shown) => format!("{quoted} (pokazano {shown} z {} {many})", text.length),
        (from, _) => format!("{quoted} ({some} {}–{end} z {})", from + 1, text.length),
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
        Reason::NotArray(at) => format!("pod adresem ${:08X} nie ma tablicy", at.0),
        Reason::Freed(at) => format!("pamięć ${:08X} już zwolniona", at.0),
        Reason::FreedElements => "tablica elementów jest już zwolniona".to_owned(),
        Reason::ImpossibleCount => "lista ma niemożliwą liczbę elementów".to_owned(),
        Reason::UnsupportedType(ty) => {
            format!("ten typ nie jest jeszcze obsługiwany, numer ${:X}", ty.0)
        }
        Reason::Interface(at) => format!(
            "interfejs pod adresem ${:08X}, debugger odczytuje tylko obiekty",
            at.0
        ),
        Reason::UnclearElements => "nie wiadomo, ile bajtów zajmuje element tablicy".to_owned(),
        Reason::NoFrame => "nie wiadomo, gdzie na stosie są teraz zmienne tej procedury".to_owned(),
        Reason::InRegister => "zmienna w rejestrze, wyłącz optymalizację".to_owned(),
        Reason::UnclearParameter => {
            "nie wiadomo, czy w tym miejscu jest parametr, czy jego adres".to_owned()
        }
        Reason::UnknownLength => {
            "informacje TD32 nie podają długości tablicy przekazanej jako array of".to_owned()
        }
    }
}

#[cfg(test)]
mod tests;
