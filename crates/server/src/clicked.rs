//! What a person sees after opening the program with a double click.

use std::io::{IsTerminal, stdin, stdout};
use std::path::Path;

/// Whether the window belongs to this program alone, so it vanishes with it.
/// A client talks through pipes, and a script or a person in a terminal has a
/// window of their own.
pub fn is_opened_by_click() -> bool {
    stdin().is_terminal() && stdout().is_terminal() && process::is_alone_in_console()
}

pub fn explain_and_wait() {
    let exe = std::env::current_exe().unwrap_or_else(|_| r"C:\ŚCIEŻKA\delphi-debugger.exe".into());
    println!("{}", explain(&exe));
    // The window closes either way.
    let _ = stdin().read_line(&mut String::new());
}

fn explain(exe: &Path) -> String {
    let exe = serde_json::Value::from(exe.to_string_lossy());
    format!(
        r#"To jest narzędzie dla Copilota w VS Code. Nie uruchamia się go kliknięciem.
To okno niczego nie podłączyło ani nie zmieniło. Gdy je zamkniesz, nic po nim
nie zostanie w tle.

JAK PODŁĄCZYĆ
W folderze otwartym w VS Code utwórz plik .vscode\mcp.json z taką treścią:

{{ "servers": {{ "delphi-debugger": {{
  "type": "stdio",
  "command": {exe},
  "args": ["--program", "C:\\ŚCIEŻKA\\PROGRAM.exe"]
}} }} }}

Zamiast C:\\ŚCIEŻKA\\PROGRAM.exe wpisz swój program. Każdy znak \ podwój.

JAK WYŁĄCZYĆ
1. Napisz Copilotowi: zakończ sesję debuggera. Program, do którego debugger
   się podłączył, działa dalej. Program uruchomiony przez debugger się zamknie.
2. W VS Code naciśnij Ctrl+Shift+P, wybierz MCP: List Servers,
   potem delphi-debugger i Stop Server.
Nie kończ debuggera w Menedżerze zadań. Jeśli sesja trwa, może to
zamknąć też badany program.

Naciśnij Enter, aby zamknąć okno."#
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_configuration_can_be_copied() {
        let text = explain(Path::new(r"C:\Narzędzia nowe\delphi-debugger.exe"));
        let start = text.find("\n{ ").unwrap();
        let end = text.find("\n} } }\n").unwrap() + 6;
        let configuration: Value = serde_json::from_str(&text[start..end]).unwrap();
        let expected = json!({ "servers": { "delphi-debugger": {
            "type": "stdio",
            "command": r"C:\Narzędzia nowe\delphi-debugger.exe",
            "args": ["--program", r"C:\ŚCIEŻKA\PROGRAM.exe"],
        }}});
        assert_eq!(configuration, expected);
    }

    #[test]
    fn all_of_it_fits_in_a_new_window() {
        // Windows opens 30 lines of 120 characters. A long path takes two more.
        let text = explain(Path::new("delphi-debugger.exe"));
        assert!(text.lines().count() <= 27);
        assert!(text.lines().all(|line| line.chars().count() <= 80));
    }
}
