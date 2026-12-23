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

/// Every call made while passing a trap, and how often it is made.
const PASSING: [(Call, u32); 4] = [
    (Call::ContinueEvent, 2),
    (Call::WriteCode, 2),
    (Call::FlushCode, 2),
    (Call::WriteContext, 1),
];

#[test]
fn passes_a_trap_after_any_single_failure() {
    for (call, times) in PASSING {
        for passed in 0..times {
            let mut sample = Sample::new("go");
            let (mut program, at) = attach(&sample);
            program.insert_trap(at).unwrap();
            sample.go();
            wait_for_hit(&mut program);
            plan(call, passed, 1);
            while program.resume().is_err() {}
            let _ = program.next_event(QUIET);
            assert!(is_over(), "{call:?} after {passed} never failed");
            // The next round comes back to the same trap.
            sample.go();
            wait_for_hit(&mut program);
            assert_eq!(read_raw(&program, at), TRAP, "{call:?} after {passed}");
            assert_eq!(program.detach(), Ok(None));
            sample.finish();
        }
    }
}

#[test]
fn a_hit_survives_a_failure_to_move_the_thread_back() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    plan(Call::WriteContext, 0, 1);
    sample.go();
    wait_for_hit(&mut program);
    assert!(is_over());
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn detaches_from_a_hit_after_any_single_failure() {
    for call in [
        Call::ContinueEvent,
        Call::WriteCode,
        Call::FlushCode,
        Call::Detach,
    ] {
        let mut sample = Sample::new("go");
        let (mut program, at) = attach(&sample);
        let original = read_raw(&program, at);
        program.insert_trap(at).unwrap();
        sample.go();
        wait_for_hit(&mut program);
        plan(call, 0, 1);
        assert_eq!(program.detach(), Ok(None), "{call:?}");
        assert!(is_over(), "{call:?} never failed");
        assert_eq!(read_raw(&program, at), original);
        drop(program);
        sample.finish();
    }
}

#[test]
fn never_lets_a_program_go_with_a_step_flag() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    let thread = program.owed.as_ref().unwrap().thread;
    program.set_step_flag(thread, true).unwrap();
    plan(Call::WriteContext, 0, FOREVER);
    // Held, or it would finish the step and lose the flag by itself.
    win32::suspend(program.thread(thread).unwrap()).unwrap();
    assert!(program.detach().is_err());
    plan(Call::WriteContext, 0, 0);
    win32::unsuspend(program.thread(thread).unwrap()).unwrap();
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_trap_written_despite_an_error_is_taken_back() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    let original = read_raw(&program, at);
    plan(Call::FlushCode, 0, 1);
    assert!(program.insert_trap(at).is_err());
    assert_eq!(read_raw(&program, at), original);
    sample.go();
    assert_eq!(program.next_event(QUIET), Ok(None));
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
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
    let detached = program.detach();
    assert!(matches!(detached, Ok(Some(_))), "{detached:?}");
}

/// Waits for an exception and returns where it was raised.
fn wait_for_exception(program: &mut WindowsProgram) -> Raised {
    let started = Instant::now();
    loop {
        match program.next_event(QUIET) {
            Ok(Some(Event::Raised(raised))) => return raised,
            Ok(Some(event)) => panic!("{event:?}"),
            _ => assert!(started.elapsed() < Duration::from_secs(20), "no exception"),
        }
    }
}

/// Nobody else would tell about it: the thread does not come back there.
#[test]
fn an_instruction_that_fails_under_a_trap_is_reported() {
    let mut sample = Sample::new("fault");
    let (mut program, _) = attach(&sample);
    sample.go();
    let raised = wait_for_exception(&mut program);
    assert_eq!(raised.code, 0xc000_0005);
    program.insert_trap(raised.at).unwrap();
    program.resume().unwrap();
    for _ in 0..3 {
        sample.go();
        wait_for_hit(&mut program);
        program.resume().unwrap();
        assert_eq!(wait_for_exception(&mut program), raised);
        program.resume().unwrap();
    }
    sample.go();
    wait_for_hit(&mut program);
    program.resume().unwrap();
    // Also when nobody asks about the exception any more.
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_postponed_exception_comes_back() {
    let mut sample = Sample::new("raise");
    let (mut program, _) = attach(&sample);
    sample.go();
    let raised = wait_for_exception(&mut program);
    program.postpone().unwrap();
    assert!(program.owed.is_none(), "the others cannot run");
    assert_eq!(wait_for_exception(&mut program), raised);
    program.resume().unwrap();
    assert_eq!(program.next_event(QUIET), Ok(None));
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

/// Windows 7 and 8 cannot postpone. A failed suspension ends the same way.
#[test]
fn an_exception_that_cannot_be_postponed_goes_to_the_program() {
    let mut sample = Sample::new("raise");
    let (mut program, _) = attach(&sample);
    sample.go();
    wait_for_exception(&mut program);
    plan(Call::Suspend, 0, 1);
    program.postpone().unwrap();
    assert!(is_over() && program.owed.is_none() && program.held.is_empty());
    assert_eq!(program.next_event(QUIET), Ok(None));
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn pauses_after_a_single_refusal() {
    // Two threads all the time.
    let sample = Sample::new("storm");
    let (mut program, _) = attach(&sample);
    plan(Call::Suspend, 0, 1);
    assert_eq!(program.pause(), Ok(None));
    assert!(is_over());
    assert_eq!(program.held.len(), program.threads.len());
    assert_eq!(program.threads()[0].0, program.main_thread);
    plan(Call::Unsuspend, 0, 1);
    assert!(program.resume().is_err());
    // The thread that Windows adds for attaching may be just ending. It cannot be
    // held any more, but its end is reported.
    assert_eq!(program.take_events(QUIET), Ok(None));
    // It still counts as stopped, so nothing may run.
    assert_eq!(program.held.len(), program.threads.len());
    program.resume().unwrap();
    assert!(program.held.is_empty());
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_refused_pause_leaves_the_program_running() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    plan(Call::Suspend, 0, FOREVER);
    let refused = program.pause().unwrap_err();
    assert_eq!(refused.code, 1);
    assert!(program.held.is_empty());
    plan(Call::Suspend, 0, 0);
    sample.go();
    wait_for_hit(&mut program);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

/// The others were already suspended when the last one refused.
#[test]
fn a_pause_refused_halfway_lets_every_thread_go() {
    let sample = Sample::new("noise");
    let (mut program, _) = attach(&sample);
    let started = Instant::now();
    // The thread that makes noise is known only after its first event.
    while program.threads.len() < 2 {
        let _ = program.next_event(QUIET).unwrap();
        assert!(started.elapsed() < Duration::from_secs(20), "one thread");
    }
    plan(Call::Suspend, 1, FOREVER);
    assert_eq!(program.pause().unwrap_err().code, 1);
    plan(Call::Suspend, 0, 0);
    assert!(program.held.is_empty());
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn detaches_from_a_pause_after_any_single_failure() {
    for call in [Call::Unsuspend, Call::ReadContext, Call::Detach] {
        let sample = Sample::new("go");
        let (mut program, at) = attach(&sample);
        let original = read_raw(&program, at);
        program.insert_trap(at).unwrap();
        assert_eq!(program.pause(), Ok(None));
        plan(call, 0, 1);
        assert_eq!(program.detach(), Ok(None), "{call:?}");
        assert!(is_over(), "{call:?} never failed");
        assert_eq!(read_raw(&program, at), original);
        drop(program);
        sample.finish();
    }
}

#[test]
fn detaches_from_an_exception_after_any_single_failure() {
    for call in [Call::ContinueEvent, Call::Detach] {
        let mut sample = Sample::new("raise");
        let (mut program, _) = attach(&sample);
        sample.go();
        wait_for_exception(&mut program);
        plan(call, 0, 1);
        assert_eq!(program.detach(), Ok(None), "{call:?}");
        assert!(is_over(), "{call:?} never failed");
        sample.finish();
    }
}

/// A thread left standing would hang the program for good.
#[test]
fn a_thread_that_was_not_let_go_after_a_step_goes_on_later() {
    let mut sample = Sample::new("threads");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    plan(Call::Unsuspend, 0, 1);
    program.resume().unwrap();
    assert!(is_over());
    assert_eq!(program.held.len(), 1);
    wait_for_hit(&mut program);
    assert!(program.held.is_empty());
    // The threads may be faster. The exit code proves correct results.
    let detached = program.detach();
    assert!(matches!(detached, Ok(None | Some(7))), "{detached:?}");
}

/// It happened before the pause, so it must not get lost.
#[test]
fn an_exception_waiting_during_a_pause_is_reported_afterwards() {
    let mut sample = Sample::new("raise");
    let (mut program, _) = attach(&sample);
    sample.go();
    // Long enough to reach Windows.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(program.pause(), Ok(None));
    assert!(program.owed.is_none());
    program.resume().unwrap();
    wait_for_exception(&mut program);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn a_pause_holds_threads_that_have_just_begun() {
    let sample = Sample::new("noise");
    let (mut program, _) = attach(&sample);
    for _ in 0..100 {
        assert_eq!(program.pause(), Ok(None));
        assert_eq!(program.held.len(), program.threads.len());
        program.resume().unwrap();
        program.next_event(Duration::from_millis(1)).unwrap();
    }
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

/// What handles the exception may take long, so others must not wait for it and
/// no step may begin.
#[test]
fn a_trap_under_a_failed_instruction_leaves_the_exception_alone() {
    let mut sample = Sample::new("fault");
    let (mut program, _) = attach(&sample);
    sample.go();
    let raised = wait_for_exception(&mut program);
    program.insert_trap(raised.at).unwrap();
    plan(Call::WriteContext, 0, 1);
    program.resume().unwrap();
    assert!(!is_over(), "the thread was changed");
    plan(Call::WriteContext, 0, 0);
    assert_eq!(program.next_event(QUIET), Ok(None));
    sample.go();
    wait_for_hit(&mut program);
    program.resume().unwrap();
    assert_eq!(wait_for_exception(&mut program), raised);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

fn step(program: &mut WindowsProgram) {
    assert_eq!(program.step(), Ok(Stepped::Done));
}

fn read_place(program: &WindowsProgram) -> Address {
    let thread = ThreadId(program.owed.as_ref().unwrap().thread);
    program.registers(thread).unwrap().instruction
}

#[test]
fn a_refused_step_runs_nothing_and_can_be_repeated() {
    for (call, passed) in [
        (Call::ReadContext, 0),
        (Call::WriteContext, 0),
        (Call::WriteCode, 0),
        (Call::ContinueEvent, 0),
    ] {
        let mut sample = Sample::new("go");
        let (mut program, at) = attach(&sample);
        program.insert_trap(at).unwrap();
        sample.go();
        wait_for_hit(&mut program);
        plan(call, passed, 1);
        assert!(program.step().is_err(), "{call:?}");
        assert!(is_over());
        assert_eq!(read_place(&program), at, "{call:?}");
        step(&mut program);
        // `mov eax, [ebp-8]` has three bytes.
        assert_eq!(read_place(&program).0, at.0 + 3);
        assert_eq!(read_raw(&program, at), TRAP);
        assert_eq!(program.detach(), Ok(None));
        sample.finish();
    }
}

/// The program would get an exception after `popfd` that it does not expect.
#[test]
fn the_flag_of_a_step_does_not_get_into_saved_flags() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    // `pushfd` and `popfd` instead of the instruction in the line.
    for (at, byte) in (at.0..).zip([SAVE_FLAGS, 0x9d, 0x90]) {
        win32::write_byte(&program.process, at, byte).unwrap();
    }
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    step(&mut program);
    assert_eq!(read_place(&program).0, at.0 + 1);
    let thread = ThreadId(program.owed.as_ref().unwrap().thread);
    let stack = program.registers(thread).unwrap().stack;
    let mut saved = [0; 4];
    program.read(stack, &mut saved).unwrap();
    let saved = u32::from_le_bytes(saved);
    // The second bit is always set.
    assert_eq!(saved & (STEP_FLAG | 2), 2, "{saved:#x}");
}

#[test]
fn others_stand_while_one_thread_steps() {
    let mut sample = Sample::new("threads");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    sample.go();
    let mut moved = Vec::new();
    for _ in 0..200 {
        wait_for_hit(&mut program);
        let thread = program.owed.as_ref().unwrap().thread;
        for _ in 0..3 {
            let place = |program: &WindowsProgram, id| {
                let found = program.registers(id).ok()?.instruction.0;
                // One that has just passed the trap is moved back to it.
                Some(if found == at.0 + 1 { at.0 } else { found })
            };
            let others = program.threads().into_iter().filter(|id| id.0 != thread);
            let before: Vec<_> = others.map(|id| (id, place(&program, id))).collect();
            step(&mut program);
            for (id, before) in before {
                // A thread that has ended has no place.
                if let (Some(before), Some(after)) = (before, place(&program, id)) {
                    moved.extend((before != after).then_some((before, after)));
                }
            }
            assert_eq!(program.owed.as_ref().unwrap().thread, thread);
            assert!(program.held.is_empty());
        }
        program.resume().unwrap();
    }
    assert_eq!(moved, [], "at {at:?}");
    let detached = program.detach();
    assert!(matches!(detached, Ok(None | Some(7))), "{detached:?}");
}

#[test]
fn a_failed_instruction_is_reported_instead_of_a_step() {
    let mut sample = Sample::new("fault");
    let (mut program, _) = attach(&sample);
    sample.go();
    let raised = wait_for_exception(&mut program);
    program.insert_trap(raised.at).unwrap();
    program.resume().unwrap();
    sample.go();
    wait_for_hit(&mut program);
    assert_eq!(
        program.step(),
        Ok(Stepped::Event(Event::Raised(raised.clone())))
    );
    program.resume().unwrap();
    // The next round comes by again.
    sample.go();
    wait_for_hit(&mut program);
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}

#[test]
fn finds_the_end_of_a_piece_of_memory() {
    let mut sample = Sample::new("go");
    let (mut program, at) = attach(&sample);
    program.insert_trap(at).unwrap();
    sample.go();
    wait_for_hit(&mut program);
    let stack = program.registers(program.threads()[0]).unwrap().stack;
    let end = program.find_end(stack).unwrap();
    assert!(end > stack && end.0.is_multiple_of(0x1000), "{end:?}");
    // The whole piece can be read.
    let mut last = [0];
    program.read(Address(end.0 - 1), &mut last).unwrap();
    // The last page of all belongs to Windows, the first one to nobody.
    for nowhere in [0, u32::MAX] {
        let end = program.find_end(Address(nowhere));
        assert!(end.is_err_and(|error| error.0 == Address(nowhere)));
    }
    plan(Call::FindEnd, 0, 1);
    assert!(program.find_end(stack).is_err());
    assert_eq!(program.detach(), Ok(None));
    sample.finish();
}
