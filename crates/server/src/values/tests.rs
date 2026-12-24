use session::{Address, CodePlace, Field, MissingField};

use super::*;

fn place() -> CodePlace {
    CodePlace {
        procedure: "Unit1.Show".to_owned(),
        file: "Unit1.pas".to_owned(),
        line: 5,
    }
}

fn describe(value: &Value) -> String {
    describe_value(value, false)
}

fn text(units: &str) -> Text {
    let units: Vec<_> = units.encode_utf16().collect();
    Text {
        from: 0,
        length: u32::try_from(units.len()).unwrap_or(0),
        units,
        life: Life::Allocated,
    }
}

fn object(at: u32, life: Life) -> Value {
    Value::Object {
        class: "TItem".to_owned(),
        at: Address(at),
        life,
    }
}

fn list(locals: Vec<Named>, globals: Vec<Named>) -> Variables {
    Variables {
        place: place(),
        is_certain: true,
        locals,
        globals,
        hidden_temporaries: 0,
    }
}

fn name(name: &str, value: Value) -> Named {
    Named {
        name: name.to_owned(),
        value,
    }
}

#[test]
fn writes_numbers_without_losing_digits() {
    for (number, shown) in [
        (0, "0.0000"),
        (85_000, "8.5000"),
        (-1, "-0.0001"),
        (-10_000, "-1.0000"),
        (i64::MAX, "922337203685477.5807"),
        (i64::MIN, "-922337203685477.5808"),
    ] {
        assert_eq!(describe(&Value::Currency(number)), shown);
    }
    assert_eq!(describe(&Value::Double(0.1 + 0.2)), "0.30000000000000004");
    assert_eq!(describe(&Value::Single(0.1)), "0.1");
    assert_eq!(describe(&Value::Double(3.0)), "3.0");
    assert_eq!(describe(&Value::Double(f64::NEG_INFINITY)), "-Infinity");
    assert_eq!(describe(&Value::Double(f64::NAN)), "NaN");
    assert_eq!(describe(&Value::Boolean(0)), "False");
    assert_eq!(describe(&Value::Boolean(1)), "True");
    assert_eq!(describe(&Value::Boolean(5)), "True (w pamięci 5)");
}

#[test]
fn a_text_stays_in_one_row() {
    for (stored, shown) in [
        ("", "''"),
        ("Zażółć", "'Zażółć'"),
        ("it's", "'it''s'"),
        ("a\r\nb", "'a'#13#10'b'"),
        ("\n", "#10"),
        ("a\u{2028}", "'a'#8232"),
        ("a\0", "'a'#0"),
        ("😀", "'😀'"),
    ] {
        assert_eq!(describe(&Value::Text(text(stored))), shown);
    }
    let half = Text {
        units: vec![0xd83d],
        ..text("x")
    };
    assert_eq!(describe(&Value::Text(half)), "#55357");
    assert_eq!(describe(&Value::Char(0x5a)), "'Z'");
    assert_eq!(describe(&Value::Char(9)), "#9");
}

#[test]
fn says_which_part_of_a_text_is_shown() {
    let part = |from, length| {
        let part = Text {
            from,
            length,
            ..text("abc")
        };
        describe(&Value::Text(part))
    };
    assert_eq!(part(0, 3), "'abc'");
    assert_eq!(part(0, 9), "'abc…' (pokazano 3 z 9 znaków)");
    assert_eq!(part(3, 9), "'abc…' (znaki 4–6 z 9)");
    assert_eq!(part(6, 9), "'abc' (znaki 7–9 z 9)");
}

#[test]
fn shows_at_most_a_hundred_variables_and_local_ones_first() {
    let row = |prefix, count| {
        let named = (1..=count).map(|n| name(&format!("{prefix}{n}"), Value::Integer(7)));
        named.collect::<Vec<_>>()
    };
    let describe =
        |locals, globals| describe_variables(&list(row("Local", locals), row("Global", globals)));
    let all = describe(2, 98);
    assert_eq!(all.matches(" = 7").count(), 100);
    assert!(!all.contains("pominięto"), "{all}");
    let cut = describe(2, 99);
    assert_eq!(cut.matches(" = 7").count(), 100);
    assert!(cut.contains("Local2 = 7") && cut.contains("Global98 = 7"));
    assert!(cut.contains("pominięto 1."), "{cut}");
    let only_locals = describe(150, 5);
    assert!(!only_locals.contains("Global"), "{only_locals}");
    assert!(only_locals.contains("pominięto 55."), "{only_locals}");
}

#[test]
fn says_a_common_doubt_once() {
    let describe = |values: Vec<Value>| {
        let named = values.into_iter().map(|value| name("Item", value));
        describe_variables(&list(named.collect(), Vec::new()))
    };
    let unclear = || object(0x5000, Life::Unconfirmed);
    let row = "  Item = obiekt TItem ($00005000)";
    let common = SHARED_DOUBT.trim_end();
    assert_eq!(
        describe(vec![unclear()]),
        format!("Zmienne lokalne:\n{row}{UNCONFIRMED}")
    );
    assert_eq!(
        describe(vec![unclear(), unclear()]),
        format!("Zmienne lokalne:\n{row}\n{row}\n{common}")
    );
    // A text in the program file says nothing about the memory manager.
    let constant = || Value::Text(text("abc"));
    assert!(describe(vec![unclear(), unclear(), constant()]).ends_with(common));
    assert_eq!(
        describe(vec![
            unclear(),
            object(0x5000, Life::Allocated),
            object(0x5000, Life::Freed)
        ]),
        format!(
            "Zmienne lokalne:\n{row}{UNCONFIRMED}\n{row}\n{row}, pamięć już zwolniona, wartości \
             mogą być stare"
        )
    );
}

#[test]
fn suggests_the_first_shown_object() {
    let object = || object(0x5000, Life::Allocated);
    let number = || name("Count", Value::Integer(7));
    let some = list(vec![number(), name("Item", object())], Vec::new());
    let example = "\nPola obiektu: variables(name: \"Item\")";
    assert_eq!(suggest_object(&some, 1), example);
    let caller = "\nPola obiektu: variables(name: \"Item\", frame: 2)";
    assert_eq!(suggest_object(&some, 2), caller);
    assert_eq!(suggest_object(&list(vec![number()], Vec::new()), 1), "");
}

fn see(path: &str, value: Value) -> Seen {
    Seen {
        path: path.to_owned(),
        value,
        fields: None,
        reached: Life::Allocated,
        also_in: None,
    }
}

fn detail(found: Vec<Result<Seen, PathError>>) -> Detail {
    Detail {
        place: place(),
        is_certain: true,
        found,
        is_self_unknown: false,
    }
}

fn show(seen: Seen, from: u32) -> String {
    let shown = describe_detail(&detail(vec![Ok(seen)]), 1, from);
    shown.unwrap_or_else(|error| format!("refused: {error}"))
}

#[test]
fn shows_an_object_with_its_classes() {
    let fields = |from: usize, shown: usize| Fields {
        classes: vec![
            ("TDiscount".to_owned(), Some(1)),
            ("TStrange".to_owned(), None),
            ("TItem".to_owned(), Some(2)),
            ("TObject".to_owned(), Some(0)),
        ],
        from,
        shown: [
            ("TDiscount", "FPercent", Value::Integer(10)),
            ("TItem", "FPrice", Value::Currency(85_000)),
            ("TItem", "FNext", object(0x5000, Life::Allocated)),
        ]
        .into_iter()
        .skip(from)
        .take(shown)
        .map(|(class, name, value)| Field {
            class: class.to_owned(),
            name: name.to_owned(),
            value,
        })
        .collect(),
    };
    let see = |from, shown| Seen {
        fields: Some(fields(from, shown)),
        ..see("Item", object(0x5000, Life::Allocated))
    };
    let head = "Item = obiekt TItem ($00005000), pól 3: TDiscount 1, TStrange nieznane, TItem 2";
    let tail = "Nieznane pola klas: TStrange. Program nie ma ich opisu albo nie wiadomo, który \
                opis jest właściwy.";
    assert_eq!(
        show(see(0, 3), 0),
        format!(
            "{head}\n  FPercent = 10\n  z TItem:\n  FPrice = 8.5000\n  FNext = obiekt TItem \
             ($00005000), ten sam obiekt\n{tail}"
        )
    );
    let first = show(see(0, 1), 0);
    assert!(first.contains("Pokazano pola 1–1 z 3. Dalej: variables(name: \"Item\", from: 100)"));
    let last = show(see(2, 1), 2);
    assert!(last.contains("Pokazano pola 3–3 z 3.\n"), "{last}");
    assert_eq!(show(see(3, 0), 3), "Item: obiekt ma 3 pól.");
}

#[test]
fn a_value_reached_through_a_freed_object_is_marked() {
    let price = |reached| Seen {
        reached,
        ..see("Item.FNext.FPrice", Value::Currency(85_000))
    };
    assert_eq!(
        show(price(Life::Allocated), 0),
        "Item.FNext.FPrice = 8.5000"
    );
    assert_eq!(
        show(price(Life::Freed), 0),
        "Item.FNext.FPrice = 8.5000\nUwaga, Item.FNext: pamięć tego obiektu jest już zwolniona, \
         wartość może być stara."
    );
    assert!(show(price(Life::Unconfirmed), 0).contains("nie potwierdzono"));
}

#[test]
fn says_how_to_read_further() {
    let long = |from, length| {
        let part = Text {
            from,
            length,
            ..text("abc")
        };
        show(see("Note", Value::Text(part)), from)
    };
    assert!(long(0, 5000).ends_with("\nDalej: variables(name: \"Note\", from: 2000)"));
    assert!(!long(4000, 5000).contains("Dalej"));
    assert_eq!(long(5000, 5000), "Note: tekst ma 5000 znaków.");
    let number = show(see("Count", Value::Integer(1)), 5);
    assert!(number.starts_with("refused: Count nie jest tekstem ani obiektem"));
}

#[test]
fn explains_what_is_missing() {
    let missing = |is_property, similar: Option<&str>| {
        PathError::NoField(Box::new(MissingField {
            before: "Item".to_owned(),
            class: "TItem".to_owned(),
            name: "Price".to_owned(),
            is_property,
            similar: similar.map(str::to_owned),
            unknown: Vec::new(),
        }))
    };
    assert_eq!(
        describe_path_error(&missing(false, None), 1),
        "TItem nie ma pola Price."
    );
    assert_eq!(
        describe_path_error(&missing(true, Some("FPrice")), 2),
        "Price to właściwość, debugger odczytuje tylko pola. Jest pole FPrice: variables(name: \
         \"Item.FPrice\", frame: 2)"
    );
    let stopped = |value| {
        let error = PathError::NoObject {
            before: "Item.FNext".to_owned(),
            value,
            name: "FPrice".to_owned(),
        };
        describe_path_error(&error, 1)
    };
    assert_eq!(
        stopped(Value::Nil),
        "Item.FNext jest nil, nie ma pola FPrice."
    );
    assert_eq!(
        stopped(Value::Integer(1)),
        "Item.FNext nie jest obiektem, nie ma pola FPrice."
    );
    let unknown = stopped(Value::Unknown(Reason::Freed(Address(0x5000))));
    assert_eq!(
        unknown,
        "Nie można odczytać pola FPrice: Item.FNext = nieznana: pamięć $00005000 już zwolniona."
    );
}

#[test]
fn doubts_are_said_next_to_the_value() {
    let seen = || Ok(see("Both", Value::Integer(6)));
    let unknown = Detail {
        is_self_unknown: true,
        ..detail(vec![seen()])
    };
    let shown = describe_detail(&unknown, 1, 0).unwrap_or_default();
    assert!(shown.starts_with("Both = 6\nTo zmienna modułu."), "{shown}");
    let nil = PathError::NoObject {
        before: "E".to_owned(),
        value: Value::Nil,
        name: "FMessage".to_owned(),
    };
    let twice = describe_detail(&detail(vec![seen(), Err(nil.clone())]), 1, 0);
    let expected = "Both = 6\nE jest nil, nie ma pola FMessage.\nKilka bloków ma zmienną o tej \
                    nazwie. Nie wiadomo, która teraz obowiązuje.";
    assert_eq!(twice, Ok(expected.to_owned()));
    let only = describe_detail(&detail(vec![Err(nil)]), 1, 0);
    assert_eq!(only, Err("E jest nil, nie ma pola FMessage.".to_owned()));
}
