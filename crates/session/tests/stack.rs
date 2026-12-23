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
    Address, Code, Event, How, Origin, Reason, Refused, Registers, Session, Stack, StackEnd,
    StepProgress, Symbols, ThreadId, Value,
};

const CODE: u32 = BASE + 0x1000;
/// Behind the program, like Windows.
const SYSTEM: u32 = 0x7000_0000;
/// Behind a call, like the one that starts every thread.
const BACK_TO_SYSTEM: u32 = SYSTEM + 0x42;
const TOP: u32 = 0x10_0000;

/// Procedures 0x20 bytes long, one after another. Lines are 10, 20 and so on.
const COMPARE: u32 = 0;
const SORT: u32 = 1;
const COUNT: u32 = 2;
const CLOSE: u32 = 3;
const OLD: u32 = 4;
const IMPORT: u32 = 5;
const LOOP: u32 = 6;
/// Not in the program.
const WINDOWS: u32 = 7;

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
        memory.put(BACK_TO_SYSTEM - 2, &[0xff, 0xd3]);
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

    /// Whether the bytes before this place in the program may be a call.
    fn looks_like_a_return(&self, at: u32) -> bool {
        let is_code = (CODE + 7..CODE + 0x100).contains(&at);
        is_code && {
            let code = self.memory.get(at - 7, 7).unwrap();
            let is_indirect = |start: usize| code[start] == 0xff && code[start + 1] & 0x38 == 0x10;
            code[2] == 0xe8 || [0, 1, 3, 4, 5].into_iter().any(is_indirect)
        }
    }

    fn push(&mut self, word: u32) -> u32 {
        self.memory.put_word(self.slot, word);
        self.slot += 4;
        self.slot - 4
    }

    /// The frame of the outermost procedure of the program, called by Windows.
    fn push_last_frames(&mut self) -> u32 {
        let frame = self.push(self.slot + 8);
        self.push(BACK_TO_SYSTEM);
        self.push(0);
        self.push(0);
        frame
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
    let close = scene.push_last_frames();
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
        "system",
    ];
    assert_eq!(draw(&stack), expected);
    assert_eq!(stack.end, StackEnd::Complete);
}

/// `Sort` has no frame, so the word where one would lead further is any number.
#[test]
fn a_random_number_is_not_taken_for_the_last_frame() {
    let numbers = [
        // Zeros in another piece of memory.
        TOP + 0x8000,
        // Between two words of the stack.
        TOP + 0x102,
        0,
        5,
        // Zeros before the way back to `Count`, and above everything.
        TOP + 8,
        TOP + 0x800,
    ];
    for number in numbers {
        let mut scene = Scene::new();
        scene.memory.put(TOP + 0x8000, &[0; 0x100]);
        let back_to_sort = scene.call(SORT, None);
        let back_to_count = scene.call(COUNT, Some(start_of(SORT)));
        let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
        let compare = scene.push(number);
        scene.push(back_to_sort);
        for _ in 0..4 {
            scene.push(0);
        }
        scene.push(back_to_count);
        scene.push(33);
        scene.push(0);
        let count = scene.push(0);
        scene.push(back_to_close);
        let close = scene.push_last_frames();
        scene.memory.put_word(count, close);
        let (session, _) = scene.look(start_of(COMPARE) + 3, compare);
        let stack = session.stack(None).unwrap();
        let expected = [
            "Sale.Compare:11",
            "Lists.Sort",
            "|Sale.Count:31?",
            "|Sale.Close:41?",
            "system",
        ];
        assert_eq!(draw(&stack), expected, "{number:x}");
        assert_eq!(stack.end, StackEnd::Complete);
        let count = session.variables(2).unwrap();
        assert_eq!(count.locals[0].value, Value::Integer(33), "{number:x}");
    }
}

/// Without the end of the stack nothing proves that the zeros are the last frame.
#[test]
fn a_stack_without_a_known_end_does_not_look_complete() {
    let (session, log) = stand_in_compare(|scene| {
        let back = scene.call(COUNT, Some(start_of(SORT)));
        scene.push(back);
    });
    log.borrow_mut().refuses_ends = true;
    let stack = session.stack(None).unwrap();
    assert!(matches!(stack.end, StackEnd::Broken(_)));
}

/// Windows has refused to read the page with the way back to `Close`.
#[test]
fn an_unreadable_part_of_the_stack_does_not_look_empty() {
    let mut scene = Scene::new();
    scene.memory.put(TOP + 0x1000, &[0; 0x2000]);
    let back = scene.call(CLOSE, Some(start_of(IMPORT)));
    scene.memory.put_word(TOP + 0x1004, back);
    let (session, log) = scene.look(SYSTEM + 0x20, TOP + 0x800);
    log.borrow_mut().refused_page = Some(TOP + 0x1000);
    let stack = session.stack(None).unwrap();
    assert!(matches!(stack.end, StackEnd::Broken(_)), "{stack:?}");
}

/// Something has written over the register that `Compare` keeps for `Count`.
/// The way back is whole, so the frame of `Count` can still be found.
#[test]
fn finds_the_frame_of_a_caller_whose_saved_register_was_overwritten() {
    // The last two lead to a word that is no frame and to a frame on the stack
    // of another thread.
    for number in [5, 0x4141_4141, TOP + 0xc, TOP + 0x8000] {
        let mut scene = Scene::new();
        let back_to_count = scene.call(COUNT, Some(start_of(COMPARE)));
        let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
        scene.memory.put(TOP + 0x8000, &[0; 0x100]);
        scene.memory.put_word(TOP + 0x8004, back_to_close);
        let compare = scene.push(number);
        scene.push(back_to_count);
        scene.push(33);
        scene.push(0);
        let count = scene.push(0);
        scene.push(back_to_close);
        let close = scene.push_last_frames();
        scene.memory.put_word(count, close);
        let (session, _) = scene.look(start_of(COMPARE) + 3, compare);
        let calls = session.stack(None).unwrap().calls;
        assert_eq!(calls.len(), 4, "{number:x}");
        let count = session.variables(2).unwrap();
        assert_eq!(count.locals[0].value, Value::Integer(33), "{number:x}");
    }
}

/// Like above, but `Count` has not yet used the place of an older call of
/// itself, which `Old` made. The frame of that call is nearer.
#[test]
fn an_old_frame_behind_an_overwritten_register_is_only_probable() {
    for number in [0, 5, 0x4141_4141] {
        let mut scene = Scene::new();
        let back_to_count = scene.call(COUNT, Some(start_of(COMPARE)));
        let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
        let back_to_old = scene.call(OLD, Some(start_of(COUNT)));
        let compare = scene.push(number);
        scene.push(back_to_count);
        scene.push(77);
        scene.push(0);
        let old = scene.push(0);
        scene.push(back_to_old);
        scene.push(33);
        scene.push(0);
        let count = scene.push(0);
        scene.push(back_to_close);
        let close = scene.push_last_frames();
        scene.memory.put_word(count, close);
        scene.memory.put_word(old, close);
        let (mut session, log) = scene.look(start_of(COMPARE) + 3, compare);
        let drawn = draw(&session.stack(None).unwrap());
        // The way back to Count is certain, everything behind it is not.
        assert_eq!(
            drawn[..3],
            ["Sale.Compare:11", "Sale.Count:31?", "|Sale.Old:51?"]
        );
        assert!(!session.variables(2).unwrap().is_certain);
        assert!(!session.variables(3).unwrap().is_certain);
        // The step waits in Count and has no doubt about it.
        session.step(How::Out).unwrap();
        assert!(log.borrow().traps.contains(&Address(back_to_count)));
        let progress = StepProgress::Going {
            is_uncertain: false,
        };
        assert_eq!(session.step_progress(), Some(progress));
    }
}

/// `Sort` has used the register, and an old call of `Count` made by `Old` is
/// nearer than the real one. Its frame leads to the one of `Close`.
#[test]
fn an_old_frame_behind_a_library_shows_no_certain_variables_of_another() {
    let mut scene = Scene::new();
    let back_to_sort = scene.call(SORT, Some(start_of(COMPARE)));
    let back_to_count = scene.call(COUNT, Some(start_of(SORT)));
    let back_to_close = scene.call(CLOSE, Some(start_of(COUNT)));
    let back_to_old = scene.call(OLD, Some(start_of(COUNT)));
    let compare = scene.push(0x4141_4141);
    scene.push(back_to_sort);
    scene.push(0);
    scene.push(back_to_count);
    scene.push(77);
    scene.push(0);
    let old = scene.push(0);
    scene.push(back_to_old);
    scene.push(33);
    scene.push(0);
    let count = scene.push(0);
    scene.push(back_to_close);
    scene.push(44);
    scene.push(0);
    let close = scene.push_last_frames();
    scene.memory.put_word(count, close);
    scene.memory.put_word(old, close);
    let (mut session, log) = scene.look(start_of(COMPARE) + 3, compare);
    let drawn = draw(&session.stack(None).unwrap());
    let expected = [
        "Sale.Compare:11",
        "Lists.Sort",
        "|Sale.Count:31?",
        "|Sale.Old:51?",
        "system",
    ];
    assert_eq!(drawn, expected);
    // 44 belongs to Close.
    let old = session.variables(3).unwrap();
    assert_eq!(
        (&old.locals[0].value, old.is_certain),
        (&Value::Integer(44), false)
    );
    session.step(How::Out).unwrap();
    assert!(log.borrow().traps.contains(&Address(back_to_count)));
}

/// Windows has called `Compare` and keeps its own number in the register. Above
/// lies an older call of `Compare`, which will not come back any more.
#[test]
fn a_step_out_doubts_a_caller_found_through_a_number_of_windows() {
    let mut scene = Scene::new();
    let back_to_count = scene.call(COUNT, Some(start_of(COMPARE)));
    scene.push(BACK_TO_SYSTEM);
    let number = scene.push(5);
    scene.push(back_to_count);
    scene.push_last_frames();
    let (mut session, _) = scene.look(start_of(COMPARE), number);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn[..2], ["Sale.Compare:10", "|Sale.Count:31?"]);
    session.step(How::Out).unwrap();
    let progress = StepProgress::Going { is_uncertain: true };
    assert_eq!(session.step_progress(), Some(progress));
}

/// Something has written over the frame of `Compare`.
#[test]
fn a_stack_overwritten_with_zeros_does_not_look_complete() {
    let mut scene = Scene::new();
    let compare = scene.push(0);
    scene.push(0);
    let (session, _) = scene.look(start_of(COMPARE) + 3, compare);
    let stack = session.stack(None).unwrap();
    assert_eq!(draw(&stack), ["Sale.Compare:11"]);
    assert_eq!(stack.end, StackEnd::Broken(Address(compare)));
}

/// The register leads to zeros, but so much of the stack is above them that
/// nobody has looked through all of it.
#[test]
fn zeros_far_from_the_end_do_not_look_like_the_last_frame() {
    for (size, is_complete) in [(0x1_0000, true), (0x1_1000, false)] {
        let mut scene = Scene::new();
        scene.memory.put(TOP, &vec![0; size]);
        let zeros = scene.push(0);
        let (session, _) = scene.look(SYSTEM + 0x20, zeros);
        let stack = session.stack(None).unwrap();
        assert_eq!(stack.end == StackEnd::Complete, is_complete, "{size:x}");
    }
}

/// Repeats the same numbers in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 % u64::from(sides)).unwrap()
    }
}

/// The caller and the target of a call in the code, and the address behind it.
type Made = ((u32, Option<u32>), u32);

/// A call that is really on the stack.
struct Truth {
    name: String,
    item: Option<i32>,
}

/// Where the thread stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Line,
    /// Before the procedure has a frame.
    Beginning,
    /// It has given its frame back.
    Return,
    Library,
    FramedWindows,
    Windows,
}

struct Layout {
    scene: Scene,
    start: Start,
    instruction: u32,
    frame: u32,
    /// Old frames lie on the stack, or something has written over the register
    /// that the first procedure keeps for its caller.
    is_misleading: bool,
    truth: Vec<Truth>,
    /// Where each call but the first comes back to.
    returns: Vec<u32>,
    /// A number in the register is by chance an address behind bytes that look
    /// like a call. Nothing tells it from a way back.
    has_false_return: bool,
    /// Below code of Windows without a frame, a number in the register leads by
    /// chance to an old frame or to one further out. Nothing tells it from the
    /// frame of that code, see the README.
    has_false_frame: bool,
    story: String,
}

/// Builds a stack of known calls. Procedures without a frame leave any number in
/// the frame register.
fn build_random_stack(dice: &mut Dice, is_misleading: bool) -> Layout {
    let mut scene = Scene::new();
    let mut truth = Vec::new();
    let mut returns = Vec::new();
    let mut story = String::new();
    let start = match dice.roll(8) {
        0 => Start::Beginning,
        1 => Start::Return,
        2 => Start::Library,
        3 => Start::FramedWindows,
        4 => Start::Windows,
        _ => Start::Line,
    };
    let (first, instruction) = match start {
        Start::Line => (COMPARE, start_of(COMPARE) + 3),
        Start::Beginning => (COMPARE, start_of(COMPARE)),
        Start::Return => (COMPARE, start_of(COMPARE) + 0x1f),
        Start::Library => (SORT, start_of(SORT) + 9),
        Start::FramedWindows | Start::Windows => (WINDOWS, SYSTEM + 0x20),
    };
    let is_overwritten = is_misleading && dice.roll(2) == 0;
    // Places that hold the frame register, with the number a procedure without
    // a frame has put there. The first one is the register itself.
    let mut saved: Vec<(u32, Option<u32>)> = vec![(0, None)];
    let mut frames = Vec::new();
    let mut old_returns = Vec::new();
    let mut has_frameless_windows = false;
    let mut numbers = Vec::new();
    let mut made: Vec<Made> = Vec::new();
    let mut callee = first;
    let depth = 2 + dice.roll(5);
    for level in 0..=depth {
        let procedure = match (level, dice.roll(6)) {
            (0, _) => first,
            // Windows calls an own procedure with a frame.
            (level, _) if level == depth => CLOSE,
            (_, 0) => COUNT,
            (_, 1) => OLD,
            (_, 2) => LOOP,
            (_, 3) => WINDOWS,
            _ => SORT,
        };
        let is_bare = level == 0 && matches!(start, Start::Beginning | Start::Return);
        // Not every procedure of Windows has a frame either.
        let has_frame = match procedure {
            SORT => false,
            WINDOWS if level == 0 => start == Start::FramedWindows,
            WINDOWS => dice.roll(2) == 0,
            _ => !is_bare,
        };
        has_frameless_windows |= procedure == WINDOWS && !has_frame;
        if level > 0 {
            let back = match procedure {
                WINDOWS => BACK_TO_SYSTEM,
                _ => pick_call(&mut scene, dice, &mut made, procedure, callee),
            };
            scene.push(back);
            returns.push(back);
        }
        let words = if is_bare { 0 } else { dice.roll(4) };
        for _ in 0..words {
            if is_misleading && dice.roll(4) == 0 {
                // What an older call has left.
                let next = scene.slot + 4 * dice.roll(24);
                scene.push([0, 5, next, next][dice.roll(4) as usize]);
                old_returns.push(scene.push(0));
            } else {
                scene.push([0, 0, 5, 0x1234_5678][dice.roll(4) as usize]);
            }
        }
        if has_frame {
            scene.push(1000 + level);
            scene.push(0);
            let frame = scene.push(0);
            frames.push(frame);
            saved.push((frame, None));
        } else if !is_bare && dice.roll(3) > 0 {
            // It keeps the register for its caller and uses it for itself.
            let number = match dice.roll(6) {
                0 => 0,
                1 => 1 + dice.roll(100),
                2 => TOP + 4 * dice.roll(0x400),
                3 => TOP + dice.roll(0x1000),
                4 => TOP + 0x8000 + 4 * dice.roll(0x40),
                _ => CODE + 4 * dice.roll(0x40),
            };
            saved.last_mut().unwrap().1 = Some(number);
            numbers.push(number);
            let place = scene.push(0);
            saved.push((place, None));
        }
        story += &format!(" {procedure}");
        let name = match procedure {
            COMPARE => "Sale.Compare",
            SORT => "Lists.Sort",
            COUNT => "Sale.Count",
            CLOSE => "Sale.Close",
            OLD => "Sale.Old",
            LOOP => "Forms.Run",
            _ => "system",
        };
        let has_item = has_frame && name.starts_with("Sale.");
        truth.push(Truth {
            name: name.to_owned(),
            item: has_item.then_some(i32::try_from(1000 + level).unwrap()),
        });
        callee = procedure;
    }
    scene.push(BACK_TO_SYSTEM);
    returns.push(BACK_TO_SYSTEM);
    let last = scene.push(0);
    scene.push(0);
    frames.push(last);
    truth.push(Truth {
        name: "system".to_owned(),
        item: None,
    });
    let pick_return = |dice: &mut Dice| made[dice.roll(9) as usize % made.len()].1;
    // The stack of another thread is full of zeros and of the same addresses.
    for place in 0..0x40 {
        let word = match place % 2 {
            0 => 0,
            _ => pick_return(dice),
        };
        scene.memory.put_word(TOP + 0x8000 + 4 * place, word);
    }
    for place in old_returns {
        let back = pick_return(dice);
        scene.memory.put_word(place, back);
        story += &format!(" old [{place:x}]={back:x}");
    }
    let mut frame = 0;
    let mut has_false_return = false;
    for (index, (place, number)) in saved.into_iter().enumerate() {
        let real = *frames.iter().find(|frame| **frame > place).unwrap();
        let mut number = number.unwrap_or(real);
        if index == 1 && start == Start::Line && is_overwritten {
            number = [0, 5, 0x4141_4141][dice.roll(3) as usize];
        }
        has_false_return |= scene.looks_like_a_return(number);
        match place {
            0 => frame = number,
            _ => scene.memory.put_word(place, number),
        }
        story += &format!(" [{place:x}]={number:x}/{real:x}");
    }
    if start == Start::Return {
        scene.memory.put(instruction, &[0xc3]);
    }
    // A way back behind the word that the number leads to makes a frame of it.
    let is_false_frame = |number: &u32| {
        let is_on_stack = (TOP..TOP + 0x1000).contains(number);
        let back = scene.memory.get(number.wrapping_add(4), 4);
        is_on_stack
            && back.is_some_and(|back| {
                let back = u32::from_le_bytes(back.try_into().unwrap());
                back == BACK_TO_SYSTEM || scene.looks_like_a_return(back)
            })
    };
    let has_false_frame = has_frameless_windows && numbers.iter().any(is_false_frame);
    Layout {
        scene,
        start,
        instruction,
        frame,
        is_misleading,
        truth,
        returns,
        has_false_return,
        has_false_frame,
        story,
    }
}

/// Returns the address behind a call that leads to `callee`, directly or not.
fn pick_call(
    scene: &mut Scene,
    dice: &mut Dice,
    made: &mut Vec<Made>,
    caller: u32,
    callee: u32,
) -> u32 {
    let direct = (dice.roll(3) > 0).then(|| match callee {
        WINDOWS => start_of(IMPORT),
        _ => start_of(callee),
    });
    let find = |target| made.iter().find(|call| call.0 == (caller, target));
    let is_direct = |call: &&Made| call.0.0 == caller && call.0.1.is_some();
    // The code of a procedure has room for two such calls and an indirect one.
    let has_room = made.iter().filter(is_direct).count() < 2;
    let target = direct.filter(|_| find(direct).is_some() || has_room);
    if let Some(call) = find(target) {
        return call.1;
    }
    let back = scene.call(caller, target);
    made.push(((caller, target), back));
    back
}

/// Answers show calls inside Windows as one. The stack does not tell when a
/// procedure without a frame stands between two of them: old addresses
/// look the same there, so a gap would nearly always be shown.
fn is_inside_windows(truth: &[Truth], place: usize) -> bool {
    let is_library = |call: &&Truth| call.name == "Lists.Sort";
    let is_system = |call: Option<&Truth>| call.is_some_and(|call| call.name == "system");
    let (before, after) = truth.split_at(place);
    is_system(before.iter().rev().find(|call| !is_library(call)))
        && is_system(after.iter().find(|call| !is_library(call)))
        || truth[place].name == "system"
}

/// Finds the first shown call that is not the true one. A gap has to stand
/// wherever a call is missing, and every variable has to be of its own call.
fn find_lie(session: &Session<Script>, stack: &Stack, truth: &[Truth]) -> Option<usize> {
    let mut frame = 0;
    // True calls that the last shown one may be, because names repeat.
    let mut last: Vec<usize> = Vec::new();
    for (index, call) in stack.calls.iter().enumerate() {
        let mut item = None;
        let name = match &call.code {
            Code::Own(place) => {
                frame += 1;
                let shown = &session.variables(frame).unwrap().locals[0].value;
                if let Value::Integer(value) = shown {
                    item = Some(*value);
                }
                place.procedure.as_str()
            }
            Code::Library(name) => name,
            Code::System => "system",
        };
        let fits = |place: &usize| {
            let true_call = &truth[*place];
            let follows = |last: &usize| {
                let mut between = last + 1..*place;
                let is_whole = between.is_empty()
                    || (truth[*last].name == "system" || true_call.name == "system")
                        && between.all(|place| is_inside_windows(truth, place));
                last < place && (call.follows_gap || is_whole)
            };
            let is_next = match index {
                0 => *place == 0,
                _ => last.iter().any(follows),
            };
            is_next && true_call.name == name && (item.is_none() || item == true_call.item)
        };
        last = (0..truth.len()).filter(fits).collect();
        if last.is_empty() {
            return Some(index);
        }
    }
    let is_whole = stack.end != StackEnd::Complete || last.contains(&(truth.len() - 1));
    (!is_whole).then_some(stack.calls.len())
}

/// Finds the first shown variable that belongs to another procedure and is not
/// even called probable.
fn find_foreign_variable(
    session: &Session<Script>,
    stack: &Stack,
    truth: &[Truth],
    counts_probable: bool,
) -> Option<usize> {
    let mut frame = 0;
    stack.calls.iter().position(|call| {
        let Code::Own(place) = &call.code else {
            return false;
        };
        frame += 1;
        let variables = session.variables(frame).unwrap();
        let Value::Integer(value) = variables.locals[0].value else {
            return false;
        };
        let is_true = |call: &Truth| call.item == Some(value) && call.name == place.procedure;
        (variables.is_certain || counts_probable) && !truth.iter().any(is_true)
    })
}

fn is_behind_gap(stack: &Stack, index: usize) -> bool {
    let mut calls = stack.calls.iter().take(index + 1);
    calls.any(|call| call.follows_gap)
}

/// Reads a number from the environment to run more rounds or other ones.
fn read_number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |number| number.parse().unwrap())
}

/// The rule for every stack: it is complete or shows where it may not be. What
/// is false stands behind a sign. Old frames may mislead further than numbers
/// in the register, so they have weaker conditions of their own.
#[test]
fn a_random_stack_is_complete_or_says_so() {
    // Only these have shown a frame of an older call and two ways back in a row.
    const RARE: [u64; 2] = [13592, 27948];
    let rounds = read_number("ROUNDS", 500);
    let seed = read_number("SEED", 0);
    let (mut plain, mut complete, mut misled, mut unmarked) = (0, 0, 0, 0);
    for round in (seed..seed + rounds).chain(RARE) {
        let mut dice = Dice((round + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let layout = build_random_stack(&mut dice, round % 2 == 1);
        let truth = &layout.truth;
        let (mut session, log) = layout.scene.look(layout.instruction, layout.frame);
        let stack = session.stack(None).unwrap();
        let shown = draw(&stack);
        let story = format!("{round}: {shown:?} {:?}, true:{}", stack.end, layout.story);
        let lie = find_lie(&session, &stack, truth);
        let is_marked = |index: usize| {
            let mut before = stack.calls.iter().take(index + 1);
            before.any(|call| call.follows_gap || !call.is_certain)
        };
        // A certain variable of another procedure needs a gap before it, and
        // without old frames there is none at all.
        let foreign = find_foreign_variable(&session, &stack, truth, !layout.is_misleading);
        let is_foreign_honest =
            foreign.is_none_or(|index| layout.is_misleading && is_behind_gap(&stack, index));
        if !(lie.is_none_or(is_marked) && is_foreign_honest) {
            assert!(layout.has_false_frame, "{story}");
            unmarked += 1;
            continue;
        }
        if layout.is_misleading {
            continue;
        }
        plain += 1;
        if let Some(lie) = lie {
            // Here a call that does not exist may appear, but only behind a gap.
            assert!(layout.has_false_return, "{story}");
            assert!(is_behind_gap(&stack, lie), "{story}");
            misled += 1;
        } else {
            complete += u64::from(stack.end == StackEnd::Complete && shown.len() == truth.len());
        }
        if matches!(layout.start, Start::Line | Start::Beginning | Start::Return) {
            // A step out does not wait in an own caller further out only.
            session.step(How::Out).unwrap();
            let traps = log.borrow().traps.clone();
            let callers = truth.iter().skip(1).zip(&layout.returns);
            let mut own = callers.filter(|(call, _)| call.name.starts_with("Sale."));
            let mut waits = own
                .by_ref()
                .map(|(_, back)| traps.contains(&Address(*back)));
            let nearest = waits.next().unwrap();
            assert!(nearest || !waits.any(|waits| waits), "{story}");
        }
    }
    assert!(
        unmarked * 1000 <= rounds,
        "{unmarked} of {rounds} give no sign"
    );
    // Always saying that something is missing would not help.
    assert!(
        complete * 3 > plain * 2,
        "only {complete} of {plain} are complete"
    );
    assert!(
        misled * 100 <= plain,
        "{misled} of {plain} show a false call"
    );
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
    let expected = ["Lists.Sort", "|Sale.Count:31?", "Sale.Close:41", "system"];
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
    assert_eq!(
        drawn,
        ["Sale.Compare:11", "Lists.Sort", "|Sale.Close:41", "system"]
    );
}

/// Close stands with a frame above Compare or Sort. Its call tells whether
/// something is missing between them.
fn stand_below_close(instruction: u32, back: impl FnOnce(&mut Scene) -> u32) -> Vec<String> {
    let mut scene = Scene::new();
    let back = back(&mut scene);
    let frame = scene.push(0);
    scene.push(back);
    let close = scene.push_last_frames();
    scene.memory.put_word(frame, close);
    let (session, _) = scene.look(instruction, frame);
    draw(&session.stack(None).unwrap())
}

#[test]
fn a_call_of_something_else_leaves_a_visible_gap() {
    let drawn = stand_below_close(start_of(COMPARE) + 3, |scene| {
        scene.call(CLOSE, Some(start_of(COUNT)))
    });
    assert_eq!(drawn, ["Sale.Compare:11", "|Sale.Close:41", "system"]);
}

/// An indirect call could lead to Sort, but the frame is not the one of Sort.
#[test]
fn a_library_without_a_caller_leaves_a_visible_gap() {
    let drawn = stand_below_close(start_of(SORT) + 9, |scene| scene.call(CLOSE, None));
    assert_eq!(drawn, ["Lists.Sort", "|Sale.Close:41", "system"]);
}

/// A call that never returns may be the last instruction of a procedure. The
/// return address is already in the next one then.
#[test]
fn a_call_at_the_end_belongs_to_the_procedure_that_made_it() {
    let drawn = stand_below_close(start_of(COMPARE) + 3, |scene| {
        scene.write_call(start_of(CLOSE + 1) - 5, Some(start_of(COMPARE)))
    });
    assert_eq!(drawn, ["Sale.Compare:11", "Sale.Close:41", "system"]);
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
    let close = scene.push_last_frames();
    let (session, _) = scene.look(start_of(COMPARE), close);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["Sale.Compare:10", "|Sale.Close:41?", "system"]);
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
    let close = scene.push_last_frames();
    scene.memory.put_word(own, close);
    let (session, _) = scene.look(SYSTEM + 0x20, own);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["system", "|Forms.Run?", "Sale.Close:41", "system"]);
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
    let close = scene.push_last_frames();
    scene.memory.put_word(count, close);
    let (session, _) = scene.look(start_of(SORT) + 9, message);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(
        drawn,
        ["Lists.Sort", "|Sale.Count:31?", "|Sale.Close:41?", "system"]
    );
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
    let close = scene.push_last_frames();
    scene.memory.put_word(count, close);
    let (session, _) = scene.look(start_of(SORT) + 9, message);
    let drawn = draw(&session.stack(None).unwrap());
    let expected = ["Lists.Sort", "|Sale.Count:31?", "|Sale.Close:41?", "system"];
    assert_eq!(drawn, expected);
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
    let close = scene.push_last_frames();
    scene.memory.put_word(system, close);
    let (session, _) = scene.look(SYSTEM + 0x20, system);
    let drawn = draw(&session.stack(None).unwrap());
    assert_eq!(drawn, ["system", "Sale.Close:41", "system"]);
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
    let close = scene.push_last_frames();
    scene.memory.put_word(count, close);
    let (session, _) = scene.look(ret, count);
    let stack = session.stack(None).unwrap();
    assert_eq!(
        draw(&stack),
        ["Forms.Run", "|Sale.Count:31?", "Sale.Close:41", "system"]
    );
}
