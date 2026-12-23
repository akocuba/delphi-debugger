//! Reads small files built by the tests. No Delphi and no Windows needed.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DOUBLE, DebugInfo, INTEGER, Procedure, build_empty_exe};
use symbols::{Inspection, LineError, Rva, Shape, StopPlace, Storage, Symbols, SymbolsError};

const CODE: u16 = 1;
const DATA: u16 = 2;

/// Line 20 is `begin`, line 21 the first statement, line 23 `end`.
fn describe_basket() -> DebugInfo {
    let mut info = DebugInfo::new("Basket.pas");
    let class = info.class("@Basket@TBasket");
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
    let mut exe = build_empty_exe();
    exe.extend(info.build());
    exe
}

fn read_basket() -> Symbols {
    Symbols::read(build(&describe_basket())).unwrap()
}

/// Only the code tells whether a library procedure builds a frame.
#[test]
fn describes_procedures_without_lines() {
    let mut exe = build(&describe_basket());
    exe[0x210..0x213].copy_from_slice(&[0x55, 0x8b, 0xec]);
    let symbols = Symbols::read(exe).unwrap();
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
    };
    assert_eq!(read_basket().find_line("Basket.pas", 20), Ok(vec![place]));
}

#[test]
fn names_the_nearest_lines_when_a_line_has_no_code() {
    let symbols = read_basket();
    let nearest = LineError::NoCode {
        before: Some(23),
        after: Some(30),
    };
    assert_eq!(symbols.find_line("Basket.pas", 25), Err(nearest));
    assert_eq!(
        symbols.find_line("Other.pas", 20),
        Err(LineError::UnknownFile)
    );
}

#[test]
fn never_stops_on_data_behind_the_code() {
    let nearest = LineError::NoCode {
        before: Some(30),
        after: None,
    };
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
    let class = Shape::Class("Basket.TBasket".to_owned());
    assert_eq!(shapes, [class, Shape::Integer, Shape::Unsupported]);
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
                    all.for_each(|variable| drop(symbols.shape(variable.ty)));
                }
            }
        }
    }
}

#[test]
fn inspection_counts_without_names() {
    let mut info = describe_basket();
    let counts = |info: &DebugInfo| symbols::inspect(build(info)).debug_info.unwrap();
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
    assert!(counts(&info).looks_optimized());
}

#[test]
fn inspection_works_without_debug_information() {
    let expected = Inspection {
        debug_info: Err(SymbolsError::NoDebugInfo),
        packages: Some(0),
    };
    assert_eq!(symbols::inspect(build_empty_exe()), expected);
}
