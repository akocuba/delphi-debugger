//! What the agent learns and what the program does when Windows refuses.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use fixtures::{SAMPLE_FILE, SampleLines, sample_exe};
use process::faults::{Call, plan};
use serde_json::json;
use session::{Address, Debuggee, Memory, Symbols};

use super::*;

const LIMIT: Duration = Duration::from_millis(300);

/// A running sample with a debugger attached.
struct Scene {
    server: Server,
    sample: Child,
    /// What the sample writes after it is ready.
    lines: Receiver<String>,
}

impl Scene {
    fn new() -> Self {
        Self::at("go", SampleLines::DOUBLE_COUNT)
    }

    fn at(mode: &str, line: u16) -> Self {
        let mut sample = Command::new(sample_exe())
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = sample.stdout.take().unwrap();
        let mut output = BufReader::new(output);
        let mut ready = String::new();
        output.read_line(&mut ready).unwrap();
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            let mut lines = output.lines().map_while(Result::ok);
            lines.all(|line| sender.send(line).is_ok())
        });
        let mut server = Server::new(
            Options {
                programs: vec![sample_exe().to_owned()],
                sources: None,
                unattended: LIMIT,
            },
            true,
        );
        let attach = json!({ "process_id": sample.id() });
        server.call(&json!(1), "attach", &attach).unwrap();
        let line = json!({ "file": SAMPLE_FILE, "line": line });
        server.call(&json!(2), "set_breakpoint", &line).unwrap();
        Self {
            server,
            sample,
            lines,
        }
    }

    fn go(&mut self) {
        writeln!(self.sample.stdin.as_mut().unwrap(), "go").unwrap();
    }

    fn call(&mut self, tool: &str) -> Result<String, String> {
        let answer = self.server.call(&json!(3), tool, &json!({}));
        answer.map(Option::unwrap_or_default)
    }

    /// The answer that comes later than its call.
    fn answer(&mut self) -> String {
        for _ in 0..1000 {
            if let Some(answer) = self.server.advance().pop() {
                return answer["result"]["content"][0]["text"].to_string();
            }
        }
        panic!("no answer");
    }

    /// A program that was let go may not have run yet. Until then a breakpoint
    /// set again at the same place stops it once more.
    fn advance_until_waiting(&mut self) {
        let started = Instant::now();
        while self.lines.try_recv().is_err() {
            assert!(started.elapsed() < Duration::from_secs(20), "never waiting");
            self.server.advance();
        }
    }

    /// Lets the server work until something is true.
    fn advance_until(&mut self, what: &str, is_true: impl Fn(&Server) -> bool) {
        let started = Instant::now();
        while !is_true(&self.server) {
            assert!(started.elapsed() < Duration::from_secs(20), "never {what}");
            self.server.advance();
        }
    }

    fn stop(&mut self) {
        self.go();
        self.advance_until("stopped", |server| server.stop.is_some());
    }

    fn finish(mut self) {
        self.server.close();
        self.go();
        drop(self.sample.stdin.take());
        assert_eq!(self.sample.wait().unwrap().code(), Some(7));
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = self.sample.kill();
    }
}

fn has_problem(server: &Server) -> bool {
    server.session().unwrap().problem().is_some()
}

#[test]
fn a_refused_continue_is_repeated_without_the_agent() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::ContinueEvent, 0, 1);
    assert!(scene.call("continue").is_err());
    scene.advance_until("running", |server| {
        server.is_program_running() && !has_problem(server)
    });
    // It really runs: the same breakpoint is reached again.
    scene.stop();
    scene.finish();
}

#[test]
fn a_lasting_failure_is_visible_and_ends_with_its_cause() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::ContinueEvent, 0, u32::MAX);
    scene.advance_until("resuming", |server| server.session().unwrap().is_resuming());
    let status = scene.call("status").unwrap();
    assert!(status.contains("może stać"), "{status}");
    assert!(status.contains("planned failure"), "{status}");
    for _ in 0..5 {
        scene.server.advance();
    }
    assert!(has_problem(&scene.server), "asking stops nothing");
    plan(Call::ContinueEvent, 0, 0);
    scene.advance_until("running", |server| {
        server.is_program_running() && !has_problem(server)
    });
    let status = scene.call("status").unwrap();
    assert!(!status.contains("może stać"), "{status}");
    scene.finish();
}

#[test]
fn a_failure_while_running_is_visible_too() {
    let mut scene = Scene::new();
    plan(Call::WriteContext, 0, u32::MAX);
    scene.go();
    scene.advance_until("in trouble", has_problem);
    let status = scene.call("status").unwrap();
    assert!(status.contains("Program działa. Uwaga"), "{status}");
    plan(Call::WriteContext, 0, 0);
    scene.advance_until("stopped", |server| server.stop.is_some());
    scene.finish();
}

#[test]
fn a_refused_pause_tells_why_and_leaves_the_program_running() {
    let mut scene = Scene::new();
    plan(Call::Suspend, 0, u32::MAX);
    let refused = scene.call("pause").unwrap_err();
    assert!(refused.contains("planned failure (kod 1)"), "{refused}");
    plan(Call::Suspend, 0, 0);
    assert!(scene.server.is_program_running() && scene.server.stop.is_none());
    scene.stop();
    scene.finish();
}

#[test]
fn a_refused_end_of_a_pause_is_repeated_without_the_agent() {
    let mut scene = Scene::new();
    scene.call("pause").unwrap();
    plan(Call::Unsuspend, 0, 1);
    scene.advance_until("resuming", |server| server.session().unwrap().is_resuming());
    scene.advance_until("running", |server| {
        server.is_program_running() && !has_problem(server)
    });
    let status = scene.call("status").unwrap();
    assert!(status.contains("Samoczynne wznowienia: 1"), "{status}");
    scene.stop();
    scene.finish();
}

#[test]
fn leaves_the_program_running_after_a_failed_goodbye() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::Detach, 0, 1);
    scene.finish();
}

#[test]
fn asking_after_a_failed_goodbye_brings_no_breakpoints_back() {
    let mut scene = Scene::new();
    plan(Call::Detach, 0, u32::MAX);
    assert!(scene.call("end").is_err());
    plan(Call::Detach, 0, 0);
    let status = scene.call("status").unwrap();
    assert!(
        status.contains("Breakpointy są teraz wyłączone"),
        "{status}"
    );
    scene.go();
    for _ in 0..20 {
        scene.server.advance();
    }
    assert!(scene.server.is_program_running());
    scene.call("end").unwrap();
    scene.finish();
}

#[test]
fn a_lasting_failure_without_a_client_ends_the_program() {
    let mut sample = Scene::new();
    sample.server.close();
    let id = sample.sample.id();
    // Windows ties the program to the debugging thread, which ends here.
    std::thread::spawn(move || {
        let mut server = Server::new(
            Options {
                programs: vec![sample_exe().to_owned()],
                sources: None,
                unattended: LIMIT,
            },
            true,
        );
        let attach = json!({ "process_id": id });
        server.call(&json!(1), "attach", &attach).unwrap();
        plan(Call::Detach, 0, u32::MAX);
        server.close();
    })
    .join()
    .unwrap();
    let started = Instant::now();
    while sample.sample.try_wait().unwrap().is_none() {
        assert!(started.elapsed() < Duration::from_secs(10), "still alive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_refused_step_tells_why_and_can_be_repeated() {
    for call in [Call::WriteContext, Call::ContinueEvent] {
        let mut scene = Scene::new();
        scene.stop();
        plan(call, 0, 1);
        scene.call("step").unwrap();
        // The first turn refuses, the answer waits for no limit.
        let answer = scene.answer();
        for part in ["Sample.pas:11", "można go powtórzyć", "planned failure"] {
            assert!(answer.contains(part), "{call:?} {answer}");
        }
        assert!(!answer.contains("może stać"), "{answer}");
        scene.call("step").unwrap();
        let answer = scene.answer();
        assert!(answer.contains("Sample.pas:12."), "{call:?} {answer}");
        scene.finish();
    }
}

/// The limit begins only when the step is over.
#[test]
fn a_stop_after_a_step_that_nobody_noticed_ends_too() {
    let mut scene = Scene::new();
    scene.stop();
    scene.call("step").unwrap();
    // The client gave up before the answer.
    scene.server.waiting = None;
    scene.advance_until("stopped after the step", |server| server.stop.is_some());
    scene.advance_until("running", |server| server.missed.is_some());
    let status = scene.call("status").unwrap();
    assert!(status.contains("Sample.pas:12"), "{status}");
    scene.stop();
    scene.finish();
}

/// Sends a call the way a client does, with everything an answer adds.
fn ask(scene: &mut Scene, tool: &str, arguments: &Value) -> String {
    let params = json!({ "name": tool, "arguments": arguments });
    let call = json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": params });
    let answers = scene.server.handle_line(&call.to_string());
    answers.iter().map(Value::to_string).collect()
}

#[test]
fn nobody_reads_that_a_standing_program_has_gone_on() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::ContinueEvent, 0, u32::MAX);
    scene.advance_until("resuming", |server| server.missed.is_some());
    let stack = ask(&mut scene, "stack", &json!({}));
    assert!(stack.contains("miał sam ruszyć"), "{stack}");
    ask(&mut scene, "pause", &json!({}));
    plan(Call::ContinueEvent, 0, 0);
    ask(&mut scene, "wait", &json!({}));
    let wait = scene.answer();
    for part in ["ale Windows odmówił, więc stał dalej", "Zatrzymanie 1"] {
        assert!(wait.contains(part), "{wait}");
    }
    assert!(!wait.contains("został wznowiony"), "{wait}");
    scene.finish();
}

/// The program has not gone on by itself, the step moved it.
#[test]
fn a_step_after_a_refused_way_on_does_not_say_that_the_program_has_gone_on() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::ContinueEvent, 0, u32::MAX);
    scene.advance_until("resuming", |server| server.missed.is_some());
    plan(Call::ContinueEvent, 0, 0);
    ask(&mut scene, "step", &json!({}));
    let step = scene.answer();
    for part in ["Sample.pas:12", "miał sam ruszyć, ale Windows odmówił"] {
        assert!(step.contains(part), "{step}");
    }
    ask(&mut scene, "wait", &json!({}));
    let wait = scene.answer();
    assert!(
        wait.contains("ale Windows odmówił, więc stał dalej"),
        "{wait}"
    );
    scene.finish();
}

#[test]
fn an_agent_that_lets_the_program_go_reads_that_it_did() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::ContinueEvent, 0, u32::MAX);
    scene.advance_until("resuming", |server| server.missed.is_some());
    ask(&mut scene, "pause", &json!({}));
    plan(Call::ContinueEvent, 0, 0);
    let resumed = ask(&mut scene, "continue", &json!({}));
    assert!(!resumed.contains("sam ruszył"), "{resumed}");
    scene.go();
    scene.stop();
    ask(&mut scene, "wait", &json!({}));
    let wait = scene.answer();
    assert!(wait.contains("więc stał dalej"), "{wait}");
    scene.finish();
}

#[test]
fn a_program_that_goes_on_late_tells_when() {
    let mut scene = Scene::new();
    scene.stop();
    plan(Call::ContinueEvent, 0, u32::MAX);
    scene.advance_until("resuming", |server| server.missed.is_some());
    std::thread::sleep(Duration::from_millis(300));
    plan(Call::ContinueEvent, 0, 0);
    scene.advance_until("running", Server::is_program_running);
    ask(&mut scene, "wait", &json!({}));
    let wait = scene.answer();
    assert!(wait.contains("ruszył sam dopiero po"), "{wait}");
    scene.finish();
}

#[test]
fn a_step_over_a_long_line_says_that_a_line_may_be_missing() {
    let mut scene = Scene::at("spin", SampleLines::LOOP);
    scene.stop();
    // The line calls the procedure again.
    ask(&mut scene, "remove_breakpoint", &json!({ "id": 1 }));
    scene.call("step").unwrap();
    let step = scene.answer();
    for part in ["Sample.pas:72", "Krok mógł minąć bliższą linię"] {
        assert!(step.contains(part), "{step}");
    }
    scene.finish();
}

/// The step was asked before the pause, so its answer notices nothing.
#[test]
fn a_pause_in_a_waiting_step_keeps_its_promise() {
    let mut scene = Scene::at("rest", SampleLines::WAIT);
    scene.stop();
    scene.call("step").unwrap();
    for _ in 0..5 {
        assert!(scene.server.advance().is_empty());
    }
    let pause = ask(&mut scene, "pause", &json!({}));
    assert!(pause.contains("program ruszy sam"), "{pause}");
    assert!(scene.answer().contains("na pauzie"));
    scene.advance_until("running", Server::is_program_running);
    scene.finish();
}

#[test]
fn the_record_tells_why_the_program_stood() {
    let mut scene = Scene::at("raise", SampleLines::FAIL_END);
    scene.call("pause").unwrap();
    let options = json!({ "stop_on_exception": true });
    ask(&mut scene, "continue", &options);
    scene.go();
    scene.advance_until("running again", |server| server.missed.is_some());
    ask(&mut scene, "wait", &json!({}));
    let wait = scene.answer();
    for part in ["na wyjątku ESampleError", "Ostatnie wyjątki", "Reason = 5"] {
        assert!(wait.contains(part), "{part}: {wait}");
    }
    scene.finish();
}

#[test]
fn a_stop_after_a_step_shows_all_kept_exceptions() {
    let mut scene = Scene::at("raise", SampleLines::RAISE);
    scene.stop();
    ask(&mut scene, "continue", &json!({}));
    scene.stop();
    scene.call("step").unwrap();
    let step = scene.answer();
    for part in [
        "podczas kroku, od najnowszego (1 z 1)",
        "Wcześniejsze wyjątki",
    ] {
        assert!(step.contains(part), "{step}");
    }
    ask(
        &mut scene,
        "set_breakpoint",
        &json!({ "file": SAMPLE_FILE, "line": 11 }),
    );
    ask(&mut scene, "continue", &json!({}));
    scene.advance_until("stopped", |server| server.stop.is_some());
    scene.call("step").unwrap();
    let step = scene.answer();
    assert!(
        step.contains("Ostatnie wyjątki, od najnowszego (2 z 2"),
        "{step}"
    );
    scene.finish();
}

/// Only `wait` returns the record, a step waits for its own end.
#[test]
fn an_old_record_does_not_shorten_a_step() {
    let mut scene = Scene::at("rest", SampleLines::WAIT);
    scene.stop();
    scene.advance_until("running", |server| server.missed.is_some());
    scene.advance_until_waiting();
    ask(&mut scene, "status", &json!({}));
    scene.go();
    scene.stop();
    scene.call("step").unwrap();
    for _ in 0..5 {
        assert!(scene.server.advance().is_empty(), "it has not ended");
    }
    scene.go();
    let step = scene.answer();
    for part in ["Sample.pas:62", "Zapis odda wait"] {
        assert!(step.contains(part), "{step}");
    }
    ask(&mut scene, "wait", &json!({}));
    assert!(scene.answer().contains("Zapis z tego zatrzymania"));
    scene.finish();
}

#[test]
fn the_first_look_at_a_new_stop_says_that_the_program_stands() {
    let mut scene = Scene::new();
    scene.stop();
    for tool in ["variables", "stack"] {
        let first = ask(&mut scene, tool, &json!({}));
        assert!(first.contains("Zatrzymanie 1 na breakpoincie"), "{first}");
        let second = ask(&mut scene, tool, &json!({}));
        assert!(!second.contains("Zatrzymanie 1"), "{second}");
        scene.server.stop.as_mut().unwrap().noticed = false;
    }
    scene.finish();
}

#[test]
fn a_killed_program_does_not_seem_to_stand() {
    let mut scene = Scene::new();
    scene.call("pause").unwrap();
    // No limit lets it go.
    scene.server.stop.as_mut().unwrap().noticed = true;
    scene.sample.kill().unwrap();
    scene.advance_until("over", |server| server.lasted.is_some());
    let status = ask(&mut scene, "status", &json!({}));
    assert!(
        status.contains("Program zakończył się z kodem 1"),
        "{status}"
    );
}

#[test]
fn a_program_that_ends_just_before_a_pause_has_a_length() {
    let mut scene = Scene::new();
    std::thread::sleep(Duration::from_millis(150));
    scene.sample.kill().unwrap();
    let pause = scene.call("pause").unwrap();
    assert!(pause.contains("zakończył się z kodem 1"), "{pause}");
    assert!(!pause.contains("trwała 0,0 s"), "{pause}");
}

/// All procedures of the sample that a step can change.
fn read_code(sample: &Child) -> Vec<u8> {
    let symbols = Symbols::read(std::fs::read(sample_exe()).unwrap()).unwrap();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    let place = symbols.find_line(SAMPLE_FILE, line).unwrap()[0].at;
    let mut program = WindowsProgram::attach(sample.id(), symbols.identity()).unwrap();
    let mut code = vec![0; 0x200];
    let at = Address(program.base().0 + place.0);
    program.read(at, &mut code).unwrap();
    program.detach().unwrap();
    code
}

#[test]
fn a_trap_that_outlives_its_step_stops_nothing_and_disappears() {
    let mut scene = Scene::at("rest", SampleLines::WAIT);
    scene.stop();
    ask(&mut scene, "remove_breakpoint", &json!({ "id": 1 }));
    scene.call("step").unwrap();
    // The trap is behind the call now.
    assert!(scene.server.advance().is_empty());
    plan(Call::WriteCode, 0, 1);
    scene.go();
    assert!(scene.answer().contains("Sample.pas:62"));
    assert!(process::faults::is_over(), "nothing was refused");
    ask(&mut scene, "continue", &json!({}));
    // The next round comes by the same place.
    scene.go();
    scene.go();
    for _ in 0..20 {
        scene.server.advance();
        let state = scene.server.describe_state();
        assert!(scene.server.stop.is_none(), "{state}");
    }
    scene.server.close();
    // Windows loads every copy of the program at the same address.
    let mut untouched = Scene::new();
    untouched.server.close();
    assert_eq!(read_code(&scene.sample), read_code(&untouched.sample));
    scene.finish();
}
