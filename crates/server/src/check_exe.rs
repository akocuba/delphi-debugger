//! Tells whether an executable suits the debugger, without running it.
//!
//! The report may leave the computer it was made on. It therefore holds only
//! yes, no and numbers: no name of a file, unit, class or procedure.

use std::path::Path;
use std::time::Instant;

use symbols::SymbolsError;

pub fn run(path: &Path) -> Result<String, String> {
    let started = Instant::now();
    let image = std::fs::read(path)
        .map_err(|error| format!("Nie można odczytać pliku ({:?}).", error.kind()))?;
    let size = image.len();
    let found = symbols::inspect(image);
    let elapsed = started.elapsed().as_millis();

    let mut report = vec![crate::options::describe_version()];
    match &found.debug_info {
        Ok(counts) => {
            report.push("Informacje TD32: tak".to_owned());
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
            "Informacje TD32: nie do odczytania, plik niepełny albo uszkodzony, pozycja {}",
            damage.offset
        )),
    }
    report.push(match found.packages {
        Some(0) => "Pakiety BPL: nie".to_owned(),
        Some(count) => format!("Pakiety BPL: tak, {count}"),
        None => "Pakiety BPL: nie ustalono".to_owned(),
    });
    report.push(format!("Rozmiar: {size} B"));
    report.push(format!("Czas wczytania: {elapsed} ms"));
    Ok(report.join("\n"))
}
