//! Which value a name means, checked on a scripted program.
#![allow(clippy::unwrap_used, clippy::panic)]

mod script;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use fixtures::{DebugInfo, INTEGER, MemoryPieces, Procedure};
use script::{BASE, Log, Script};
use session::{
    Address, Detail, Event, Life, NotFound, Origin, PathError, Refused, Registers, Session,
    Symbols, ThreadId, Value,
};

const FRAME: u32 = 0x10_0000;
const LINE_21: Address = Address(BASE + 0x1019);
const OBJECT: u32 = 0x50_0000;
/// Inside the data of the program.
const CLASS: u32 = BASE + 0x2400;

/// Memory that Delphi's manager did not give out.
const ELSEWHERE: u32 = 0x60_0000;

/// Stands in a method of `TItem` with fields `Price`, `Count` and `Both`. The
/// local variables are `Self`, `Count`, two of the name `Twice`, long ones and
/// the parameter `Sum`.
fn stand_in_method(change: impl FnOnce(&mut MemoryPieces)) -> Session<Script> {
    stand(false, change)
}

fn stand(is_nested: bool, change: impl FnOnce(&mut MemoryPieces)) -> Session<Script> {
    let mut info = DebugInfo::new("Shop.pas");
    let fields = [
        ("Price", 4, INTEGER),
        ("Count", 8, INTEGER),
        ("Both", 12, INTEGER),
    ];
    let class = info.class_with("@Shop@TItem", None, 16, &fields);
    let names: Vec<_> = (0..101).map(|index| format!("F{index}")).collect();
    let fields = names.iter().zip((4..).step_by(4));
    let fields: Vec<_> = fields.map(|(n, at)| (&**n, at, INTEGER)).collect();
    let wide = info.class_with("@Shop@TWide", None, 408, &fields);
    let locals = [
        ("Self", -4, class),
        ("Count", -8, INTEGER),
        ("Twice", -12, INTEGER),
        ("Twice", -16, class),
        ("Wide", -20, wide),
        ("Long", -24, info.text()),
        ("Row", -28, info.dynamic_array(INTEGER)),
        ("Sum", -32, info.reference(INTEGER)),
    ];
    let procedure = Procedure {
        name: "@Shop@TItem@Sell$qqrv",
        section: 1,
        distance: 0x10,
        length: 0x30,
        frame_start: 9,
        frame_end: 0x2a,
        locals: &locals[usize::from(is_nested)..],
        registers: &[("Fast", INTEGER)],
    };
    match is_nested {
        true => info.nested_procedure(&procedure),
        false => info.procedure(&procedure),
    }
    info.global("@Shop@Both", 2, 8, INTEGER);
    info.global("@Shop@Total", 2, 12, INTEGER);
    for (distance, line) in [(0x10, 20), (0x19, 21), (0x3a, 23)] {
        info.line(1, distance, line);
    }

    let mut memory = MemoryPieces::default();
    memory.put(BASE + 0x1000, &[0; 0x100]);
    memory.put_class(CLASS, "Shop", "TItem", 20, 0);
    memory.put_class(CLASS + 0x400, "Shop", "TWide", 412, 0);
    memory.put(ELSEWHERE, &[0; 0x3000]);
    memory.put_word(ELSEWHERE, CLASS + 0x400);
    memory.put_text(ELSEWHERE + 0x1000, 1, &"x".repeat(2001));
    memory.put_array(ELSEWHERE + 0x2100, 1, 101, &[0; 404]);
    let values = [
        (FRAME - 4, OBJECT),
        (FRAME - 8, 1),
        (FRAME - 12, 2),
        (FRAME - 16, 0),
        (FRAME - 20, ELSEWHERE),
        (FRAME - 24, ELSEWHERE + 0x1000),
        (FRAME - 28, ELSEWHERE + 0x2100),
        (FRAME - 32, FRAME + 0x20),
        (FRAME, 0),
        (FRAME + 0x20, 9),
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
    stop_in_line_21(info.build_exe(), memory)
}

fn stop_in_line_21(exe: Vec<u8>, memory: MemoryPieces) -> Session<Script> {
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
    let longest = refuse(&["Nothing"; 20].join("."));
    assert!(matches!(longest, NotFound::Variable { .. }));
    let missing = refuse("Nothing");
    let NotFound::Variable {
        name,
        in_self: Some(PathError::NoField(_)),
        is_nested: false,
    } = missing
    else {
        panic!("{missing:?}");
    };
    assert_eq!(name, "Nothing");
    let wrong = session.look_up(4, "Self", 0).unwrap_err();
    assert_eq!(wrong, NotFound::Refused(Refused::NoSuchFrame(1)));
}

#[test]
fn a_nested_procedure_may_mean_a_variable_of_the_outer_one() {
    for (is_nested, path) in [(true, "Total"), (false, "Total")] {
        let detail = stand(is_nested, |_| ()).look_up(1, path, 0).unwrap();
        assert_eq!(number(&detail), ("Total", 7));
        assert_eq!(detail.is_nested, is_nested);
    }
    let session = stand(true, |_| ());
    // Its own variable hides every other.
    assert!(!session.look_up(1, "Count", 0).unwrap().is_nested);
    let missing = session.look_up(1, "Nothing", 0).unwrap_err();
    assert!(matches!(
        missing,
        NotFound::Variable {
            is_nested: true,
            ..
        }
    ));
}

/// A `var` parameter may refer to a field of an object that is freed meanwhile.
#[test]
fn a_parameter_is_as_doubtful_as_what_it_refers_to() {
    for (at, reached) in [
        (FRAME + 0x20, Life::Allocated),
        (BASE + 0x2008, Life::Allocated),
        (ELSEWHERE + 8, Life::Unconfirmed),
        // Below the frame there are only calls that have ended.
        (FRAME - 8, Life::Unconfirmed),
    ] {
        let session = stand_in_method(|memory| memory.put_word(FRAME - 32, at));
        let detail = session.look_up(1, "Sum", 0).unwrap();
        assert_eq!(detail.found[0].as_ref().unwrap().reached, reached, "{at:x}");
        let all = session.variables(1).unwrap().locals;
        let sum = all.iter().find(|variable| variable.name == "Sum").unwrap();
        assert_eq!(sum.reached, reached, "{at:x}");
    }
}

/// `procedure Sell(Sale: TSale)` gets the address of a record of 24 bytes.
#[test]
fn a_record_behind_an_address_is_as_doubtful_as_a_var_parameter() {
    let mut info = DebugInfo::new("Shop.pas");
    let sale = info.record_with("TSale", 24, &[("Id", 0, INTEGER)]);
    let ty = info.routine(&[sale]);
    let procedure = Procedure {
        name: "@Shop@Sell",
        section: 1,
        distance: 0x10,
        length: 0x30,
        frame_start: 9,
        frame_end: 0x2a,
        locals: &[("Sale", -4, sale)],
        registers: &[],
    };
    info.procedure_with_code(&procedure, ty, &[0x89, 0x55, 0xfc]);
    for (distance, line) in [(0x10, 20), (0x19, 21), (0x3a, 23)] {
        info.line(1, distance, line);
    }
    let exe = info.build_exe();
    for (at, reached) in [
        (FRAME + 0x20, Life::Allocated),
        (ELSEWHERE, Life::Unconfirmed),
    ] {
        let mut memory = MemoryPieces::default();
        memory.put(BASE + 0x1000, &[0; 0x100]);
        memory.put(FRAME, &[0; 0x40]);
        memory.put(ELSEWHERE, &[0; 24]);
        memory.put_word(at, 7);
        memory.put_word(FRAME - 4, at);
        let session = stop_in_line_21(exe.clone(), memory);
        let id = session.look_up(1, "Sale.Id", 0).unwrap();
        assert_eq!(number(&id), ("Sale.Id", 7));
        assert_eq!(id.found[0].as_ref().unwrap().reached, reached);
        let all = session.variables(1).unwrap().locals;
        assert_eq!(all[0].reached, reached);
    }
}

#[test]
fn long_values_are_shown_in_parts() {
    let session = stand_in_method(|_| ());
    let see = |path, from| {
        let mut found = session.look_up(1, path, from).unwrap().found;
        found.remove(0).unwrap()
    };
    let fields = |from| {
        let fields = see("Wide", from).fields.unwrap();
        (fields.shown.len(), fields.count())
    };
    assert_eq!(fields(0), (100, 101));
    assert_eq!(fields(100), (1, 101));
    assert_eq!(fields(101), (0, 101));
    let units = |from| match see("Long", from).value {
        Value::Text(text) => (text.units.len(), text.length),
        other => panic!("{other:?}"),
    };
    assert_eq!(units(0), (2000, 2001));
    assert_eq!(units(2000), (1, 2001));
    let elements = |value| match value {
        Value::Array {
            elements, count, ..
        } => (elements.len(), count),
        other => panic!("{other:?}"),
    };
    assert_eq!(elements(see("Row", 0).value), (100, 101));
    assert_eq!(elements(see("Row", 100).value), (1, 101));
    let all = session.variables(1).unwrap().locals;
    let brief = |name: &str| {
        let own = all.iter().find(|variable| variable.name == name);
        own.unwrap().value.clone()
    };
    assert_eq!(elements(brief("Row")), (10, 101));
    let Value::Text(text) = brief("Long") else {
        panic!("no text");
    };
    assert_eq!((text.units.len(), text.length), (200, 2001));
}
