//! What the session remembers about exceptions, and when they or a pause stop
//! the program.
#![allow(clippy::unwrap_used, clippy::panic)]

mod script;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use fixtures::{DebugInfo, INTEGER, MemoryPieces, Procedure, build_empty_exe};
use script::{BASE, Log, Script};
use session::{
    Address, Code, End, Event, Origin, Raised, Refused, Registers, Session, State, StopReason,
    Symbols, ThreadId, Value,
};

const CODE: u32 = BASE + 0x1000;
const SYSTEM: u32 = 0x7000_0000;
const STACK: u32 = 0x10_0000;
const OBJECT: u32 = 0x20_0000;
const DELPHI: u32 = 0x0eed_fade;
const MAIN: ThreadId = ThreadId(7);
const OTHER: ThreadId = ThreadId(8);

/// `Sale.Count` stands at line 11 behind a call. Its frame is at `STACK`.
fn open(file: &str) -> (Session<Script>, Rc<RefCell<Log>>) {
    open_with(file, |_| ())
}

fn open_with(file: &str, more: impl FnOnce(&mut DebugInfo)) -> (Session<Script>, Rc<RefCell<Log>>) {
    let mut info = DebugInfo::new(file);
    info.procedure(&Procedure {
        name: "@Sale@Count$qqrv",
        section: 1,
        distance: 0,
        length: 0x20,
        frame_start: 3,
        frame_end: 0x20,
        locals: &[("Item", -8, INTEGER)],
        registers: &[],
    });
    info.line(1, 0, 10);
    info.line(1, 3, 11);
    more(&mut info);
    let mut code = [0x90; 0x20];
    code[..3].copy_from_slice(&[0x55, 0x8b, 0xec]);
    // A call of something outside the program.
    code[8] = 0xe8;
    code[9..13].copy_from_slice(&SYSTEM.wrapping_sub(CODE + 13).to_le_bytes());
    let mut exe = build_empty_exe();
    exe[0x200..0x220].copy_from_slice(&code);
    exe.extend(info.build());
    let mut memory = MemoryPieces::default();
    memory.put(CODE, &code);
    memory.put(STACK - 0x100, &[0; 0x1100]);
    memory.put_word(STACK - 8, 33);
    // A frame of Windows, called by `Sale.Count`.
    memory.put_word(STACK - 0x40, STACK);
    memory.put_word(STACK - 0x3c, CODE + 13);
    memory.put_exception(OBJECT, "ESampleError", "Wrong sum");
    let log = Rc::new(RefCell::new(Log::default()));
    log.borrow_mut().registers = Registers {
        instruction: Address(CODE + 5),
        frame: Address(STACK),
        stack: Address(STACK - 0x10),
    };
    let script = Script {
        log: Rc::clone(&log),
        memory,
    };
    let symbols = Symbols::read(exe).unwrap();
    (Session::new(script, symbols, Origin::Attached), log)
}

/// As Delphi raises it, from the given place.
fn raise_at(instruction: u32) -> Raised {
    Raised {
        thread: MAIN,
        code: DELPHI,
        at: Address(SYSTEM),
        arguments: vec![instruction, OBJECT, 0, 0, 0, STACK, STACK - 0x10],
        is_unhandled: false,
    }
}

fn raise() -> Raised {
    raise_at(CODE + 13)
}

fn play(session: &mut Session<Script>, log: &RefCell<Log>, raised: &Raised) -> State {
    let event = Event::Raised(raised.clone());
    log.borrow_mut().events.push_back(event);
    session.turn(Duration::ZERO).unwrap().clone()
}

fn is_at_exception(state: &State) -> bool {
    matches!(state, State::Stopped(stop) if stop.reason == StopReason::Exception)
}

/// The nearest line is the one of a caller when the procedure itself has lost its
/// lines. Then it is only probable.
#[test]
fn the_place_of_an_exception_is_doubtful_behind_code_without_its_lines() {
    for (lost, is_certain) in [(None, true), (Some(900), false)] {
        let (mut session, log) = open_with("Sale.pas", |info| {
            info.next_unit("Tools", "Tools.pas");
            info.procedure(&Procedure {
                name: "@Tools@Check$qqrv",
                section: 1,
                distance: 0x20,
                length: 0x20,
                frame_start: 3,
                frame_end: 0x20,
                locals: &[],
                registers: &[],
            });
            if let Some(number) = lost {
                info.line(1, 0x20, number);
                info.lose_line(number);
            }
        });
        // The frame of Windows from `open` now belongs to `Check`.
        let mut raised = raise_at(CODE + 0x28);
        raised.arguments[5] = STACK - 0x40;
        raised.arguments[6] = STACK - 0x60;
        play(&mut session, &log, &raised);
        let known = session.exceptions().next().unwrap();
        let nearest = known.place.as_ref().unwrap();
        assert_eq!((nearest.place.line, nearest.is_certain), (11, is_certain));
    }
}

#[test]
fn a_handled_exception_is_remembered_and_goes_to_the_program() {
    let (mut session, log) = open("Sale.pas");
    assert_eq!(play(&mut session, &log, &raise()), State::Running);
    assert_eq!(log.borrow().calls, ["resume"]);
    let known = session.exceptions().next().unwrap();
    assert_eq!(known.class.as_deref(), Some("ESampleError"));
    assert_eq!(known.message.as_deref(), Some("Wrong sum"));
    let nearest = known.place.as_ref().unwrap();
    assert_eq!((nearest.place.line, nearest.is_certain), (11, true));
    assert!(!known.is_unhandled);
}

#[test]
fn stops_on_exceptions_only_until_the_next_resume() {
    let (mut session, log) = open("Sale.pas");
    play(&mut session, &log, &raise());
    session.pause().unwrap();
    session.resume(true).unwrap();
    // Nothing of the program itself is on this stack.
    let mut foreign = raise_at(SYSTEM);
    foreign.arguments[5] = 0;
    assert_eq!(play(&mut session, &log, &foreign), State::Running);
    assert!(is_at_exception(&play(&mut session, &log, &raise())));
    session.resume(false).unwrap();
    assert_eq!(play(&mut session, &log, &raise()), State::Running);
    assert_eq!(session.exception_count(), 4);
}

/// The registers of the thread already belong to Windows then.
#[test]
fn shows_the_stack_and_variables_of_the_place_that_raised() {
    let (mut session, log) = open("Sale.pas");
    session.pause().unwrap();
    session.resume(true).unwrap();
    log.borrow_mut().registers.instruction = Address(SYSTEM);
    log.borrow_mut().registers.frame = Address(0);
    play(&mut session, &log, &raise());
    for thread in [None, Some(MAIN)] {
        let stack = session.stack(thread).unwrap();
        assert!(matches!(&stack.calls[0].code, Code::Own(place) if place.line == 11));
    }
    let variables = session.variables(1).unwrap();
    assert_eq!(variables.locals[0].value, Value::Integer(33));
    assert_eq!(session.place().unwrap().place.line, 11);
}

#[test]
fn keeps_the_last_five() {
    let (mut session, log) = open("Sale.pas");
    for at in 1..=6 {
        let mut raised = raise();
        raised.at = Address(at);
        play(&mut session, &log, &raised);
    }
    let kept: Vec<_> = session.exceptions().map(|known| known.at.0).collect();
    assert_eq!(kept, [6, 5, 4, 3, 2]);
    assert_eq!(session.exception_count(), 6);
}

/// Windows reports it twice. Another one may come between.
#[test]
fn an_unhandled_exception_always_stops_and_is_counted_once() {
    let (mut session, log) = open("Sale.pas");
    let mut raised = raise();
    let mut between = raise();
    between.thread = OTHER;
    play(&mut session, &log, &raised);
    play(&mut session, &log, &between);
    raised.is_unhandled = true;
    assert!(is_at_exception(&play(&mut session, &log, &raised)));
    let known: Vec<_> = session.exceptions().collect();
    assert_eq!(known.len(), 2);
    assert!(known[0].is_unhandled && known[0].thread == MAIN);
    assert!(!known[1].is_unhandled && known[1].thread == OTHER);
    assert_eq!(session.exception_count(), 2);
}

#[test]
fn an_exception_of_windows_has_a_code_and_an_address() {
    let (mut session, log) = open("Sale.pas");
    let raised = Raised {
        thread: MAIN,
        code: 0xc000_0005,
        at: Address(CODE + 5),
        // Looks like the arguments of Delphi, but means something else.
        ..raise()
    };
    play(&mut session, &log, &raised);
    let known = session.exceptions().next().unwrap();
    assert_eq!((known.code, known.at), (0xc000_0005, Address(CODE + 5)));
    assert_eq!((&known.class, &known.message), (&None, &None));
    assert_eq!(known.place.as_ref().unwrap().place.line, 11);
}

#[test]
fn an_unreadable_object_leaves_the_rest() {
    let (mut session, log) = open("Sale.pas");
    let mut raised = raise();
    raised.arguments[1] = 0x10;
    play(&mut session, &log, &raised);
    let known = session.exceptions().next().unwrap();
    assert_eq!((&known.class, &known.message), (&None, &None));
    assert!(known.place.is_some());
}

/// The message loop is below everything a Delphi program does. Otherwise every
/// exception inside a library would stop the program.
#[test]
fn the_main_block_behind_windows_is_not_an_own_line() {
    for (file, instruction, is_own) in [
        ("Sale.pas", SYSTEM, true),
        ("Sale.dpr", SYSTEM, false),
        ("Sale.dpr", CODE + 13, true),
    ] {
        let (mut session, log) = open(file);
        // A procedure of Windows called from the program.
        session.pause().unwrap();
        session.resume(true).unwrap();
        let mut raised = raise_at(instruction);
        if instruction == SYSTEM {
            raised.arguments[5] = STACK - 0x40;
            raised.arguments[6] = STACK - 0x50;
        }
        let state = play(&mut session, &log, &raised);
        assert_eq!(is_at_exception(&state), is_own, "{file} {instruction:x}");
        let known = session.exceptions().next().unwrap();
        assert_eq!(known.place.is_some(), is_own);
    }
}

#[test]
fn nothing_stops_a_program_that_was_let_go() {
    let (mut session, log) = open("Sale.pas");
    session.pause().unwrap();
    session.resume(true).unwrap();
    play(&mut session, &log, &raise());
    session.resume_silently().unwrap();
    let mut raised = raise();
    assert_eq!(play(&mut session, &log, &raised), State::Running);
    raised.is_unhandled = true;
    assert_eq!(play(&mut session, &log, &raised), State::Running);
    assert_eq!(session.exception_count(), 2);
    // Somebody is there again.
    session.arm_breakpoints().unwrap();
    assert!(is_at_exception(&play(&mut session, &log, &raise())));
}

#[test]
fn an_exception_does_not_stop_the_way_to_the_end() {
    let (mut session, log) = open("Sale.pas");
    let mut raised = raise();
    raised.is_unhandled = true;
    log.borrow_mut().events.push_back(Event::Raised(raised));
    assert!(matches!(session.end(End::Close), Ok(State::Ended(_))));
    assert_eq!(session.exception_count(), 0);
}

#[test]
fn a_pause_shows_the_main_thread_and_the_others() {
    let (mut session, _) = open("Sale.pas");
    assert_eq!(session.stack(None), Err(Refused::NotStopped));
    assert!(session.other_threads().is_err());
    let State::Stopped(stop) = session.pause().unwrap().clone() else {
        panic!("it runs");
    };
    assert_eq!((stop.number, stop.reason), (1, StopReason::Pause));
    assert_eq!(session.place().unwrap().place.line, 11);
    assert_eq!(session.stack(None), session.stack(Some(MAIN)));
    assert_eq!(session.other_threads(), Ok(vec![(OTHER, None)]));
    let other = session.stack(Some(OTHER)).unwrap();
    assert_eq!(other.calls[0].code, Code::System);
    let gone = session.stack(Some(ThreadId(9)));
    assert_eq!(gone, Err(Refused::NoSuchThread(vec![MAIN, OTHER])));
}

#[test]
fn what_happened_before_the_pause_is_not_lost() {
    let (mut session, log) = open("Sale.pas");
    session.set_breakpoint("Sale.pas", 11).unwrap();
    let hit = Event::TrapHit {
        thread: OTHER,
        at: Address(CODE + 3),
    };
    log.borrow_mut().events = [Event::Raised(raise()), hit].into();
    let state = session.pause().unwrap().clone();
    let State::Stopped(stop) = &state else {
        panic!("it runs");
    };
    assert!(matches!(stop.reason, StopReason::Breakpoint { .. }));
    assert_eq!(session.exception_count(), 1);
    // Asking twice changes nothing.
    let calls = log.borrow().calls.clone();
    assert_eq!(*session.pause().unwrap(), state);
    assert_eq!(log.borrow().calls, calls);
}

#[test]
fn a_pause_that_never_comes_is_an_error() {
    let (mut session, log) = open("Sale.pas");
    let events = std::iter::repeat_n(Event::Raised(raise()), 200);
    log.borrow_mut().events = events.collect();
    assert_eq!(session.pause(), Err(Refused::NotStopped));
    assert_eq!(*session.state(), State::Running);
}

#[test]
fn a_pause_takes_back_a_refused_resume() {
    let (mut session, log) = open("Sale.pas");
    session.pause().unwrap();
    log.borrow_mut().refused_resumes = 1;
    assert!(session.resume(false).is_err());
    assert!(session.is_resuming());
    session.pause().unwrap();
    session.retry_resume().unwrap();
    assert!(matches!(session.state(), State::Stopped(_)));
    assert!(session.problem().is_none());
}
