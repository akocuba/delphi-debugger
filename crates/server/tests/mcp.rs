//! Talks to the built server like an MCP client. Needs the built sample.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use fixtures::sample_exe;
use serde_json::{Value, json};

struct Client {
    server: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    next_id: u32,
}

impl Client {
    fn new(exe: &Path, options: &[&str]) -> Self {
        let mut server = Command::new(env!("CARGO_BIN_EXE_delphi-debugger"))
            .arg("--program")
            .arg(exe)
            .args(options)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut client = Self {
            input: server.stdin.take(),
            output: BufReader::new(server.stdout.take().unwrap()),
            server,
            next_id: 1,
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
    assert_contains(&set("Sample.pas", 13), &["12 i 14"]);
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
    std::fs::write(folder.join("SAMPLE.PAS"), "").unwrap();
    let mut client = Client::new(sample_exe(), &["--sources", folder.to_str().unwrap()]);
    client.call_ok("start", json!({}));
    let place = json!({ "file": "Sample.pas", "line": 12 });
    let answer = client.call_ok("set_breakpoint", place.clone());
    assert_contains(&answer, &["jest nowszy"]);
    let mut unsure = Client::new(sample_exe(), &[]);
    unsure.call_ok("start", json!({}));
    let answer = unsure.call_ok("set_breakpoint", place);
    assert_contains(&answer, &["Nie sprawdzono"]);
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
        "Linie: 7",
        "Ślady optymalizacji: nie",
        "Pakiety BPL: nie",
    ];
    assert_contains(&report, &expected);
    assert!(!report.to_lowercase().contains("sample"), "{report}");
    let own = check(Path::new(env!("CARGO_BIN_EXE_delphi-debugger")));
    assert_contains(&own, &["to nie jest program Win32"]);
}
