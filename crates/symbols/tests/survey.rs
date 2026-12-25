//! Every place the reader cannot use, not only the first one.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{DebugInfo, INTEGER, Procedure};
use symbols::{Checked, Survey, Symbols, SymbolsError, inspect};

const SYMBOLS: u16 = 0x125;
const TYPES: u16 = 0x12b;

fn describe_shop() -> DebugInfo {
    let mut info = DebugInfo::new("Shop.pas");
    info.unit("Shop");
    let class = info.class_with("@Shop@TItem", None, 8, &[("FId", 4, INTEGER)]);
    add_procedure(&mut info, 0x10, &[("Self", -4, class)], &[]);
    info.line(1, 0x10, 5);
    info
}

fn add_procedure(
    info: &mut DebugInfo,
    distance: u32,
    locals: &[(&str, i32, u32)],
    registers: &[(&str, u32)],
) {
    info.procedure(&Procedure {
        name: "@Shop@Show$qqrv",
        section: 1,
        distance,
        length: 0x10,
        frame_start: 3,
        frame_end: 0x10,
        locals,
        registers,
    });
}

fn survey(info: &DebugInfo) -> Survey {
    inspect(&info.build_exe()).survey.unwrap()
}

fn describe(survey: &Survey) -> Vec<(&str, usize, Option<Checked>)> {
    let groups = survey.groups.iter();
    let describe = groups.map(|group| {
        let damage = group.examples[0].damage;
        (damage.reason, group.count, damage.checked)
    });
    describe.collect()
}

#[test]
fn a_whole_file_has_no_such_places() {
    let survey = survey(&describe_shop());
    assert_eq!((survey.total, survey.groups.len()), (0, 0));
    assert_eq!((survey.modules, survey.procedures, survey.files), (1, 1, 1));
    assert_eq!((survey.usable.lines, survey.usable.variables), (1, 1));
    assert_eq!(survey.start, 0x400);
}

/// What comes behind an unusable place is examined too.
#[test]
fn finds_every_kind_of_trouble_at_once() {
    let mut info = describe_shop();
    for number in 0..5 {
        info.global("Lost", 9, number, INTEGER);
    }
    info.global("Far", 2, 0x1001, INTEGER);
    add_procedure(&mut info, 0x30, &[("Odd", -4, 0x5000)], &[]);
    // Outside every procedure.
    info.symbol(0x211, &[1, 0, 0, 0, 0, 0, 7, 0, 0, 0, 17, 0]);
    add_procedure(&mut info, 0x50, &[("Good", -4, INTEGER)], &[]);
    info.line(1, 0x50, 9);
    let types = 3;

    let survey = survey(&info);
    let checked = |value, limit| Some(Checked { value, limit });
    assert_eq!(
        describe(&survey),
        [
            ("section number outside the program", 5, checked(9, 2)),
            ("address outside its section", 1, checked(0x1001, 0x1000)),
            ("type number outside the table", 1, checked(0x4000, types)),
            ("a register range outside every procedure", 1, checked(7, 0)),
        ]
    );
    assert_eq!(survey.total, 8);
    assert_eq!(survey.damaged_modules.len(), 1);
    assert_eq!(survey.in_shared_tables, 0);
    // The rest is there.
    assert_eq!((survey.usable.lines, survey.usable.variables), (2, 2));

    let examples = &survey.groups[0].examples;
    assert_eq!(examples.len(), 3, "only the first ones");
    let (first, table) = (examples[0], examples[0].table.unwrap());
    let record = first.record.unwrap();
    assert_eq!((table.kind, table.module), (SYMBOLS, 1));
    assert_eq!((record.kind, record.length), (0x201, 18));
    assert_eq!(first.damage.offset, record.start + 4);
    assert!((table.start..table.end).contains(&record.start));
}

/// A type that cannot be read keeps its number, so the others keep theirs.
#[test]
fn a_type_that_cannot_be_read_does_not_move_the_others() {
    let mut info = DebugInfo::new("Shop.pas");
    info.reference(0x5000);
    let good = info.record_with("TGood", 12, &[("FId", 0, INTEGER)]);
    info.array(good, INTEGER, 24, 2);
    info.line(1, 0, 1);
    let survey = survey(&info);
    assert_eq!(survey.total, 1);
    assert_eq!(survey.in_shared_tables, 1);
    assert_eq!(survey.usable.skipped_records, 0);
    let place = survey.groups[0].examples[0];
    assert_eq!(place.table.unwrap().kind, TYPES);
    assert_eq!(place.record.unwrap().kind, 2);
}

/// Trouble of ever new kinds must not fill the report.
#[test]
fn many_kinds_of_trouble_are_only_counted() {
    let mut info = describe_shop();
    for length in 0..3 {
        info.symbol(0x201, &vec![0; length]);
    }
    for section in 100..200 {
        info.global("Lost", section, 0, INTEGER);
    }
    let survey = survey(&info);
    assert!(survey.groups.len() <= 20);
    assert!(survey.groups.iter().all(|group| group.examples.len() <= 3));
    assert!(survey.total >= 103);
}

/// The strict reader and the survey are one reader.
#[test]
fn the_survey_begins_where_the_reader_stops() {
    let whole = describe_shop().build_exe();
    let mut damaged = 0;
    for index in 0..whole.len() {
        for value in [0x00, 0x01, 0x7f, 0x80, 0xff] {
            let mut exe = whole.clone();
            exe[index] = value;
            let found = inspect(&exe);
            match Symbols::read(exe) {
                Ok(_) => assert!(found.debug_info.is_ok(), "{index}: {value}"),
                Err(error) => {
                    assert_eq!(found.debug_info, Err(error), "{index}: {value}");
                    let first = found.survey.and_then(|survey| survey.first());
                    if let Some(first) = first {
                        assert_eq!(error, SymbolsError::Damaged(first));
                        damaged += 1;
                    }
                }
            }
        }
    }
    assert!(damaged > 100, "{damaged}");
}

#[test]
fn numbers_of_a_large_program_fit() {
    let mut info = describe_shop();
    // The length of a name is written in one byte, the numbers of names, types
    // and symbols in more than two.
    let long = "N".repeat(700);
    for number in 0..70_000 {
        let name = if number % 1000 == 0 { &long } else { "Count" };
        info.global(name, 2, 0, INTEGER);
    }
    let mut last = INTEGER;
    for _ in 0..70_000 {
        last = info.reference(last);
    }
    info.global("@Shop@Last", 2, 8, last);
    let survey = survey(&info);
    assert_eq!(describe(&survey), []);
    assert_eq!(survey.long_names, 70);
    assert!(survey.first_long_name.is_some());
    assert!(survey.names > 70_000 && survey.types > 70_000);
}
