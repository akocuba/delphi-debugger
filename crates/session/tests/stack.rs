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
            "Sale.Close:41",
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

struct Layout {
    scene: Scene,
    /// Of `Compare`, where the thread stands.
    frame: u32,
    truth: Vec<Truth>,
    /// A number in the register is by chance an address behind bytes that look
    /// like a call. Nothing tells it from a way back.
    has_false_return: bool,
    story: String,
}

/// Builds a stack of known calls. Procedures without a frame leave any number in
/// the frame register.
fn build_random_stack(dice: &mut Dice) -> Layout {
    let mut scene = Scene::new();
    let mut truth = Vec::new();
    let mut story = String::new();
    // Places that hold the frame register, with the number a procedure without
    // a frame has put there.
    let mut saved: Vec<(u32, Option<u32>)> = Vec::new();
    let mut frames = Vec::new();
    let mut start = 0;
    let mut made: Vec<Made> = Vec::new();
    let mut callee = COMPARE;
    let depth = 2 + dice.roll(5);
    for level in 0..=depth {
        let procedure = match (level, dice.roll(6)) {
            (0, _) => COMPARE,
            // Windows calls an own procedure with a frame.
            (level, _) if level == depth => CLOSE,
            (_, 0) => COUNT,
            (_, 1) => OLD,
            (_, 2) => LOOP,
            (_, 3) => WINDOWS,
            _ => SORT,
        };
        // Not every procedure of Windows has a frame either.
        let has_frame = match procedure {
            SORT => false,
            WINDOWS => dice.roll(2) == 0,
            _ => true,
        };
        if procedure == WINDOWS {
            scene.push(BACK_TO_SYSTEM);
        } else if level > 0 {
            // The code of a procedure has room for two such calls and an indirect
            // one.
            let direct = (dice.roll(3) > 0).then(|| match callee {
                WINDOWS => start_of(IMPORT),
                _ => start_of(callee),
            });
            let find = |target| made.iter().find(|call| call.0 == (procedure, target));
            let is_direct = |call: &&Made| call.0.0 == procedure && call.0.1.is_some();
            let has_room = made.iter().filter(is_direct).count() < 2;
            let target = direct.filter(|_| find(direct).is_some() || has_room);
            let back = match find(target) {
                Some(call) => call.1,
                None => {
                    let back = scene.call(procedure, target);
                    made.push(((procedure, target), back));
                    back
                }
            };
            scene.push(back);
        }
        for _ in 0..dice.roll(4) {
            let word = [0, 0, 5, 0x1234_5678][dice.roll(4) as usize];
            scene.push(word);
        }
        let item = i32::try_from(1000 + level).unwrap();
        if has_frame {
            scene.push(1000 + level);
            scene.push(0);
            let frame = scene.push(0);
            frames.push(frame);
            saved.push((frame, None));
            if level == 0 {
                start = frame;
            }
        } else if dice.roll(3) > 0 {
            // It keeps the register for its caller and uses it for itself.
            let number = match dice.roll(6) {
                0 => 0,
                1 => 1 + dice.roll(100),
                2 => TOP + 4 * dice.roll(0x400),
                3 => TOP + dice.roll(0x1000),
                4 => TOP + 0x8000 + 4 * dice.roll(0x40),
                _ => CODE + 4 * dice.roll(0x40),
            };
            if let Some(last) = saved.last_mut() {
                last.1 = Some(number);
            }
            let place = scene.push(0);
            saved.push((place, None));
        }
        story += &format!(" {procedure}");
        truth.push(Truth {
            name: [
                "Sale.Compare",
                "Lists.Sort",
                "Sale.Count",
                "Sale.Close",
                "Sale.Old",
                "",
                "Forms.Run",
                "system",
            ][procedure as usize]
                .to_owned(),
            item: (has_frame && procedure != LOOP && procedure != WINDOWS).then_some(item),
        });
        callee = procedure;
    }
    scene.push(BACK_TO_SYSTEM);
    let last = scene.push(0);
    scene.push(0);
    frames.push(last);
    truth.push(Truth {
        name: "system".to_owned(),
        item: None,
    });
    // The stack of another thread is full of zeros and of the same addresses.
    for place in 0..0x40 {
        let word = match place % 2 {
            0 => 0,
            _ => made[dice.roll(9) as usize % made.len()].1,
        };
        scene.memory.put_word(TOP + 0x8000 + 4 * place, word);
    }
    let mut has_false_return = false;
    for (place, number) in saved {
        has_false_return |= number.is_some_and(|number| scene.looks_like_a_return(number));
        let real = *frames.iter().find(|frame| **frame > place).unwrap();
        let number = number.unwrap_or(real);
        scene.memory.put_word(place, number);
        story += &format!(" [{place:x}]={number:x}/{real:x}");
    }
    Layout {
        scene,
        frame: start,
        truth,
        has_false_return,
        story,
    }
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

/// Whether every shown variable is of a call of the same procedure.
fn has_own_variables(session: &Session<Script>, stack: &Stack, truth: &[Truth]) -> bool {
    let own = stack.calls.iter().filter_map(|call| match &call.code {
        Code::Own(place) => Some(&place.procedure),
        _ => None,
    });
    own.enumerate().all(|(index, name)| {
        let variables = session.variables(index + 1).unwrap();
        let Value::Integer(value) = variables.locals[0].value else {
            return true;
        };
        let is_true = |call: &Truth| call.item == Some(value) && call.name == *name;
        truth.iter().any(is_true)
    })
}

/// The rule for every stack: it is complete or shows where it may not be.
#[test]
fn a_random_stack_is_complete_or_says_so() {
    const ROUNDS: u32 = 500;
    // Only these have shown a frame of an older call and two ways back in a row.
    const RARE: [u32; 2] = [8132, 17216];
    let (mut complete, mut misled) = (0, 0);
    for round in (0..ROUNDS).chain(RARE) {
        let mut dice = Dice((u64::from(round) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let layout = build_random_stack(&mut dice);
        let truth = &layout.truth;
        let (session, _) = layout.scene.look(start_of(COMPARE) + 3, layout.frame);
        let stack = session.stack(None).unwrap();
        let shown = draw(&stack);
        let story = format!("{round}: {shown:?} {:?}, true:{}", stack.end, layout.story);
        assert!(has_own_variables(&session, &stack, truth), "{story}");
        let Some(lie) = find_lie(&session, &stack, truth) else {
            complete += u32::from(stack.end == StackEnd::Complete && shown.len() == truth.len());
            continue;
        };
        // Here a call that does not exist may appear, but only behind a gap.
        assert!(layout.has_false_return, "{story}");
        let mut before = stack.calls.iter().take(lie + 1);
        assert!(before.any(|call| call.follows_gap), "{story}");
        misled += 1;
    }
    // Always saying that something is missing would not help.
    assert!(complete * 4 > ROUNDS * 3, "only {complete} are complete");
    assert!(misled * 100 <= ROUNDS, "{misled} show a false call");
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
        ["Lists.Sort", "|Sale.Count:31?", "Sale.Close:41", "system"]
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
    let expected = ["Lists.Sort", "|Sale.Count:31?", "|Sale.Close:41", "system"];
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
