//! Which value a name means, checked on a scripted program.
#![allow(clippy::unwrap_used, clippy::panic)]

mod script;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use fixtures::{DebugInfo, INTEGER, MemoryPieces, Procedure};
use script::{BASE, Log, Script};
use session::{
    Address, Detail, Event, NotFound, Origin, PathError, Refused, Registers, Session, Symbols,
    ThreadId, Value,
};

const FRAME: u32 = 0x10_0000;
const LINE_21: Address = Address(BASE + 0x1019);
const OBJECT: u32 = 0x50_0000;
/// Inside the data of the program.
const CLASS: u32 = BASE + 0x2400;

/// Stands in a method of `TItem` with fields `Price`, `Count` and `Both`. The
/// local variables are `Self`, `Count` and two of the name `Twice`.
fn stand_in_method(change: impl FnOnce(&mut MemoryPieces)) -> Session<Script> {
    let mut info = DebugInfo::new("Shop.pas");
    let fields = [
        ("Price", 4, INTEGER),
        ("Count", 8, INTEGER),
        ("Both", 12, INTEGER),
    ];
    let class = info.class_with("@Shop@TItem", None, 16, &fields);
    info.procedure(&Procedure {
        name: "@Shop@TItem@Sell$qqrv",
        section: 1,
        distance: 0x10,
        length: 0x30,
        frame_start: 9,
        frame_end: 0x2a,
        locals: &[
            ("Self", -4, class),
            ("Count", -8, INTEGER),
            ("Twice", -12, INTEGER),
            ("Twice", -16, class),
        ],
        registers: &[("Fast", INTEGER)],
    });
    info.global("@Shop@Both", 2, 8, INTEGER);
    info.global("@Shop@Total", 2, 12, INTEGER);
    for (distance, line) in [(0x10, 20), (0x19, 21), (0x3a, 23)] {
        info.line(1, distance, line);
    }
    let exe = info.build_exe();

    let mut memory = MemoryPieces::default();
    memory.put(BASE + 0x1000, &[0; 0x100]);
    memory.put_class(CLASS, "Shop", "TItem", 20, 0);
    let values = [
        (FRAME - 4, OBJECT),
        (FRAME - 8, 1),
        (FRAME - 12, 2),
        (FRAME - 16, 0),
        (OBJECT, CLASS),
        (OBJECT + 4, 3),
        (OBJECT + 8, 4),
        (OBJECT + 12, 5),
        (BASE + 0x2008, 6),
        (BASE + 0x200c, 7),
    ];
    for (at, value) in values {
        memory.put_word(at, value);
    }
    change(&mut memory);
    let log = Rc::new(RefCell::new(Log::default()));
    log.borrow_mut().registers = Registers {
        instruction: LINE_21,
        frame: Address(FRAME),
        stack: Address(FRAME - 16),
    };
    let script = Script {
        log: Rc::clone(&log),
        memory,
    };
    let mut session = Session::new(script, Symbols::read(exe).unwrap(), Origin::Attached);
    session.set_breakpoint("Shop.pas", 21).unwrap();
    log.borrow_mut().events.push_back(Event::TrapHit {
        thread: ThreadId(7),
        at: LINE_21,
    });
    session.turn(Duration::ZERO).unwrap();
    session
}

/// The only answer: the whole path and the number.
fn number(detail: &Detail) -> (&str, i128) {
    match &detail.found[..] {
        [Ok(seen)] => match seen.value {
            Value::Integer(number) => (&seen.path, number),
            _ => panic!("{seen:?}"),
        },
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_name_means_what_it_means_in_the_source() {
    let session = stand_in_method(|_| ());
    for (path, whole, value) in [
        // A local variable hides a field, a field hides a variable of the unit.
        ("count", "Count", 1),
        ("both", "Self.Both", 5),
        ("TOTAL", "Total", 7),
        ("Price", "Self.Price", 3),
        ("Self.Count", "Self.Count", 4),
        (" Self . Price ", "Self.Price", 3),
    ] {
        let detail = session.look_up(1, path, 0).unwrap();
        assert_eq!(number(&detail), (whole, value), "{path}");
        assert!(!detail.is_self_unknown && detail.is_certain);
    }
}

#[test]
fn a_variable_of_the_unit_is_doubtful_when_self_is_not_known() {
    let without_self = stand_in_method(|memory| memory.put_word(FRAME - 4, 0));
    let foreign = stand_in_method(|memory| memory.put_word(CLASS - 52, 60));
    for session in [without_self, foreign] {
        let detail = session.look_up(1, "Both", 0).unwrap();
        assert_eq!(number(&detail), ("Both", 6));
        assert!(detail.is_self_unknown);
        let missing = session.look_up(1, "Price", 0).unwrap_err();
        assert!(matches!(
            missing,
            NotFound::Variable {
                in_self: Some(_),
                ..
            }
        ));
    }
}

#[test]
fn shows_every_variable_with_the_name() {
    let session = stand_in_method(|_| ());
    let values = |path| {
        let found = session.look_up(1, path, 0).unwrap().found;
        found
            .into_iter()
            .map(|seen| seen.map(|seen| seen.value))
            .collect::<Vec<_>>()
    };
    assert_eq!(values("Twice"), [Ok(Value::Integer(2)), Ok(Value::Nil)]);
    assert!(matches!(
        values("Twice.Price")[..],
        [
            Err(PathError::NoObject { .. }),
            Err(PathError::NoObject { ref value, .. })
        ] if **value == Value::Nil
    ));
}

#[test]
fn shows_fields_of_an_object_only() {
    let session = stand_in_method(|_| ());
    let fields = |path, from| match session.look_up(1, path, from).unwrap().found.remove(0) {
        Ok(seen) => seen.fields,
        other => panic!("{other:?}"),
    };
    assert_eq!(fields("Self", 0).unwrap().shown.len(), 3);
    let rest = fields("Self", 2).unwrap();
    assert_eq!((rest.from, rest.shown.len(), rest.count()), (2, 1, 3));
    assert_eq!(rest.shown[0].value, Value::Integer(5));
    assert_eq!(fields("Count", 0), None);
}

#[test]
fn refuses_what_is_not_a_path() {
    let session = stand_in_method(|_| ());
    let refuse = |path: &str| session.look_up(1, path, 0).unwrap_err();
    for path in [
        "",
        ".",
        "Self.",
        "Self..Price",
        &["Self"; 21].join("."),
        "[0]",
        "Self[",
        "Self[]",
        "Self[1,]",
        "Self[1]x",
        "Self]",
    ] {
        assert_eq!(refuse(path), NotFound::NoPath, "{path}");
    }
    let missing = refuse("Nothing");
    let NotFound::Variable {
        name,
        in_self: Some(PathError::NoField(_)),
    } = missing
    else {
        panic!("{missing:?}");
    };
    assert_eq!(name, "Nothing");
    let wrong = session.look_up(4, "Self", 0).unwrap_err();
    assert_eq!(wrong, NotFound::Refused(Refused::NoSuchFrame(1)));
}
