//! Everything the agent and the user read, in Polish.

use std::fmt::Write;
use std::time::{Duration, SystemTime};

use process::{AttachError, Found};
use session::{
    Breakpoint, Call, Code, CodePlace, DebuggeeError, Ending, Exception, ExeIdentity, How,
    LineError, Nearby, Nearest, Refused, Stack, StackEnd, StepNote, StepProgress, ThreadId,
};
use symbols::SymbolsError;

use crate::sources::Freshness;

pub const TIED_TO_CLIENT: &str = "\nUwaga: gdy klient nagle zniknie, na przykład po zamknięciu \
    VS Code, Windows może zamknąć razem z nim debugger i program. Najpierw zakończ sesję \
    przez end.";
const ELEVATION_REQUIRED: u32 = 740;
/// Counted after calls without source have been joined.
const MOST_ROWS: usize = 100;
const MOST_THREADS: usize = 100;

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
        Refused::Line(LineError::NoCode(nearest)) => {
            format!("Ta linia nie ma kodu. {}", describe_nearby(nearest))
        }
        Refused::Line(LineError::Lost(nearest)) => format!(
            "Program ma w tej linii kod, którego adresu nie da się odczytać. {}",
            describe_nearby(nearest)
        ),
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

/// A line of another procedure may never run, so the procedure is named.
fn describe_nearby(nearest: &Nearby) -> String {
    let lines = [&nearest.before, &nearest.after].into_iter().flatten();
    let lines: Vec<_> = lines
        .map(|near| {
            let places = match near.places {
                1 => String::new(),
                count => format!(", miejsc w kodzie: {count}"),
            };
            format!("{} ({}{places})", near.line, near.procedure)
        })
        .collect();
    match lines.as_slice() {
        [] => "W tym pliku nie ma linii, na której można ustawić breakpoint.".to_owned(),
        lines => format!(
            "Najbliższe linie, na których można ustawić breakpoint: {}.",
            lines.join(" i ")
        ),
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
        Some(place) => format!(
            "{}, {}:{}{}",
            place.procedure,
            place.file,
            place.line,
            describe_lost_lines(place.lost_lines)
        ),
        None => "kod bez informacji o liniach".to_owned(),
    }
}

/// An entry that cannot be used may be the one for this code.
fn describe_lost_lines(count: usize) -> String {
    let entries = if count == 1 { "wpisu" } else { "wpisów" };
    match count {
        0 => String::new(),
        _ => {
            format!(" (numer linii niepewny, {count} {entries} linii w module nie da się odczytać)")
        }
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

/// Whoever reads the line alone takes its branch for one that ran.
pub fn describe_skipped_beginning(line: u32) -> String {
    format!(
        " Uwaga: program przeskoczył w środek linii {line}, jej początek mógł się nie wykonać. \
         Zatrzymanie w tej linii nie dowodzi, że warunek przed nią był spełniony."
    )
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
        StepNote::MissedLines => {
            "Linia wywołała procedurę z modułu, w którym części linii nie da się \
             odczytać. Krok do niej nie wszedł, choć może mieć źródło."
                .to_owned()
        }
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
    let known = calls.iter().map(|call| (call.is_certain, call.lost_lines));
    let doubt = describe_library_doubt(&known.collect::<Vec<_>>());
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

/// For each call whether it is certain and how many lines of its unit are lost.
fn describe_library_doubt(calls: &[(bool, usize)]) -> String {
    let doubt = match calls.iter().filter(|(is_certain, _)| !is_certain).count() {
        0 => "",
        doubtful if doubtful == calls.len() => " (prawdopodobne)",
        _ => " (część prawdopodobna)",
    };
    match calls.iter().any(|(_, lost_lines)| *lost_lines > 0) {
        true => format!("{doubt} (może mieć źródło, części linii modułu nie da się odczytać)"),
        false => doubt.to_owned(),
    }
}

pub fn describe_call(place: &CodePlace, is_certain: bool) -> String {
    let doubt = match is_certain {
        true => "",
        false => " (ramka prawdopodobna)",
    };
    format!("{}{doubt}", describe_place(Some(place)))
}

pub fn describe_breakpoint(breakpoint: &Breakpoint) -> String {
    let mut text = format!(
        "Breakpoint {}: {}:{}, trafienia: {}",
        breakpoint.id, breakpoint.file, breakpoint.line, breakpoint.hits
    );
    if breakpoint.line != breakpoint.requested_line {
        let _ = write!(
            text,
            ". Linia {} tylko przygotowuje procedurę, więc program stanie w linii {}{}",
            breakpoint.requested_line,
            breakpoint.line,
            describe_lost_lines(breakpoint.lost_lines)
        );
    }
    if breakpoint.places.len() > 1 {
        let _ = write!(text, ", miejsc w kodzie: {}", breakpoint.places.len());
    }
    if breakpoint.lost_places > 0 {
        text.push_str(
            ". Ta linia ma też kod, którego adresu nie da się odczytać, tam program nie stanie",
        );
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
            "Uwaga: plik źródłowy zmieniono {} po kompilacji programu, jej czas jest zapisany w \
             pliku exe. Numery linii mogą nie pasować.",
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
    use super::*;

    #[test]
    fn a_breakpoint_tells_about_places_it_cannot_reach() {
        let mut breakpoint = Breakpoint {
            id: 1,
            file: "Unit1.pas".to_owned(),
            requested_line: 5,
            line: 5,
            places: vec![session::Address(0x1000)],
            lost_places: 0,
            lost_lines: 2,
            hits: 0,
        };
        // The line was asked for, so nothing about it is doubtful.
        let text = describe_breakpoint(&breakpoint);
        assert_eq!(text, "Breakpoint 1: Unit1.pas:5, trafienia: 0");
        breakpoint.lost_places = 1;
        assert!(describe_breakpoint(&breakpoint).ends_with(
            "Ta linia ma też kod, którego adresu nie da się odczytać, tam program nie stanie"
        ));
    }

    #[test]
    fn limits_the_list_of_threads() {
        let nearest = |line| Nearest {
            place: CodePlace {
                procedure: "Unit1.Work".to_owned(),
                file: "Unit1.pas".to_owned(),
                line,
                lost_lines: 0,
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
    fn a_library_may_be_own_code_without_its_lines() {
        let lost = " (może mieć źródło, części linii modułu nie da się odczytać)";
        let describe = describe_library_doubt;
        assert_eq!(describe(&[(true, 0)]), "");
        assert_eq!(describe(&[(true, 0), (true, 2)]), lost);
        assert_eq!(describe(&[(false, 1)]), format!(" (prawdopodobne){lost}"));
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
