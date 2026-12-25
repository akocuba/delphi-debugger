//! Lines whose address lies behind their section. The rest of the file is used,
//! and nothing that depends on such a line may look certain.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{DebugInfo, Procedure};
use symbols::{LineError, NearLine, Nearby, Rva, StopPlace, Symbols, SymbolsError, inspect};

const CODE: u16 = 1;
const DATA: u16 = 2;
const CODE_START: u32 = 0x1000;
/// Both sections are 0x1000 bytes long.
const BEHIND: u32 = 0x1800;
const LIBRARY: &str = "Library.pas";
const LINE_NUMBERS: u16 = 24;

/// Two procedures of the unit with the entry, then one of another unit. The
/// other unit has a line with the number of the entry in its own file.
fn build_shop(lines: &[(u32, u16)], last: (u16, u32, u16)) -> Symbols {
    let mut info = DebugInfo::new("Shop.pas");
    info.unit("Shop");
    add_procedure(&mut info, "@Shop@Sell$qqrv", 0x10, 0x40);
    add_procedure(&mut info, "@Shop@Close$qqrv", 0x50, 0x20);
    for (distance, number) in lines {
        info.line(CODE, *distance, *number);
    }
    info.next_file(LIBRARY);
    info.line(last.0, last.1, last.2);
    info.next_unit("Discount", "Discount.pas");
    add_procedure(&mut info, "@Discount@Count$qqrv", 0x80, 0x20);
    info.line(CODE, 0x80, 900);
    info.line(CODE, 0x88, 901);
    info.line(CODE, 0x90, 902);
    Symbols::read(info.build_exe()).unwrap()
}

const SHOP_LINES: [(u32, u16); 7] = [
    (0x10, 10),
    (0x18, 11),
    (0x28, 12),
    (0x48, 13),
    (0x50, 20),
    (0x58, 21),
    (0x6c, 22),
];

fn add_procedure(info: &mut DebugInfo, name: &str, distance: u32, length: u32) {
    info.procedure(&Procedure {
        name,
        section: CODE,
        distance,
        length,
        frame_start: 3,
        frame_end: length,
        locals: &[],
        registers: &[],
    });
}

fn near(line: u32, procedure: &str) -> Option<NearLine> {
    Some(NearLine {
        line,
        procedure: procedure.to_owned(),
        places: 1,
    })
}

/// The mark for the end of a unit, written like an entry for a line.
#[test]
fn a_lost_end_of_a_unit_leaves_every_line_where_it_was() {
    let whole = build_shop(&SHOP_LINES, (CODE, 0x70, 901));
    let shop = build_shop(&SHOP_LINES, (DATA, BEHIND, 901));
    assert_eq!((whole.lost_lines().len(), shop.lost_lines().len()), (0, 1));
    for at in CODE_START..CODE_START + 0x100 {
        let (expected, found) = (whole.locate(Rva(at)), shop.locate(Rva(at)));
        let line = |place: &symbols::CodePlace| (place.file.clone(), place.line);
        assert_eq!(expected.as_ref().map(line), found.as_ref().map(line));
        let is_shop = found.as_ref().is_some_and(|p| p.file == "Shop.pas");
        assert_eq!(found.map_or(0, |p| p.lost_lines), usize::from(is_shop));
    }
    assert!(shop.find_line("Shop.pas", 12).is_ok());
}

/// The same number in another file is an ordinary line.
#[test]
fn only_the_file_of_a_lost_line_is_concerned() {
    let shop = build_shop(&SHOP_LINES, (DATA, BEHIND, 901));
    let place = StopPlace {
        at: Rva(0x1088),
        line: 901,
        code: 0,
        lost_lines: 0,
    };
    assert_eq!(shop.find_line("Discount.pas", 901), Ok(vec![place]));
    assert_eq!(shop.count_lost("Discount.pas", 901), 0);
    assert_eq!(shop.count_lost(r"C:\source\library.pas", 901), 1);
    assert_eq!(shop.count_lost(LIBRARY, 900), 0);
    let nothing = Nearby {
        before: None,
        after: None,
    };
    assert_eq!(
        shop.find_line(LIBRARY, 901),
        Err(LineError::Lost(nothing.clone()))
    );
    assert_eq!(
        shop.find_line(LIBRARY, 900),
        Err(LineError::NoCode(nothing))
    );
}

#[test]
fn a_lost_line_inside_a_procedure_is_never_silent() {
    let mut info = DebugInfo::new("Shop.pas");
    info.unit("Shop");
    add_procedure(&mut info, "@Shop@Sell$qqrv", 0x10, 0x40);
    for (distance, number) in [(0x10, 10), (0x18, 11), (BEHIND, 12), (0x48, 13)] {
        info.line(CODE, distance, number);
    }
    let shop = Symbols::read(info.build_exe()).unwrap();
    // The code of line 12 looks like line 11.
    let place = shop.locate(Rva(0x1028)).unwrap();
    assert_eq!((place.line, place.lost_lines), (11, 1));
    let nearest = Nearby {
        before: near(11, "Shop.Sell"),
        after: near(13, "Shop.Sell"),
    };
    assert_eq!(
        shop.find_line("Shop.pas", 12),
        Err(LineError::Lost(nearest))
    );
}

#[test]
fn a_file_with_no_other_line_is_still_damaged() {
    let mut info = DebugInfo::new("Shop.pas");
    info.line(CODE, BEHIND, 1);
    let exe = info.build_exe();
    let found = Symbols::read(exe.clone()).map(|_| ());
    assert!(matches!(found, Err(SymbolsError::Damaged(_))), "{found:?}");
    assert_eq!(inspect(&exe).debug_info.map(|_| ()), found);
}

/// Only the address may be wrong.
#[test]
fn a_line_in_no_section_still_refuses_the_file() {
    let mut info = DebugInfo::new("Shop.pas");
    info.line(CODE, 0x10, 1);
    info.line(9, 0x10, 2);
    let found = Symbols::read(info.build_exe()).map(|_| ());
    assert!(matches!(found, Err(SymbolsError::Damaged(_))), "{found:?}");
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from((self.0 >> 20) % u64::from(sides)).unwrap()
    }
}

struct Unit {
    /// Where each one begins, how long it is and whether it has a frame.
    procedures: Vec<(u32, u32, bool)>,
    /// Whether it is a line of the library, its place and its number.
    lines: Vec<(bool, u32, u16)>,
}

fn make_units(dice: &mut Dice) -> Vec<Unit> {
    let mut end = 0;
    let mut make_unit = |_| {
        let mut unit = Unit {
            procedures: Vec::new(),
            lines: Vec::new(),
        };
        for _ in 0..=dice.roll(3) {
            let start = end + dice.roll(2) * 4;
            let length = 0x10 + dice.roll(0x20);
            end = start + length;
            unit.procedures.push((start, length, dice.roll(4) > 0));
            let mut at = start;
            while at < end {
                let number = 1 + u16::try_from(dice.roll(LINE_NUMBERS.into())).unwrap();
                unit.lines.push((dice.roll(4) == 0, at, number));
                at += 1 + dice.roll(12);
            }
        }
        // The end of the unit, in its own file or in the last one used.
        if dice.roll(2) == 0 {
            let number = 1 + u16::try_from(dice.roll(LINE_NUMBERS.into())).unwrap();
            end += dice.roll(4);
            unit.lines.push((dice.roll(2) == 0, end, number));
        }
        unit
    };
    (0..3).map(&mut make_unit).collect()
}

/// The entry with the given number in its unit gets an address behind a section.
fn build(units: &[Unit], lost: Option<(usize, usize, u16)>) -> Symbols {
    let mut info = DebugInfo::new("Unit0.pas");
    info.unit("Unit0");
    for (index, unit) in units.iter().enumerate() {
        if index > 0 {
            info.next_unit(&format!("Unit{index}"), &format!("Unit{index}.pas"));
        }
        for (number, (start, length, has_frame)) in unit.procedures.iter().enumerate() {
            info.procedure(&Procedure {
                name: &format!("@Unit{index}@Run{number}$qqrv"),
                section: CODE,
                distance: *start,
                length: *length,
                frame_start: if *has_frame { 3 } else { 0 },
                frame_end: length / 2,
                locals: &[],
                registers: &[],
            });
        }
        for of_library in [false, true] {
            if of_library {
                info.next_file(LIBRARY);
            }
            for (entry, line) in unit.lines.iter().enumerate() {
                let (section, distance) = match lost {
                    Some((unit, lost, section)) if (unit, lost) == (index, entry) => {
                        (section, BEHIND)
                    }
                    _ => (CODE, line.1),
                };
                if line.0 == of_library {
                    info.line(section, distance, line.2);
                }
            }
        }
    }
    Symbols::read(info.build_exe()).unwrap()
}

/// What nobody would notice: another line than the true one, or a line that is
/// said to have no code, both without a word about the lost entry.
#[test]
fn no_answer_that_a_lost_line_may_change_looks_certain() {
    let (mut wrong_lines, mut lost_answers, mut hints) = (0, 0, 0);
    let mut without_line = 0;
    for seed in 1..=1500 {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let units = make_units(&mut dice);
        let unit = dice.roll(3) as usize;
        let entry = dice.roll(u32::try_from(units[unit].lines.len()).unwrap()) as usize;
        let section = [CODE, DATA][dice.roll(2) as usize];
        let whole = build(&units, None);
        let found = build(&units, Some((unit, entry, section)));
        assert_eq!(found.lost_lines().len(), 1);

        for at in CODE_START..CODE_START + 0x200 {
            let (truth, place) = (whole.locate(Rva(at)), found.locate(Rva(at)));
            let is_other_unit = found
                .describe_procedure(Rva(at))
                .is_none_or(|own| !own.name.starts_with(&format!("Unit{unit}.")));
            if is_other_unit {
                assert_eq!(truth, place, "seed {seed}, {at:#x}");
            } else if let (Some(_), None) = (&truth, &place) {
                // It looks like a procedure of a library.
                let own = found.describe_procedure(Rva(at)).unwrap();
                assert_eq!(own.lost_lines, 1, "seed {seed}, {at:#x}");
                without_line += 1;
            } else if let (Some(truth), Some(place)) = (truth, place) {
                assert_eq!(place.lost_lines, 1, "seed {seed}, {at:#x}");
                wrong_lines += u32::from((truth.line, truth.file) != (place.line, place.file));
            }
            let is_ready = found.is_frame_ready(Rva(at));
            assert!(!is_ready || whole.is_frame_ready(Rva(at)), "seed {seed}");
        }

        for file in ["Unit0.pas", "Unit1.pas", "Unit2.pas", LIBRARY] {
            let stops = |number| found.find_line(file, number);
            for number in 0..=u32::from(LINE_NUMBERS) + 1 {
                let context = format!("seed {seed}, {file}:{number}");
                let truth = whole.find_line(file, number).unwrap_or_default();
                let lost = found.count_lost(file, number);
                let shown = stops(number).unwrap_or_default();
                for place in &shown {
                    // The line may go on behind the place that is lost.
                    let Some(same) = truth.iter().find(|own| own.at == place.at) else {
                        assert!(lost > 0, "{context}: {place:?}");
                        continue;
                    };
                    let is_same = same.line == place.line;
                    assert!(is_same || place.lost_lines > 0, "{context}");
                }
                assert!(shown.len() == truth.len() || lost > 0, "{context}");
                let nearest = match stops(number) {
                    Ok(_) => continue,
                    Err(LineError::UnknownFile) => {
                        assert!(truth.is_empty() && lost == 0, "{context}");
                        continue;
                    }
                    Err(LineError::NoCode(nearest)) => {
                        assert!(truth.is_empty() && lost == 0, "{context}");
                        nearest
                    }
                    Err(LineError::Lost(nearest)) => {
                        assert!(lost > 0, "{context}");
                        lost_answers += 1;
                        nearest
                    }
                };
                // The nearest ones, and a breakpoint works on them.
                let can_stop = |number: &u32| stops(*number).is_ok();
                let before = (0..number).rev().find(can_stop);
                let after = (number + 1..=u32::from(LINE_NUMBERS)).find(can_stop);
                let line = |near: &Option<NearLine>| near.as_ref().map(|near| near.line);
                assert_eq!(line(&nearest.before), before, "{context}");
                assert_eq!(line(&nearest.after), after, "{context}");
                for near in [nearest.before, nearest.after].into_iter().flatten() {
                    let places = stops(near.line).unwrap();
                    let own = found.describe_procedure(places[0].at).unwrap();
                    assert_eq!((near.procedure, near.places), (own.name, places.len()));
                    hints += 1;
                }
            }
        }
    }
    // The rules above say nothing about cases that never came.
    assert!(wrong_lines > 500, "{wrong_lines}");
    assert!(without_line > 200, "{without_line}");
    assert!(lost_answers > 200, "{lost_answers}");
    assert!(hints > 1000, "{hints}");
}
