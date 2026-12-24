//! Everything the agent and the user read, in Polish.

use std::fmt::Write;
use std::time::{Duration, SystemTime};

use process::{AttachError, Found};
use session::{
    Breakpoint, Call, Code, CodePlace, DebuggeeError, Ending, Exception, ExeIdentity, How, Life,
    LineError, Named, Nearest, Reason, Refused, Stack, StackEnd, StepNote, StepProgress, ThreadId,
    Value, Variables,
};
use symbols::SymbolsError;

use crate::sources::Freshness;

pub const TIED_TO_CLIENT: &str = "\nUwaga: gdy klient nagle zniknie, na przykład po zamknięciu \
    VS Code, Windows może zamknąć razem z nim debugger i program. Najpierw zakończ sesję \
    przez end.";
const ELEVATION_REQUIRED: u32 = 740;
/// A unit may have thousands of variables, an agent cannot read that many.
const MOST_VARIABLES: usize = 100;
/// Counted after calls without source have been joined.
const MOST_ROWS: usize = 100;
const MOST_THREADS: usize = 100;
const UNCONFIRMED: &str = ", nie potwierdzono, że ta pamięć jest nadal zajęta";

pub fn describe_symbols(error: SymbolsError) -> String {
    match error {
        SymbolsError::NotWin32Program => "To nie jest program Win32.".to_owned(),
        SymbolsError::NoDebugInfo => {
            "Program nie ma informacji TD32. Włącz w Delphi: Project Options, Linking, \
             Debug information, i zbuduj go ponownie."
                .to_owned()
        }
        SymbolsError::Damaged(damage) => format!(
            "Plik exe jest niepełny albo uszkodzony. Skopiuj go lub zbuduj ponownie. \
             Szczegóły: pozycja {}, {}.",
            damage.offset, damage.reason
        ),
    }
}

pub fn describe_attach(error: AttachError, file: ExeIdentity) -> String {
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
        AttachError::DifferentBuild { running } => format!(
            "Działający program pochodzi z innej kompilacji niż plik z konfiguracji. \
             Program: {}, plik: {}. Uruchom program ponownie albo popraw ścieżkę.",
            describe_build(running),
            describe_build(file)
        ),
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
        // Refused by the debugger itself, before asking Windows.
        0 => format!(
            "Debugger nie mógł wykonać operacji. Szczegóły: {}.",
            error.operation
        ),
        code => format!("Windows odmówił: {} (kod {code}).", error.operation),
    }
}

pub fn describe_refusal(refused: &Refused) -> String {
    match refused {
        Refused::NotStopped => {
            "Program działa. Stos, zmienne i krok są dostępne po zatrzymaniu.".to_owned()
        }
        Refused::NotStarted => "Program jeszcze nie wszedł do kodu.".to_owned(),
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
        Refused::CannotStep => {
            "Krok zaczyna się tylko od breakpointu albo poprzedniego kroku. Ustaw breakpoint w \
             linii, którą chcesz zobaczyć, i wywołaj continue."
                .to_owned()
        }
        Refused::OtherStep(how) => {
            let how = match how {
                How::Over => "over",
                How::Into => "into",
                How::Out => "out",
            };
            format!(
                "Poprzedni krok się nie dokończył i program stoi w bibliotece. Powtórz step z \
                 how: {how} albo wywołaj continue."
            )
        }
        Refused::NoSource => "Na stosie nie ma procedury z informacjami o liniach.".to_owned(),
        Refused::NoSuchFrame(count) => {
            format!("Nie ma takiej ramki. Ramki na stosie mają numery od 1 do {count}.")
        }
        Refused::NoSuchThread(threads) => {
            let threads: Vec<_> = threads.iter().map(|thread| thread.0.to_string()).collect();
            format!("Nie ma takiego wątku. Teraz są: {}.", threads.join(", "))
        }
        Refused::Debuggee(error) => describe_system_error(error),
    }
}

pub fn list_processes<'a>(found: impl Iterator<Item = &'a Found>) -> String {
    let lines = found.map(|process| {
        let path = process.path.as_ref();
        let path = path.map(|path| path.display().to_string());
        let path = path.unwrap_or("brak dostępu, wyższe uprawnienia".to_owned());
        let start = process.started_at.map_or(String::new(), |started| {
            format!(", start {}", describe_date(started))
        });
        let role = process
            .started_by
            .map(|parent| format!(" (proces pomocniczy, uruchomiony przez {parent})"));
        format!(
            "  {}: {path}{start}{}",
            process.id,
            role.unwrap_or_default()
        )
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub fn describe_place(place: Option<&CodePlace>) -> String {
    match place {
        Some(place) => format!("{}, {}:{}", place.procedure, place.file, place.line),
        None => "kod bez informacji o liniach".to_owned(),
    }
}

pub fn describe_nearest(nearest: Option<&Nearest>) -> String {
    let place = describe_place(nearest.map(|nearest| &nearest.place));
    match nearest {
        Some(Nearest {
            is_certain: false, ..
        }) => format!("{place} (prawdopodobne)"),
        _ => place,
    }
}

pub fn describe_step_note(note: &StepNote) -> String {
    match note {
        StepNote::Refused(error) => format!(
            "Krok się nie dokończył, można go powtórzyć z tym samym how. {}",
            describe_system_error(error)
        ),
        StepNote::NotEntered => "Linia wywołała tylko procedury bez źródeł. Jeśli któraś z nich \
             woła nasz kod, ustaw w nim breakpoint."
            .to_owned(),
        StepNote::MissedCaller => {
            "Na stosie była luka, bliższy wołający mógł zostać pominięty.".to_owned()
        }
        StepNote::RanFreely => "Poprzednia linia trwała długo, więc program działał w tym czasie \
             swobodnie. Krok mógł minąć bliższą linię albo wołającego, a into także wejście do \
             naszej procedury."
            .to_owned(),
    }
}

pub fn describe_step_progress(progress: StepProgress) -> String {
    match progress {
        StepProgress::Going {
            is_uncertain: false,
        } => "Krok trwa, program działa. Wywołaj wait.",
        StepProgress::Going { is_uncertain: true } => {
            "Krok trwa, program działa. Wołający był niepewny, krok może się nie skończyć. \
             Wywołaj wait albo pause."
        }
        StepProgress::NoCaller => {
            "Krok jest zakończony, program działa dalej. Na stosie nie znaleziono naszej \
             procedury, która wywołała bieżącą."
        }
        StepProgress::Lost => {
            "Krok się nie dokończył, program działa dalej. Wątek się skończył albo nie dało się \
             go śledzić."
        }
    }
    .to_owned()
}

/// `EConvertError` or the code of Windows.
pub fn describe_kind(exception: &Exception) -> String {
    match &exception.class {
        Some(class) => class.clone(),
        None => format!("${:08X}", exception.code),
    }
}

/// The latest first. Nothing when the program has raised none.
pub fn describe_exceptions<'a>(
    exceptions: impl Iterator<Item = &'a Exception>,
    count: u32,
) -> Option<String> {
    let rows: Vec<_> = exceptions.map(describe_exception).collect();
    (count > 0).then(|| {
        format!(
            "Ostatnie wyjątki, od najnowszego ({} z {count} w tej sesji):\n{}",
            rows.len(),
            rows.join("\n")
        )
    })
}

/// Those of `count` raised during a step that are still kept, the latest first.
pub fn describe_step_exceptions<'a>(
    exceptions: impl Iterator<Item = &'a Exception>,
    count: u32,
) -> Option<String> {
    let rows: Vec<_> = exceptions
        .take(count as usize)
        .map(describe_exception)
        .collect();
    (count > 0).then(|| {
        format!(
            "Wyjątki podczas kroku, od najnowszego ({} z {count}):\n{}",
            rows.len(),
            rows.join("\n")
        )
    })
}

/// With a leading line break. Nothing when all were raised during the step.
pub fn describe_earlier_exceptions<'a>(
    exceptions: impl Iterator<Item = &'a Exception>,
) -> Option<String> {
    let rows: Vec<_> = exceptions.map(describe_exception).collect();
    (!rows.is_empty()).then(|| format!("\nWcześniejsze wyjątki:\n{}", rows.join("\n")))
}

fn describe_exception(exception: &Exception) -> String {
    let what = match &exception.message {
        // One row for one exception.
        Some(message) => format!(
            ": {}",
            message.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
        None => format!(", adres ${:08X}", exception.at.0),
    };
    let place = match &exception.place {
        None => "bez naszego kodu na stosie".to_owned(),
        nearest => describe_nearest(nearest.as_ref()),
    };
    let end = match exception.is_unhandled {
        true => ", nieobsłużony",
        false => "",
    };
    format!(
        "  {} temu  {}{what}\n    {place}, wątek {}{end}",
        describe_time(exception.raised.elapsed()),
        describe_kind(exception),
        exception.thread.0
    )
}

pub fn describe_threads(threads: &[(ThreadId, Option<Nearest>)]) -> String {
    let own = threads.iter().filter(|(_, nearest)| nearest.is_some());
    let mut rows: Vec<_> = own
        .clone()
        .take(MOST_THREADS)
        .map(|(thread, nearest)| format!("  {}: {}", thread.0, describe_nearest(nearest.as_ref())))
        .collect();
    if !rows.is_empty() {
        rows.insert(
            0,
            "Inne wątki z naszym kodem, ich stos pokaże stack:".to_owned(),
        );
    }
    let count = own.count();
    if count > MOST_THREADS {
        rows.push(format!(
            "  Pominięto dalsze wątki: {}.",
            count - MOST_THREADS
        ));
    }
    rows.push(format!(
        "Inne wątki bez naszego kodu: {}.",
        threads.len() - count
    ));
    rows.join("\n")
}

/// Own calls have numbers, which `variables` accepts. Neighbouring calls without
/// source share one row.
pub fn describe_stack(stack: &Stack) -> String {
    let mut rows: Vec<String> = Vec::new();
    let mut own = 0;
    let mut is_in_gap = false;
    for calls in stack.calls.chunk_by(|a, b| can_share_row(&a.code, &b.code)) {
        let has_gap = calls.iter().any(|call| call.follows_gap);
        let signs = calls.iter().map(|call| (call.follows_gap, call.is_certain));
        if needs_gap_row(signs, is_in_gap) {
            rows.push("   — luka: mogło tu zniknąć wywołanie".to_owned());
        }
        is_in_gap = has_gap;
        rows.push(match calls {
            [
                Call {
                    code: Code::Own(place),
                    is_certain,
                    ..
                },
                ..,
            ] => {
                own += 1;
                let doubt = if *is_certain { "" } else { " (prawdopodobne)" };
                format!("{own}  {}{doubt}", describe_place(Some(place)))
            }
            _ => format!("   … {}", describe_foreign_calls(calls)),
        });
    }
    limit_rows(&mut rows);
    match stack.end {
        StackEnd::Complete => {}
        StackEnd::Broken(at) => rows.push(format!("   Dalej nieczytelne, adres ${:08X}.", at.0)),
        StackEnd::TooDeep => rows.push("   Stos jest głębszy, dalej nie czytano.".to_owned()),
    }
    rows.join("\n")
}

/// Whether a row of calls, each with `follows_gap` and `is_certain`, has to show
/// a gap. One sign is enough for several probable calls. A certain call behind
/// them would look as if it had called them.
fn needs_gap_row(calls: impl IntoIterator<Item = (bool, bool)>, is_in_gap: bool) -> bool {
    let mut gaps = calls.into_iter().filter(|(follows_gap, _)| *follows_gap);
    gaps.any(|(_, is_certain)| is_certain || !is_in_gap)
}

fn limit_rows(rows: &mut Vec<String>) {
    let hidden = rows.len().saturating_sub(MOST_ROWS);
    rows.truncate(MOST_ROWS);
    if hidden > 0 {
        rows.push(format!("   Pominięto dalsze wiersze: {hidden}."));
    }
}

fn can_share_row(left: &Code, right: &Code) -> bool {
    matches!(
        (left, right),
        (Code::Library(_), Code::Library(_)) | (Code::System, Code::System)
    )
}

fn describe_foreign_calls(calls: &[Call]) -> String {
    let name = |call: Option<&Call>| match call.map(|call| &call.code) {
        Some(Code::Library(name)) => Some(name.clone()),
        _ => None,
    };
    let doubt = match calls.iter().filter(|call| !call.is_certain).count() {
        0 => "",
        doubtful if doubtful == calls.len() => " (prawdopodobne)",
        _ => " (część prawdopodobna)",
    };
    match (name(calls.first()), name(calls.last())) {
        (Some(only), Some(_)) if calls.len() == 1 => format!("{only}, biblioteka{doubt}"),
        (Some(first), Some(last)) => {
            format!(
                "procedury bibliotek: {}, od {first} do {last}{doubt}",
                calls.len()
            )
        }
        _ => "Windows lub inna biblioteka DLL".to_owned(),
    }
}

/// Place and variables of one call.
pub fn describe_call(variables: &Variables) -> String {
    let doubt = match variables.is_certain {
        true => "",
        false => " (ramka prawdopodobna)",
    };
    format!("{}{doubt}", describe_place(Some(&variables.place)))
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

pub fn describe_ending(ending: Ending, lasted: Duration, hits: u32) -> String {
    match ending {
        Ending::Exited { code } => format!(
            "Program zakończył się z kodem {code}. Sesja trwała {}, trafienia breakpointów: {hits}.",
            describe_time(lasted)
        ),
        Ending::Detached => "Debugger jest odłączony, program działa dalej.".to_owned(),
    }
}

pub fn describe_variables(variables: &Variables) -> String {
    let mut text = String::new();
    let locals = variables.locals.len().min(MOST_VARIABLES);
    let globals = variables.globals.len().min(MOST_VARIABLES - locals);
    for (title, list) in [
        ("Zmienne lokalne", &variables.locals[..locals]),
        ("Zmienne modułu", &variables.globals[..globals]),
    ] {
        if !list.is_empty() {
            let lines: Vec<_> = list.iter().map(describe_variable).collect();
            let _ = writeln!(text, "{title}:\n  {}", lines.join("\n  "));
        }
    }
    if text.is_empty() {
        text.push_str("Brak zmiennych.\n");
    }
    move_common_doubt(&mut text);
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

/// With another memory manager nothing can be confirmed. One sentence then says
/// it better than every row.
fn move_common_doubt(text: &mut String) {
    let objects = text.matches(" = obiekt ").count();
    if objects > 1 && text.matches(UNCONFIRMED).count() == objects {
        *text = text.replace(UNCONFIRMED, "");
        text.push_str(
            "Dla żadnego z tych obiektów nie potwierdzono, że jego pamięć jest nadal zajęta.\n",
        );
    }
}

pub fn describe_variable(variable: &Named) -> String {
    format!("{} = {}", variable.name, describe_value(&variable.value))
}

fn describe_value(value: &Value) -> String {
    match value {
        Value::Integer(number) => number.to_string(),
        // All digits, because a rounding error may be what the user looks for.
        Value::Double(number) => format!("{number:?}"),
        Value::Object { class, at, life } => {
            format!("obiekt {class} (${:08X}){}", at.0, describe_life(*life))
        }
        Value::Nil => "nil".to_owned(),
        Value::Unknown(reason) => format!("nieznana: {}", describe_reason(*reason)),
    }
}

fn describe_life(life: Life) -> &'static str {
    match life {
        Life::Allocated => "",
        Life::Freed => ", pamięć już zwolniona, wartości mogą być stare",
        Life::Unconfirmed => UNCONFIRMED,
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
        Reason::UnsupportedType(ty) => {
            format!("ten typ nie jest jeszcze obsługiwany, numer ${:X}", ty.0)
        }
        Reason::NoFrame => "nie wiadomo, gdzie na stosie są teraz zmienne tej procedury".to_owned(),
        Reason::InRegister => "zmienna w rejestrze, wyłącz optymalizację".to_owned(),
    }
}

/// `3,2 s`
pub fn describe_time(time: Duration) -> String {
    format!("{:.1} s", time.as_secs_f64()).replace('.', ",")
}

/// The largest fitting unit: `3 dni`, `5 godz.`, `12 min`, `40 s`
fn describe_long_time(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..172_800 => format!("{} godz.", seconds / 3600),
        _ => format!("{} dni", seconds / 86_400),
    }
}

pub fn describe_freshness(freshness: &Freshness) -> Option<String> {
    match freshness {
        Freshness::NotNewer => None,
        Freshness::Newer(later) => Some(format!(
            "Uwaga: plik źródłowy jest nowszy niż program o {}. Numery linii mogą nie pasować.",
            describe_long_time(*later)
        )),
        Freshness::Unknown => Some(
            "Nie sprawdzono, czy źródło pasuje do programu: w --sources nie ma dokładnie \
             jednego pliku o tej nazwie."
                .to_owned(),
        ),
    }
}

/// `2026-12-23 14:05:10 UTC`
fn describe_date(time: SystemTime) -> String {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH);
    let seconds = seconds.unwrap_or_default().as_secs();
    let (days, second) = (seconds / 86_400, seconds % 86_400);
    // Years that begin in March end with the leap day. Day 0 is 0000-03-01.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let shifted = (5 * day + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let day = day - (153 * shifted + 2) / 5 + 1;
    let year = era * 400 + year + u64::from(month < 3);
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// The time a compiler writes into a program.
fn describe_build(identity: ExeIdentity) -> String {
    let since_1970 = Duration::from_secs(u64::from(identity.linked_at));
    describe_date(SystemTime::UNIX_EPOCH + since_1970)
}

#[cfg(test)]
mod tests {
    use session::Address;

    use super::*;

    fn name_variables(prefix: &str, count: usize) -> Vec<Named> {
        let named = (1..=count).map(|number| Named {
            name: format!("{prefix}{number}"),
            value: Value::Integer(7),
        });
        named.collect()
    }

    #[test]
    fn shows_at_most_a_hundred_variables_and_local_ones_first() {
        let describe = |locals, globals| {
            describe_variables(&Variables {
                place: CodePlace {
                    procedure: "Unit1.Show".to_owned(),
                    file: "Unit1.pas".to_owned(),
                    line: 5,
                },
                is_certain: true,
                locals: name_variables("Local", locals),
                globals: name_variables("Global", globals),
                hidden_temporaries: 0,
            })
        };
        let all = describe(2, 98);
        assert_eq!(all.matches(" = 7").count(), 100);
        assert!(!all.contains("pominięto"), "{all}");
        let cut = describe(2, 99);
        assert_eq!(cut.matches(" = 7").count(), 100);
        assert!(cut.contains("Local2 = 7") && cut.contains("Global98 = 7"));
        assert!(cut.contains("pominięto 1."), "{cut}");
        let only_locals = describe(150, 5);
        assert!(!only_locals.contains("Global"), "{only_locals}");
        assert!(only_locals.contains("pominięto 55."), "{only_locals}");
    }

    #[test]
    fn says_a_common_doubt_once() {
        let describe = |lives: &[Life]| {
            let objects = lives.iter().map(|life| Named {
                name: "Item".to_owned(),
                value: Value::Object {
                    class: "TItem".to_owned(),
                    at: Address(0x5000),
                    life: *life,
                },
            });
            describe_variables(&Variables {
                place: CodePlace {
                    procedure: "Unit1.Show".to_owned(),
                    file: "Unit1.pas".to_owned(),
                    line: 5,
                },
                is_certain: true,
                locals: objects.collect(),
                globals: Vec::new(),
                hidden_temporaries: 0,
            })
        };
        let row = "  Item = obiekt TItem ($00005000)";
        let doubt = "nie potwierdzono, że ta pamięć jest nadal zajęta";
        assert_eq!(
            describe(&[Life::Unconfirmed]),
            format!("Zmienne lokalne:\n{row}, {doubt}")
        );
        let common = "Dla żadnego z tych obiektów nie potwierdzono, że jego pamięć jest nadal \
             zajęta.";
        assert_eq!(
            describe(&[Life::Unconfirmed, Life::Unconfirmed]),
            format!("Zmienne lokalne:\n{row}\n{row}\n{common}")
        );
        assert_eq!(
            describe(&[Life::Unconfirmed, Life::Allocated, Life::Freed]),
            format!(
                "Zmienne lokalne:\n{row}, {doubt}\n{row}\n{row}, pamięć już zwolniona, \
                 wartości mogą być stare"
            )
        );
    }

    #[test]
    fn limits_the_list_of_threads() {
        let nearest = |line| Nearest {
            place: CodePlace {
                procedure: "Unit1.Work".to_owned(),
                file: "Unit1.pas".to_owned(),
                line,
            },
            is_certain: false,
        };
        let own = (1..=101).map(|id| (ThreadId(id), Some(nearest(id))));
        let threads: Vec<_> = own.chain([(ThreadId(200), None)]).collect();
        let text = describe_threads(&threads);
        assert_eq!(text.matches("Unit1.Work").count(), 100);
        assert!(text.contains("  5: Unit1.Work, Unit1.pas:5 (prawdopodobne)"));
        assert!(text.contains("dalsze wątki: 1."), "{text}");
        assert!(text.contains("bez naszego kodu: 1."), "{text}");
        assert_eq!(describe_threads(&[]), "Inne wątki bez naszego kodu: 0.");
    }

    #[test]
    fn no_gap_disappears_behind_another() {
        let certain = (true, true);
        let probable = (true, false);
        let plain = (false, true);
        assert!(!needs_gap_row([plain], false));
        assert!(needs_gap_row([plain, probable], false));
        // One row is enough for probable calls next to each other.
        assert!(!needs_gap_row([probable], true));
        assert!(needs_gap_row([certain], true));
        assert!(needs_gap_row([probable, certain], true));
    }

    #[test]
    fn a_long_stack_says_how_much_is_hidden() {
        let mut rows = vec![String::new(); MOST_ROWS];
        limit_rows(&mut rows);
        assert_eq!(rows.len(), MOST_ROWS);
        rows.extend([String::new(), String::new()]);
        limit_rows(&mut rows);
        assert_eq!(rows.len(), MOST_ROWS + 1);
        assert!(rows[MOST_ROWS].contains("wiersze: 2."), "{rows:?}");
    }

    #[test]
    fn writes_dates() {
        let describe =
            |seconds| describe_date(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(describe(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(describe(951_782_399), "2000-02-28 23:59:59 UTC");
        assert_eq!(describe(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(describe(1_600_000_000), "2020-09-13 12:26:40 UTC");
        assert_eq!(describe(1_735_689_599), "2024-12-31 23:59:59 UTC");
    }
}
