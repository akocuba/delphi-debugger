//! Kills the client, the debugger or a whole tree of processes, without any
//! word to the debugger. Needs the built sample.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use fixtures::{sample_client, sample_exe};
use process::WindowsProgram;
use serde_json::{Value, json};
use session::{Address, Debuggee, Memory, Symbols};

const WARNING: &str = "Windows może zamknąć razem z nim debugger";
const LIMIT: Duration = Duration::from_secs(30);

/// A client that keeps the debugger in a job, like those built on Node.
struct Client {
    process: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    /// The only process of the debugger that the client knows.
    launcher: u32,
    /// Whether the client itself is in a job, for example the one of Cargo. The
    /// debugger cannot leave that one.
    is_in_job: bool,
    debugger: PathBuf,
}

impl Client {
    /// The debugger gets a file name of its own, so that its processes can be
    /// found.
    fn new(kind: &str, name: &str, program: &Path) -> Self {
        let debugger = sample_exe().with_file_name(format!("debugger-{name}.exe"));
        std::fs::copy(env!("CARGO_BIN_EXE_delphi-debugger"), &debugger).unwrap();
        let mut process = Command::new(sample_client())
            .arg(kind)
            .arg(&debugger)
            .arg("--program")
            .arg(program)
            .env(
                "LOCALAPPDATA",
                Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("user-{name}")),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut first = String::new();
        let errors = process.stderr.take().unwrap();
        BufReader::new(errors).read_line(&mut first).unwrap();
        let (launcher, is_in_job) = first.trim().split_once(' ').unwrap();
        let mut client = Self {
            input: process.stdin.take(),
            output: BufReader::new(process.stdout.take().unwrap()),
            launcher: launcher.parse().unwrap(),
            is_in_job: is_in_job.parse().unwrap(),
            process,
            debugger,
        };
        client.ask("initialize", &json!({ "protocolVersion": "2025-06-18" }));
        client
    }

    fn send(&mut self, method: &str, params: &Value) {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn ask(&mut self, method: &str, params: &Value) -> Value {
        self.send(method, params);
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn call(&mut self, tool: &str, arguments: Value) -> String {
        let params = json!({ "name": tool, "arguments": arguments });
        let result = &self.ask("tools/call", &params)["result"];
        assert_eq!(result["isError"], false, "{result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }

    fn kill(&mut self, way: Way) {
        match way {
            // Windows closes the pipes of a process that ends.
            Way::Client => {
                self.process.kill().unwrap();
                self.input = None;
            }
            Way::ClientTree => {
                kill(self.process.id(), true);
                self.input = None;
            }
            // The client itself goes on, so the input stays open.
            Way::Debugger => kill(self.launcher, false),
            Way::DebuggerTree => kill(self.launcher, true),
        }
    }

    /// Every process of the debugger holds the output.
    fn wait_until_nothing_is_left(self) {
        let Self {
            mut output,
            debugger,
            input: _input,
            ..
        } = self;
        let (sender, end) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = output.read_to_string(&mut String::new());
            let _ = sender.send(());
        });
        end.recv_timeout(LIMIT).unwrap();
        // The pipes are closed a moment before the process ends.
        wait_until_gone(&debugger);
    }
}

#[derive(Clone, Copy, Debug)]
enum Way {
    Client,
    ClientTree,
    Debugger,
    DebuggerTree,
}

const WAYS: [Way; 4] = [
    Way::Client,
    Way::ClientTree,
    Way::Debugger,
    Way::DebuggerTree,
];

fn kill(process: u32, with_descendants: bool) {
    let mut command = Command::new("taskkill");
    command.args(["/F", "/PID", &process.to_string()]);
    if with_descendants {
        command.arg("/T");
    }
    let output = command.output().unwrap();
    let problem = String::from_utf8_lossy(&output.stderr);
    // A descendant may end by itself before its turn comes, which is an error too.
    let is_done = output.status.success() || with_descendants;
    assert!(is_done, "{problem}");
}

/// Windows does not delete the file of a process, not even of one that is just
/// ending.
fn wait_until_gone(exe: &Path) {
    let started = Instant::now();
    while let Err(error) = std::fs::remove_file(exe) {
        let left = find(exe);
        assert!(
            started.elapsed() < LIMIT,
            "{} {left:?} {error}",
            exe.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn find(exe: &Path) -> Vec<u32> {
    let name = exe.file_name().unwrap().to_string_lossy();
    let found = process::find(&name).unwrap();
    // Other runs of the tests have programs with the same name.
    let own = found.iter().filter(|process| {
        let path = process.path.as_deref();
        // Windows tells no path of a process that is just ending.
        path.is_some_and(|path| path == exe)
    });
    own.map(|process| process.id).collect()
}

/// The sample running on its own.
struct Running(Child);

impl Running {
    fn new() -> Self {
        let mut child = Command::new(sample_exe())
            .arg("rest")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let mut ready = String::new();
        BufReader::new(output).read_line(&mut ready).unwrap();
        Self(child)
    }

    fn go(&mut self) {
        writeln!(self.0.stdin.as_mut().unwrap(), "go").unwrap();
    }

    /// Attaches once more to read the code that breakpoints change.
    fn read_code(&self) -> Vec<u8> {
        let symbols = Symbols::read(std::fs::read(sample_exe()).unwrap()).unwrap();
        let place = symbols.find_line("Sample.pas", 11).unwrap()[0].at;
        let mut program = WindowsProgram::attach(self.0.id(), symbols.identity()).unwrap();
        let mut code = vec![0; 0x200];
        let at = Address(program.base().0 + place.0);
        program.read(at, &mut code).unwrap();
        program.detach().unwrap();
        code
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn check_survival(state: &str, prepare: impl Fn(&mut Client, &mut Running)) {
    check_survival_in("free", state, prepare);
}

fn check_survival_in(kind: &str, state: &str, prepare: impl Fn(&mut Client, &mut Running)) {
    for way in WAYS {
        let mut sample = Running::new();
        let before = sample.read_code();
        let mut client = Client::new(kind, state, sample_exe());
        let answer = client.call("attach", json!({ "process_id": sample.0.id() }));
        assert_eq!(answer.contains(WARNING), client.is_in_job, "{answer}");
        prepare(&mut client, &mut sample);
        client.kill(way);
        client.wait_until_nothing_is_left();
        assert_eq!(sample.0.try_wait().unwrap(), None, "{state} {way:?}");
        assert_eq!(sample.read_code(), before, "{state} {way:?}");
        // The changed places run once more.
        sample.go();
        sample.go();
        drop(sample.0.stdin.take());
        assert_eq!(sample.0.wait().unwrap().code(), Some(7), "{state} {way:?}");
    }
}

fn set_breakpoint(client: &mut Client) {
    let place = json!({ "file": "Sample.pas", "line": 61 });
    client.call("set_breakpoint", place);
}

fn stop(client: &mut Client, sample: &mut Running) {
    set_breakpoint(client);
    sample.go();
    let answer = client.call("wait", json!({}));
    assert!(answer.contains("Sample.pas:61"), "{answer}");
}

#[test]
fn an_attached_program_survives() {
    check_survival("attached", |_, _| {});
}

#[test]
fn a_debugger_asks_to_leave_the_job() {
    check_survival_in("asked", "asked", |_, _| {});
}

#[test]
fn a_program_with_a_breakpoint_survives() {
    check_survival("breakpoint", |client, _| set_breakpoint(client));
}

#[test]
fn a_program_at_a_breakpoint_survives() {
    check_survival("stopped", stop);
}

#[test]
fn a_paused_program_survives() {
    check_survival("paused", |client, _| {
        client.call("pause", json!({}));
    });
}

#[test]
fn a_program_in_a_step_survives() {
    check_survival("step", |client, sample| {
        stop(client, sample);
        // The line waits for input, so the step lasts.
        client.send("tools/call", &json!({ "name": "step", "arguments": {} }));
        std::thread::sleep(Duration::from_millis(200));
    });
}

#[test]
fn a_launched_program_is_closed() {
    for (way, has_run) in WAYS.into_iter().flat_map(|way| [(way, false), (way, true)]) {
        let program = sample_exe().with_file_name("launched-by-killed.exe");
        std::fs::copy(sample_exe(), &program).unwrap();
        let mut client = Client::new("free", "launched", &program);
        client.call("start", json!({}));
        if has_run {
            let place = json!({ "file": "Sample.pas", "line": 11 });
            client.call("set_breakpoint", place);
            client.call("continue", json!({}));
            let answer = client.call("wait", json!({}));
            assert!(answer.contains("Sample.pas:11"), "{answer}");
        }
        assert_eq!(find(&program).len(), 1);
        client.kill(way);
        client.wait_until_nothing_is_left();
        wait_until_gone(&program);
    }
}

/// Traps would stay in the program otherwise.
#[test]
fn a_program_ends_with_a_debugger_that_is_killed_itself() {
    let mut sample = Running::new();
    let mut client = Client::new("free", "worker", sample_exe());
    client.call("attach", json!({ "process_id": sample.0.id() }));
    set_breakpoint(&mut client);
    let mut workers = find(&client.debugger);
    workers.retain(|id| *id != client.launcher);
    assert_eq!(workers.len(), 1, "the helper has ended");
    kill(workers[0], false);
    client.wait_until_nothing_is_left();
    assert_ne!(sample.0.wait().unwrap().code(), Some(7));
}

#[test]
fn a_debugger_that_cannot_leave_the_job_says_so() {
    for kind in ["locked", "nested", "alone"] {
        let mut sample = Running::new();
        let mut client = Client::new(kind, kind, sample_exe());
        let answer = client.call("attach", json!({ "process_id": sample.0.id() }));
        assert!(answer.contains(WARNING), "{kind} {answer}");
        let processes = find(&client.debugger).len();
        assert_eq!(processes, if kind == "alone" { 1 } else { 2 }, "{kind}");
        assert!(client.call("end", json!({})).contains("jest odłączony"));
        client.kill(Way::Client);
        client.wait_until_nothing_is_left();
        drop(sample.0.stdin.take());
        assert_eq!(sample.0.wait().unwrap().code(), Some(7), "{kind}");
    }
}

/// The client is gone, so nobody needs what it wanted.
#[test]
fn requests_that_still_wait_are_dropped() {
    let mut sample = Running::new();
    let mut client = Client::new("free", "queue", sample_exe());
    client.call("attach", json!({ "process_id": sample.0.id() }));
    client.call("pause", json!({}));
    // They take much longer than killing the debugger.
    for _ in 0..5000 {
        client.send("tools/call", &json!({ "name": "stack", "arguments": {} }));
    }
    let close = json!({ "name": "end", "arguments": { "how": "close" } });
    client.send("tools/call", &close);
    client.kill(Way::Debugger);
    client.wait_until_nothing_is_left();
    drop(sample.0.stdin.take());
    assert_eq!(sample.0.wait().unwrap().code(), Some(7));
}
