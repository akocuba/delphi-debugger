//! What the debugger could not show, written to a file for whoever improves it.
//!
//! A row has names from the program, so that the case can be built again. It never
//! has a value of a variable, because that may come from a database. So nothing
//! here takes the text of an answer, only names, types and the texts below.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{Error, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use session::{
    CodePlace, Member, Miss, PathError, Reason, Seen, Symbols, Value, ValueSource, Variables,
};
use symbols::TypeId;

use crate::options::COMMIT;
use crate::values::dates;

/// How long an answer waits for the file. Then the writing goes on without it.
const PATIENCE: Duration = Duration::from_millis(100);
/// Thousands of rows. Then the owner has to move the file away.
const MOST_BYTES: u64 = 1024 * 1024;
const MOST_CHARACTERS: usize = 300;
const HEAD: &str = "czas_utc\twersja\tnarzedzie\tpytanie\tprocedura\tplik\tlinia\tnazwa\tklasa\ttyp\ttd32\tpowod\n";

pub const LOST_LINE: &str = "linia, której adresu nie da się odczytać";
pub const NO_STEP: &str = "krok po pauzie lub wyjątku";
pub const NO_NAME: &str = "nie ma takiej nazwy, może literówka";
const MAYBE_FIELD: &str = "nie ma takiej nazwy, klasa ma nieznane pola albo to literówka";
const MAYBE_LIST: &str = "obiekt z polem FCount, może nierozpoznana lista";

/// One thing that was not shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gap {
    /// The same name elsewhere is another gap.
    owner: String,
    name: String,
    class: String,
    type_name: String,
    /// The kind of the record that describes the type.
    td32: String,
    reason: &'static str,
}

impl Gap {
    pub fn new(reason: &'static str, owner: &str, name: &str) -> Self {
        Self {
            owner: owner.to_owned(),
            name: drop_indexes(name),
            reason,
            ..Self::default()
        }
    }
}

pub struct Finder<'a> {
    pub symbols: &'a Symbols,
    pub found: Vec<Gap>,
}

impl Finder<'_> {
    pub fn add_variables(&mut self, variables: &Variables) {
        let place = &variables.place;
        for (owner, variables) in [
            (&place.procedure, &variables.locals),
            (&place.procedure, &variables.constants),
            (&place.file, &variables.globals),
        ] {
            for own in variables {
                self.add_value(&own.value, owner, &own.name, "");
            }
        }
    }

    /// `class` is the one of what the last name was taken from.
    pub fn add_seen(&mut self, seen: &Seen, owner: &str, class: &str) {
        self.add_value(&seen.value, owner, &seen.path, class);
        let fields = seen.fields.iter().flat_map(|fields| &fields.shown);
        for field in fields.clone() {
            self.add_value(&field.value, &field.class, &field.name, &field.class);
        }
        let has_count = fields.into_iter().any(|field| field.name == "FCount");
        if let (Value::Object { class, .. }, true) = (&seen.value, has_count) {
            self.found.push(Gap {
                class: class.clone(),
                ..Gap::new(MAYBE_LIST, class, &seen.path)
            });
        }
    }

    fn add_value(&mut self, value: &Value, owner: &str, name: &str, class: &str) {
        match value {
            Value::Unknown(reason) => {
                let Some(text) = name_reason(*reason) else {
                    return;
                };
                let mut gap = Gap::new(text, owner, name);
                class.clone_into(&mut gap.class);
                if let Reason::UnsupportedType(ty) = reason {
                    let (type_name, record) = self.symbols.describe_unsupported(*ty);
                    gap.type_name = type_name.unwrap_or_default();
                    gap.td32 = name_record(*ty, record);
                }
                self.found.push(gap);
            }
            Value::Record {
                name: class,
                fields,
                ..
            } => {
                for (field, value) in fields.iter().flatten() {
                    self.add_value(value, owner, &format!("{name}.{field}"), class);
                }
            }
            Value::Array { elements, .. } => self.add_elements(elements, owner, name),
            Value::List {
                class,
                elements,
                strange,
                ..
            } => {
                self.add_elements(elements, owner, name);
                if let Some(type_name) = strange {
                    let reason = "elementy listy, które nie są obiektami";
                    self.found.push(Gap {
                        class: class.clone(),
                        type_name: type_name.clone(),
                        ..Gap::new(reason, owner, name)
                    });
                }
            }
            _ => {}
        }
    }

    fn add_elements(&mut self, elements: &[Value], owner: &str, name: &str) {
        for value in elements {
            self.add_value(value, owner, &format!("{name}[]"), "");
        }
    }

    pub fn add_miss(&mut self, miss: &Miss, owner: &str) {
        match &miss.why {
            PathError::NoObject { before, value, .. } | PathError::NoArray { before, value } => {
                self.add_value(value, owner, before, "");
            }
            PathError::NoField(missing) => {
                let reason = match (missing.member, &missing.source) {
                    (Some(Member::Property), Some(ValueSource::Method { .. })) => {
                        "właściwość liczona metodą"
                    }
                    (Some(Member::Property), None) => "właściwość bez znanego źródła",
                    (None, _) if !missing.unknown.is_empty() => MAYBE_FIELD,
                    (None, _) => NO_NAME,
                    // The answer tells the field or that it is a method.
                    _ => return,
                };
                self.found.push(Gap {
                    class: missing.class.clone(),
                    ..Gap::new(reason, &missing.class, &missing.name)
                });
            }
            PathError::NoElement { .. } => {}
        }
    }
}

pub fn name_class(value: Value) -> String {
    match value {
        Value::Object { class, .. } | Value::List { class, .. } => class,
        Value::Record { name, .. } => name,
        _ => String::new(),
    }
}

/// Nothing when the reason lies in the program, for example released memory.
fn name_reason(reason: Reason) -> Option<&'static str> {
    Some(match reason {
        Reason::UnsupportedType(_) => "typ nieobsługiwany",
        Reason::Interface(_) => "interfejs",
        Reason::UnclearElements => "tablica o nieznanym rozmiarze elementu",
        Reason::NoFrame => "zmienna procedury bez gotowej ramki",
        Reason::InRegister => "zmienna w rejestrze",
        Reason::UnclearParameter => "parametr: rekord albo jego adres",
        Reason::UnknownLength => "parametr array of bez długości",
        Reason::Unreadable(_)
        | Reason::NotAnObject(_)
        | Reason::NotText(_)
        | Reason::NotArray(_)
        | Reason::Freed(_)
        | Reason::FreedElements
        | Reason::ImpossibleCount => return None,
    })
}

fn name_record(ty: TypeId, record: Option<u16>) -> String {
    let Some(record) = record else {
        return format!("typ prosty {:#06x}", ty.0);
    };
    let name = match record {
        0x08 => " procedura",
        0x33 => " ShortString",
        0x34 => " zdarzenie",
        0x37 => " Variant",
        0x38 => " referencja klasy",
        0x39 => " WideString",
        _ => "",
    };
    format!("{record:#06x}{name}")
}

/// An index may be a value, and `Items[2]` is the same gap as `Items[5]`.
fn drop_indexes(path: &str) -> String {
    let mut depth = 0_u32;
    let mut kept = String::new();
    for letter in path.chars() {
        if letter == ']' {
            depth = depth.saturating_sub(1);
        }
        if depth == 0 {
            kept.push(letter);
        }
        if letter == '[' {
            depth = depth.saturating_add(1);
        }
    }
    kept
}

/// What the agent has written, unless it is something else than names.
fn clean_question(path: &str) -> Option<String> {
    let path = drop_indexes(path);
    let is_name = |name: &str| {
        let is_letter = |letter: char| letter.is_alphabetic() || letter == '_';
        name.starts_with(is_letter) && name.chars().all(|own| is_letter(own) || own.is_numeric())
    };
    let mut names = path
        .split('.')
        .map(|name| name.trim_end_matches("[]").trim());
    (path.is_empty() || names.all(is_name)).then_some(path)
}

/// Writes gaps, each one once in a session. A thread of its own does it, because the
/// folder may lie on a disk that does not answer.
pub struct Gaps {
    known: HashSet<(String, &'static str)>,
    rows: Option<Sender<String>>,
    written: Receiver<()>,
    /// How many times rows were sent and the thread has not answered yet.
    waiting: u32,
}

impl Gaps {
    /// In the folder that Windows keeps for programs of the user.
    pub fn new() -> Self {
        let folder = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        Self::in_folder(folder.filter(|folder| folder.is_absolute()))
    }

    fn in_folder(folder: Option<PathBuf>) -> Self {
        let (rows, incoming) = channel();
        let (done, written) = channel();
        let started = folder.and_then(|folder| {
            let keep = move || keep_writing(&folder.join("delphi-debugger"), &incoming, &done);
            std::thread::Builder::new().spawn(keep).ok()
        });
        Self {
            known: HashSet::new(),
            rows: started.map(|_| rows),
            written,
            waiting: 0,
        }
    }

    pub fn begin_session(&mut self) {
        self.known.clear();
    }

    /// Called before the answer leaves, so what the agent has seen is written. The path
    /// is empty for a list of all variables.
    pub fn record(&mut self, tool: &str, path: &str, place: &CodePlace, found: Vec<Gap>) {
        // What is no name in Pascal may be a value.
        let path = clean_question(path).unwrap_or_else(|| "?".to_owned());
        let mut rows = String::new();
        for gap in found {
            let is_asked = !path.is_empty();
            let key = format!("{}|{}|{is_asked}", gap.owner, gap.name).to_lowercase();
            // A missing name is repeated as the agent wrote it.
            let is_readable = path != "?" || clean_question(&gap.name).is_some();
            if is_readable && self.known.insert((key, gap.reason)) {
                rows.push_str(&write_row(tool, &path, place, &gap));
            }
        }
        if rows.is_empty() || !self.rows.as_ref().is_some_and(|own| own.send(rows).is_ok()) {
            return;
        }
        self.waiting = self.waiting.saturating_add(1);
        let end = Instant::now() + PATIENCE;
        while self.waiting > 0 {
            // A disk that was too slow once does not hold the next answer.
            let left = match self.waiting {
                1 => end.saturating_duration_since(Instant::now()),
                _ => Duration::ZERO,
            };
            if self.written.recv_timeout(left).is_err() {
                return;
            }
            self.waiting -= 1;
        }
    }
}

fn write_row(tool: &str, path: &str, place: &CodePlace, gap: &Gap) -> String {
    let cells = [
        &tell_time(),
        COMMIT.unwrap_or("lokalna"),
        tool,
        path,
        &place.procedure,
        &place.file,
        &place.line.to_string(),
        &gap.name,
        &gap.class,
        &gap.type_name,
        &gap.td32,
        gap.reason,
    ];
    let is_special = |own: char| own.is_control() || own == '"';
    let cells = cells.map(|cell| -> String {
        let cell = cell.chars().take(MOST_CHARACTERS);
        cell.map(|own| if is_special(own) { ' ' } else { own })
            .collect()
    });
    cells.join("\t") + "\n"
}

fn tell_time() -> String {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let seconds = since.unwrap_or_default().as_secs_f64().floor();
    // Delphi counts days from an earlier one.
    dates::guess(25_569.0 + seconds / 86_400.0).unwrap_or_default()
}

/// Keeps what could not be written for the next time.
fn keep_writing(folder: &Path, rows: &Receiver<String>, done: &Sender<()>) {
    let mut unsaved = String::new();
    let mut is_told = false;
    for rows in rows {
        unsaved.push_str(&rows);
        match append(folder, &unsaved) {
            Ok(()) => unsaved.clear(),
            Err(error) if !is_told => {
                is_told = true;
                let code = error.raw_os_error();
                let code = code.map_or("plik jest pełny".to_owned(), |code| format!("kod {code}"));
                // The client shows it to a person, not to the agent. No path, because it
                // has the name of the user.
                let problem = format!("Nie udało się zapisać listy braków ({code}).");
                let _ = writeln!(std::io::stderr(), "{problem}");
            }
            Err(_) => {}
        }
        if done.send(()).is_err() {
            return;
        }
    }
}

/// Windows puts each write at the end, also when two debuggers write at once.
fn append(folder: &Path, rows: &str) -> Result<(), Error> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join("braki.txt");
    let mut options = OpenOptions::new();
    if let Ok(mut new) = options.append(true).create_new(true).open(&path) {
        return new.write_all(format!("{HEAD}{rows}").as_bytes());
    }
    let mut file = options.create_new(false).open(&path)?;
    if file.metadata()?.len() > MOST_BYTES {
        return Err(Error::other("full"));
    }
    file.write_all(rows.as_bytes())
}

#[cfg(test)]
mod tests;
