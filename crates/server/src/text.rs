//! Everything the agent and the user read, in Polish.

use std::fmt::Write;
use std::time::Duration;

use process::{AttachError, Found};
use session::{
    Breakpoint, CodePlace, DebuggeeError, Ending, LineError, Named, Reason, Refused, Value,
    Variables,
};
use symbols::SymbolsError;

const ELEVATION_REQUIRED: u32 = 740;

pub fn describe_symbols(error: SymbolsError) -> String {
    match error {
        SymbolsError::NotWin32Program => "To nie jest program Win32.".to_owned(),
        SymbolsError::NoDebugInfo => {
            "Program nie ma informacji TD32. Włącz w Delphi: Project Options, Linking, \
             Debug information, i zbuduj go ponownie."
                .to_owned()
        }
        SymbolsError::Damaged(damage) => format!(
            "Informacji TD32 nie można odczytać, pozycja {}: {}. Zbuduj program ponownie.",
            damage.offset, damage.reason
        ),
    }
}

pub fn describe_attach(error: AttachError) -> String {
    match error {
        AttachError::NotRunning => "Program już nie działa.".to_owned(),
        AttachError::AccessDenied => {
            "Windows odmawia dostępu. Program działa na innym koncie albo z wyższymi \
             uprawnieniami. Debugger musi wtedy działać jako administrator."
                .to_owned()
        }
        AttachError::NotWin32 => "Działający program nie jest programem Win32.".to_owned(),
        AttachError::AlreadyDebugged => {
            "Do programu jest już podłączony debugger, na przykład Delphi.".to_owned()
        }
        AttachError::DifferentBuild => {
            "Działający program pochodzi z innej kompilacji niż plik z konfiguracji. \
             Uruchom go ponownie."
                .to_owned()
        }
        AttachError::NotReleased(error) => format!(
            "Podłączenie się nie udało, a debugger nie może się odłączyć. Program może stać. \
             Gdy debugger się zakończy, Windows zamknie też program. {}",
            describe_system_error(&error)
        ),
        AttachError::Debuggee(error) => describe_system_error(&error),
    }
}

pub fn describe_system_error(error: &DebuggeeError) -> String {
    match error.code {
        ELEVATION_REQUIRED => "Program wymaga uprawnień administratora.".to_owned(),
        code => format!("Windows odmówił: {} (kod {code}).", error.operation),
    }
}

pub fn describe_refusal(refused: &Refused) -> String {
    match refused {
        Refused::NotStopped => "Program działa. Zmienne widać po zatrzymaniu.".to_owned(),
        Refused::AlreadyRunning => "Program już działa.".to_owned(),
        Refused::Closing => "Program jest właśnie zamykany.".to_owned(),
        Refused::Ended => "Sesja jest zakończona.".to_owned(),
        Refused::Line(LineError::UnknownFile) => {
            "Program nie ma informacji o takim pliku.".to_owned()
        }
        Refused::Line(LineError::NoCode { before, after }) => {
            let nearest = [before, after].into_iter().flatten();
            let nearest: Vec<_> = nearest.map(u32::to_string).collect();
            format!(
                "Ta linia nie ma kodu. Najbliższe linie z kodem: {}.",
                nearest.join(" i ")
            )
        }
        Refused::DifferentCode => {
            "Program w pamięci ma w tym miejscu inny kod niż plik exe, więc numery linii mogą \
             być błędne. Breakpoint nie jest ustawiony."
                .to_owned()
        }
        Refused::UnknownBreakpoint => "Nie ma takiego breakpointa.".to_owned(),
        Refused::NoSource => "Program nie stoi w kodzie z informacjami o liniach.".to_owned(),
        Refused::Debuggee(error) => describe_system_error(error),
    }
}

pub fn list_processes<'a>(found: impl Iterator<Item = &'a Found>) -> String {
    let lines = found.map(|process| {
        let path = process.path.as_ref();
        let path = path.map(|path| path.display().to_string());
        let path = path.unwrap_or("brak dostępu, wyższe uprawnienia".to_owned());
        let role = process
            .started_by
            .map(|parent| format!(" (proces pomocniczy, uruchomiony przez {parent})"));
        format!("  {}: {path}{}", process.id, role.unwrap_or_default())
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub fn describe_place(place: Option<&CodePlace>) -> String {
    match place {
        Some(place) => format!("{}, {}:{}", place.procedure, place.file, place.line),
        None => "kod bez informacji o liniach".to_owned(),
    }
}

pub fn describe_breakpoint(breakpoint: &Breakpoint) -> String {
    let mut text = format!(
        "Breakpoint {}: {}:{}, trafienia: {}",
        breakpoint.id, breakpoint.file, breakpoint.line, breakpoint.hits
    );
    if breakpoint.line != breakpoint.requested_line {
        let _ = write!(
            text,
            ". Linia {} tylko przygotowuje procedurę, więc program stanie w linii {}",
            breakpoint.requested_line, breakpoint.line
        );
    }
    if breakpoint.places.len() > 1 {
        let _ = write!(text, ", miejsc w kodzie: {}", breakpoint.places.len());
    }
    text
}

pub fn describe_ending(ending: Ending) -> String {
    match ending {
        Ending::Exited { code } => format!("Program zakończył się z kodem {code}."),
        Ending::Detached => "Debugger jest odłączony, program działa dalej.".to_owned(),
    }
}

pub fn describe_variables(variables: &Variables) -> String {
    let mut text = String::new();
    for (title, list) in [
        ("Zmienne lokalne", &variables.locals),
        ("Zmienne modułu", &variables.globals),
    ] {
        if !list.is_empty() {
            let lines: Vec<_> = list.iter().map(describe_variable).collect();
            let _ = writeln!(text, "{title}:\n  {}", lines.join("\n  "));
        }
    }
    if text.is_empty() {
        text.push_str("Brak zmiennych.\n");
    }
    if variables.hidden_temporaries > 0 {
        let hidden = variables.hidden_temporaries;
        let _ = writeln!(text, "Pominięte zmienne pomocnicze kompilatora: {hidden}.");
    }
    text.trim_end().to_owned()
}

pub fn describe_variable(variable: &Named) -> String {
    format!("{} = {}", variable.name, describe_value(&variable.value))
}

fn describe_value(value: &Value) -> String {
    match value {
        Value::Integer(number) => number.to_string(),
        // All digits, because a rounding error may be what the user looks for.
        Value::Double(number) => format!("{number:?}"),
        Value::Object { class, at } => format!("obiekt {class} (${:08X})", at.0),
        Value::Nil => "nil".to_owned(),
        Value::Unknown(reason) => format!("nieznana: {}", describe_reason(*reason)),
    }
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
        Reason::UnsupportedType(_) => "ten typ nie jest jeszcze obsługiwany".to_owned(),
        Reason::NoFrame => "w tym miejscu procedura nie ma zmiennych na stosie".to_owned(),
        Reason::InRegister => "zmienna w rejestrze, wyłącz optymalizację".to_owned(),
    }
}

/// `3,2 s`
pub fn describe_time(time: Duration) -> String {
    format!("{:.1} s", time.as_secs_f64()).replace('.', ",")
}
