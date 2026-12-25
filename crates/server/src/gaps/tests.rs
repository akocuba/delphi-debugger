#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::DebugInfo;
use session::{Address, Field, Life, MissingField};

use super::*;

const SECRET: &str = "Kowalska 77123";

fn place() -> CodePlace {
    CodePlace {
        procedure: "Shop.TCart.Fill".to_owned(),
        file: "Shop.pas".to_owned(),
        line: 7,
        lost_lines: 0,
    }
}

/// A new folder for one test.
fn folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

fn read(folder: &Path) -> String {
    std::fs::read_to_string(folder.join("delphi-debugger/braki.txt")).unwrap_or_default()
}

fn gap(name: &str) -> Vec<Gap> {
    vec![Gap::new("interfejs", "Shop.TCart.Fill", name)]
}

fn text() -> Value {
    Value::Text(session::Text {
        units: SECRET.encode_utf16().collect(),
        code_page: None,
        from: 0,
        read: 14,
        length: 14,
        life: Life::Allocated,
    })
}

/// Everything next to a gap has a value nobody may find in the file.
#[test]
fn rows_have_names_and_no_values() {
    let mut info = DebugInfo::new("Shop.pas");
    let types = [0x08, 0x33, 0x34, 0x37, 0x38, 0x39, 0x99].map(|kind| info.other_type(kind));
    info.type_of_unit("TNoticeEvent", types[2]);
    info.line(1, 0, 1);
    let symbols = Symbols::read(info.build_exe()).unwrap();
    let mut finder = Finder {
        symbols: &symbols,
        found: Vec::new(),
    };
    let unsupported = |ty| Value::Unknown(Reason::UnsupportedType(TypeId(ty)));
    let mut elements = vec![text(), Value::Unknown(Reason::Interface(Address(77_123)))];
    elements.extend(types.map(unsupported));
    let record = Value::Record {
        name: "TPrice".to_owned(),
        count: 2,
        fields: Some(vec![
            ("Net".to_owned(), Value::Currency(77_123)),
            ("Tags".to_owned(), array(elements)),
        ]),
    };
    finder.add_value(&record, "Shop.TCart.Fill", "Price", "");
    let found: Vec<_> = finder
        .found
        .iter()
        .map(|gap| (&*gap.td32, gap.reason))
        .collect();
    let unsupported = "typ nieobsługiwany";
    let expected = [
        ("", "interfejs"),
        ("0x0008 procedura", unsupported),
        ("0x0033 ShortString", unsupported),
        ("0x0034 zdarzenie", unsupported),
        ("0x0037 Variant", unsupported),
        ("0x0038 referencja klasy", unsupported),
        ("0x0039 WideString", unsupported),
        ("0x0099", unsupported),
    ];
    assert_eq!(found, expected);
    assert_eq!(finder.found[3].type_name, "TNoticeEvent");
    assert!(finder.found.iter().all(|gap| gap.name == "Price.Tags[]"));

    let own = folder("values");
    let mut gaps = Gaps::in_folder(Some(own.clone()));
    gaps.record("variables", "Price", &place(), finder.found);
    gaps.record(
        "variables",
        &format!("Price = '{SECRET}'"),
        &place(),
        gap(SECRET),
    );
    let written = read(&own);
    assert_eq!(written.lines().count(), 3, "{written}");
    assert!(
        !written.contains("77123") && !written.contains("Kowalska"),
        "{written}"
    );
    let cells: Vec<_> = written.lines().map(|row| row.split('\t').count()).collect();
    assert_eq!(cells, [12; 3]);
}

fn array(elements: Vec<Value>) -> Value {
    Value::Array {
        from: 0,
        low: 0,
        count: 9,
        life: Life::Allocated,
        elements,
    }
}

#[test]
fn a_reason_in_the_program_is_no_gap() {
    let at = Address(1);
    let own = [
        Reason::Unreadable(at),
        Reason::NotAnObject(at),
        Reason::NotText(at),
        Reason::NotArray(at),
        Reason::Freed(at),
        Reason::FreedElements,
        Reason::ImpossibleCount,
    ];
    assert!(own.into_iter().all(|reason| name_reason(reason).is_none()));
    let gaps = [
        Reason::UnclearElements,
        Reason::NoFrame,
        Reason::InRegister,
        Reason::UnclearParameter,
        Reason::UnknownLength,
    ];
    assert!(gaps.into_iter().all(|reason| name_reason(reason).is_some()));
}

#[test]
fn a_miss_tells_the_class_and_the_reason() {
    let mut info = DebugInfo::new("Shop.pas");
    info.line(1, 0, 1);
    let symbols = Symbols::read(info.build_exe()).unwrap();
    let tell = |member, source, unknown: &[&str]| {
        let missing = MissingField {
            before: "Item".to_owned(),
            class: "TItem".to_owned(),
            name: "Total".to_owned(),
            member,
            source,
            similar: None,
            unknown: unknown.iter().map(|&own| own.to_owned()).collect(),
        };
        let mut finder = Finder {
            symbols: &symbols,
            found: Vec::new(),
        };
        finder.add_miss(&PathError::NoField(Box::new(missing)).into(), "Shop.Run");
        finder
            .found
            .pop()
            .map(|gap| (gap.class, gap.name, gap.reason))
    };
    let method = ValueSource::Method {
        name: "GetTotal".to_owned(),
        class: None,
        replaced_in: Vec::new(),
    };
    let field = ValueSource::Field {
        name: "FTotal".to_owned(),
        hidden: None,
    };
    let gap = |reason| Some(("TItem".to_owned(), "Total".to_owned(), reason));
    let property = Some(Member::Property);
    assert_eq!(
        tell(property, Some(method), &[]),
        gap("właściwość liczona metodą")
    );
    assert_eq!(
        tell(property, None, &[]),
        gap("właściwość bez znanego źródła")
    );
    assert_eq!(tell(None, None, &["TBase"]), gap(MAYBE_FIELD));
    assert_eq!(tell(None, None, &[]), gap(NO_NAME));
    assert_eq!(tell(property, Some(field), &[]), None);
    assert_eq!(tell(Some(Member::Method), None, &[]), None);

    let mut finder = Finder {
        symbols: &symbols,
        found: Vec::new(),
    };
    let count = Field {
        class: "TBag".to_owned(),
        name: "FCount".to_owned(),
        value: Value::Integer(77_123),
    };
    let seen = Seen {
        path: "Bags[77123]".to_owned(),
        value: Value::Object {
            class: "TBag".to_owned(),
            at: Address(77_123),
            life: Life::Allocated,
        },
        fields: Some(session::Fields {
            classes: Vec::new(),
            from: 0,
            shown: vec![count],
        }),
        reached: Life::Allocated,
        doubts: Vec::new(),
    };
    finder.add_seen(&seen, "Shop.Run", "");
    let list = Value::List {
        class: "TList<System.Integer>".to_owned(),
        at: Address(77_123),
        elements: Vec::new(),
        count: 3,
        life: Life::Allocated,
        strange: Some("Integer".to_owned()),
        is_guessed: false,
    };
    finder.add_value(&list, "Shop.Run", "Numbers", "");
    let found = finder.found.iter();
    let found: Vec<_> = found
        .map(|gap| (&*gap.name, &*gap.class, &*gap.type_name))
        .collect();
    let expected = [
        ("Bags[]", "TBag", ""),
        ("Numbers", "TList<System.Integer>", "Integer"),
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_gap_counts_once_in_a_session() {
    let own = folder("sessions");
    let mut gaps = Gaps::in_folder(Some(own.clone()));
    for path in ["Items[0].FTag", "Items[5].FTag", "items[1].ftag"] {
        gaps.record("variables", path, &place(), gap(path));
    }
    assert_eq!(read(&own).lines().count(), 2);
    gaps.begin_session();
    gaps.record("variables", "Items[0].FTag", &place(), gap("Items[0].FTag"));
    // A list of variables has it too, but nobody has asked for it.
    gaps.record("variables", "", &place(), gap("Items[0].FTag"));
    assert_eq!(read(&own).lines().count(), 4);
}

#[test]
fn a_file_that_cannot_be_written_now_gets_everything_later() {
    let own = folder("busy");
    let mut gaps = Gaps::in_folder(Some(own.clone()));
    gaps.record("variables", "", &place(), gap("First"));
    let path = own.join("delphi-debugger/braki.txt");
    let set = |is_readonly| {
        let mut rights = std::fs::metadata(&path).unwrap().permissions();
        rights.set_readonly(is_readonly);
        std::fs::set_permissions(&path, rights).unwrap();
    };
    set(true);
    gaps.record("variables", "", &place(), gap("Second"));
    assert_eq!(read(&own).lines().count(), 2);
    set(false);
    gaps.record("variables", "", &place(), gap("Third"));
    assert_eq!(read(&own).lines().count(), 4);
}

#[test]
fn a_full_file_grows_no_more() {
    let own = folder("full");
    std::fs::create_dir_all(own.join("delphi-debugger")).unwrap();
    let full = "x".repeat(usize::try_from(MOST_BYTES).unwrap() + 1);
    std::fs::write(own.join("delphi-debugger/braki.txt"), &full).unwrap();
    let mut gaps = Gaps::in_folder(Some(own.clone()));
    gaps.record("variables", "", &place(), gap("First"));
    assert_eq!(read(&own), full);
}

#[test]
fn a_disk_that_does_not_answer_holds_one_answer_for_a_moment() {
    let (rows, _kept) = channel();
    let (_never, written) = channel();
    let mut gaps = Gaps {
        known: HashSet::new(),
        rows: Some(rows),
        written,
        waiting: 0,
    };
    let mut measure = |name| {
        let started = Instant::now();
        gaps.record("variables", "", &place(), gap(name));
        started.elapsed()
    };
    let first = measure("First");
    assert!(first >= PATIENCE && first < 10 * PATIENCE, "{first:?}");
    assert!(measure("Second") < PATIENCE);
    let mut nowhere = Gaps::in_folder(None);
    nowhere.record("variables", "", &place(), gap("First"));
}

/// Run with `--ignored --nocapture` to see how long an answer waits.
#[test]
#[ignore = "only measures"]
fn measure_writing() {
    let own = folder("speed");
    let mut gaps = Gaps::in_folder(Some(own));
    let mut times: Vec<_> = (0..1000)
        .map(|number| {
            let found = gap(&format!("Name{number}"));
            let started = Instant::now();
            gaps.record("variables", "", &place(), found);
            started.elapsed()
        })
        .collect();
    times.sort();
    println!("{:?}, {:?}, {:?}", times[500], times[990], times[999]);
}

#[test]
fn only_names_are_kept_from_a_question() {
    let clean = |path: &str| clean_question(path);
    for path in ["", "Item", "_Own.FName", " Item . Łąka2 ", "Items[].FName"] {
        assert_eq!(clean(path).as_deref(), Some(path));
    }
    let index = "Table[Kowalska 77123, 2][7].FName";
    assert_eq!(clean(index).as_deref(), Some("Table[][].FName"));
    for path in [
        SECRET,
        "77123",
        "Name = 5",
        "'Kowalska'",
        "a@b.pl",
        "A..B",
        "A-7",
    ] {
        assert_eq!(clean(path), None, "{path}");
    }
}
