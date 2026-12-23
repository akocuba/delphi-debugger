//! Debugging rules checked on a scripted program. Nothing is started.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use fixtures::{DOUBLE, DebugInfo, INTEGER, MemoryPieces, Procedure, build_empty_exe};
use session::{
    Address, Debuggee, DebuggeeError, End, Ending, Event, LineError, Memory, Origin, Reason,
    Refused, Session, State, Symbols, ThreadId, Unreadable, Value,
};

const BASE: u32 = 0x40_0000;
const FRAME: u32 = 0x10_0000;
/// Line 21, the first with a frame.
const LINE_21: Address = Address(BASE + 0x1019);
const LINE_22: Address = Address(BASE + 0x1020);

struct Log {
    traps: BTreeSet<Address>,
    events: VecDeque<Event>,
    calls: Vec<&'static str>,
    broken_trap: Option<Address>,
    ignores_terminate: bool,
    refused_resumes: u32,
    detached: Result<Option<u32>, DebuggeeError>,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            traps: BTreeSet::new(),
            events: VecDeque::new(),
            calls: Vec::new(),
            broken_trap: None,
            ignores_terminate: false,
            refused_resumes: 0,
            detached: Ok(None),
        }
    }
}

/// Plays back events and writes down what it was asked for.
struct Script {
    log: Rc<RefCell<Log>>,
    memory: MemoryPieces,
}

impl Memory for Script {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        let data = self.memory.get(at.0, into.len()).ok_or(Unreadable(at))?;
        into.copy_from_slice(&data);
        Ok(())
    }
}

impl Debuggee for Script {
    fn base(&self) -> Address {
        Address(BASE)
    }

    fn next_event(&mut self, _: Duration) -> Result<Option<Event>, DebuggeeError> {
        Ok(self.log.borrow_mut().events.pop_front())
    }

    fn resume(&mut self) -> Result<(), DebuggeeError> {
        let mut log = self.log.borrow_mut();
        if log.refused_resumes > 0 {
            log.refused_resumes -= 1;
            return Err(DebuggeeError {
                operation: "resume",
                code: 5,
            });
        }
        log.calls.push("resume");
        Ok(())
    }

    fn frame(&self, _: ThreadId) -> Result<Address, DebuggeeError> {
        Ok(Address(FRAME))
    }

    fn insert_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        let mut log = self.log.borrow_mut();
        if log.broken_trap == Some(at) {
            return Err(DebuggeeError {
                operation: "insert trap",
                code: 5,
            });
        }
        log.traps.insert(at);
        Ok(())
    }

    fn remove_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        assert!(self.log.borrow_mut().traps.remove(&at), "no such trap");
        Ok(())
    }

    fn terminate(&mut self) -> Result<(), DebuggeeError> {
        let mut log = self.log.borrow_mut();
        log.calls.push("terminate");
        if !log.ignores_terminate {
            log.events.push_back(Event::Exited { code: 1 });
        }
        Ok(())
    }

    fn detach(&mut self) -> Result<Option<u32>, DebuggeeError> {
        let mut log = self.log.borrow_mut();
        log.calls.push("detach");
        log.detached
    }
}

fn open(origin: Origin) -> (Session<Script>, Rc<RefCell<Log>>) {
    let mut memory = MemoryPieces::default();
    // The code section of the built file holds only zeros.
    memory.put(BASE + 0x1000, &[0; 0x100]);
    memory.put(FRAME - 8, &3_i32.to_le_bytes());
    memory.put(BASE + 0x2008, &2.5_f64.to_le_bytes());
    let log = Rc::new(RefCell::new(Log::default()));
    let script = Script {
        log: Rc::clone(&log),
        memory,
    };
    (Session::new(script, read_symbols(), origin), log)
}

fn read_symbols() -> Symbols {
    let mut info = DebugInfo::new("Basket.pas");
    info.procedure(&Procedure {
        name: "@Basket@Add$qqri",
        section: 1,
        distance: 0x10,
        length: 0x30,
        frame_start: 9,
        frame_end: 0x2a,
        locals: &[("Count", -8, INTEGER), ("Missing", -80, INTEGER)],
        registers: &[("Fast", INTEGER)],
    });
    info.global("@Basket@Total", 2, 8, DOUBLE);
    for (distance, line) in [(0x10, 20), (0x19, 21), (0x20, 22), (0x3a, 23)] {
        info.line(1, distance, line);
    }
    let mut exe = build_empty_exe();
    exe.extend(info.build());
    Symbols::read(exe).unwrap()
}

fn hit(at: Address) -> Event {
    Event::TrapHit {
        thread: ThreadId(7),
        at,
    }
}

/// Lets the session handle one prepared event.
fn play(session: &mut Session<Script>, log: &RefCell<Log>, event: Event) -> State {
    log.borrow_mut().events.push_back(event);
    session.turn(Duration::ZERO).unwrap().clone()
}

fn stop_at_line_21(origin: Origin) -> (Session<Script>, Rc<RefCell<Log>>) {
    let (mut session, log) = open(origin);
    session.set_breakpoint("Basket.pas", 21).unwrap();
    if origin == Origin::Launched {
        session.resume().unwrap();
    }
    play(&mut session, &log, hit(LINE_21));
    (session, log)
}

#[test]
fn a_launched_program_waits_and_an_attached_one_runs() {
    let launched = open(Origin::Launched).0;
    assert!(matches!(launched.state(), State::Stopped(stop) if stop.number == 1));
    assert_eq!(launched.variables(), Err(Refused::NoSource));
    let attached = open(Origin::Attached).0;
    assert_eq!(*attached.state(), State::Running);
    assert_eq!(attached.variables(), Err(Refused::NotStopped));
}

#[test]
fn stops_at_a_breakpoint_and_reads_variables() {
    let session = stop_at_line_21(Origin::Attached).0;
    let place = session.place().unwrap();
    assert_eq!((place.procedure.as_str(), place.line), ("Basket.Add", 21));
    assert_eq!(session.breakpoints()[0].hits, 1);
    let variables = session.variables().unwrap();
    let values: Vec<_> = variables.locals.iter().map(|v| v.value.clone()).collect();
    let missing = Reason::Unreadable(Address(FRAME - 80));
    let expected = [
        Value::Integer(3),
        Value::Unknown(missing),
        Value::Unknown(Reason::InRegister),
    ];
    assert_eq!(values, expected);
    assert_eq!(variables.globals[0].value, Value::Double(2.5));
}

#[test]
fn a_breakpoint_on_begin_reports_the_line_it_really_uses() {
    let (mut session, log) = open(Origin::Attached);
    let breakpoint = session.set_breakpoint("Basket.pas", 20).unwrap();
    assert_eq!((breakpoint.requested_line, breakpoint.line), (20, 21));
    assert_eq!(log.borrow().traps, BTreeSet::from([LINE_21]));
}

#[test]
fn a_line_without_code_changes_nothing() {
    let (mut session, log) = open(Origin::Attached);
    let refused = session.set_breakpoint("Basket.pas", 99).unwrap_err();
    assert!(matches!(refused, Refused::Line(LineError::NoCode { .. })));
    assert!(session.breakpoints().is_empty());
    assert!(log.borrow().traps.is_empty());
}

#[test]
fn a_shared_trap_stays_until_its_last_breakpoint_goes() {
    let (mut session, log) = open(Origin::Attached);
    let first = session.set_breakpoint("Basket.pas", 20).unwrap().id;
    let second = session.set_breakpoint("Basket.pas", 21).unwrap().id;
    session.remove_breakpoint(first).unwrap();
    assert_eq!(log.borrow().traps.len(), 1);
    session.remove_breakpoint(second).unwrap();
    assert!(log.borrow().traps.is_empty());
    let again = session.remove_breakpoint(second);
    assert_eq!(again, Err(Refused::UnknownBreakpoint));
}

#[test]
fn a_failed_trap_leaves_no_breakpoint() {
    let (mut session, log) = open(Origin::Attached);
    log.borrow_mut().broken_trap = Some(LINE_21);
    assert!(session.set_breakpoint("Basket.pas", 21).is_err());
    assert!(session.breakpoints().is_empty());
    assert!(session.set_breakpoint("Basket.pas", 22).is_ok());
}

#[test]
fn a_late_hit_of_a_removed_breakpoint_is_passed() {
    let (mut session, log) = open(Origin::Attached);
    let state = play(&mut session, &log, hit(LINE_22));
    assert_eq!(state, State::Running);
    assert_eq!(log.borrow().calls, ["resume"]);
}

#[test]
fn silenced_breakpoints_come_back() {
    let (mut session, log) = stop_at_line_21(Origin::Attached);
    session.silence_breakpoints().unwrap();
    assert!(log.borrow().traps.is_empty());
    session.set_breakpoint("Basket.pas", 22).unwrap();
    assert!(log.borrow().traps.is_empty());
    session.arm_breakpoints().unwrap();
    assert_eq!(log.borrow().traps, BTreeSet::from([LINE_21, LINE_22]));
}

#[test]
fn resuming_twice_is_refused() {
    let (mut session, _) = stop_at_line_21(Origin::Attached);
    session.resume().unwrap();
    assert_eq!(session.resume(), Err(Refused::AlreadyRunning));
}

#[test]
fn a_refused_resume_is_remembered_until_it_works() {
    let (mut session, log) = stop_at_line_21(Origin::Attached);
    log.borrow_mut().refused_resumes = 2;
    assert!(session.resume().is_err());
    assert!(session.is_resuming() && session.is_moving());
    assert!(session.retry_resume().is_err());
    assert_eq!(session.problem().unwrap().operation, "resume");
    assert!(matches!(session.state(), State::Stopped(_)));
    session.retry_resume().unwrap();
    assert_eq!(*session.state(), State::Running);
    assert!(!session.is_resuming() && session.problem().is_none());
}

#[test]
fn a_stop_nobody_resumed_is_not_left_by_a_retry() {
    let (mut session, _) = stop_at_line_21(Origin::Attached);
    session.retry_resume().unwrap();
    assert!(matches!(session.state(), State::Stopped(_)));
    assert!(!session.is_moving());
}

#[test]
fn a_session_ends_the_way_it_began() {
    for (origin, how, call) in [
        (Origin::Launched, End::AsFound, "terminate"),
        (Origin::Attached, End::AsFound, "detach"),
        (Origin::Launched, End::Detach, "detach"),
        (Origin::Attached, End::Close, "terminate"),
    ] {
        let (mut session, log) = stop_at_line_21(origin);
        session.end(how).unwrap();
        assert!(matches!(session.state(), State::Ended(_)));
        assert_eq!(log.borrow().calls.last(), Some(&call), "{origin:?} {how:?}");
    }
}

#[test]
fn a_program_that_ends_while_detaching_is_not_reported_as_running() {
    let (mut session, log) = stop_at_line_21(Origin::Attached);
    log.borrow_mut().detached = Ok(Some(3));
    let ended = State::Ended(Ending::Exited { code: 3 });
    assert_eq!(session.end(End::AsFound), Ok(&ended));
}

#[test]
fn a_failed_detach_can_be_repeated() {
    let (mut session, log) = stop_at_line_21(Origin::Attached);
    log.borrow_mut().detached = Err(DebuggeeError {
        operation: "detach",
        code: 5,
    });
    assert!(session.end(End::AsFound).is_err());
    assert_eq!(*session.state(), State::Running);
    assert!(session.is_leaving() && session.problem().is_some());
    session.arm_breakpoints().unwrap();
    assert!(!session.is_leaving() && !session.is_silenced());
    log.borrow_mut().detached = Ok(None);
    assert_eq!(
        session.end(End::AsFound),
        Ok(&State::Ended(Ending::Detached))
    );
}

#[test]
fn a_program_with_other_code_gets_no_trap() {
    let log = Rc::new(RefCell::new(Log::default()));
    let mut memory = MemoryPieces::default();
    memory.put(LINE_21.0, &[0x90]);
    let script = Script {
        log: Rc::clone(&log),
        memory,
    };
    let mut session = Session::new(script, read_symbols(), Origin::Attached);
    let refused = session.set_breakpoint("Basket.pas", 21).unwrap_err();
    assert_eq!(refused, Refused::DifferentCode);
    assert!(log.borrow().traps.is_empty());
}

#[test]
fn nothing_works_after_the_end_except_asking_for_the_state() {
    let (mut session, log) = open(Origin::Attached);
    play(&mut session, &log, Event::Exited { code: 7 });
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(*session.state(), ended);
    assert_eq!(session.resume(), Err(Refused::Ended));
    assert_eq!(session.variables(), Err(Refused::Ended));
    assert!(session.set_breakpoint("Basket.pas", 21).is_err());
    assert_eq!(session.end(End::AsFound), Ok(&ended));
    assert!(log.borrow().calls.is_empty());
}

#[test]
fn a_program_that_will_not_close_is_reported_as_closing() {
    let (mut session, log) = stop_at_line_21(Origin::Launched);
    log.borrow_mut().ignores_terminate = true;
    assert_eq!(session.end(End::Close), Ok(&State::Closing));
    assert_eq!(session.resume(), Err(Refused::Closing));
    let state = play(&mut session, &log, Event::Exited { code: 1 });
    assert_eq!(state, State::Ended(Ending::Exited { code: 1 }));
}
