//! Where a step ends. The story is the one from the rules: `Compare` is called
//! by a library, `Count` called the library, and `Close` called `Count`.
#![allow(clippy::unwrap_used, clippy::panic)]

mod script;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use fixtures::{DebugInfo, MemoryPieces, Procedure, build_empty_exe};
use script::{BASE, Log, Script};
use session::{
    Address, DebuggeeError, End, Event, How, Origin, Raised, Refused, Registers, Session, State,
    StepNote, StepProgress, Stepped, StopReason, Symbols, ThreadId,
};

const CODE: u32 = BASE + 0x1000;
const SYSTEM: u32 = 0x7000_0000;
const TOP: u32 = 0x10_0000;
const OWN: ThreadId = ThreadId(7);
const OTHER: ThreadId = ThreadId(8);

/// Procedures 0x20 bytes long. `begin` is line 10, 20 and so on, the next line
/// starts at 3, the one after it at 0x10.
const COMPARE: u32 = 0;
const SORT: u32 = 1;
const COUNT: u32 = 2;
const CLOSE: u32 = 3;
const OLD: u32 = 4;
const MAIN: u32 = 5;
const HANDLER: u32 = 6;
const QUICK: u32 = 7;

/// Name, has lines, builds a frame.
const NAMES: [(&str, bool, bool); 8] = [
    ("@Sale@Compare$qqrv", true, true),
    ("@Lists@Sort$qqrv", false, false),
    ("@Sale@Count$qqrv", true, true),
    ("@Sale@Close$qqrv", true, true),
    ("@Sale@Old$qqrv", true, true),
    ("@Shop@Shop$qqrv", true, true),
    ("@Forms@Handle$qqrv", false, true),
    ("@Sale@Quick$qqrv", true, false),
];

fn at(procedure: u32, distance: u32) -> u32 {
    CODE + 0x20 * procedure + distance
}

fn call(from: u32, to: u32) -> [u8; 5] {
    let [a, b, c, d] = to.wrapping_sub(from + 5).to_le_bytes();
    [0xe8, a, b, c, d]
}

/// Calls in the code: `Compare` calls itself in line 11 and `Sort` in line 12,
/// and has a return in line 11,
/// `Sort` calls `Compare` through a register. The others call as named.
fn read_code() -> Vec<u8> {
    let mut code = vec![0x90; 0x100];
    let mut put = |place: u32, bytes: &[u8]| {
        let start = usize::try_from(place - CODE).unwrap();
        code[start..start + bytes.len()].copy_from_slice(bytes);
    };
    for (index, (_, _, has_frame)) in (0..).zip(NAMES) {
        if has_frame {
            put(at(index, 0), &[0x55, 0x8b, 0xec]);
        }
    }
    put(at(COMPARE, 4), &call(at(COMPARE, 4), at(COMPARE, 0)));
    put(at(COMPARE, 0xe), &[0xc3]);
    put(at(COMPARE, 0x1f), &[0xc3]);
    put(at(COMPARE, 0x10), &call(at(COMPARE, 0x10), at(SORT, 0)));
    put(at(SORT, 4), &[0xff, 0xd3]);
    put(at(COUNT, 8), &call(at(COUNT, 8), at(SORT, 0)));
    put(at(CLOSE, 0xb), &call(at(CLOSE, 0xb), at(COUNT, 0)));
    put(at(OLD, 8), &call(at(OLD, 8), at(SORT, 0)));
    put(at(MAIN, 8), &call(at(MAIN, 8), SYSTEM));
    put(at(HANDLER, 8), &[0xff, 0xd3]);
    // The program has a trap of its own.
    put(at(QUICK, 0), &[0xcc]);
    put(at(QUICK, 0xb), &call(at(QUICK, 0xb), at(QUICK, 0)));
    code
}

/// With `has_lost_line` one more line has an address that cannot be used.
fn read_symbols(file: &str, has_lost_line: bool) -> Symbols {
    let mut exe = build_empty_exe();
    exe[0x200..0x300].copy_from_slice(&read_code());
    let mut info = DebugInfo::new(file);
    for (index, (name, has_lines, has_frame)) in (0..).zip(NAMES) {
        let distance = 0x20 * index;
        info.procedure(&Procedure {
            name,
            section: 1,
            distance,
            length: 0x20,
            frame_start: if has_frame { 3 } else { 0 },
            // `Old` removes its frame in the last line.
            frame_end: if index == OLD { 0x10 } else { 0x20 },
            locals: &[],
            registers: &[],
        });
        if has_lines {
            let line = 10 * (u16::try_from(index).unwrap() + 1);
            info.line(1, distance, line);
            info.line(1, distance + 3, line + 1);
            info.line(1, distance + 0x10, line + 2);
        }
    }
    if has_lost_line {
        info.line(1, 0x18, 900);
        info.lose_line(900);
    }
    exe.extend(info.build());
    Symbols::read(exe).unwrap()
}

fn registers(instruction: u32, stack: u32, frame: u32) -> Registers {
    Registers {
        instruction: Address(instruction),
        frame: Address(frame),
        stack: Address(stack),
    }
}

struct Scene {
    session: Session<Script>,
    log: Rc<RefCell<Log>>,
}

/// `Compare` stands in a line with its frame at `FRAME`.
const FRAME: u32 = TOP + 0x100;
const STACK: u32 = FRAME - 0x10;

impl Scene {
    /// Words are written at the given places of the stack.
    fn new(file: &str, words: &[(u32, u32)], line: u32) -> Self {
        Self::with_symbols(read_symbols(file, false), file, words, line)
    }

    fn with_symbols(symbols: Symbols, file: &str, words: &[(u32, u32)], line: u32) -> Self {
        let mut memory = MemoryPieces::default();
        memory.put(CODE, &read_code());
        memory.put(SYSTEM, &[0x90; 0x100]);
        memory.put(SYSTEM + 0x1e, &[0xff, 0xd3]);
        memory.put(TOP, &[0; 0x1_2000]);
        for (place, word) in words {
            memory.put_word(*place, *word);
        }
        let log = Rc::new(RefCell::new(Log::default()));
        let script = Script {
            log: Rc::clone(&log),
            memory,
        };
        let mut session = Session::new(script, symbols, Origin::Attached);
        let breakpoint = session.set_breakpoint(file, line).unwrap();
        let place = breakpoint.places[0];
        log.borrow_mut().registers = registers(place.0, STACK, FRAME);
        let hit = Event::TrapHit {
            thread: OWN,
            at: place,
        };
        log.borrow_mut().events.push_back(hit);
        session.turn(Duration::ZERO).unwrap();
        session.remove_breakpoint(1).unwrap();
        log.borrow_mut().calls.clear();
        Self { session, log }
    }

    /// The stack of the story. `Sort` leaves no frame, so the frame above
    /// `Compare` belongs to `Count`. An address from `Old` was left behind.
    fn in_compare(line: u32) -> Self {
        Self::in_changed_compare(line, &[])
    }

    /// `changes` are words in memory that differ from the file.
    fn in_changed_compare(line: u32, changes: &[(u32, u32)]) -> Self {
        let words = [
            // The next call of line 12 leaves this.
            (STACK - 4, at(COMPARE, 0x15)),
            (FRAME, FRAME + 0x40),
            (FRAME + 4, at(SORT, 6)),
            (FRAME + 0x10, at(OLD, 13)),
            (FRAME + 0x20, at(COUNT, 13)),
            (FRAME + 0x40, FRAME + 0x80),
            (FRAME + 0x44, at(CLOSE, 0x10)),
            (FRAME + 0x80, 0),
        ];
        Self::new("Sale.pas", &[&words, changes].concat(), line)
    }

    /// The same stack, but nobody can tell whether `Sort` has lines.
    fn in_compare_with_a_lost_line(line: u32) -> Self {
        let words = [
            (STACK - 4, at(COMPARE, 0x15)),
            (FRAME, FRAME + 0x40),
            (FRAME + 4, at(SORT, 6)),
            (FRAME + 0x20, at(COUNT, 13)),
            (FRAME + 0x40, FRAME + 0x80),
            (FRAME + 0x44, at(CLOSE, 0x10)),
            (FRAME + 0x80, 0),
        ];
        let symbols = read_symbols("Sale.pas", true);
        Self::with_symbols(symbols, "Sale.pas", &words, line)
    }

    /// The program runs alone up to a trap.
    fn hit(&mut self, thread: ThreadId, instruction: u32, stack: u32) -> &State {
        self.hit_in(thread, instruction, stack, FRAME)
    }

    fn hit_in(&mut self, thread: ThreadId, instruction: u32, stack: u32, frame: u32) -> &State {
        let at = Address(instruction);
        let mut log = self.log.borrow_mut();
        assert!(log.traps.contains(&at), "no trap at {instruction:x}");
        let now = registers(instruction, stack, frame);
        match thread {
            OWN => log.registers = now,
            _ => log.other = now,
        }
        log.events.push_back(Event::TrapHit { thread, at });
        drop(log);
        self.session.turn(Duration::from_secs(1)).unwrap()
    }

    fn turn(&mut self) -> &State {
        self.session.turn(Duration::from_secs(1)).unwrap()
    }

    /// The next single instructions lead there.
    fn lead(&self, places: &[(u32, u32)]) {
        let places = places
            .iter()
            .map(|(at, stack)| registers(*at, *stack, FRAME));
        self.log.borrow_mut().places.extend(places);
    }

    fn line(&self) -> u32 {
        self.session.place().unwrap().place.line
    }

    /// Of a step that ended at a beginning or behind a call.
    fn note(&self) -> Option<StepNote> {
        assert!(!self.skipped_beginning());
        match self.session.state() {
            State::Stopped(stop) => match stop.reason {
                StopReason::Step { note, .. } => note,
                _ => panic!("{stop:?}"),
            },
            state => panic!("{state:?}"),
        }
    }

    fn skipped_beginning(&self) -> bool {
        matches!(self.session.state(), State::Stopped(stop)
            if matches!(stop.reason, StopReason::Step { skipped_beginning: true, .. }))
    }

    fn has_no_traps(&self) -> bool {
        self.log.borrow().traps.is_empty()
    }
}

fn raise(thread: ThreadId, is_unhandled: bool) -> Event {
    Event::Raised(Raised {
        thread,
        code: 0xc000_0005,
        at: Address(SYSTEM),
        arguments: Vec::new(),
        is_unhandled,
    })
}

#[test]
fn over_passes_a_call_and_ends_in_the_next_line() {
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Over).unwrap();
    assert_eq!(*scene.session.state(), State::Running);
    scene.lead(&[(at(COMPARE, 4), STACK)]);
    assert_eq!(*scene.turn(), State::Running);
    // Only the call ran freely.
    assert_eq!(scene.log.borrow().calls, ["step", "resume"]);
    scene.lead(&[(at(COMPARE, 0x10), STACK)]);
    scene.hit(OWN, at(COMPARE, 9), STACK);
    scene.turn();
    assert_eq!((scene.line(), scene.note()), (12, None));
    assert!(scene.has_no_traps());
}

#[test]
fn a_step_ends_in_its_own_call_of_a_recursive_procedure() {
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 4), STACK)]);
    scene.turn();
    let deeper = scene.hit(OWN, at(COMPARE, 9), STACK - 0x20);
    assert_eq!(*deeper, State::Running);
    scene.lead(&[(at(COMPARE, 0x10), STACK)]);
    scene.hit(OWN, at(COMPARE, 9), STACK);
    scene.turn();
    assert_eq!(scene.line(), 12);
}

#[test]
fn another_thread_passes_the_traps_of_a_step() {
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 4), STACK)]);
    scene.turn();
    let other = scene.hit(OTHER, at(COMPARE, 9), STACK);
    assert_eq!(*other, State::Running);
    // It still waits for its own thread.
    assert!(!scene.has_no_traps());
    assert_eq!(scene.log.borrow().calls, ["step", "resume", "resume"]);
}

#[test]
fn into_stops_behind_the_beginning_of_an_own_procedure() {
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Into).unwrap();
    scene.lead(&[(at(COMPARE, 4), STACK), (at(COMPARE, 0), STACK - 4)]);
    scene.turn();
    let state = scene.hit(OWN, at(COMPARE, 3), STACK - 0x20);
    assert!(matches!(state, State::Stopped(_)));
    assert_eq!((scene.line(), scene.note()), (11, None));
    assert!(scene.has_no_traps());
}

#[test]
fn into_a_library_passes_it_and_says_so() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Into).unwrap();
    scene.lead(&[(at(SORT, 0), STACK - 4)]);
    assert_eq!(*scene.turn(), State::Running);
    // `end` and the return are one line here, so the procedure is left.
    scene.lead(&[(at(COMPARE, 3), STACK)]);
    scene.hit(OWN, at(COMPARE, 0x15), STACK);
    scene.turn();
    assert_eq!(scene.note(), Some(StepNote::NotEntered));
}

/// `Sort` looks like a library, but its lines may be the ones that are lost.
#[test]
fn a_procedure_without_its_lines_is_not_passed_in_silence() {
    let mut scene = Scene::in_compare_with_a_lost_line(12);
    let stack = scene.session.stack(None).unwrap();
    let lost: Vec<_> = stack.calls.iter().map(|call| call.lost_lines).collect();
    assert_eq!(lost, [0, 1, 0, 0]);
    scene.session.step(How::Into).unwrap();
    scene.lead(&[(at(SORT, 0), STACK - 4)]);
    scene.turn();
    scene.lead(&[(at(COMPARE, 3), STACK)]);
    scene.hit(OWN, at(COMPARE, 0x15), STACK);
    scene.turn();
    assert_eq!(scene.note(), Some(StepNote::MissedLines));

    let mut scene = Scene::in_compare_with_a_lost_line(12);
    scene.session.step(How::Out).unwrap();
    scene.hit(OWN, at(COUNT, 13), FRAME + 0x24);
    assert_eq!(scene.note(), Some(StepNote::MissedCaller));
}

/// Three rows of the rules for an uncertain caller.
#[test]
fn out_waits_for_the_caller_that_really_comes() {
    for (back, slot, line, note) in [
        (at(COUNT, 13), FRAME + 0x20, 31, None),
        (
            at(CLOSE, 0x10),
            FRAME + 0x44,
            41,
            Some(StepNote::MissedCaller),
        ),
    ] {
        let mut scene = Scene::in_compare(12);
        scene.session.step(How::Out).unwrap();
        assert_eq!(
            scene.session.step_progress(),
            Some(StepProgress::Going {
                is_uncertain: false
            })
        );
        let traps = [at(COUNT, 13), at(CLOSE, 0x10), at(OLD, 13)].map(Address);
        assert_eq!(scene.log.borrow().traps, traps.into());
        // Another thread passes here with any stack.
        assert_eq!(*scene.hit(OTHER, back, slot + 0x100), State::Running);
        // `Sort` calls again and something below runs the same code.
        assert_eq!(*scene.hit(OWN, back, slot), State::Running);
        assert_eq!(*scene.hit(OTHER, back, slot + 4), State::Running);
        scene.hit(OWN, back, slot + 4);
        assert_eq!((scene.line(), scene.note()), (line, note));
        assert!(scene.has_no_traps());
    }
}

#[test]
fn a_step_after_a_return_shows_the_line_behind_the_call() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    // The call was the last instruction of line 41.
    scene.hit(OWN, at(CLOSE, 0x10), FRAME + 0x48);
    assert_eq!(scene.line(), 41);
    scene.log.borrow_mut().calls.clear();
    // Even a refusal does not move it to the next line.
    scene.log.borrow_mut().refused_resumes = 1;
    scene.session.step(How::Out).unwrap();
    assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
    assert_eq!(scene.line(), 41);
    scene.session.step(How::Over).unwrap();
    scene.turn();
    assert_eq!(scene.line(), 42);
    assert!(scene.log.borrow().calls.is_empty(), "nothing had to run");
}

#[test]
fn leaving_the_last_line_leads_to_the_caller() {
    // `Compare` as if `Close` had called it.
    let words = [(FRAME, FRAME + 0x40), (FRAME + 4, at(CLOSE, 0x10))];
    let mut scene = Scene::new("Sale.pas", &words, 12);
    scene.session.step(How::Over).unwrap();
    scene.lead(&[]);
    scene.turn();
    scene.lead(&[(at(CLOSE, 0x10), FRAME + 8)]);
    scene.hit(OWN, at(COMPARE, 0x15), STACK);
    scene.turn();
    assert_eq!((scene.line(), scene.note()), (41, None));
}

/// `Compare` handles a click: only the message loop is below it.
fn handle_click(line: u32) -> Scene {
    Scene::new(
        "Shop.dpr",
        &[
            (FRAME, FRAME + 0x40),
            (FRAME + 4, at(HANDLER, 0xa)),
            (FRAME + 0x20, at(MAIN, 13)),
            (FRAME + 0x40, FRAME + 0x80),
            (FRAME + 0x44, SYSTEM + 0x20),
            (FRAME + 0x80, FRAME + 0xc0),
            (FRAME + 0x84, at(MAIN, 13)),
            (FRAME + 0xc0, 0),
        ],
        line,
    )
}

#[test]
fn out_without_an_own_caller_ends_with_the_procedure() {
    let mut scene = handle_click(12);
    scene.session.step(How::Out).unwrap();
    let going = StepProgress::Going {
        is_uncertain: false,
    };
    assert_eq!(scene.session.step_progress(), Some(going));
    scene.hit(OWN, at(HANDLER, 0xa), FRAME + 8);
    assert_eq!(*scene.session.state(), State::Running);
    assert_eq!(scene.session.step_progress(), Some(StepProgress::NoCaller));
    assert!(scene.has_no_traps());
}

/// The rest of the procedure still belongs to the step.
#[test]
fn an_exception_before_the_procedure_ends_stops_a_step_out_of_it() {
    let mut scene = handle_click(12);
    scene.session.step(How::Out).unwrap();
    scene.log.borrow_mut().events.push_back(raise(OWN, false));
    assert!(matches!(scene.turn(), State::Stopped(stop)
        if stop.reason == StopReason::Exception));
}

#[test]
fn leaving_the_last_line_without_an_own_caller_ends_at_once() {
    let mut scene = handle_click(12);
    scene.session.step(How::Over).unwrap();
    scene.turn();
    scene.lead(&[(at(HANDLER, 0xa), FRAME + 8)]);
    scene.hit(OWN, at(COMPARE, 0x15), STACK);
    scene.log.borrow_mut().calls.clear();
    assert_eq!(*scene.turn(), State::Running);
    assert_eq!(scene.session.step_progress(), Some(StepProgress::NoCaller));
    assert!(scene.has_no_traps());
    assert_eq!(scene.log.borrow().calls, ["step", "resume"]);
}

/// All candidates are old. A library further out proves that none is left.
#[test]
fn wrong_candidates_end_with_the_library_that_called_them() {
    let mut scene = Scene::new(
        "Sale.pas",
        &[
            (FRAME, FRAME + 0x40),
            (FRAME + 4, at(SORT, 6)),
            (FRAME + 0x10, at(OLD, 13)),
            (FRAME + 0x40, FRAME + 0x80),
            (FRAME + 0x44, at(HANDLER, 0xa)),
            (FRAME + 0x80, 0),
        ],
        12,
    );
    scene.session.step(How::Out).unwrap();
    let uncertain = StepProgress::Going { is_uncertain: true };
    assert_eq!(scene.session.step_progress(), Some(uncertain));
    // The same library deeper on the stack proves nothing.
    scene.hit(OWN, at(HANDLER, 0xa), FRAME + 0x44);
    assert_eq!(scene.session.step_progress(), Some(uncertain));
    scene.hit(OWN, at(HANDLER, 0xa), FRAME + 0x48);
    assert_eq!(scene.session.step_progress(), Some(StepProgress::NoCaller));
    assert!(scene.has_no_traps());
}

#[test]
fn a_breakpoint_on_the_way_ends_the_step_in_any_thread() {
    for thread in [OWN, OTHER] {
        let mut scene = Scene::in_compare(12);
        scene.session.set_breakpoint("Sale.pas", 51).unwrap();
        scene.session.step(How::Out).unwrap();
        let state = scene.hit(thread, at(OLD, 3), STACK - 0x40);
        assert!(matches!(state, State::Stopped(stop)
            if matches!(stop.reason, StopReason::Breakpoint { .. })));
        let traps = [Address(at(OLD, 3))];
        assert_eq!(scene.log.borrow().traps, traps.into());
    }
}

/// The trap behind the call belongs to a breakpoint as well.
#[test]
fn a_step_leaves_the_traps_of_breakpoints() {
    let mut scene = Scene::in_compare(12);
    scene.session.set_breakpoint("Sale.pas", 42).unwrap();
    scene.session.set_breakpoint("Sale.pas", 41).unwrap();
    scene.session.step(How::Out).unwrap();
    scene.hit(OWN, at(COUNT, 13), FRAME + 0x24);
    let own = [at(CLOSE, 3), at(CLOSE, 0x10)].map(Address);
    assert_eq!(scene.log.borrow().traps, own.into());
}

/// Going on from there would pass it without a report.
#[test]
fn a_step_that_ends_at_a_breakpoint_counts_as_a_hit() {
    let mut scene = Scene::in_compare(11);
    let id = scene.session.set_breakpoint("Sale.pas", 12).unwrap().id;
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 0x10), STACK)]);
    let state = scene.turn().clone();
    assert!(matches!(state, State::Stopped(stop)
        if matches!(stop.reason, StopReason::Breakpoint { id: found, .. } if found == id)));
    assert_eq!(scene.session.breakpoints()[0].hits, 1);
}

#[test]
fn only_an_exception_in_the_stepping_thread_ends_the_step() {
    for stop_on_exceptions in [false, true] {
        for (thread, is_unhandled, ends) in [
            (OTHER, false, false),
            (OTHER, true, true),
            (OWN, false, true),
        ] {
            let mut scene = Scene::in_compare(12);
            if stop_on_exceptions {
                // Reaches the same line again with the option turned on.
                scene.session.set_breakpoint("Sale.pas", 12).unwrap();
                scene.session.resume(true).unwrap();
                scene.hit(OWN, at(COMPARE, 0x10), STACK);
            }
            scene.session.step(How::Out).unwrap();
            let event = raise(thread, is_unhandled);
            scene.log.borrow_mut().events.push_back(event);
            let is_stopped = matches!(scene.turn(), State::Stopped(_));
            assert_eq!(is_stopped, ends, "{thread:?} {is_unhandled}");
            assert_eq!(scene.session.step_progress().is_none(), ends);
            assert_eq!(scene.session.exception_count(), 1);
        }
    }
}

#[test]
fn an_exception_of_a_single_instruction_ends_the_step() {
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Over).unwrap();
    let event = Ok(Stepped::Event(raise(OWN, false)));
    scene.log.borrow_mut().steps.push_back(event);
    assert!(matches!(scene.turn(), State::Stopped(stop)
        if stop.reason == StopReason::Exception));
}

#[test]
fn a_step_begins_only_at_a_known_line() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    assert_eq!(scene.session.step(How::Over), Err(Refused::NotStopped));
    scene.session.pause().unwrap();
    assert_eq!(scene.session.step(How::Over), Err(Refused::CannotStep));
    scene.session.resume(false).unwrap();
    let event = raise(OWN, true);
    scene.log.borrow_mut().events.push_back(event);
    scene.turn();
    assert_eq!(scene.session.step(How::Over), Err(Refused::CannotStep));
}

#[test]
fn a_pause_and_an_end_give_up_the_step() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    // Another thread was faster than the pause.
    let late = Event::TrapHit {
        thread: OTHER,
        at: Address(at(COUNT, 13)),
    };
    scene.log.borrow_mut().events.push_back(late);
    let state = scene.session.pause().unwrap();
    assert!(matches!(state, State::Stopped(stop) if stop.reason == StopReason::Pause));
    assert!(scene.has_no_traps() && scene.session.step_progress().is_none());
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    scene.session.end(End::Detach).unwrap();
    assert!(scene.has_no_traps() && scene.session.step_progress().is_none());
}

#[test]
fn a_step_that_was_faster_than_the_pause_is_shown() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    let hit = Event::TrapHit {
        thread: OWN,
        at: Address(at(COUNT, 13)),
    };
    scene.log.borrow_mut().events.push_back(hit);
    scene.log.borrow_mut().registers = registers(at(COUNT, 13), FRAME + 0x24, FRAME);
    scene.session.pause().unwrap();
    assert_eq!((scene.line(), scene.note()), (31, None));
    // Back from a call the step goes on, so here the pause is first.
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 4), STACK)]);
    scene.turn();
    let back = Event::TrapHit {
        thread: OWN,
        at: Address(at(COMPARE, 9)),
    };
    scene.log.borrow_mut().events.push_back(back);
    scene.log.borrow_mut().registers = registers(at(COMPARE, 9), STACK, FRAME);
    let state = scene.session.pause().unwrap();
    assert!(matches!(state, State::Stopped(stop) if stop.reason == StopReason::Pause));
    assert_eq!(scene.log.borrow().calls, ["step", "resume", "pause"]);
    assert!(scene.has_no_traps());
}

#[test]
fn a_refused_pause_does_not_give_up_the_step() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    scene.log.borrow_mut().refused_pauses = 1;
    assert!(scene.session.pause().is_err());
    assert!(scene.session.step_progress().is_some());
    scene.hit(OWN, at(COUNT, 13), FRAME + 0x24);
    assert_eq!((scene.line(), scene.note()), (31, None));
}

/// The last instruction leads into the same procedure, one call further out.
#[test]
fn the_end_of_a_recursive_call_leads_to_the_line_of_the_call() {
    for how in [How::Over, How::Into] {
        let words = [(FRAME, FRAME + 0x40), (FRAME + 4, at(COMPARE, 9))];
        let mut scene = Scene::new("Sale.pas", &words, 12);
        scene.lead(&[(at(COMPARE, 0x1f), FRAME + 4), (at(COMPARE, 9), FRAME + 8)]);
        scene.log.borrow_mut().registers = registers(at(COMPARE, 0x16), STACK, FRAME);
        scene.session.step(how).unwrap();
        scene.turn();
        assert_eq!((scene.line(), scene.note()), (11, None), "{how:?}");
        let is_return = matches!(scene.session.state(), State::Stopped(stop)
            if matches!(stop.reason, StopReason::Step { is_return: true, .. }));
        assert!(is_return, "{how:?}");
    }
}

/// `finally` ends with a return that only jumps, here behind a call of another
/// procedure.
#[test]
fn a_return_inside_the_procedure_does_not_end_the_step() {
    let mut scene = Scene::in_compare(11);
    scene.log.borrow_mut().registers = registers(at(COMPARE, 0xe), STACK, FRAME);
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 0x15), STACK)]);
    scene.turn();
    assert_eq!((scene.line(), scene.skipped_beginning()), (12, true));
    let is_return = matches!(scene.session.state(), State::Stopped(stop)
        if matches!(stop.reason, StopReason::Step { is_return: true, .. }));
    assert!(!is_return);
}

#[test]
fn a_breakpoint_in_the_line_of_the_step_stops_every_round() {
    let mut scene = Scene::in_compare(12);
    scene.session.set_breakpoint("Sale.pas", 12).unwrap();
    for hits in 1..3 {
        scene.session.step(How::Over).unwrap();
        // Behind the call the line begins again.
        scene.turn();
        scene.lead(&[(at(COMPARE, 0x10), STACK)]);
        scene.hit(OWN, at(COMPARE, 0x15), STACK);
        scene.turn();
        assert!(matches!(scene.session.state(), State::Stopped(stop)
            if matches!(stop.reason, StopReason::Breakpoint { .. })));
        assert_eq!(scene.session.breakpoints()[0].hits, hits);
    }
}

/// Over a branch that was not taken, whose end has no line of its own.
#[test]
fn a_jump_into_a_line_is_not_its_beginning() {
    let step_to = |from: u32, places: &[(u32, u32)]| {
        let mut scene = Scene::in_compare(from);
        // Not the call the line begins with.
        let start = if from == 11 { 0xa } else { 0x16 };
        scene.log.borrow_mut().registers = registers(at(COMPARE, start), STACK, FRAME);
        scene.session.step(How::Over).unwrap();
        scene.lead(places);
        scene.turn();
        (scene.line(), scene.skipped_beginning())
    };
    assert_eq!(step_to(11, &[(at(COMPARE, 0x18), STACK)]), (12, true));
    assert_eq!(step_to(11, &[(at(COMPARE, 0x10), STACK)]), (12, false));
    // The next round of a loop.
    assert_eq!(step_to(12, &[(at(COMPARE, 3), STACK)]), (11, false));

    // The next step begins in the middle and ends at a beginning.
    let mut scene = Scene::in_compare(11);
    scene.log.borrow_mut().registers = registers(at(COMPARE, 0xa), STACK, FRAME);
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 0x18), STACK)]);
    scene.turn();
    scene.session.step(How::Over).unwrap();
    scene.lead(&[(at(COMPARE, 3), STACK)]);
    scene.turn();
    assert_eq!((scene.line(), scene.skipped_beginning()), (11, false));
}

/// Behind a library with a large variable.
#[test]
fn out_finds_a_certain_caller_far_away() {
    let far = FRAME + 0x1_1000;
    let words = [
        (FRAME, far),
        (FRAME + 4, at(HANDLER, 10)),
        (far + 4, at(COUNT, 13)),
    ];
    let mut scene = Scene::new("Sale.pas", &words, 12);
    scene.session.step(How::Out).unwrap();
    assert!(matches!(
        scene.session.step_progress(),
        Some(StepProgress::Going {
            is_uncertain: false
        })
    ));
    scene.hit(OWN, at(COUNT, 13), far + 8);
    assert_eq!(scene.line(), 31);
}

/// The thread already stands in the procedure that the step enters.
#[test]
fn an_entry_refused_by_windows_can_be_repeated() {
    let mut scene = Scene::in_compare(11);
    scene.log.borrow_mut().broken_trap = Some(Address(at(COMPARE, 3)));
    scene.session.step(How::Into).unwrap();
    scene.lead(&[(at(COMPARE, 4), STACK), (at(COMPARE, 0), STACK - 4)]);
    scene.turn();
    assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
    scene.log.borrow_mut().broken_trap = None;
    scene.session.step(How::Into).unwrap();
    scene.hit(OWN, at(COMPARE, 3), STACK - 0x20);
    assert_eq!((scene.line(), scene.note()), (11, None));
}

/// Windows refuses when the thread is already in the library.
#[test]
fn a_step_refused_in_a_library_can_be_repeated() {
    let back = Address(at(COMPARE, 0x15));
    for is_trap_refused in [true, false] {
        let mut scene = Scene::in_compare(12);
        scene.session.step(How::Into).unwrap();
        match is_trap_refused {
            true => scene.log.borrow_mut().broken_trap = Some(back),
            false => scene.log.borrow_mut().refused_resumes = 1,
        }
        scene.lead(&[(at(SORT, 0), STACK - 4)]);
        scene.turn();
        assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
        assert_eq!(scene.line(), 12);
        assert!(scene.has_no_traps());
        // Another kind of step cannot begin in a library.
        let other = Err(Refused::OtherStep(How::Into));
        assert_eq!(scene.session.step(How::Over), other);
        scene.log.borrow_mut().broken_trap = None;
        // A refused `resume` leaves the program where the step ended.
        scene.log.borrow_mut().refused_resumes = 1;
        assert!(scene.session.resume(false).is_err());
        assert_eq!(scene.session.step(How::Over), other);
        scene.session.step(How::Into).unwrap();
        assert_eq!(*scene.session.state(), State::Running);
        scene.lead(&[(at(COMPARE, 3), STACK)]);
        scene.hit(OWN, back.0, STACK);
        scene.turn();
        assert_eq!(scene.note(), Some(StepNote::NotEntered));
    }
    // Also on the way back to the caller.
    let mut scene = Scene::in_compare(12);
    scene.log.borrow_mut().registers = registers(at(COMPARE, 0x1f), FRAME + 4, FRAME + 0x40);
    scene.session.step(How::Over).unwrap();
    scene.log.borrow_mut().refused_resumes = 1;
    let sort = registers(at(SORT, 6), FRAME + 8, FRAME + 0x40);
    scene.log.borrow_mut().places.push_back(sort);
    scene.turn();
    assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
    scene.session.step(How::Over).unwrap();
    scene.hit(OWN, at(COUNT, 13), FRAME + 0x24);
    assert_eq!((scene.line(), scene.note()), (31, None));
}

/// The program already stands between two instructions.
#[test]
fn a_pause_between_instructions_needs_nothing_from_windows() {
    let mut scene = Scene::in_compare(11);
    scene.session.step(How::Over).unwrap();
    let state = scene.session.pause().unwrap();
    assert!(matches!(state, State::Stopped(stop) if stop.reason == StopReason::Pause));
    assert!(scene.log.borrow().calls.is_empty());
}

#[test]
fn a_refused_step_leaves_the_program_standing_and_can_be_repeated() {
    let error = DebuggeeError {
        operation: "resume",
        code: 5,
    };
    let mut scene = Scene::in_compare(12);
    scene.log.borrow_mut().refused_resumes = 1;
    scene.session.step(How::Out).unwrap();
    assert_eq!(
        (scene.line(), scene.note()),
        (12, Some(StepNote::Refused(error)))
    );
    assert!(scene.has_no_traps() && !scene.session.is_resuming());
    scene.log.borrow_mut().broken_trap = Some(Address(at(COUNT, 13)));
    scene.session.step(How::Out).unwrap();
    assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
    assert!(scene.has_no_traps());
    scene.log.borrow_mut().broken_trap = None;
    scene.session.step(How::Out).unwrap();
    assert_eq!(*scene.session.state(), State::Running);
    let mut scene = Scene::in_compare(11);
    scene.log.borrow_mut().steps.push_back(Err(error));
    scene.session.step(How::Over).unwrap();
    scene.turn();
    assert_eq!(scene.note(), Some(StepNote::Refused(error)));
}

#[test]
fn a_step_ends_with_its_thread() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    scene
        .log
        .borrow_mut()
        .threads
        .retain(|thread| *thread != OWN);
    assert_eq!(*scene.turn(), State::Running);
    assert_eq!(scene.session.step_progress(), Some(StepProgress::Lost));
    assert!(scene.has_no_traps());
}

#[test]
fn the_end_of_the_program_ends_the_step() {
    let mut scene = Scene::in_compare(12);
    scene.session.step(How::Out).unwrap();
    let event = Event::Exited { code: 3 };
    scene.log.borrow_mut().events.push_back(event);
    assert!(matches!(scene.turn(), State::Ended(_)));
    assert!(scene.session.step_progress().is_none());
}

/// A line that goes round until the program runs freely.
fn wait_in_line(scene: &mut Scene, how: How) {
    scene.session.step(how).unwrap();
    assert_eq!(*scene.turn(), State::Running);
    let calls = &scene.log.borrow().calls;
    assert_eq!(calls.last(), Some(&"resume"), "the line still holds others");
    assert_eq!(calls.iter().filter(|call| **call == "resume").count(), 1);
}

#[test]
fn a_long_line_ends_in_another_line_of_the_same_call() {
    for how in [How::Over, How::Into] {
        let mut scene = Scene::in_compare(11);
        wait_in_line(&mut scene, how);
        let going = StepProgress::Going {
            is_uncertain: false,
        };
        assert_eq!(scene.session.step_progress(), Some(going));
        // Before the frame exists, nobody knows whose call it is.
        let begin = Address(at(COMPARE, 0));
        assert!(!scene.log.borrow().traps.contains(&begin));
        let same_line = Address(at(COMPARE, 3));
        assert!(!scene.log.borrow().traps.contains(&same_line));
        // Another thread, and a deeper call from this line.
        let next = at(COMPARE, 0x10);
        assert_eq!(*scene.hit(OTHER, next, STACK), State::Running);
        let deeper = scene.hit_in(OWN, next, STACK - 0x20, STACK - 8);
        assert_eq!(*deeper, State::Running);
        scene.hit(OWN, next, STACK);
        assert_eq!(
            (scene.line(), scene.note()),
            (12, Some(StepNote::RanFreely))
        );
        assert!(scene.has_no_traps());
    }
}

#[test]
fn a_long_line_without_a_frame_ends_in_the_same_call() {
    // The deeper call and the caller come by the address of the next line.
    let words = [
        // Left from an earlier call.
        (STACK - 8, at(QUICK, 0x10)),
        (STACK + 8, at(QUICK, 0x10)),
    ];
    for is_caller in [false, true] {
        let mut scene = Scene::new("Sale.pas", &words, 81);
        // The step begins while something is on the stack, and later more is.
        scene.log.borrow_mut().registers = registers(at(QUICK, 3), STACK - 4, FRAME);
        scene.lead(&[(at(QUICK, 4), STACK), (at(QUICK, 5), STACK - 8)]);
        wait_in_line(&mut scene, How::Over);
        let own_trap = Address(at(QUICK, 0));
        assert!(!scene.log.borrow().traps.contains(&own_trap));
        let next = at(QUICK, 0x10);
        assert_eq!(*scene.hit(OWN, next, STACK - 4), State::Running);
        let stack = if is_caller { STACK + 12 } else { STACK };
        scene.hit(OWN, next, stack);
        let line = if is_caller { 81 } else { 82 };
        assert_eq!(
            (scene.line(), scene.note()),
            (line, Some(StepNote::RanFreely))
        );
    }
}

#[test]
fn a_long_line_may_end_at_the_caller() {
    let mut scene = Scene::in_compare(12);
    scene.log.borrow_mut().registers = registers(at(COMPARE, 0x16), STACK, FRAME);
    wait_in_line(&mut scene, How::Over);
    scene.hit(OWN, at(COUNT, 13), FRAME + 0x24);
    assert_eq!(
        (scene.line(), scene.note()),
        (31, Some(StepNote::RanFreely))
    );
    assert!(scene.has_no_traps());
}

#[test]
fn a_long_line_ends_like_any_step() {
    let mut scene = Scene::in_compare(11);
    wait_in_line(&mut scene, How::Over);
    let state = scene.session.pause().unwrap();
    assert!(matches!(state, State::Stopped(stop) if stop.reason == StopReason::Pause));
    assert!(scene.has_no_traps());

    let mut scene = Scene::in_compare(11);
    wait_in_line(&mut scene, How::Over);
    scene.log.borrow_mut().events.push_back(raise(OWN, false));
    scene.turn();
    assert!(matches!(scene.session.state(), State::Stopped(stop)
        if stop.reason == StopReason::Exception));
    assert!(scene.has_no_traps());

    // The breakpoint stays and counts.
    let mut scene = Scene::in_compare(11);
    scene.session.set_breakpoint("Sale.pas", 12).unwrap();
    wait_in_line(&mut scene, How::Over);
    scene.hit(OWN, at(COMPARE, 0x10), STACK);
    assert!(matches!(scene.session.state(), State::Stopped(stop)
        if matches!(stop.reason, StopReason::Breakpoint { .. })));
    assert!(!scene.has_no_traps());

    let mut scene = Scene::in_compare(11);
    wait_in_line(&mut scene, How::Over);
    scene.session.end(End::Detach).unwrap();
    assert!(scene.has_no_traps());
}

#[test]
fn a_long_line_that_windows_does_not_let_go_can_be_repeated() {
    let mut scene = Scene::in_compare(11);
    scene.log.borrow_mut().broken_trap = Some(Address(at(COMPARE, 0x10)));
    scene.session.step(How::Over).unwrap();
    scene.turn();
    assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
    assert!(scene.has_no_traps());
    scene.log.borrow_mut().broken_trap = None;
    scene.session.step(How::Over).unwrap();
    scene.hit(OWN, at(COMPARE, 0x10), STACK);
    assert_eq!(
        (scene.line(), scene.note()),
        (12, Some(StepNote::RanFreely))
    );
}

/// The thread already stands at the trap, so a repeated step may not let it
/// pass.
#[test]
fn a_trap_that_could_not_be_examined_is_not_passed() {
    // Begins a step, and tells the place of its trap, the line there and the
    // line it ends in.
    type Begin = fn(&mut Scene) -> (How, u32, u32, [u32; 2]);
    let ways: [Begin; 4] = [
        |scene| {
            scene.session.step(How::Out).unwrap();
            (How::Out, at(COUNT, 13), FRAME + 0x24, [31, 31])
        },
        |scene| {
            wait_in_line(scene, How::Over);
            (How::Over, at(COUNT, 13), FRAME + 0x24, [31, 31])
        },
        |scene| {
            wait_in_line(scene, How::Over);
            (How::Over, at(COMPARE, 0x10), STACK, [12, 12])
        },
        |scene| {
            scene.session.step(How::Over).unwrap();
            scene.lead(&[(at(COMPARE, 4), STACK)]);
            scene.turn();
            scene.lead(&[(at(COMPARE, 0x10), STACK)]);
            (How::Over, at(COMPARE, 9), STACK, [11, 12])
        },
    ];
    for begin in ways {
        let mut scene = Scene::in_compare(11);
        let (how, place, stack, [here, line]) = begin(&mut scene);
        scene.log.borrow_mut().refuses_registers = true;
        scene.hit(OWN, place, stack);
        assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
        // A call that ends its line is still in that line.
        let is_behind_call = here == 31;
        assert!(matches!(scene.session.state(), State::Stopped(stop)
            if matches!(stop.reason, StopReason::Step { is_return, .. }
                if is_return == is_behind_call)));
        assert_eq!(scene.line(), here);
        // It may be refused again, also before the thread is asked.
        scene.log.borrow_mut().broken_trap = Some(Address(place));
        scene.session.step(how).unwrap();
        assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
        scene.log.borrow_mut().broken_trap = None;
        scene.log.borrow_mut().calls.clear();
        scene.session.step(how).unwrap();
        assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
        assert_eq!(scene.line(), here);
        scene.log.borrow_mut().refuses_registers = false;
        scene.session.step(how).unwrap();
        scene.turn();
        assert_eq!(scene.line(), line);
        assert!(!scene.log.borrow().calls.contains(&"resume"));
        assert!(scene.has_no_traps());
    }
}

/// A deeper call has come by, so the program goes on with all traps.
#[test]
fn a_trap_of_a_deeper_call_does_not_end_a_repeated_step() {
    let mut scene = Scene::in_compare(11);
    wait_in_line(&mut scene, How::Over);
    let next = at(COMPARE, 0x10);
    scene.log.borrow_mut().refuses_registers = true;
    scene.hit_in(OWN, next, STACK - 0x20, STACK - 8);
    scene.log.borrow_mut().refuses_registers = false;
    scene.session.step(How::Over).unwrap();
    assert_eq!(*scene.session.state(), State::Running);
    scene.hit(OWN, next, STACK);
    assert_eq!(scene.line(), 12);
}

#[test]
fn a_refused_step_out_to_windows_can_be_repeated() {
    let mut scene = Scene::new("Sale.pas", &[(FRAME, 0)], 11);
    scene.log.borrow_mut().refused_resumes = 1;
    scene.session.step(How::Out).unwrap();
    assert!(matches!(scene.note(), Some(StepNote::Refused(_))));
    scene.session.step(How::Out).unwrap();
    assert_eq!(*scene.turn(), State::Running);
    assert_eq!(scene.session.step_progress(), Some(StepProgress::NoCaller));
}

/// Behind `pop ebp` only the line of `begin` has no frame, and it belongs to the
/// next call.
#[test]
fn a_long_end_does_not_wait_for_the_next_call() {
    let mut scene = Scene::in_compare(12);
    scene.log.borrow_mut().registers = registers(at(OLD, 0x14), STACK, FRAME);
    wait_in_line(&mut scene, How::Over);
    let begin = Address(at(OLD, 0));
    assert!(!scene.log.borrow().traps.contains(&begin));
}

/// Something else has changed the code there, so nobody knows what a trap would
/// replace.
#[test]
fn a_long_line_puts_no_trap_into_changed_code() {
    let next = at(COMPARE, 0x10);
    let mut scene = Scene::in_changed_compare(11, &[(next, 0x9090_90e9)]);
    wait_in_line(&mut scene, How::Over);
    assert!(!scene.log.borrow().traps.contains(&Address(next)));
    scene.hit(OWN, at(COUNT, 13), FRAME + 0x24);
    assert_eq!(
        (scene.line(), scene.note()),
        (31, Some(StepNote::RanFreely))
    );
}
