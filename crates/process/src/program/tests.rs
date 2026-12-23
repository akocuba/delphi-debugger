//! What a refused Windows call leaves in a real program.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};

use fixtures::{SAMPLE_FILE, SampleLines, sample_exe};
use session::Symbols;

use super::*;
use crate::win32::faults::{Call, is_over, plan};

const FOREVER: u32 = u32::MAX;
const CALLS: [Call; 3] = [Call::ContinueEvent, Call::WriteCode, Call::WriteContext];

struct Sample(Child);

impl Sample {
    fn new(mode: &str) -> Self {
        let mut child = Command::new(sample_exe())
            .arg(mode)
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

    /// Fails unless the program still computes correctly.
    fn finish(mut self) {
        self.go();
        drop(self.0.stdin.take());
        let started = Instant::now();
        while self.0.try_wait().unwrap().is_none() {
            assert!(started.elapsed() < Duration::from_secs(20), "it stands");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(self.0.wait().unwrap().code(), Some(7));
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn attach(sample: &Sample) -> (WindowsProgram, Address) {
    // Forgets a failure that the previous round did not reach.
    plan(Call::Detach, 0, 0);
    let symbols = Symbols::read(std::fs::read(sample_exe()).unwrap()).unwrap();
    let program = WindowsProgram::attach(sample.0.id(), symbols.identity()).unwrap();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    let place = symbols.find_line(SAMPLE_FILE, line).unwrap()[0].at;
    let at = Address(program.base + place.0);
    (program, at)
}

/// The byte in memory, not hidden by [`Memory::read`].
fn read_raw(program: &WindowsProgram, at: Address) -> u8 {
    let mut byte = [0];
    win32::read_memory(&program.process, at.0, &mut byte).unwrap();
    byte[0]
}

fn wait_for_hit(program: &mut WindowsProgram) {
    let started = Instant::now();
    loop {
        match program.next_event(QUIET) {
            Ok(Some(Event::TrapHit { .. })) => return,
            Ok(Some(event)) => panic!("{event:?}"),
            _ => assert!(started.elapsed() < Duration::from_secs(20), "no hit"),
        }
    }
}

#[test]
fn passes_a_trap_after_any_single_failure() {
    for call in CALLS {
        for passed in 0..4 {
            let mut sample = Sample::new("go");
            let (mut program, at) = attach(&sample);
            program.insert_trap(at).unwrap();
            sample.go();
            plan(call, passed, 1);
            wait_for_hit(&mut program);
            while program.resume().is_err() {}
            let _ = program.next_event(QUIET);
            // The next round comes back to the same trap.
            sample.go();
            wait_for_hit(&mut program);
            assert_eq!(read_raw(&program, at), TRAP, "{call:?} after {passed}");
            plan(call, 0, 0);
            assert_eq!(program.detach(), Ok(None));
            sample.finish();
        }
    }
}

#[test]
fn detaches_from_a_hit_after_any_single_failure() {
    for call in CALLS.into_iter().chain([Call::Detach]) {
        for passed in 0..2 {
            let mut sample = Sample::new("go");
            let (mut program, at) = attach(&sample);
            let original = read_raw(&program, at);
            program.insert_trap(at).unwrap();
            sample.go();
            wait_for_hit(&mut program);
            plan(call, passed, 1);
            let detached = program.detach().or_else(|_| program.detach());
            assert_eq!(detached, Ok(None), "{call:?} after {passed}");
            assert_eq!(read_raw(&program, at), original);
            drop(program);
            sample.finish();
        }
    }
}

#[test]
fn busy_threads_survive_failures_between_hits() {
    for call in CALLS {
        let mut sample = Sample::new("threads");
        let (mut program, at) = attach(&sample);
        let original = read_raw(&program, at);
        program.insert_trap(at).unwrap();
        sample.go();
        for hit in 0..60 {
            wait_for_hit(&mut program);
            plan(call, hit % 7, 1);
            while program.resume().is_err() {}
        }
        plan(call, 1, 1);
        let detached = program.detach().or_else(|_| program.detach());
        match detached {
            Ok(None) => {
                assert_eq!(read_raw(&program, at), original);
                sample.finish();
            }
            // The threads were faster. The exit code proves correct results.
            ended => assert_eq!(ended, Ok(Some(7)), "{call:?}"),
        }
    }
}

#[test]
fn a_refused_trap_is_never_reported_as_set() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    let original = read_raw(&program, at);
    // Both the change and undoing it fail, twice.
    plan(Call::WriteCode, 0, 4);
    assert!(program.insert_trap(at).is_err());
    assert!(program.insert_trap(at).is_err());
    assert_eq!(read_raw(&program, at), original);
    plan(Call::WriteCode, 0, 0);
    program.insert_trap(at).unwrap();
    assert_eq!(read_raw(&program, at), TRAP);
    sample.go();
    wait_for_hit(&mut program);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_trap_lost_while_passing_it_comes_back() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    // Lifting works. Putting back fails twice and so does the direct request.
    plan(Call::WriteCode, 1, 3);
    program.resume().unwrap();
    assert_ne!(read_raw(&program, at), TRAP);
    assert!(program.insert_trap(at).is_err(), "it is not there");
    program.next_event(QUIET).unwrap();
    assert!(is_over());
    assert_eq!(read_raw(&program, at), TRAP);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_lasting_failure_is_reported_and_leaves_everything_repairable() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    let original = read_raw(&program, at);
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    plan(Call::ContinueEvent, 0, FOREVER);
    assert!(program.resume().is_err());
    assert!(program.next_event(QUIET).is_err());
    let started = Instant::now();
    assert!(program.detach().is_err());
    assert!(started.elapsed() < DETACH_LIMIT * 2);
    assert_eq!(read_raw(&program, at), original);
    plan(Call::ContinueEvent, 0, 0);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_program_that_ends_while_detaching_gives_its_exit_code() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    win32::terminate(&program.process).unwrap();
    // The exit is reported only after the answer to the hit.
    plan(Call::Detach, 0, 1);
    let detached = program.detach();
    assert!(matches!(detached, Ok(Some(_))), "{detached:?}");
}
