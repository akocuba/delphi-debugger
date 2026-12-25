//! Reads small files built by the tests. No Delphi and no Windows needed.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DOUBLE, DebugInfo, EXTENDED, INTEGER, Procedure, build_empty_exe};
use symbols::{
    FoundClasses, Inspection, LineError, Member, NearLine, Nearby, Rva, Shape, StopPlace, Storage,
    Symbols, SymbolsError, TypeId,
};

const CODE: u16 = 1;
const DATA: u16 = 2;

/// Line 20 is `begin`, line 21 the first statement, line 23 `end`.
fn describe_basket() -> DebugInfo {
    let mut info = DebugInfo::new("Basket.pas");
    let base = info.class_with("@Basket@TBase", None, 8, &[("FCount", 4, INTEGER)]);
    let property = info.property(CURRENCY);
    let fields = [
        ("FTotal", 8, CURRENCY),
        ("Total", 0, property),
        ("FNext", 16, 0),
    ];
    let class = info.class_with("@Basket@TBasket", Some(base), 20, &fields);
    info.procedure(&Procedure {
        name: "@Basket@TBasket@Add$qqri",
        section: CODE,
        distance: 0x10,
        length: 0x30,
        frame_start: 9,
        frame_end: 0x15,
        locals: &[
            ("Self", -4, class),
            ("Count", -8, INTEGER),
            ("$1", -12, INTEGER),
            ("Price", -20, CURRENCY),
        ],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Basket@TBasket@Show$qqrv",
        section: CODE,
        distance: 0x50,
        length: 5,
        frame_start: 0,
        frame_end: 5,
        locals: &[],
        registers: &[],
    });
    info.global("@Basket@Total", DATA, 8, DOUBLE);
    for (distance, line) in [(0x10, 20), (0x19, 21), (0x20, 22), (0x28, 21), (0x3a, 23)] {
        info.line(CODE, distance, line);
    }
    info.line(CODE, 0x50, 30);
    // The final `end.` of a unit points behind its last procedure.
    info.line(CODE, 0x80, 40);
    info
}

fn build(info: &DebugInfo) -> Vec<u8> {
    info.build_exe()
}

fn read_basket() -> Symbols {
    Symbols::read(build(&describe_basket())).unwrap()
}

/// Only the code tells whether a library procedure builds a frame.
#[test]
fn describes_procedures_without_lines() {
    let symbols = read_basket();
    let describe = |at| {
        let found = symbols.describe_procedure(Rva(at))?;
        Some((found.name, found.start, found.builds_frame))
    };
    let add = ("Basket.TBasket.Add".to_owned(), Rva(0x1010), true);
    assert_eq!(describe(0x1010), Some(add.clone()));
    assert_eq!(describe(0x103f), Some(add));
    assert_eq!(describe(0x1040), None);
    let show = ("Basket.TBasket.Show".to_owned(), Rva(0x1050), false);
    assert_eq!(describe(0x1052), Some(show));
}

#[test]
fn finds_a_line_once_per_procedure() {
    let place = StopPlace {
        at: Rva(0x1019),
        line: 21,
        code: 0,
        lost_lines: 0,
    };
    let symbols = read_basket();
    assert_eq!(symbols.find_line("Basket.pas", 21), Ok(vec![place]));
    assert_eq!(
        symbols.find_line(r"C:\work\BASKET.PAS", 21),
        Ok(vec![place])
    );
}

#[test]
fn finds_every_line_of_a_procedure() {
    let symbols = read_basket();
    let start = symbols.describe_procedure(Rva(0x1019)).unwrap().start;
    let starts = symbols.find_line_starts(start);
    let lines: Vec<_> = starts.iter().map(|place| place.line).collect();
    assert_eq!(lines, [20, 21, 22, 21, 23]);
    assert_eq!(starts[1].at, Rva(0x1019));
    assert!(symbols.find_line_starts(Rva(0)).is_empty());
}

#[test]
fn moves_a_begin_line_behind_the_frame_setup() {
    let place = StopPlace {
        at: Rva(0x1019),
        line: 21,
        code: 0,
        lost_lines: 0,
    };
    assert_eq!(read_basket().find_line("Basket.pas", 20), Ok(vec![place]));
}

fn near(line: u32, procedure: &str) -> Option<NearLine> {
    Some(NearLine {
        line,
        procedure: procedure.to_owned(),
        places: 1,
    })
}

#[test]
fn names_the_nearest_lines_when_a_line_has_no_code() {
    let symbols = read_basket();
    let nearest = LineError::NoCode(Nearby {
        before: near(23, "Basket.TBasket.Add"),
        after: near(30, "Basket.TBasket.Show"),
    });
    assert_eq!(symbols.find_line("Basket.pas", 25), Err(nearest));
    assert_eq!(
        symbols.find_line("Other.pas", 20),
        Err(LineError::UnknownFile)
    );
}

#[test]
fn never_stops_on_data_behind_the_code() {
    let past = read_basket().find_line("Basket.pas", 50);
    let nearest = LineError::NoCode(Nearby {
        before: near(30, "Basket.TBasket.Show"),
        after: None,
    });
    assert_eq!(past.as_ref(), Err(&nearest));
    assert_eq!(read_basket().find_line("Basket.pas", 40), Err(nearest));
}

#[test]
fn locates_an_address_in_the_source() {
    let symbols = read_basket();
    let place = symbols.locate(Rva(0x1022)).unwrap();
    assert_eq!(place.procedure, "Basket.TBasket.Add");
    assert_eq!((place.file.as_str(), place.line), ("Basket.pas", 22));
    assert_eq!(symbols.locate(Rva(0x1048)), None);
}

#[test]
fn lists_variables_and_hides_the_ones_from_the_compiler() {
    let symbols = read_basket();
    let scope = symbols.scope_at(Rva(0x1019)).unwrap();
    let names: Vec<_> = scope.locals.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["Self", "Count", "Price"]);
    assert_eq!(scope.hidden_temporaries, 1);
    assert_eq!(scope.globals[0].name, "Total");
    assert_eq!(scope.globals[0].storage, Storage::Global(Rva(0x2008)));
    let shapes: Vec<_> = scope.locals.iter().map(|v| symbols.shape(v.ty)).collect();
    let [Shape::Class(ty), count, price] = shapes[..] else {
        panic!("{shapes:?}");
    };
    assert_eq!(count, INTEGER_SHAPE);
    assert_eq!(price, Shape::Currency);
    let class = symbols.class(ty).unwrap();
    assert_eq!(class.size, 20);
    let fields: Vec<_> = class.fields.iter().map(|f| (&*f.name, f.offset)).collect();
    assert_eq!(fields, [("FTotal", 8), ("FNext", 16)]);
    let member = |name| symbols.find_member(ty, name);
    assert_eq!(member("total"), Some(Member::Property));
    assert_eq!(member("FTotal"), None);
    let base = symbols.class(class.parent.unwrap()).unwrap();
    assert_eq!((base.parent, base.size), (None, 8));
    assert_eq!(symbols.shape(base.fields[0].ty), INTEGER_SHAPE);
}

const INTEGER_SHAPE: Shape = Shape::Integer {
    bytes: 4,
    is_signed: true,
};

#[test]
fn knows_the_size_and_the_sign_of_simple_types() {
    let symbols = read_basket();
    let integer = |bytes, is_signed| Shape::Integer { bytes, is_signed };
    for (ty, shape) in [
        (0x20, integer(1, false)),
        (0x30, Shape::Boolean { bytes: 1 }),
        (0x40, Shape::Single),
        (DOUBLE, Shape::Double),
        (0x71, Shape::Char),
        (0x72, integer(2, true)),
        (0x73, integer(2, false)),
        (0x75, integer(4, false)),
        (0x76, integer(8, true)),
        (0x77, integer(8, false)),
        (0x10, integer(1, true)),
        (0x61, Shape::AnsiChar),
        (0x403, Shape::Pointer),
        (EXTENDED, Shape::Extended),
        (0x5000, Shape::Unsupported),
    ] {
        assert_eq!(symbols.shape(TypeId(ty)), shape, "{ty:x}");
    }
}

#[test]
fn tells_references_from_pointers() {
    let mut info = describe_basket();
    let class = info.class("TItem");
    let text = info.text();
    let types = [
        text,
        info.reference(INTEGER),
        info.reference(class),
        info.visible_pointer(INTEGER),
        info.visible_pointer(class - 1),
    ];
    let symbols = Symbols::read(build(&info)).unwrap();
    assert_eq!(
        types.map(|ty| symbols.shape(TypeId(ty))),
        [
            Shape::Text,
            Shape::Reference(TypeId(INTEGER)),
            Shape::Reference(TypeId(class)),
            Shape::Pointer,
            Shape::Pointer,
        ]
    );
}

#[test]
fn copies_of_a_part_are_no_fields() {
    let mut info = describe_basket();
    let fields = [("FItems", 4, INTEGER), ("\0it", 8, INTEGER)];
    let list = info.class_with("TList", None, 12, &fields);
    let symbols = Symbols::read(build(&info)).unwrap();
    let fields = symbols.class(TypeId(list - 1)).unwrap().fields;
    assert_eq!(fields.len(), 1);
}

#[test]
fn finds_generic_classes_by_the_name_in_the_program() {
    let mut info = describe_basket();
    let goods = info.class("@Lists@%TList__1$p10Shop@TItem%");
    let numbers = info.class("@Lists@%TList__1$i%");
    let symbols = Symbols::read(build(&info)).unwrap();
    let find = |name| match symbols.find_classes("Lists", name) {
        FoundClasses::InUnit(found) => found.to_vec(),
        FoundClasses::ByName(found) => panic!("{found:?}"),
    };
    assert_eq!(find("TList<Shop.TItem>"), [TypeId(goods - 1)]);
    // Any elements.
    assert_eq!(find("TList<>"), [TypeId(goods - 1), TypeId(numbers - 1)]);
}

#[test]
fn finds_classes_by_unit_and_name() {
    let mut info = describe_basket();
    let first = info.class("TItem");
    let second = info.class("TItem");
    let nested = info.class("@System@Classes@TList@TPart");
    let symbols = Symbols::read(build(&info)).unwrap();
    let found = |unit, name| match symbols.find_classes(unit, name) {
        FoundClasses::InUnit(found) => (true, found.iter().map(|ty| ty.0).collect::<Vec<_>>()),
        FoundClasses::ByName(found) => (false, found.iter().map(|ty| ty.0).collect()),
    };
    assert_eq!(
        found("Unit1", "TItem"),
        (false, vec![first - 1, second - 1])
    );
    assert_eq!(
        found("system.classes", "TList.TPart"),
        (true, vec![nested - 1])
    );
    assert!(found("BASKET", "TBasket").0);
    // The unit is written for this class, so it is not the one of another unit.
    assert_eq!(found("Other", "TBasket"), (false, vec![]));
}

/// The number of members is written apart from the list.
#[test]
fn a_class_written_in_an_unknown_way_has_no_fields() {
    let info = describe_basket();
    let whole = build(&info);
    let count = whole.windows(4).position(|bytes| bytes == [4, 0, 6, 0]);
    let mut damaged = whole.clone();
    damaged[count.unwrap() + 2] = 4;
    let symbols = Symbols::read(damaged).unwrap();
    assert_eq!(symbols.skipped_records(), 1);
    let FoundClasses::InUnit(classes) = symbols.find_classes("Basket", "TBasket") else {
        panic!("not found");
    };
    assert_eq!(symbols.class(classes[0]), None);
    assert_eq!(Symbols::read(whole).unwrap().skipped_records(), 0);
}

#[test]
fn drops_the_mark_of_unit_variables() {
    let names = |stored: &[&str]| {
        let mut info = DebugInfo::new("Basket.pas");
        info.procedure(&Procedure {
            name: "@Show",
            section: CODE,
            distance: 0,
            length: 8,
            frame_start: 1,
            frame_end: 8,
            locals: &[("_Own", -4, INTEGER)],
            registers: &[],
        });
        for name in stored {
            info.global(name, DATA, 0, INTEGER);
        }
        info.line(CODE, 0, 1);
        let scope = Symbols::read(build(&info)).unwrap().scope_at(Rva(0x1000));
        let scope = scope.unwrap();
        assert_eq!(scope.locals[0].name, "_Own");
        let globals = scope.globals.into_iter().map(|variable| variable.name);
        globals.collect::<Vec<_>>()
    };
    assert_eq!(names(&["_Counter", "__Own", "Fixed"]), ["Counter", "_Own"]);
    // With names of units the underscore comes from the source.
    assert_eq!(
        names(&["@Basket@Counter", "@Basket@_Own"]),
        ["Counter", "_Own"]
    );
}

#[test]
fn knows_where_the_frame_exists() {
    let symbols = read_basket();
    let is_ready = |at| {
        let is_ready = symbols.is_frame_ready(Rva(at));
        assert_eq!(symbols.scope_at(Rva(at)).unwrap().frame_ready, is_ready);
        is_ready
    };
    assert!(!is_ready(0x1010));
    assert!(!is_ready(0x1018));
    assert!(is_ready(0x1019));
    assert!(
        is_ready(0x103a),
        "the line of `end`, behind the recorded end"
    );
    assert!(!is_ready(0x103b));
    assert!(!is_ready(0x1050), "a procedure without a frame");
}

/// The debug information gives a start of the frame here too, but variables are
/// counted from the top of the stack. From a frame they would be wrong.
#[test]
fn optimized_code_without_a_frame_has_none() {
    let mut info = describe_basket();
    info.procedure_without_frame(&Procedure {
        name: "@Basket@Quick$qqrv",
        section: CODE,
        distance: 0x60,
        length: 0x20,
        frame_start: 6,
        frame_end: 0x1c,
        locals: &[("Full", 8, CURRENCY)],
        registers: &[],
    });
    info.line(CODE, 0x60, 35);
    let symbols = Symbols::read(build(&info)).unwrap();
    for at in 0x1060..0x1080 {
        assert!(!symbols.scope_at(Rva(at)).unwrap().frame_ready);
        assert!(!symbols.is_frame_ready(Rva(at)));
    }
}

#[test]
fn a_frame_behind_the_last_instruction_is_no_frame() {
    let mut info = describe_basket();
    info.procedure(&Procedure {
        name: "@Basket@Empty$qqrv",
        section: CODE,
        distance: 0x60,
        length: 8,
        frame_start: 8,
        frame_end: 8,
        locals: &[],
        registers: &[],
    });
    let symbols = Symbols::read(build(&info)).unwrap();
    assert!(!symbols.scope_at(Rva(0x1060)).unwrap().frame_ready);
}

#[test]
fn skips_records_of_an_unknown_kind() {
    let mut info = describe_basket();
    info.symbol(0x7777, &[1, 2, 3]);
    let symbols = Symbols::read(build(&info)).unwrap();
    assert_eq!(symbols.skipped_records(), 1);
}

#[test]
fn checks_ranges_of_registers() {
    let read = |data: &[u8]| {
        let mut info = DebugInfo::new("Basket.pas");
        // Outside every procedure, so the range has no room.
        info.symbol(0x211, data);
        info.line(CODE, 0, 1);
        Symbols::read(build(&info)).map(|symbols| symbols.register_ranges())
    };
    let range = |length| [1, 0, 0, 0, 0, 0, length, 0, 0, 0, 17, 0];
    assert_eq!(read(&range(0)), Ok(1));
    assert!(read(&range(1)).is_err(), "outside the procedure");
    assert!(read(&range(0)[..11]).is_err(), "too short");
    let mut two = range(0);
    two[0] = 2;
    assert!(read(&two).is_err(), "two ranges in the place of one");
}

#[test]
fn refuses_files_without_debug_information() {
    let read = |file: &[u8]| Symbols::read(file.to_vec()).unwrap_err();
    assert_eq!(read(&build_empty_exe()), SymbolsError::NoDebugInfo);
    assert_eq!(read(b"text"), SymbolsError::NotWin32Program);
    let mut other = build(&describe_basket());
    other[0x44..0x46].copy_from_slice(&0x8664_u16.to_le_bytes());
    assert_eq!(read(&other), SymbolsError::NotWin32Program);
}

#[test]
fn refuses_a_type_number_outside_the_table() {
    let mut info = describe_basket();
    info.global("@Basket@Broken", DATA, 0, 0x5000);
    let error = Symbols::read(build(&info)).unwrap_err();
    assert!(matches!(error, SymbolsError::Damaged(_)), "{error:?}");
}

#[test]
fn never_accepts_a_file_cut_short() {
    let whole = build(&describe_basket());
    for length in 0..whole.len() {
        let result = Symbols::read(whole[..length].to_vec());
        assert!(result.is_err(), "cut to {length} bytes");
    }
}

/// Damage may go unnoticed when it only changes a name or a number, but it must
/// never crash the reader or any later question.
#[test]
fn survives_every_single_byte_change() {
    let whole = build(&describe_basket());
    for index in 0..whole.len() {
        for value in [0x00, 0x01, 0x7f, 0x80, 0xff] {
            let mut damaged = whole.clone();
            damaged[index] = value;
            let Ok(symbols) = Symbols::read(damaged) else {
                continue;
            };
            for line in [0, 20, 21, 25, 40] {
                let _ = symbols.find_line("Basket.pas", line);
            }
            for at in [0, 0x1010, 0x1019, 0x1050, 0x2000, u32::MAX] {
                let _ = symbols.locate(Rva(at));
                if let Some(scope) = symbols.scope_at(Rva(at)) {
                    let all = scope.locals.iter().chain(&scope.globals);
                    for variable in all {
                        if let Shape::Class(class) = symbols.shape(variable.ty) {
                            drop(symbols.class(class));
                        }
                        drop(symbols.class(variable.ty));
                        drop(symbols.enumeration(variable.ty));
                        let _ = symbols.size(variable.ty);
                    }
                }
            }
        }
    }
}

#[test]
fn inspection_counts_without_names() {
    let mut info = describe_basket();
    let counts = |info: &DebugInfo| symbols::inspect(&build(info)).debug_info.unwrap();
    let plain = counts(&info);
    assert_eq!(plain.lines, 7);
    assert_eq!(plain.procedures_with_lines, 2);
    assert_eq!(plain.procedures_without_frame, 1);
    assert_eq!((plain.variables, plain.register_variables), (4, 0));

    info.procedure(&Procedure {
        name: "@Basket@Fast$qqrv",
        section: CODE,
        distance: 0x60,
        length: 8,
        frame_start: 0,
        frame_end: 8,
        locals: &[],
        registers: &[("Index", INTEGER)],
    });
    info.line(CODE, 0x60, 50);
    assert_eq!(counts(&info).register_variables, 1);
    assert_eq!(counts(&info).register_ranges, 1);
    assert_eq!(counts(&info).skipped_records, 0);
    assert!(counts(&info).looks_optimized());
}

#[test]
fn inspection_works_without_debug_information() {
    let expected = Inspection {
        debug_info: Err(SymbolsError::NoDebugInfo),
        packages: Some(0),
        survey: None,
    };
    assert_eq!(symbols::inspect(&build_empty_exe()), expected);
}
