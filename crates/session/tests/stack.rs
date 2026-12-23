//! Who called whom, checked on a stack written by hand. The story is the one
//! that loses calls: own code, a library without frames, own code again.
#![allow(clippy::unwrap_used, clippy::panic)]

mod script;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use fixtures::{DebugInfo, INTEGER, MemoryPieces, Procedure, build_empty_exe};
use script::{BASE, Log, Script};
use session::{
    Address, Code, Event, Origin, Reason, Refused, Registers, Session, Stack, StackEnd, Symbols,
    ThreadId, Value,
};

const CODE: u32 = BASE + 0x1000;
/// Behind the program, like Windows.
const SYSTEM: u32 = 0x7000_0000;
const TOP: u32 = 0x10_0000;

/// Procedures 0x20 bytes long, one after another. Lines are 10, 20 and so on.
const COMPARE: u32 = 0;
const SORT: u32 = 1;
const COUNT: u32 = 2;
const CLOSE: u32 = 3;
const OLD: u32 = 4;
const IMPORT: u32 = 5;
const LOOP: u32 = 6;

const NAMES: [(&str, bool, bool); 7] = [
    // Name, has lines, builds a frame.
    ("@Sale@Compare$qqrv", true, true),
    ("@Lists@Sort$qqrv", false, false),
    ("@Sale@Count$qqrv", true, true),
    ("@Sale@Close$qqrv", true, true),
    ("@Sale@Old$qqrv", true, true),
    ("@Windows@WaitMessage", false, false),
    ("@Forms@Run$qqrv", false, true),
];

fn start_of(procedure: u32) -> u32 {
    CODE + 0x20 * procedure
}

struct Scene {
    memory: MemoryPieces,
    /// The next free place in code for a call.
    calls: [u32; 7],
    slot: u32,
}

impl Scene {
    fn new() -> Self {
        let mut memory = MemoryPieces::default();
        memory.put(CODE, &read_code());
        memory.put(SYSTEM, &[0x90; 0x100]);
        // Windows gives a stack in whole pages.
        memory.put(TOP, &[0; 0x1000]);
        Self {
            memory,
            calls: [8; 7],
            slot: TOP,
        }
    }

    /// Writes a call instruction into a procedure and returns the address
    /// behind it.
    fn call(&mut self, caller: u32, target: Option<u32>) -> u32 {
        let free = &mut self.calls[usize::try_from(caller).unwrap()];
        let at = start_of(caller) + *free;
        *free += 7;
        self.write_call(at, target)
    }

    fn write_call(&mut self, at: u32, target: Option<u32>) -> u32 {
        match target {
            Some(target) => {
                self.memory.put(at, &[0xe8]);
                self.memory.put_word(at + 1, target.wrapping_sub(at + 5));
                at + 5
            }
            None => {
                self.memory.put(at, &[0xff, 0xd3]);
                at + 2
            }
        }
    }

    fn push(&mut self, word: u32) -> u32 {
        self.memory.put_word(self.slot, word);
        self.slot += 4;
        self.slot - 4
    }

    fn look(self, instruction: u32, frame: u32) -> (Session<Script>, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        log.borrow_mut().registers = Registers {
            instruction: Address(instruction),
            frame: Address(frame),
            stack: Address(TOP),
        };
        let script = Script {
            log: Rc::clone(&log),
            memory: self.memory,
        };
        let mut session = Session::new(script, read_symbols(), Origin::Attached);
        session.set_breakpoint("Sale.pas", 11).unwrap();
        let at = Address(start_of(COMPARE) + 3);
        let thread = ThreadId(7);
        log.borrow_mut()
            .events
            .push_back(Event::TrapHit { thread, at });
        session.turn(Duration::ZERO).unwrap();
        (session, log)
    }
}

fn read_code() -> Vec<u8> {
    let mut code = vec![0x90; 0x100];
    for (index, (_, _, builds_frame)) in NAMES.iter().enumerate() {
        if *builds_frame {
            code[0x20 * index..][..3].copy_from_slice(&[0x55, 0x8b, 0xec]);
        }
    }
    let import = usize::try_from(0x20 * IMPORT).unwrap();
    code[import..][..2].copy_from_slice(&[0xff, 0x25]);
    code
}

fn read_symbols() -> Symbols {
    let mut info = DebugInfo::new("Sale.pas");
    for (index, (name, has_lines, builds_frame)) in (0_u32..).zip(NAMES) {
        let distance = 0x20 * index;
        info.procedure(&Procedure {
            name,
            section: 1,
            distance,
            length: 0x20,
            frame_start: if builds_frame { 3 } else { 0 },
            frame_end: 0x20,
            locals: &[("Item", -8, INTEGER)],
            registers: &[],
        });
        if has_lines {
            let line = 10 * u16::try_from(index + 1).unwrap();
            info.line(1, distance, line);
            info.line(1, distance + 3, line + 1);
        }
    }
    let mut exe = build_empty_exe();
    exe[0x200..0x300].copy_from_slice(&read_code());
    exe.extend(info.build());
    Symbols::read(exe).unwrap()
}

/// One line per call: the name, `?` when only probable, `|` behind a gap.
fn draw(stack: &Stack) -> Vec<String> {
    let draw = |call: &session::Call| {
        let name = match &call.code {
            Code::Own(place) => format!("{}:{}", place.procedure, place.line),
            Code::Library(name) => name.clone(),
            Code::System => "system".to_owned(),
        };
        let gap = if call.follows_gap { "|" } else { "" };
        let doubt = if call.is_certain { "" } else { "?" };
        format!("{gap}{name}{doubt}")
    };
    stack.calls.iter().map(draw).collect()
}

/// Compare stands at its first line, called by Sort, which has no frame.
/// `below_sort` puts words between the two frames.
fn stand_in_compare(below_sort: impl FnOnce(&mut Scene)) -> (Session<Script>, Rc<RefCell<Log>>) {
    let mut scene = Scene::new();
    let back_to_sort = scene.call(SORT, None);
    let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
    scene.push(1);
    scene.push(2);
    let compare = scene.push(0);
    scene.push(back_to_sort);
    below_sort(&mut scene);
    scene.push(33);
    scene.push(0);
    let count = scene.push(0);
    scene.push(back_to_close);
    scene.push(44);
    scene.push(0);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(compare, count);
    scene.memory.put_word(count, close);
    scene.look(start_of(COMPARE) + 3, compare)
}

#[test]
fn finds_a_caller_hidden_by_a_library_without_frames() {
    let (session, _) = stand_in_compare(|scene| {
        let back = scene.call(COUNT, Some(start_of(SORT)));
        scene.push(back);
    });
    let stack = session.stack(None).unwrap();
    let expected = [
        "Sale.Compare:11",
        "Lists.Sort",
        "|Sale.Count:31?",
        "Sale.Close:41",
    ];
    assert_eq!(draw(&stack), expected);
    assert_eq!(stack.end, StackEnd::Complete);
}

/// `Sort` has no frame, so the word where one would lead further is any number.
#[test]
fn a_random_number_is_not_taken_for_the_last_frame() {
    // Zeros in another piece of memory, and between two words of the stack.
    for number in [TOP + 0x8000, TOP + 0x102] {
        let mut scene = Scene::new();
        scene.memory.put(TOP + 0x8000, &[0; 0x100]);
        let back_to_sort = scene.call(SORT, None);
        let back_to_count = scene.call(COUNT, Some(start_of(SORT)));
        let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
        let compare = scene.push(number);
        scene.push(back_to_sort);
        scene.push(back_to_count);
        scene.push(33);
        let count = scene.push(0);
        scene.push(back_to_close);
        let close = scene.push(0);
        scene.push(0);
        scene.memory.put_word(count, close);
        let (session, _) = scene.look(start_of(COMPARE) + 3, compare);
        let stack = session.stack(None).unwrap();
        let expected = [
            "Sale.Compare:11",
            "Lists.Sort",
            "|Sale.Count:31?",
            "Sale.Close:41",
        ];
        assert_eq!(draw(&stack), expected, "{number:x}");
        assert_eq!(stack.end, StackEnd::Complete);
    }
}

#[test]
fn an_old_address_is_not_taken_for_a_caller() {
    let (session, _) = stand_in_compare(|scene| {
        // Left by a call to something else that has already ended.
        let old = scene.call(OLD, Some(start_of(CLOSE)));
        scene.push(old);
        let old = scene.call(SORT, Some(start_of(CLOSE)));
        scene.push(old);
        let back = scene.call(COUNT, Some(start_of(SORT)));
        scene.push(back);
    });
    let drawn = draw(&session.stack(None).unwrap());
    let expected = ["Lists.Sort", "|Sale.Count:31?", "Sale.Close:41"];
    assert_eq!(drawn[1..], expected);
}

/// Old could have called Sort, but the next frame belongs to Count.
#[test]
fn the_owner_of_the_next_frame_wins_over_an_old_call() {
    let (session, _) = stand_in_compare(|scene| {
        let old = scene.call(OLD, Some(start_of(SORT)));
        scene.push(old);
        let back = scene.call(COUNT, Some(start_of(SORT)));
        scene.push(back);
    });
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn[2], "|Sale.Count:31?");
}

#[test]
fn a_caller_that_cannot_be_found_leaves_a_visible_gap() {
    let (session, _) = stand_in_compare(|_| {});
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["Sale.Compare:11", "Lists.Sort", "|Sale.Close:41"]);
}

/// Close stands with a frame above Compare or Sort. Its call tells whether
/// something is missing between them.
fn stand_below_close(instruction: u32, back: impl FnOnce(&mut Scene) -> u32) -> Vec<String> {
    let mut scene = Scene::new();
    let back = back(&mut scene);
    let frame = scene.push(0);
    scene.push(back);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(frame, close);
    let (session, _) = scene.look(instruction, frame);
    draw(&session.stack(None).unwrap())
}

#[test]
fn a_call_of_something_else_leaves_a_visible_gap() {
    let drawn = stand_below_close(start_of(COMPARE) + 3, |scene| {
        scene.call(CLOSE, Some(start_of(COUNT)))
    });
    assert_eq!(drawn, ["Sale.Compare:11", "|Sale.Close:41"]);
}

/// An indirect call could lead to Sort, but the frame is not the one of Sort.
#[test]
fn a_library_without_a_caller_leaves_a_visible_gap() {
    let drawn = stand_below_close(start_of(SORT) + 9, |scene| scene.call(CLOSE, None));
    assert_eq!(drawn, ["Lists.Sort", "|Sale.Close:41"]);
}

/// A call that never returns may be the last instruction of a procedure. The
/// return address is already in the next one then.
#[test]
fn a_call_at_the_end_belongs_to_the_procedure_that_made_it() {
    let drawn = stand_below_close(start_of(COMPARE) + 3, |scene| {
        scene.write_call(start_of(CLOSE + 1) - 5, Some(start_of(COMPARE)))
    });
    assert_eq!(drawn, ["Sale.Compare:11", "Sale.Close:41"]);
}

#[test]
fn reads_variables_of_the_chosen_call() {
    let (session, _) = stand_in_compare(|scene| {
        let back = scene.call(COUNT, Some(start_of(SORT)));
        scene.push(back);
    });
    for (frame, procedure, item, is_certain) in [
        (1, "Sale.Compare", 1, true),
        (2, "Sale.Count", 33, false),
        (3, "Sale.Close", 44, true),
    ] {
        let variables = session.variables(frame).unwrap();
        assert_eq!(variables.place.procedure, procedure);
        assert_eq!(variables.locals[0].value, Value::Integer(item));
        assert_eq!(variables.is_certain, is_certain);
    }
    for wrong in [0, 4] {
        assert_eq!(session.variables(wrong), Err(Refused::NoSuchFrame(3)));
    }
}

/// The frame register still belongs to the caller then.
#[test]
fn a_procedure_before_its_frame_shows_no_variables_of_another() {
    let mut scene = Scene::new();
    let back = scene.call(CLOSE, Some(start_of(COMPARE)));
    scene.push(back);
    scene.push(44);
    scene.push(0);
    let close = scene.push(0);
    scene.push(0);
    let (session, _) = scene.look(start_of(COMPARE), close);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["Sale.Compare:10", "|Sale.Close:41?"]);
    let unknown = Value::Unknown(Reason::NoFrame);
    assert_eq!(session.variables(1).unwrap().locals[0].value, unknown);
    let close = session.variables(2).unwrap();
    assert_eq!(close.locals[0].value, Value::Integer(44));
}

#[test]
fn finds_the_program_behind_windows() {
    let mut scene = Scene::new();
    let back = scene.call(LOOP, Some(start_of(IMPORT)));
    let back_to_close = scene.call(CLOSE, Some(start_of(LOOP)));
    scene.push(5);
    scene.push(back);
    let own = scene.push(0);
    scene.push(back_to_close);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(own, close);
    let (session, _) = scene.look(SYSTEM + 0x20, own);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["system", "|Forms.Run?", "Sale.Close:41"]);
}

/// The message loop of a Delphi program does that, and own code that shows a
/// modal window stands behind it.
#[test]
fn finds_a_frame_when_the_register_was_used_for_something_else() {
    let mut scene = Scene::new();
    let back = scene.call(COUNT, Some(start_of(SORT)));
    let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
    let message = scene.push(5);
    scene.push(back);
    scene.push(33);
    scene.push(0);
    let count = scene.push(0);
    scene.push(back_to_close);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(count, close);
    let (session, _) = scene.look(start_of(SORT) + 9, message);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["Lists.Sort", "|Sale.Count:31?", "Sale.Close:41"]);
    let count = session.variables(1).unwrap();
    assert_eq!(count.locals[0].value, Value::Integer(33));
}

/// The return address behind the frame follows an indirect call, so another
/// frame may lie there just as well.
#[test]
fn an_unproven_frame_shows_no_variables() {
    let mut scene = Scene::new();
    let back = scene.call(COUNT, Some(start_of(SORT)));
    let back_to_close = scene.call(CLOSE, None);
    let message = scene.push(5);
    scene.push(back);
    scene.push(33);
    scene.push(0);
    let count = scene.push(0);
    scene.push(back_to_close);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(count, close);
    let (session, _) = scene.look(start_of(SORT) + 9, message);
    let count = session.variables(1).unwrap();
    assert_eq!(count.place.procedure, "Sale.Count");
    assert_eq!(count.locals[0].value, Value::Unknown(Reason::NoFrame));
}

#[test]
fn an_old_call_of_windows_is_not_a_caller() {
    let mut scene = Scene::new();
    let old = scene.call(SORT, Some(start_of(IMPORT)));
    let back = scene.call(CLOSE, Some(start_of(IMPORT)));
    scene.push(old);
    let system = scene.push(0);
    scene.push(back);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(system, close);
    let (session, _) = scene.look(SYSTEM + 0x20, system);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["system", "Sale.Close:41"]);
}

#[test]
fn an_unreadable_frame_ends_the_stack_openly() {
    let mut scene = Scene::new();
    let back = scene.call(CLOSE, Some(start_of(COMPARE)));
    let compare = scene.push(0x20_0000);
    scene.push(back);
    let (session, _) = scene.look(start_of(COMPARE) + 3, compare);
    let stack = session.stack(None).unwrap();
    assert_eq!(draw(&stack), ["Sale.Compare:11", "Sale.Close:41"]);
    assert_eq!(stack.end, StackEnd::Broken(Address(0x20_0000)));
}

#[test]
fn endless_recursion_has_a_limit() {
    let mut scene = Scene::new();
    let back = scene.call(COMPARE, Some(start_of(COMPARE)));
    let first = scene.slot;
    for _ in 0..3000 {
        let next = scene.slot + 8;
        scene.push(next);
        scene.push(back);
    }
    let (session, _) = scene.look(start_of(COMPARE) + 3, first);
    let stack = session.stack(None).unwrap();
    assert_eq!((stack.calls.len(), stack.end), (1000, StackEnd::TooDeep));
}

/// It has given back its frame, and the register belongs to the caller.
#[test]
fn a_library_just_before_its_return_hides_no_caller() {
    let mut scene = Scene::new();
    let ret = start_of(LOOP) + 0x1f;
    scene.memory.put(ret, &[0xc3]);
    let back_to_count = scene.call(COUNT, None);
    let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
    scene.push(back_to_count);
    let count = scene.push(0);
    scene.push(back_to_close);
    let close = scene.push(0);
    scene.push(0);
    scene.memory.put_word(count, close);
    let (session, _) = scene.look(ret, count);
    let stack = session.stack(None).unwrap();
    assert_eq!(
        draw(&stack),
        ["Forms.Run", "|Sale.Count:31?", "Sale.Close:41"]
    );
}
