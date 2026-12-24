//! Tools offered to the agent and their arguments.

use serde_json::{Map, Value, json};
use session::{End, How};

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Start {
        program: Option<String>,
    },
    Attach {
        program: Option<String>,
        id: Option<u32>,
    },
    Status,
    SetBreakpoint {
        file: String,
        line: u32,
    },
    RemoveBreakpoint {
        id: u32,
    },
    Continue {
        stop_on_exception: bool,
    },
    Pause,
    Step(How),
    Wait {
        seconds: u32,
    },
    Stack {
        thread: Option<u32>,
    },
    Variables {
        name: Option<String>,
        frame: usize,
        from: u32,
    },
    End(End),
}

const DEFAULT_WAIT: u32 = 10;
/// Clients give up on calls that take much longer.
const LONGEST_WAIT: u32 = 30;

struct Tool {
    name: &'static str,
    description: &'static str,
    /// Name, JSON type, description, whether it is required.
    arguments: &'static [(&'static str, &'static str, &'static str, bool)],
    only_reads: bool,
}

const PROGRAM: (&str, &str, &str, bool) = (
    "program",
    "string",
    "Nazwa pliku exe z konfiguracji. Zbędna, gdy jest tylko jeden program.",
    false,
);

const TOOLS: [Tool; 12] = [
    Tool {
        name: "start",
        description: "Uruchamia program i zatrzymuje go przed pierwszą instrukcją. Ustaw breakpointy i wywołaj continue.",
        arguments: &[PROGRAM],
        only_reads: false,
    },
    Tool {
        name: "attach",
        description: "Podłącza się do działającego programu, także bez okna. Program działa dalej. Debugger widzi tylko kod Delphi, nie JavaScript ani strony w webview. Gdy z tego samego pliku działa kilka procesów, odmowa wymienia je i oznacza pomocnicze.",
        arguments: &[
            PROGRAM,
            (
                "process_id",
                "integer",
                "Numer procesu, gdy program działa kilka razy.",
                false,
            ),
        ],
        only_reads: false,
    },
    Tool {
        name: "status",
        description: "Pokazuje stan programu, breakpointy, liczby do raportu i pięć ostatnich wyjątków z tekstem i miejscem w kodzie. Zacznij od niego, gdy program pokazał okno z błędem.",
        arguments: &[],
        only_reads: true,
    },
    Tool {
        name: "set_breakpoint",
        description: "Ustawia breakpoint w linii pliku źródłowego Delphi (nie JavaScriptu), także w działającym programie.",
        arguments: &[
            ("file", "string", "Nazwa pliku, np. Unit1.pas.", true),
            ("line", "integer", "Numer linii od 1.", true),
        ],
        only_reads: false,
    },
    Tool {
        name: "remove_breakpoint",
        description: "Usuwa breakpoint.",
        arguments: &[("id", "integer", "Numer z set_breakpoint lub status.", true)],
        only_reads: false,
    },
    Tool {
        name: "continue",
        description: "Wznawia program i od razu wraca. Potem wykonaj czynność w programie i wywołaj wait.",
        arguments: &[(
            "stop_on_exception",
            "boolean",
            "Zatrzymaj też na wyjątku, który ma na stosie nasz kod, nawet gdy program go obsłuży. Domyślnie nie. Obowiązuje do następnego continue.",
            false,
        )],
        only_reads: false,
    },
    Tool {
        name: "pause",
        description: "Zatrzymuje działający program tam, gdzie jest. Pokazuje stos głównego wątku i inne wątki z naszym kodem. Przydatne, gdy program wisi. Po oknie z błędem najpierw wywołaj status.",
        arguments: &[],
        only_reads: false,
    },
    Tool {
        name: "step",
        description: "Wykonuje krok od breakpointu albo poprzedniego kroku i czeka na wynik do 5 s. Dłuższy krok trwa dalej: program działa, można w nim klikać, wynik odda wait, a pause odwoła krok. Breakpoint po drodze i wyjątek w tym samym wątku kończą krok.",
        arguments: &[(
            "how",
            "string",
            "over (domyślnie): do następnej linii tej procedury. into: także do naszej procedury wywołanej wprost z tej linii. out: do najbliższej naszej procedury, która wywołała bieżącą.",
            false,
        )],
        only_reads: false,
    },
    Tool {
        name: "wait",
        description: "Czeka na zatrzymanie lub koniec programu. Oddaje też zatrzymanie, które nastąpiło wcześniej.",
        arguments: &[(
            "seconds",
            "integer",
            "Najdłuższe czekanie, od 0 do 30, domyślnie 10.",
            false,
        )],
        only_reads: true,
    },
    Tool {
        name: "stack",
        description: "Pokazuje, kto wywołał bieżącą procedurę. Numer mają procedury ze źródłami. Luka oznacza, że mogło zniknąć wywołanie, a „prawdopodobne” znaleziono tylko przeglądem stosu.",
        arguments: &[(
            "thread",
            "integer",
            "Numer innego wątku, z odpowiedzi pause albo z listy wyjątków.",
            false,
        )],
        only_reads: true,
    },
    Tool {
        name: "variables",
        description: "Pokazuje zmienne lokalne procedury i zmienne jej modułu, a z name jedną wartość dokładniej: pola obiektu lub rekordu, elementy tablicy lub listy albo dłuższy tekst. Zmienna przed pierwszym przypisaniem ma przypadkową wartość z pamięci, więc sprawdź w źródle, czy linia z przypisaniem już się wykonała.",
        arguments: &[
            (
                "name",
                "string",
                "Zmienna albo ścieżka przez pola i elementy tablic lub list, np. Item, Item.FPrice, Self.FItems[2].FName, Table[1, knCard]. Samo FPrice znaczy w metodzie Self.FPrice. Wewnątrz with podaj pełną ścieżkę, np. Item.FPrice. Indeks to liczba albo nazwa z wyliczenia, nie zmienna. Tylko pola, bez właściwości, wywołań i działań. Bez name: do 100 zmiennych, najpierw lokalne.",
                false,
            ),
            (
                "frame",
                "integer",
                "Numer procedury ze stack bez argumentu thread, bo zmienne są tylko z wątku, który stoi w zatrzymaniu. Domyślnie 1, najbliższa procedura ze źródłem.",
                false,
            ),
            (
                "from",
                "integer",
                "Ile znaków tekstu, pól obiektu lub rekordu albo elementów tablicy lub listy z name pominąć, gdy odpowiedź mówi, że jest ich więcej.",
                false,
            ),
        ],
        only_reads: true,
    },
    Tool {
        name: "end",
        description: "Kończy sesję. Domyślnie zamyka program uruchomiony przez start, a od podłączonego się odłącza.",
        arguments: &[(
            "how",
            "string",
            "as_found (domyślnie), close (zamknij program) albo detach (zostaw działający).",
            false,
        )],
        only_reads: false,
    },
];

pub fn exists(name: &str) -> bool {
    TOOLS.iter().any(|tool| tool.name == name)
}

pub fn describe() -> Vec<Value> {
    TOOLS.iter().map(describe_tool).collect()
}

fn describe_tool(tool: &Tool) -> Value {
    let properties: Map<_, _> = tool
        .arguments
        .iter()
        .map(|(name, kind, description, _)| {
            let property = json!({ "type": kind, "description": description });
            ((*name).to_owned(), property)
        })
        .collect();
    let required = tool.arguments.iter().filter(|argument| argument.3);
    let required: Vec<_> = required.map(|argument| argument.0).collect();
    json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": tool.only_reads, "openWorldHint": false },
    })
}

pub fn read_request(tool: &str, arguments: &Value) -> Result<Request, String> {
    let known = TOOLS.iter().find(|known| known.name == tool);
    let known = known.ok_or("Nieznane narzędzie.")?;
    if let Some(arguments) = arguments.as_object() {
        for name in arguments.keys() {
            if known.arguments.iter().all(|argument| argument.0 != name) {
                return Err(format!("Narzędzie {tool} nie ma argumentu {name}."));
            }
        }
    }
    let text = |name| read_text(arguments, name);
    let number = |name| read_number(arguments, name);
    Ok(match tool {
        "start" => Request::Start {
            program: text("program")?,
        },
        "attach" => Request::Attach {
            program: text("program")?,
            id: number("process_id")?,
        },
        "set_breakpoint" => Request::SetBreakpoint {
            file: text("file")?.ok_or("Podaj file.")?,
            line: number("line")?.ok_or("Podaj line.")?,
        },
        "remove_breakpoint" => Request::RemoveBreakpoint {
            id: number("id")?.ok_or("Podaj id.")?,
        },
        "continue" => Request::Continue {
            stop_on_exception: read_flag(arguments, "stop_on_exception")?,
        },
        "pause" => Request::Pause,
        "step" => Request::Step(match text("how")?.as_deref() {
            None | Some("over") => How::Over,
            Some("into") => How::Into,
            Some("out") => How::Out,
            Some(_) => return Err("how to over, into albo out.".to_owned()),
        }),
        "wait" => Request::Wait {
            seconds: number("seconds")?.unwrap_or(DEFAULT_WAIT).min(LONGEST_WAIT),
        },
        "variables" => Request::Variables {
            name: text("name")?,
            frame: number("frame")?.map_or(1, |frame| frame as usize),
            from: number("from")?.unwrap_or(0),
        },
        "stack" => Request::Stack {
            thread: number("thread")?,
        },
        "end" => Request::End(match text("how")?.as_deref() {
            None | Some("as_found") => End::AsFound,
            Some("close") => End::Close,
            Some("detach") => End::Detach,
            Some(_) => return Err("how to as_found, close albo detach.".to_owned()),
        }),
        "status" => Request::Status,
        _ => return Err("Nieznane narzędzie.".to_owned()),
    })
}

fn read_text(arguments: &Value, name: &str) -> Result<Option<String>, String> {
    match &arguments[name] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(format!("{name} musi być tekstem.")),
    }
}

fn read_number(arguments: &Value, name: &str) -> Result<Option<u32>, String> {
    match &arguments[name] {
        Value::Null => Ok(None),
        value => {
            let number = value.as_u64().and_then(|number| u32::try_from(number).ok());
            let number = number.ok_or(format!("{name} musi być liczbą całkowitą od 0."));
            number.map(Some)
        }
    }
}

fn read_flag(arguments: &Value, name: &str) -> Result<bool, String> {
    match &arguments[name] {
        Value::Null => Ok(false),
        Value::Bool(flag) => Ok(*flag),
        _ => Err(format!("{name} musi być true albo false.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_arguments() {
        let request = read_request("set_breakpoint", &json!({ "file": "A.pas", "line": 5 }));
        let file = "A.pas".to_owned();
        assert_eq!(request, Ok(Request::SetBreakpoint { file, line: 5 }));
        let longest = Request::Wait { seconds: 30 };
        assert_eq!(
            read_request("wait", &json!({ "seconds": 500 })),
            Ok(longest)
        );
        let default = Request::Wait { seconds: 10 };
        assert_eq!(read_request("wait", &Value::Null), Ok(default));
    }

    #[test]
    fn refuses_wrong_arguments() {
        for (tool, arguments) in [
            ("set_breakpoint", json!({ "file": "A.pas" })),
            ("set_breakpoint", json!({ "file": "A.pas", "line": "5" })),
            ("set_breakpoint", json!({ "file": "A.pas", "line": -5 })),
            ("continue", json!({ "steps": 1 })),
            ("continue", json!({ "stop_on_exception": 1 })),
            ("end", json!({ "how": "kill" })),
            ("step", json!({ "how": "back" })),
        ] {
            assert!(
                read_request(tool, &arguments).is_err(),
                "{tool} {arguments}"
            );
        }
    }

    #[test]
    fn every_offered_tool_can_be_called() {
        let arguments = json!({ "file": "A.pas", "line": 1, "id": 1 });
        for tool in &TOOLS {
            let own = tool.arguments.iter().map(|argument| argument.0);
            let own = own.map(|name| (name.to_owned(), arguments[name].clone()));
            let request = read_request(tool.name, &Value::Object(own.collect())).unwrap();
            assert_eq!(request == Request::Status, tool.name == "status");
        }
    }
}
