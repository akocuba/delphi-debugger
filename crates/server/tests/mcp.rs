//! Talks to the built server like an MCP client. Needs the built sample.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use fixtures::{sample_exe, sample_exe_with};
use process::WindowsProgram;
use serde_json::{Value, json};
use session::{Address, Debuggee, Memory, Symbols};

const GAPS: &str = "delphi-debugger/braki.txt";

/// A new empty folder in the place of the one of the developer.
fn own_folder() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("user-{number}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

struct Client {
    server: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    next_id: u32,
    /// Where the debugger believes the user keeps data of programs.
    folder: PathBuf,
}

impl Client {
    fn new(exe: &Path, options: &[&str]) -> Self {
        Self::in_folder(exe, options, &own_folder())
    }

    fn in_folder(exe: &Path, options: &[&str], folder: &Path) -> Self {
        let mut server = Command::new(env!("CARGO_BIN_EXE_delphi-debugger"))
            .arg("--program")
            .arg(exe)
            .args(options)
            .env("LOCALAPPDATA", folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut client = Self {
            input: server.stdin.take(),
            output: BufReader::new(server.stdout.take().unwrap()),
            server,
            next_id: 1,
            folder: folder.to_owned(),
        };
        let params = json!({ "protocolVersion": "2025-06-18", "capabilities": {} });
        client.ask("initialize", &params);
        client.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        client
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn ask(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let answer = self.receive();
        assert_eq!(answer["id"], id);
        answer["result"].clone()
    }

    /// The text of the answer, `Err` for a refusal.
    fn call(&mut self, tool: &str, arguments: Value) -> Result<String, String> {
        let result = self.ask(
            "tools/call",
            &json!({ "name": tool, "arguments": arguments }),
        );
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        match result["isError"].as_bool().unwrap() {
            true => Err(text),
            false => Ok(text),
        }
    }

    fn call_ok(&mut self, tool: &str, arguments: Value) -> String {
        self.call(tool, arguments)
            .unwrap_or_else(|text| panic!("{tool}: {text}"))
    }

    /// Rows of the file with gaps, without the time and the version.
    fn read_gaps(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.folder.join(GAPS)).unwrap_or_default();
        let rows = text.lines().skip(1);
        rows.map(|row| row.splitn(3, '\t').last().unwrap().to_owned())
            .collect()
    }

    /// Closes the connection and waits for the server.
    fn leave(mut self) {
        self.input = None;
        assert!(self.server.wait().unwrap().success());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.server.kill();
    }
}

/// The sample running on its own.
struct Running(Child);

impl Running {
    fn new(exe: &Path) -> Self {
        Self::in_mode(exe, "go")
    }

    fn in_mode(exe: &Path, mode: &str) -> Self {
        let mut child = Command::new(exe)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        let output = child.stdout.take().unwrap();
        BufReader::new(output).read_line(&mut ready).unwrap();
        Self(child)
    }

    fn go(&mut self) {
        writeln!(self.0.stdin.as_mut().unwrap(), "go").unwrap();
    }

    fn finish(&mut self) -> Option<i32> {
        self.0.wait().unwrap().code()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

/// A copy nobody else runs, so that it is found without a process number.
fn copy_sample(name: &str) -> PathBuf {
    let copy = sample_exe().with_file_name(name);
    std::fs::copy(sample_exe(), &copy).unwrap();
    copy
}

fn assert_contains(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "no {part:?} in:\n{text}");
    }
}

#[test]
fn shows_variables_of_a_launched_program() {
    let exe = copy_sample("launch.exe");
    let mut client = Client::new(&exe, &[]);
    client.call_ok("start", json!({}));
    let place = json!({ "file": "Sample.pas", "line": 10 });
    assert_contains(
        &client.call_ok("set_breakpoint", place),
        &["Sample.pas:11", "Linia 10"],
    );
    client.call_ok(
        "set_breakpoint",
        json!({ "file": "Sample.pas", "line": 12 }),
    );
    client.call_ok("continue", json!({}));
    let stop = client.call_ok("wait", json!({}));
    assert_contains(&stop, &["Sample.TSample.Compute", "Sample.pas:11"]);
    client.call_ok("continue", json!({}));
    client.call_ok("wait", json!({}));
    let shown = client.call_ok("variables", json!({}));
    let expected = [
        "Self = obiekt TDerivedSample ($",
        "Count = 21",
        "Doubled = 42",
        "Product = 1.5",
        "kompilatora: 1",
    ];
    assert_contains(&shown, &expected);
    let one = client.call_ok("variables", json!({ "name": "doubled" }));
    assert_eq!(one, "Sample.TSample.Compute, Sample.pas:12\nDoubled = 42");
    let price = client.call_ok("variables", json!({ "name": "fprice" }));
    assert!(price.ends_with("\nSelf.FPrice = 8.5000"), "{price}");
    let whole = client.call_ok("variables", json!({ "name": "Self" }));
    let expected = [
        "pól 2: TDerivedSample nieznane, TSample 2",
        "z TSample:\n  FCount = 21\n  FPrice = 8.5000",
        "Nieznane pola klas: TDerivedSample.",
    ];
    assert_contains(&whole, &expected);
    let missing = client.call("variables", json!({ "name": "Self.Price" }));
    assert_contains(&missing.unwrap_err(), &["variables(name: \"Self.FPrice\")"]);
    let ended = client.call_ok("end", json!({}));
    assert_contains(&ended, &["z kodem 1.", "trafienia breakpointów: 2"]);
    // Delphi must be able to build the program again. Windows needs a moment.
    let started = Instant::now();
    while let Err(error) = std::fs::OpenOptions::new().write(true).open(&exe) {
        assert!(started.elapsed() < Duration::from_secs(5), "{error}");
        std::thread::sleep(Duration::from_millis(50));
    }
    client.leave();
}

#[test]
fn shows_the_stack_and_variables_of_a_caller() {
    let exe = copy_sample("stack.exe");
    let mut client = Client::new(&exe, &[]);
    client.call_ok("start", json!({}));
    let early = client.call("stack", json!({})).unwrap_err();
    assert_contains(&early, &["jeszcze nie wszedł do kodu"]);
    let place = json!({ "file": "Sample.pas", "line": 12 });
    client.call_ok("set_breakpoint", place);
    client.call_ok("continue", json!({}));
    client.call_ok("wait", json!({}));
    let expected = [
        "1  Sample.TSample.Compute, Sample.pas:12",
        "   … Lists.Apply, biblioteka",
        "   — luka: mogło tu zniknąć wywołanie",
        "2  Sample.TSample.Total, Sample.pas:31 (prawdopodobne)",
        "   … Windows lub inna biblioteka DLL",
    ];
    let stack = client.call_ok("stack", json!({}));
    assert_eq!(stack.lines().take(5).collect::<Vec<_>>(), expected);
    let shown = client.call_ok("variables", json!({ "frame": 2 }));
    let expected = ["Sample.pas:31 (ramka prawdopodobna)", "Amount = 21"];
    assert_contains(&shown, &expected);
    let none = client.call("variables", json!({ "frame": 7 })).unwrap_err();
    assert_contains(&none, &["od 1 do 2"]);
    client.call_ok("end", json!({}));
    let ended = client.call("stack", json!({})).unwrap_err();
    assert_contains(&ended, &["Sesja jest zakończona"]);
}

#[test]
fn attaches_and_leaves_the_program_running() {
    let exe = copy_sample("attach.exe");
    let mut running = Running::new(&exe);
    let mut client = Client::new(&exe, &[]);
    client.call_ok("attach", json!({}));
    client.call_ok(
        "set_breakpoint",
        json!({ "file": "Sample.pas", "line": 12 }),
    );
    running.go();
    client.call_ok("wait", json!({}));
    let shown = client.call_ok("variables", json!({ "name": "Doubled" }));
    assert_contains(&shown, &["Doubled = 42"]);
    client.call_ok("end", json!({}));
    running.go();
    assert_eq!(running.finish(), Some(7));
}

/// The agent may click in a program that already stands at a breakpoint. It
/// cannot ask for anything until the program answers.
#[test]
fn an_unattended_program_goes_on_and_leaves_a_record() {
    let exe = copy_sample("unattended.exe");
    let mut running = Running::new(&exe);
    let mut client = Client::new(&exe, &["--unattended-seconds", "1"]);
    client.call_ok("attach", json!({}));
    client.call_ok(
        "set_breakpoint",
        json!({ "file": "Sample.pas", "line": 12 }),
    );
    running.go();
    running.go();
    std::thread::sleep(Duration::from_millis(2500));
    let record = client.call_ok("wait", json!({}));
    let expected = [
        "został wznowiony",
        "Doubled = 42",
        "2  Sample.TSample.Total, Sample.pas:31 (prawdopodobne)",
        "Amount = 21",
        "Program działa",
    ];
    assert_contains(&record, &expected);
    // Asking armed the breakpoint again.
    running.go();
    assert_contains(&client.call_ok("wait", json!({})), &["Zatrzymanie 2"]);
    // A stop somebody asked about lasts as long as needed.
    std::thread::sleep(Duration::from_millis(1500));
    client.call_ok("variables", json!({}));
    let status = client.call_ok("status", json!({}));
    assert_contains(&status, &["Samoczynne wznowienia: 1", "Zatrzymania: 2"]);
    client.leave();
    assert_eq!(running.finish(), Some(7));
}

/// Any call turns off the limit, so its answer must tell that the program
/// stands or has stood.
#[test]
fn every_answer_tells_about_a_stop() {
    let exe = copy_sample("told.exe");
    let mut running = Running::new(&exe);
    let mut client = Client::new(&exe, &["--unattended-seconds", "1"]);
    client.call_ok("attach", json!({}));
    let place = |line| json!({ "file": "Sample.pas", "line": line });
    client.call_ok("set_breakpoint", place(12));
    running.go();
    std::thread::sleep(Duration::from_millis(400));
    let answer = client.call_ok("set_breakpoint", place(14));
    assert_contains(&answer, &["Zatrzymanie 1"]);
    client.call_ok("continue", json!({}));
    client.call_ok("wait", json!({}));
    client.call_ok("continue", json!({}));
    running.go();
    std::thread::sleep(Duration::from_millis(1800));
    let late = client.call("variables", json!({})).unwrap_err();
    assert_contains(&late, &["Program działa", "sam ruszył"]);
    // Asking for the state also counts and brings the breakpoints back.
    running.go();
    std::thread::sleep(Duration::from_millis(1800));
    let status = client.call_ok("status", json!({}));
    assert_contains(&status, &["został wznowiony", "Breakpointy znów działają"]);
    client.call_ok("wait", json!({ "seconds": 0 }));
    running.go();
    assert_contains(&client.call_ok("wait", json!({})), &["Zatrzymanie 5"]);
    client.leave();
}

/// The program shows its own message and goes on, and only then somebody asks.
#[test]
fn tells_where_a_handled_exception_came_from() {
    let exe = copy_sample("raising.exe");
    let mut running = Running::in_mode(&exe, "raise");
    let mut client = Client::new(&exe, &[]);
    client.call_ok("attach", json!({}));
    running.go();
    let known = [
        "Ostatnie wyjątki, od najnowszego (1 z 1 w tej sesji)",
        "ESampleError: Wrong sum",
        "Sample.TSample.Fail, Sample.pas:41, wątek ",
    ];
    let started = Instant::now();
    let mut status = client.call_ok("status", json!({}));
    while !status.contains("Ostatnie wyjątki") {
        assert!(started.elapsed() < Duration::from_secs(20), "{status}");
        status = client.call_ok("status", json!({}));
    }
    assert_contains(&status, &["Program działa", "Zatrzymania: 0"]);
    assert_contains(&status, &known);
    // The answer explains how to see the variables next time.
    let wanted = json!({ "stop_on_exception": true });
    let refused = client.call("continue", wanted.clone()).unwrap_err();
    assert_contains(&refused, &["najpierw wywołaj pause"]);
    client.call_ok("pause", json!({}));
    client.call_ok("continue", wanted);
    running.go();
    let stop = client.call_ok("wait", json!({}));
    let expected = ["na wyjątku ESampleError: Sample.TSample.Fail", "(2 z 2"];
    assert_contains(&stop, &expected);
    let shown = client.call_ok("variables", json!({}));
    assert_contains(&shown, &["Sample.pas:41", "Reason = 5"]);
    client.leave();
    running.go();
    drop(running.0.stdin.take());
    assert_eq!(running.finish(), Some(7));
}

#[test]
fn an_unhandled_exception_is_shown_before_the_program_ends() {
    let exe = copy_sample("crashing.exe");
    let mut running = Running::in_mode(&exe, "crash");
    let mut client = Client::new(&exe, &[]);
    client.call_ok("attach", json!({}));
    running.go();
    let stop = client.call_ok("wait", json!({}));
    assert_contains(&stop, &["nie obsłużył", "nieobsłużony", "Sample.pas:41"]);
    client.call_ok("continue", json!({}));
    let end = client.call_ok("wait", json!({}));
    assert_contains(&end, &["zakończył się", "ESampleError"]);
}

#[test]
fn a_pause_lasts_only_while_somebody_asks() {
    let exe = copy_sample("paused.exe");
    let mut running = Running::new(&exe);
    let mut client = Client::new(&exe, &["--unattended-seconds", "1"]);
    let early = client.call("pause", json!({})).unwrap_err();
    assert_contains(&early, &["Nie ma sesji"]);
    client.call_ok("attach", json!({}));
    let paused = client.call_ok("pause", json!({}));
    let expected = [
        "Zatrzymanie 1 na pauzie",
        "Windows lub inna biblioteka DLL",
        "Inne wątki bez naszego kodu: ",
        "przez 1,0 s nikt",
    ];
    assert_contains(&paused, &expected);
    std::thread::sleep(Duration::from_millis(1800));
    let missed = client.call_ok("wait", json!({}));
    assert_contains(&missed, &["został wznowiony", "Program działa"]);
    // Now somebody asks in time.
    client.call_ok("pause", json!({}));
    let again = client.call_ok("pause", json!({}));
    assert_contains(&again, &["Zatrzymanie 2 na pauzie"]);
    assert!(!again.contains("nikt o nic nie zapyta"), "{again}");
    std::thread::sleep(Duration::from_millis(1800));
    let unknown = client.call("stack", json!({ "thread": 1 })).unwrap_err();
    assert_contains(&unknown, &["Teraz są: ", "Zatrzymanie 2 na pauzie"]);
    client.call_ok("stack", json!({}));
    // A client that leaves now must not leave the program standing.
    client.leave();
    running.go();
    drop(running.0.stdin.take());
    assert_eq!(running.finish(), Some(7));
}

#[test]
fn nothing_can_be_paused_after_the_end() {
    let exe = copy_sample("over.exe");
    let mut client = Client::new(&exe, &[]);
    client.call_ok("start", json!({}));
    let start = client.call_ok("pause", json!({}));
    assert_contains(&start, &["stoi przed pierwszą instrukcją"]);
    client.call_ok("end", json!({}));
    for tool in ["pause", "stack"] {
        let refused = client.call(tool, json!({})).unwrap_err();
        assert_contains(&refused, &["Sesja jest zakończona"]);
    }
}

#[test]
fn a_client_that_disappears_leaves_an_attached_program_alone() {
    let exe = copy_sample("abandoned.exe");
    let mut running = Running::new(&exe);
    let mut client = Client::new(&exe, &[]);
    client.call_ok("attach", json!({}));
    client.call_ok(
        "set_breakpoint",
        json!({ "file": "Sample.pas", "line": 12 }),
    );
    running.go();
    client.call_ok("wait", json!({}));
    client.leave();
    running.go();
    assert_eq!(running.finish(), Some(7));
}

#[test]
fn wait_can_be_cancelled_and_does_not_block_other_requests() {
    let exe = copy_sample("cancel.exe");
    let running = Running::new(&exe);
    let mut client = Client::new(&exe, &[]);
    client.call_ok("attach", json!({}));
    let wait = json!({ "name": "wait", "arguments": { "seconds": 30 } });
    client.send(&json!({ "jsonrpc": "2.0", "id": 900, "method": "tools/call", "params": wait }));
    assert_contains(&client.call_ok("status", json!({})), &["Program działa"]);
    assert!(client.call("wait", json!({})).is_err(), "one at a time");
    let cancelled = json!({ "requestId": 900 });
    client.send(&json!({
        "jsonrpc": "2.0", "method": "notifications/cancelled", "params": cancelled
    }));
    let answer = client.call_ok("wait", json!({ "seconds": 0 }));
    assert_eq!(answer, "Program działa.");
    drop(running);
}

/// Browser engines start helpers from the file of the main program.
#[test]
fn helper_processes_are_told_apart() {
    let exe = copy_sample("helper.exe");
    let mut running = Running::in_mode(&exe, "helper");
    let main = running.0.id();
    let mut client = Client::new(&exe, &[]);
    let list = client.call("attach", json!({})).unwrap_err();
    assert_contains(&list, &[&format!("uruchomiony przez {main}")]);
    let main_line = list
        .lines()
        .find(|line| line.contains(&format!("  {main}:")));
    assert!(!main_line.unwrap().contains("pomocniczy"), "{list}");
    client.call_ok("attach", json!({ "process_id": main }));
    client.call_ok("end", json!({}));
    assert_eq!(running.finish(), Some(7));
}

#[test]
fn explains_refusals() {
    let mut client = Client::new(sample_exe(), &[]);
    for tool in ["continue", "wait", "stack", "variables", "end"] {
        let refusal = client.call(tool, json!({})).unwrap_err();
        assert_contains(&refusal, &["Nie ma sesji"]);
    }
    let other = client.call("start", json!({ "program": "other.exe" }));
    assert_contains(&other.unwrap_err(), &["Dostępne: sample.exe"]);
    client.call_ok("start", json!({}));
    let again = client.call("start", json!({})).unwrap_err();
    assert_contains(&again, &["Sesja już trwa"]);
    let mut set = |file, line| {
        let place = json!({ "file": file, "line": line });
        client.call("set_breakpoint", place).unwrap_err()
    };
    assert_contains(
        &set("Sample.pas", 13),
        &["12 (Sample.TSample.Compute) i 14 (Sample.TSample.Compute)."],
    );
    assert_contains(&set("Other.pas", 1), &["takim pliku", "Program stoi"]);
    let mut other = Client::new(sample_exe(), &[]);
    let own = json!({ "process_id": std::process::id() });
    let refusal = other.call("attach", own).unwrap_err();
    assert_contains(&refusal, &["to mcp-", "nie sample.exe"]);
    let nobody = other
        .call("attach", json!({ "process_id": 3 }))
        .unwrap_err();
    assert_contains(&nobody, &["Proces 3 nie działa"]);
}

#[test]
fn warns_about_sources_newer_than_the_program() {
    let folder = sample_exe().with_file_name("sources");
    std::fs::create_dir_all(&folder).unwrap();
    // The program may have been built a moment ago.
    let source = std::fs::File::create(folder.join("SAMPLE.PAS")).unwrap();
    let later = SystemTime::now() + Duration::from_secs(60);
    source.set_modified(later).unwrap();
    let mut client = Client::new(sample_exe(), &["--sources", folder.to_str().unwrap()]);
    client.call_ok("start", json!({}));
    let place = json!({ "file": "Sample.pas", "line": 12 });
    let answer = client.call_ok("set_breakpoint", place.clone());
    assert_contains(&answer, &["po kompilacji programu"]);
    let mut unsure = Client::new(sample_exe(), &[]);
    unsure.call_ok("start", json!({}));
    let answer = unsure.call_ok("set_breakpoint", place);
    assert_contains(&answer, &["Nie sprawdzono"]);
}

/// tools/check_click.py checks the window that a person opens.
#[test]
fn without_arguments_a_client_gets_an_error_at_once() {
    let mut server = Command::new(env!("CARGO_BIN_EXE_delphi-debugger"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It stays open, so waiting for Enter would never end.
    let _input = server.stdin.take();
    let end = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = server.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > end {
            let _ = server.kill();
            panic!("it waits");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(2));
    let output = server.wait_with_output().unwrap();
    let problem = String::from_utf8(output.stderr).unwrap();
    assert_contains(&problem, &["Podaj co najmniej jeden --program.", "Użycie:"]);
    assert!(output.stdout.is_empty());
}

#[test]
fn check_exe_reports_numbers_without_names() {
    let check = |path: &Path| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_delphi-debugger"));
        let output = command.arg("check-exe").arg(path).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let report = check(sample_exe());
    let expected = [
        "Informacje TD32: tak",
        "Linie: 35",
        "Zakresy rejestrów: 0",
        "Ślady optymalizacji: nie",
        "Pakiety BPL: nie",
    ];
    assert_contains(&report, &expected);
    assert!(!report.to_lowercase().contains("sample"), "{report}");
    let lost = check(&sample_exe_with("lost-check", |info| info.lose_line(12)));
    let expected = [
        "Informacje TD32: tak, do użycia, pominięte wpisy linii: 1",
        "Linie: 34",
        "Pominięte miejsca TD32: 1. pozycja ",
    ];
    assert_contains(&lost, &expected);
    assert!(!lost.contains("nie do odczytania"), "{lost}");
    let own = check(Path::new(env!("CARGO_BIN_EXE_delphi-debugger")));
    assert_contains(&own, &["to nie jest program Win32"]);
}

const LOST_IN_UNIT: &str = "(numer linii niepewny, 1 wpisu linii w module nie da się odczytać)";

/// The end of a unit, written as a line of a library, as in a real program.
#[test]
fn a_lost_end_of_a_unit_only_marks_line_numbers() {
    let exe = sample_exe_with("lost-end", |info| {
        info.next_file("Library.pas");
        info.line(2, 0x0100_0000, 901);
    });
    let mut client = Client::new(&exe, &[]);
    client.call_ok("start", json!({}));
    let mut set = |file, line| client.call("set_breakpoint", json!({ "file": file, "line": line }));
    assert_eq!(
        set("Library.pas", 901).unwrap_err().lines().next(),
        Some(
            "Program ma w tej linii kod, którego adresu nie da się odczytać. W tym pliku nie ma \
             linii, na której można ustawić breakpoint."
        )
    );
    assert!(!set("Sample.pas", 12).unwrap().contains("odczytać"));
    client.call_ok("continue", json!({}));
    let stop = client.call_ok("wait", json!({}));
    let place = format!("Sample.TSample.Compute, Sample.pas:12 {LOST_IN_UNIT}");
    assert_contains(&stop, &[&place]);
    assert_contains(&client.call_ok("stack", json!({})), &[&place]);
    let shown = client.call_ok("variables", json!({}));
    assert_contains(&shown, &[&place, "Doubled = 42"]);
    let status = client.call_ok("status", json!({}));
    let (_, report) = status.split_once("Do raportu").unwrap();
    let lost = "Pominięte miejsca TD32: 1. pozycja ";
    assert_contains(report, &[lost, "tabela linii", "Wartości nieznane: "]);
    assert!(!report.contains("Library"), "{report}");
    client.call_ok("end", json!({}));
}

/// The code of line 12 looks like line 11, and nobody would notice.
#[test]
fn a_lost_line_inside_a_procedure_is_told_everywhere() {
    let exe = sample_exe_with("lost-line", |info| info.lose_line(12));
    let mut client = Client::new(&exe, &[]);
    client.call_ok("start", json!({}));
    let place = |line| json!({ "file": "Sample.pas", "line": line });
    let lost = client.call("set_breakpoint", place(12)).unwrap_err();
    assert_eq!(
        lost.lines().next(),
        Some(
            "Program ma w tej linii kod, którego adresu nie da się odczytać. Najbliższe linie, na \
             których można ustawić breakpoint: 11 (Sample.TSample.Compute) i 14 \
             (Sample.TSample.Compute)."
        )
    );
    let moved = client.call_ok("set_breakpoint", place(10));
    assert_contains(&moved, &[&format!("stanie w linii 11 {LOST_IN_UNIT}")]);
    client.call_ok("continue", json!({}));
    let stop = client.call_ok("wait", json!({}));
    assert_contains(&stop, &[&format!("Sample.pas:11 {LOST_IN_UNIT}")]);
    let step = client.call_ok("step", json!({}));
    assert_contains(&step, &[&format!("Sample.pas:14 {LOST_IN_UNIT}")]);
    client.call_ok("end", json!({}));
}

fn stand_at(client: &mut Client, sample: &mut Running, line: u32) {
    client.call_ok("attach", json!({ "process_id": sample.0.id() }));
    let place = json!({ "file": "Sample.pas", "line": line });
    client.call_ok("set_breakpoint", place);
    sample.go();
    let stop = client.call_ok("wait", json!({}));
    assert_contains(&stop, &["na breakpoincie 1"]);
    client.call_ok("remove_breakpoint", json!({ "id": 1 }));
}

#[test]
fn a_step_answers_with_the_place_it_ends_at() {
    let mut sample = Running::new(sample_exe());
    let mut client = Client::new(sample_exe(), &[]);
    stand_at(&mut client, &mut sample, 31);
    let into = client.call_ok("step", json!({ "how": "into" }));
    assert_contains(
        &into,
        &["po kroku", "Sample.pas:32", "tylko procedury bez źródeł"],
    );
    assert!(!into.contains("w środek"), "{into}");
    let started = Instant::now();
    let over = client.call_ok("step", json!({}));
    assert!(started.elapsed() < Duration::from_secs(3), "it waited");
    assert_contains(&over, &["Krok jest zakończony, program działa dalej"]);
    // The program runs, so the next one is refused with a reason.
    let refused = client.call("step", json!({})).unwrap_err();
    assert_contains(&refused, &["krok są dostępne po zatrzymaniu"]);
    client.leave();
    drop(sample.0.stdin.take());
    assert_eq!(sample.finish(), Some(7));
}

/// The line waits in Windows, and the agent has to click there.
#[test]
fn a_long_step_answers_after_five_seconds_and_goes_on() {
    let mut sample = Running::in_mode(sample_exe(), "storm-rest");
    let mut client = Client::new(sample_exe(), &["--unattended-seconds", "1"]);
    stand_at(&mut client, &mut sample, 61);
    let started = Instant::now();
    let step = client.call_ok("step", json!({}));
    let took = started.elapsed();
    assert!((4..8).contains(&took.as_secs()), "{took:?}");
    assert_contains(
        &step,
        &[
            "Krok trwa, program działa. Wywołaj wait",
            "Wyjątki podczas kroku",
            "ESampleError",
        ],
    );
    let wait = client.call_ok("wait", json!({ "seconds": 0 }));
    assert!(!wait.contains("Od zatrzymania"), "{wait}");
    for (tool, part) in [("continue", "już działa"), ("step", "po zatrzymaniu")] {
        assert_contains(&client.call(tool, json!({})).unwrap_err(), &[part]);
    }
    sample.go();
    let end = client.call_ok("wait", json!({}));
    assert_contains(
        &end,
        &[
            "po kroku",
            "Sample.pas:62",
            "w środek linii 62",
            "Od zatrzymania",
        ],
    );
    client.leave();
    drop(sample.0.stdin.take());
    assert_eq!(sample.finish(), Some(7));
}

#[test]
fn steps_only_from_a_known_line() {
    let mut client = Client::new(sample_exe(), &[]);
    let refused = client.call("step", json!({})).unwrap_err();
    assert_contains(&refused, &["Nie ma sesji"]);
    let mut sample = Running::in_mode(sample_exe(), "rest");
    client.call_ok("attach", json!({ "process_id": sample.0.id() }));
    client.call_ok("pause", json!({}));
    let refused = client.call("step", json!({ "how": "out" })).unwrap_err();
    assert_contains(&refused, &["Krok zaczyna się tylko od", "na pauzie"]);
    client.call_ok("end", json!({}));
    let refused = client.call("step", json!({})).unwrap_err();
    assert_contains(&refused, &["Sesja jest zakończona"]);
    client.leave();
    drop(sample.0.stdin.take());
    assert_eq!(sample.finish(), Some(7));
}

/// All procedures of the sample that a step can change.
fn read_code(sample: &Running) -> Vec<u8> {
    let symbols = Symbols::read(std::fs::read(sample_exe()).unwrap()).unwrap();
    let place = symbols.find_line("Sample.pas", 11).unwrap()[0].at;
    let mut program = WindowsProgram::attach(sample.0.id(), symbols.identity()).unwrap();
    let mut code = vec![0; 0x200];
    let at = Address(program.base().0 + place.0);
    program.read(at, &mut code).unwrap();
    program.detach().unwrap();
    code
}

/// Neither may wait for the end of the step.
#[test]
fn a_running_step_can_be_paused_ended_and_left() {
    // In a call that waits, and in a loop inside one line.
    let lines = [("rest", 61), ("spin-wait", 71)];
    let ways = ["pause", "end", "leave"].map(|way| lines.map(|line| (way, line)));
    for (way, (mode, line)) in ways.into_iter().flatten() {
        let mut sample = Running::in_mode(sample_exe(), mode);
        let before = read_code(&sample);
        let mut client = Client::new(sample_exe(), &[]);
        stand_at(&mut client, &mut sample, line);
        // Nobody waits for the answer to the step.
        let params = json!({ "name": "step", "arguments": {} });
        client.send(
            &json!({ "jsonrpc": "2.0", "id": 900, "method": "tools/call", "params": params }),
        );
        std::thread::sleep(Duration::from_millis(200));
        if way != "leave" {
            let params = json!({ "name": way, "arguments": {} });
            client.send(
                &json!({ "jsonrpc": "2.0", "id": 901, "method": "tools/call", "params": params }),
            );
            let mut answers = [client.receive(), client.receive()];
            answers.sort_by_key(|answer| answer["id"].as_u64());
            let part = if way == "pause" {
                "na pauzie"
            } else {
                "jest odłączony"
            };
            for answer in &answers {
                assert_contains(&answer.to_string(), &[part]);
            }
        }
        client.leave();
        assert_eq!(read_code(&sample), before, "{way} {mode}");
        sample.go();
        drop(sample.0.stdin.take());
        assert_eq!(sample.finish(), Some(7), "{way} {mode}");
    }
}

#[test]
fn a_program_that_ends_during_a_step_is_an_ordinary_answer() {
    let mut sample = Running::in_mode(sample_exe(), "rest");
    let mut client = Client::new(sample_exe(), &[]);
    stand_at(&mut client, &mut sample, 61);
    let id = sample.0.id();
    let killer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &id.to_string()])
            .output();
    });
    let end = client.call_ok("step", json!({}));
    assert_contains(&end, &["Program zakończył się z kodem 1"]);
    killer.join().unwrap();
    client.leave();
}

/// A test that starts the debugger in its own way gets this folder from Cargo.
#[test]
fn no_test_can_write_to_the_folder_of_the_developer() {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap();
    assert!(folder.starts_with(target), "{}", folder.display());
}

/// A program whose unit has a variable of a type that cannot be shown.
fn sample_with_event(name: &str) -> PathBuf {
    sample_exe_with(name, |info| {
        // The beginning of an event. Only its kind is read.
        let event = info.other_type(0x34);
        info.type_of_unit("TNoticeEvent", event);
        info.global("@Sample@OnNotice", 1, 0, event);
    })
}

/// Stands at line 12.
fn stop_in(exe: &Path, folder: &Path) -> Client {
    let mut client = Client::in_folder(exe, &[], folder);
    client.call_ok("start", json!({}));
    let place = json!({ "file": "Sample.pas", "line": 12 });
    client.call_ok("set_breakpoint", place);
    client.call_ok("continue", json!({}));
    client.call_ok("wait", json!({}));
    client
}

#[test]
fn a_gap_is_written_once_before_its_answer_and_without_values() {
    let (exe, folder) = (sample_with_event("gaps"), own_folder());
    let mut client = stop_in(&exe, &folder);
    assert!(!folder.join(GAPS).exists());
    let status = client.call_ok("status", json!({}));
    client.call_ok("variables", json!({}));
    client.call_ok("variables", json!({}));
    let mut ask = |name: &str| client.call("variables", json!({ "name": name }));
    ask("onnotice").unwrap();
    ask("OnNotice").unwrap();
    ask("Self.Discount").unwrap_err();
    ask("Amuont").unwrap_err();
    // Whoever writes an expression may write a value in it.
    ask("Count = 77123").unwrap_err();
    ask("Doubled[77123]").unwrap_err();
    // It gets no time to finish anything.
    client.server.kill().unwrap();
    let place = "Sample.TSample.Compute\tSample.pas\t12";
    let event = "TNoticeEvent\t0x0034 zdarzenie\ttyp nieobsługiwany";
    let expected = [
        format!("variables\t\t{place}\tOnNotice\t\t{event}"),
        format!("variables\tonnotice\t{place}\tOnNotice\t\t{event}"),
        format!(
            "variables\tSelf.Discount\t{place}\tDiscount\tTDerivedSample\t\t\t\
             nie ma takiej nazwy, klasa ma nieznane pola albo to literówka"
        ),
    ];
    let rows = client.read_gaps();
    assert_eq!(rows[..3], expected, "{rows:#?}");
    assert_eq!(rows.len(), 4, "{rows:#?}");
    assert!(rows[3].contains("\tAmuont\t"), "{rows:#?}");
    let text = std::fs::read_to_string(folder.join(GAPS)).unwrap();
    for value in ["77123", "42", "8.5", "1.5", "$"] {
        assert!(!text.contains(value), "{value} in:\n{text}");
    }
    // The agent learns nothing about the file.
    assert!(!status.contains("braki"), "{status}");
}

#[test]
fn two_debuggers_add_to_one_file() {
    let (exe, folder) = (sample_with_event("two-gaps"), own_folder());
    let mut clients = [stop_in(&exe, &folder), stop_in(&exe, &folder)];
    for client in &mut clients {
        client.call_ok("variables", json!({}));
    }
    assert_eq!(clients[0].read_gaps().len(), 2);
    let text = std::fs::read_to_string(folder.join(GAPS)).unwrap();
    assert_eq!(text.matches("czas_utc").count(), 1, "{text}");
}

/// The folder cannot be made, because a file has its name.
#[test]
fn a_refused_write_changes_no_answer() {
    let exe = sample_with_event("no-gaps");
    let [good, bad] = [own_folder(), own_folder()];
    std::fs::write(bad.join("delphi-debugger"), "").unwrap();
    let [good, bad] = [good, bad].map(|folder| {
        let mut client = stop_in(&exe, &folder);
        let shown = client.call_ok("variables", json!({ "name": "OnNotice" }));
        let stack = client.call_ok("stack", json!({}));
        client.call_ok("continue", json!({}));
        (shown, stack, client.call_ok("end", json!({})))
    });
    assert_eq!(good.0, bad.0);
    assert_eq!(good.1, bad.1);
    assert_contains(&bad.2, &["Program zakończył się"]);
}

#[test]
fn a_lost_line_and_a_refused_step_are_gaps() {
    let exe = sample_exe_with("lost-gap", |info| info.lose_line(12));
    let mut sample = Running::in_mode(&exe, "go");
    let mut client = Client::new(&exe, &[]);
    client.call_ok("attach", json!({ "process_id": sample.0.id() }));
    let place = json!({ "file": "C:\\Users\\Nobody\\Sample.pas", "line": 12 });
    client.call("set_breakpoint", place).unwrap_err();
    client.call_ok("pause", json!({}));
    client.call("step", json!({})).unwrap_err();
    let rows = client.read_gaps();
    let lost = "linia, której adresu nie da się odczytać";
    let lost = format!("set_breakpoint\t\t\tSample.pas\t12\t12\t\t\t\t{lost}");
    assert_eq!(rows[0], lost);
    assert!(rows[1].starts_with("step\t"), "{rows:#?}");
    assert!(rows[1].ends_with("krok po pauzie lub wyjątku"), "{rows:#?}");
    client.call_ok("end", json!({}));
    sample.go();
    sample.finish();
}
