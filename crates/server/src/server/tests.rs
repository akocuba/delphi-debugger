//! What the agent learns and what the program does when Windows refuses.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use fixtures::{SAMPLE_FILE, SampleLines, sample_exe};
use process::faults::{Call, plan};
use serde_json::json;

use super::*;

const LIMIT: Duration = Duration::from_millis(300);

/// A running sample with a debugger attached.
struct Scene {
    server: Server,
    sample: Child,
}

impl Scene {
    fn new() -> Self {
        let mut sample = Command::new(sample_exe())
            .arg("go")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = sample.stdout.take().unwrap();
        let mut ready = String::new();
        BufReader::new(output).read_line(&mut ready).unwrap();
        let mut server = Server::new(Options {
            programs: vec![sample_exe().to_owned()],
            sources: None,
            unattended: LIMIT,
        });
        let attach = json!({ "process_id": sample.id() });
        server.call(&json!(1), "attach", &attach).unwrap();
        let line = json!({ "file": SAMPLE_FILE, "line": SampleLines::DOUBLE_COUNT });
        server.call(&json!(2), "set_breakpoint", &line).unwrap();
        Self { server, sample }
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
        let mut server = Server::new(Options {
            programs: vec![sample_exe().to_owned()],
            sources: None,
            unattended: LIMIT,
        });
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
