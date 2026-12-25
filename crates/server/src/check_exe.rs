//! Tells whether an executable suits the debugger, without running it.
//!
//! The report may leave the computer it was made on. It therefore holds only
//! yes, no and numbers: no name of a file, unit, class or procedure.

use std::path::Path;
use std::time::Instant;

use symbols::{Place, Survey, SymbolsError, TableTotal};

/// The kind of table that every module has one of.
const MODULES: u16 = 0x120;
/// More of the same kind tell nothing new.
const MOST_LOST: usize = 3;

pub fn run(path: &Path) -> Result<String, String> {
    let started = Instant::now();
    let image = std::fs::read(path)
        .map_err(|error| format!("Nie można odczytać pliku ({:?}).", error.kind()))?;
    let size = image.len();
    let loaded = started.elapsed().as_millis();
    let found = symbols::inspect(&image);
    let elapsed = started.elapsed().as_millis();

    let mut report = vec![crate::options::describe_version()];
    match &found.debug_info {
        Ok(counts) => {
            let lost = found.survey.as_ref().map_or(0, |s| s.lost_lines.len());
            report.push(match lost {
                0 => "Informacje TD32: tak".to_owned(),
                _ => format!("Informacje TD32: tak, do użycia, pominięte wpisy linii: {lost}"),
            });
            report.push(format!("Linie: {}", counts.lines));
            report.push(format!(
                "Procedury z liniami: {}, w tym bez ramki: {}",
                counts.procedures_with_lines, counts.procedures_without_frame
            ));
            report.push(format!(
                "Zmienne w tych procedurach: {}, w tym w rejestrach: {}",
                counts.variables, counts.register_variables
            ));
            let optimized = if counts.looks_optimized() {
                "tak"
            } else {
                "nie"
            };
            report.push(format!("Zakresy rejestrów: {}", counts.register_ranges));
            report.push(format!("Ślady optymalizacji: {optimized}"));
            report.push(format!("Pominięte rekordy: {}", counts.skipped_records));
        }
        Err(SymbolsError::NoDebugInfo) => report.extend(
            [
                "Informacje TD32: nie",
                "Zmienne: nie oceniono",
                "Ślady optymalizacji: nie oceniono",
                "Włącz w Delphi: Project Options, Linking, Debug information, i zbuduj program \
                 ponownie przez Build.",
            ]
            .map(str::to_owned),
        ),
        Err(SymbolsError::NotWin32Program) => {
            report.push("Informacje TD32: nie, to nie jest program Win32".to_owned());
        }
        Err(SymbolsError::Damaged(damage)) => report.push(format!(
            "Informacje TD32: nie do odczytania, plik niepełny, uszkodzony albo zapisany w sposób, \
             którego debugger nie zna. Pierwsze miejsce: pozycja {}, {}",
            damage.offset, damage.reason
        )),
    }
    if let Some(survey) = &found.survey {
        report.extend(describe_tables(survey));
        report.push(describe_lost_lines(&survey.lost_lines));
        report.extend(describe_places(survey));
    }
    report.push(match found.packages {
        Some(0) => "Pakiety BPL: nie".to_owned(),
        Some(count) => format!("Pakiety BPL: tak, {count}"),
        None => "Pakiety BPL: nie ustalono".to_owned(),
    });
    report.push(format!("Rozmiar: {size} B"));
    report.push(format!(
        "Czas wczytania: {elapsed} ms, w tym odczyt pliku z dysku: {loaded} ms"
    ));
    Ok(report.join("\n"))
}

/// How large the program is for the reader, and where the time goes.
fn describe_tables(survey: &Survey) -> Vec<String> {
    let mut report = vec![format!(
        "Liczności: nazwy {}, typy {}, moduły {}, procedury {}, pliki źródłowe {}, sekcje {}",
        survey.names,
        survey.types,
        survey.modules,
        survey.procedures,
        survey.files,
        survey.sections
    )];
    report.push(format!("Początek TD32: pozycja {}", survey.start));
    if let Some(first) = survey.first_long_name {
        report.push(format!(
            "Nazwy dłuższe niż 255 bajtów: {}, pierwsza na pozycji {first}",
            survey.long_names
        ));
    }
    report.extend(survey.tables.iter().map(|table| {
        format!(
            "Tabele {}: {}, razem {} B, {} ms",
            name_table(table.kind),
            table.count,
            table.bytes,
            table.elapsed.as_millis()
        )
    }));
    report
}

/// Entries for lines that the debugger leaves out.
pub fn describe_lost_lines(places: &[Place]) -> String {
    let mut parts: Vec<_> = places.iter().take(MOST_LOST).map(describe_place).collect();
    if places.len() > MOST_LOST {
        parts.push(format!("dalszych: {}", places.len() - MOST_LOST));
    }
    match parts.as_slice() {
        [] => "Pominięte miejsca TD32: 0".to_owned(),
        parts => format!(
            "Pominięte miejsca TD32: {}. {}",
            places.len(),
            parts.join("; ")
        ),
    }
}

fn describe_places(survey: &Survey) -> Vec<String> {
    if survey.total == 0 {
        return Vec::new();
    }
    let is_module = |table: &&TableTotal| table.kind == MODULES;
    let modules = survey.tables.iter().find(is_module);
    let mut report = vec![
        format!(
            "Miejsca nie do odczytania: {}, w modułach: {} z {}, w tabelach wspólnych: {}",
            survey.total,
            survey.damaged_modules.len(),
            modules.map_or(0, |table| table.count),
            survey.in_shared_tables
        ),
        format!(
            "Bez tych miejsc zostaje: linie {}, procedury z liniami {}, zmienne {}, w rejestrach {}, \
             pominięte rekordy {}",
            survey.usable.lines,
            survey.usable.procedures_with_lines,
            survey.usable.variables,
            survey.usable.register_variables,
            survey.usable.skipped_records
        ),
    ];
    let mut listed = 0_usize;
    for (group, number) in survey.groups.iter().zip(1..) {
        listed = listed.saturating_add(group.count);
        let reason = group.examples.first().map_or("", |p| p.damage.reason);
        report.push(format!("{number}. Razy: {}. Powód: {reason}", group.count));
        let examples = group.examples.iter().map(describe_place);
        report.extend(examples.map(|example| format!("   {example}")));
    }
    let others = survey.total.saturating_sub(listed);
    if others > 0 {
        report.push(format!("Miejsca innych rodzajów, bez opisu: {others}"));
    }
    report
}

fn describe_place(place: &Place) -> String {
    let at = place.damage.offset;
    let mut parts = vec![format!("pozycja {at}")];
    match place.table {
        Some(table) => parts.push(format!(
            "tabela {}, moduł {}, miejsce w tabeli {} z {}",
            name_table(table.kind),
            table.module,
            subtract(at, table.start),
            subtract(table.end, table.start)
        )),
        None => parts.push("spis tabel".to_owned()),
    }
    if let Some(record) = place.record {
        let place = subtract(at, record.start);
        let [a, b] = record.length.to_le_bytes();
        let [c, d] = record.kind.to_le_bytes();
        parts.push(if looks_like_text(&[a, b, c, d]) {
            format!("miejsce w rekordzie {place}, nagłówek rekordu wygląda na tekst")
        } else {
            format!(
                "rekord {:#06x} o długości {}, miejsce w rekordzie {place}",
                record.kind, record.length
            )
        });
    }
    if let Some(checked) = place.damage.checked {
        let value = if looks_like_text(&checked.value.to_le_bytes()) {
            let bits = usize::BITS.saturating_sub(checked.value.leading_zeros());
            format!("liczba {bits}-bitowa, która wygląda na tekst")
        } else {
            checked.value.to_string()
        };
        parts.push(format!("wartość {value}, granica {}", checked.limit));
    }
    parts.join(", ")
}

/// A number read from a wrong place may be a part of a name. Two letters say
/// nothing, more are not shown.
fn looks_like_text(bytes: &[u8]) -> bool {
    let letters = bytes.iter().filter(|byte| (b' '..=b'~').contains(byte));
    letters.count() > 2
}

fn name_table(kind: u16) -> String {
    let name = match kind {
        MODULES => "modułów",
        0x125 => "symboli",
        0x127 => "linii",
        0x129 => "symboli wspólnych",
        0x12b => "typów",
        0x130 => "nazw",
        _ => "nieużywane",
    };
    format!("{name} ({kind:#05x})")
}

/// The place of a table may be damaged too, so a distance may be negative.
fn subtract(at: usize, start: usize) -> String {
    match at.checked_sub(start) {
        Some(distance) => distance.to_string(),
        None => format!("-{}", start.abs_diff(at)),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fixtures::{DebugInfo, INTEGER};

    /// Where the program has a letter, the report must not have it.
    #[test]
    fn names_never_reach_the_report() {
        let mut info = DebugInfo::new("Klient.pas");
        info.unit("Klient");
        info.global("Lost", 9, 0, INTEGER);
        let data_section = b"\0\0\0\0\x02\0\0\0";
        info.symbol(0x201, &[&data_section[..], b"Klie", &[0; 4]].concat());
        info.symbol(0x201, &[&data_section[..], &[0; 4], b"Nowa"].concat());
        info.symbol(0x201, b"after");
        info.line(1, 0, 1);
        let mut exe = info.build_exe();
        // The last record begins with letters instead of its length and kind.
        let last = exe.windows(5).position(|bytes| bytes == b"after").unwrap();
        exe[last - 4..last].copy_from_slice(b"ntNo");
        let survey = symbols::inspect(&exe).survey.unwrap();
        let report = describe_places(&survey).join("\n");
        assert_eq!(survey.total, 4, "{report}");
        assert_eq!(report.matches("bitowa, która wygląda na tekst").count(), 2);
        assert!(report.contains("nagłówek rekordu wygląda na tekst"));
        for part in [*b"Klie", *b"Nowa", *b"ntNo"] {
            let number = u32::from_le_bytes(part);
            assert!(!report.contains(&number.to_string()), "{report}");
        }
        assert!(report.contains("wartość 9, granica 2"), "{report}");
        assert!(!report.contains("lient"), "{report}");
    }

    #[test]
    fn two_letters_say_nothing() {
        assert!(looks_like_text(b"Ada\0"));
        assert!(!looks_like_text(&0x4142_u32.to_le_bytes()));
        assert!(!looks_like_text(&1_000_000_u32.to_le_bytes()));
        assert!(!looks_like_text(&u32::MAX.to_le_bytes()));
    }

    #[test]
    fn a_place_before_its_table_has_a_negative_distance() {
        assert_eq!(subtract(5, 8), "-3");
        assert_eq!(subtract(8, 5), "3");
    }
}
