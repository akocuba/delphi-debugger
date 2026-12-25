use session::{Address, CodePlace, Field, MissingField};

use session::Named;

use super::*;

fn place() -> CodePlace {
    CodePlace {
        procedure: "Unit1.Show".to_owned(),
        file: "Unit1.pas".to_owned(),
        line: 5,
        lost_lines: 0,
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
        read: u32::try_from(units.len()).unwrap_or(0),
        code_page: None,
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
        constants: Vec::new(),
        globals,
        hidden_temporaries: 0,
        doubts: Vec::new(),
    }
}

fn name(name: &str, value: Value) -> Named {
    Named {
        name: name.to_owned(),
        value,
        reached: Life::Allocated,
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
    let describe = |locals, globals| {
        describe_variables(&list(row("Local", locals), row("Global", globals)), 1)
    };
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
        describe_variables(&list(named.collect(), Vec::new()), 1)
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
        doubts: Vec::new(),
    }
}

fn detail(found: Vec<Result<Seen, Miss>>) -> Detail {
    Detail {
        place: place(),
        is_certain: true,
        found,
        doubts: Vec::new(),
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
    assert_eq!(
        show(see(3, 0), 3),
        format!("Item: obiekt ma 3 pola. {tail}")
    );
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
    assert!(number.starts_with("refused: Count to jedna wartość"));
}

#[test]
fn explains_what_is_missing() {
    let missing = |member, source, similar: Option<&str>| {
        PathError::NoField(Box::new(MissingField {
            before: "Item".to_owned(),
            class: "TItem".to_owned(),
            name: "Price".to_owned(),
            member,
            source,
            similar: similar.map(str::to_owned),
            unknown: Vec::new(),
        }))
    };
    assert_eq!(
        describe_path_error(&missing(None, None, None), 1),
        "TItem nie ma pola Price."
    );
    assert_eq!(
        describe_path_error(&missing(None, None, Some("FPrice")), 2),
        "TItem nie ma pola Price. Jest pole FPrice: variables(name: \"Item.FPrice\", frame: 2)"
    );
    // A field with a similar name proves nothing about a property.
    let property = |source| missing(Some(Member::Property), source, Some("FPrice"));
    assert_eq!(
        describe_path_error(&property(None), 2),
        "Price to właściwość, debugger odczytuje tylko pola."
    );
    let own = ValueSource::Field {
        name: "FAmount".to_owned(),
        hidden: None,
    };
    assert_eq!(
        describe_path_error(&property(Some(own)), 1),
        "Price to właściwość, która czyta pole FAmount: variables(name: \"Item.FAmount\")"
    );
    let hidden = ValueSource::Field {
        name: "FPrice".to_owned(),
        hidden: Some(("TItem".to_owned(), "TLast".to_owned())),
    };
    assert_eq!(
        describe_path_error(&property(Some(hidden)), 1),
        "Price to właściwość, która czyta pole FPrice klasy TItem. Ścieżka Item.FPrice prowadzi do \
         pola klasy TLast, które może mieć inną wartość. Oba pola pokazuje variables(name: \
         \"Item\")"
    );
    let getter = |class: Option<&str>, replaced_in: &[&str]| ValueSource::Method {
        name: "GetPrice".to_owned(),
        class: class.map(str::to_owned),
        replaced_in: replaced_in.iter().map(|own| (*own).to_owned()).collect(),
    };
    let field = "Pole FPrice może mieć inną wartość: variables(name: \"Item.FPrice\")";
    for (source, who) in [
        (getter(Some("TItem"), &[]), "TItem.GetPrice"),
        (getter(None, &[]), "GetPrice"),
        (
            getter(Some("TItem"), &["TLast", "TMiddle"]),
            "TItem.GetPrice albo, gdy to metoda wirtualna, TLast.GetPrice lub TMiddle.GetPrice",
        ),
    ] {
        assert_eq!(
            describe_path_error(&property(Some(source)), 1),
            format!(
                "Price to właściwość, jej wartość liczy {who}. Debugger jej nie uruchamia. {field}"
            )
        );
    }
    let stopped = |value| {
        let error = PathError::NoObject {
            before: "Item.FNext".to_owned(),
            value: Box::new(value),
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
        "Item.FNext nie jest obiektem ani rekordem, nie ma pola FPrice."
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
    let nil = PathError::NoObject {
        before: "E".to_owned(),
        value: Box::new(Value::Nil),
        name: "FMessage".to_owned(),
    };
    let twice = describe_detail(&detail(vec![seen(), Err(nil.clone().into())]), 1, 0);
    let expected = "Both = 6\nE jest nil, nie ma pola FMessage.\nKilka bloków ma zmienną o tej \
                    nazwie. Nie wiadomo, która teraz obowiązuje.";
    assert_eq!(twice, Ok(expected.to_owned()));
    let only = describe_detail(&detail(vec![Err(nil.into())]), 1, 0);
    assert_eq!(only, Err("E jest nil, nie ma pola FMessage.".to_owned()));
}

fn kinds() -> Enumeration {
    let values = [("knNone", 0), ("knCash", 1), ("knCard", 2)];
    Enumeration {
        name: "TKind".to_owned(),
        values: values
            .map(|(name, number)| (name.to_owned(), number))
            .into(),
    }
}

fn array(elements: Vec<Value>, low: i32, count: u32) -> Value {
    Value::Array {
        elements,
        from: 0,
        low,
        count,
        life: Life::Allocated,
    }
}

fn record(name: &str, fields: Vec<(&str, Value)>, count: usize) -> Value {
    let fields = fields
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value));
    Value::Record {
        name: name.to_owned(),
        fields: Some(fields.collect()),
        count,
    }
}

#[test]
fn writes_ten_byte_numbers_and_says_when_digits_are_lost() {
    let extended = |value, is_rounded| describe(&Value::Extended { value, is_rounded });
    assert_eq!(extended(3.125, false), "3.125");
    assert_eq!(extended(0.1, true), "0.1 (zaokrąglone do Double)");
    assert_eq!(extended(f64::INFINITY, true), "liczba poza zakresem Double");
    assert_eq!(
        extended(f64::INFINITY, false),
        describe(&Value::Double(f64::INFINITY))
    );
}

#[test]
fn writes_names_next_to_numbers() {
    let named = |number| {
        let of = Some(kinds());
        describe(&Value::Enumeration { number, of })
    };
    assert_eq!(named(2), "knCard (2)");
    assert_eq!(named(200), "200, poza zakresem TKind (0–2)");
    let gap = Enumeration {
        values: vec![("knNone".to_owned(), 0), ("knCard".to_owned(), 5)],
        ..kinds()
    };
    let inside = Value::Enumeration {
        number: 3,
        of: Some(gap),
    };
    assert_eq!(describe(&inside), "3, TKind nie ma takiej wartości");
    let nameless = Value::Enumeration {
        number: 3,
        of: None,
    };
    assert_eq!(describe(&nameless), "3 (nazwy wartości nieznane)");
}

#[test]
fn writes_sets_as_the_source_does() {
    let set = |present: &[u32], of| {
        let present = present.to_vec();
        describe(&Value::Set { present, of })
    };
    let named = |present: &[u32]| set(present, Elements::Named(kinds()));
    assert_eq!(named(&[]), "[]");
    assert_eq!(named(&[1, 2]), "[knCash, knCard]");
    assert_eq!(named(&[1, 6]), "[knCash] i numery spoza TKind: 6");
    let numbers = |present: &[u32]| set(present, Elements::Numbers);
    assert_eq!(numbers(&[1, 2, 5, 7, 8, 9]), "[1, 2, 5, 7..9]");
    let letters = set(&[9, 97, 98, 99, 200], Elements::Characters);
    assert_eq!(letters, "[#9, 'a'..'c', #200]");
}

#[test]
fn writes_short_arrays_and_records_in_one_row() {
    let numbers = |many: i128| (1..=many).map(Value::Integer).collect::<Vec<_>>();
    assert_eq!(describe(&array(numbers(3), 0, 3)), "[1, 2, 3]");
    assert_eq!(
        describe(&array(numbers(3), 2, 3)),
        "[1, 2, 3], elementy 2–4"
    );
    let cut = describe(&array(numbers(2), 0, 40));
    assert_eq!(cut, "[1, 2] (pokazano 2 z 40 elementów)");
    assert_eq!(describe(&array(vec![], 0, 0)), "nil (pusta)");
    assert_eq!(describe(&array(vec![], 0, 3)), "tablica, 3 elementy");
    let price = |many| record("TPrice", vec![("Id", Value::Integer(7))], many);
    assert_eq!(describe(&price(1)), "(Id: 7)");
    assert_eq!(describe(&price(6)), "(Id: 7) i jeszcze 5 pól");
    let unknown = Value::Record {
        name: "TPrice".to_owned(),
        fields: None,
        count: 0,
    };
    assert_eq!(describe(&unknown), "rekord TPrice, pola nieznane");
}

#[test]
fn writes_named_arrays_and_records_in_rows() {
    let price = record(
        "TPrice",
        vec![("Id", Value::Integer(7)), ("Next", Value::Nil)],
        2,
    );
    assert_eq!(
        show(see("Price", price.clone()), 0),
        "Price = rekord TPrice, 2 pola\n  Id = 7\n  Next = nil"
    );
    assert_eq!(
        show(see("Price", price.clone()), 5),
        "Price: rekord ma 2 pola."
    );
    assert_eq!(
        show(see("Prices", array(vec![price.clone(), price], 3, 200)), 0),
        "Prices = tablica, 200 elementów\n  [3] (Id: 7; Next: nil)\n  [4] (Id: 7; Next: nil)\n\
         Pokazano elementy [3]–[4] z 200. Dalej: variables(name: \"Prices\", from: 2)"
    );
    let numbers = array(vec![Value::Integer(8)], 0, 200);
    let last = show(see("Numbers", numbers.clone()), 199);
    assert!(
        last.ends_with("Pokazano elementy [199]–[199] z 200."),
        "{last}"
    );
    assert_eq!(
        show(see("Numbers", numbers), 200),
        "Numbers: tablica ma 200 elementów."
    );
}

#[test]
fn a_doubt_reaches_into_arrays() {
    let object = object(0x5000, Life::Unconfirmed);
    let items = array(vec![object.clone(), object], 0, 2);
    let shown = show(see("Items", items), 0);
    assert!(shown.ends_with(SHARED_DOUBT.trim_end()), "{shown}");
    assert!(!shown.contains(UNCONFIRMED), "{shown}");
    let freed = Seen {
        reached: Life::Freed,
        ..see("Item.FItems[2]", Value::Integer(1))
    };
    assert_eq!(
        show(freed, 0),
        "Item.FItems[2] = 1\nUwaga, Item.FItems: pamięć tej tablicy jest już zwolniona, wartość \
         może być stara."
    );
}

#[test]
fn explains_which_elements_exist() {
    let before = || "Items".to_owned();
    let missing = PathError::NoElement {
        before: before(),
        index: "5".to_owned(),
        low: 2,
        count: 3,
    };
    assert_eq!(
        describe_path_error(&missing, 1),
        "Items nie ma elementu [5]. Ma elementy 2–4."
    );
    let stopped = |value| {
        let error = PathError::NoArray {
            before: before(),
            value: Box::new(value),
        };
        describe_path_error(&error, 1)
    };
    assert_eq!(
        stopped(array(vec![], 0, 0)),
        "Items jest nil, nie ma elementów."
    );
    assert_eq!(
        stopped(Value::Integer(1)),
        "Items nie jest tablicą ani listą, nie ma elementów."
    );
    assert!(stopped(Value::Unknown(Reason::InRegister)).starts_with("Nie można odczytać elementu"));
}

#[test]
fn a_text_of_bytes_names_what_it_could_not_read() {
    let strange = Text {
        code_page: Some(852),
        ..text("Za\u{fffd}")
    };
    let shown = describe(&Value::Text(strange));
    assert_eq!(
        shown,
        "'Za\u{fffd}' (strona kodowa 852, znaki \u{fffd} nieodczytane)"
    );
    let cut = Text {
        code_page: Some(65001),
        read: 4,
        length: 10,
        ..text("Zaż")
    };
    let shown = describe(&Value::Text(cut));
    assert!(shown.ends_with("(pokazano 4 z 10 bajtów)"), "{shown}");
}

fn objects(elements: Vec<Value>, count: u32, life: Life, strange: Option<&str>) -> Value {
    Value::List {
        class: "TObjectList<Shop.TItem>".to_owned(),
        at: Address(0x400),
        elements,
        count,
        life,
        strange: strange.map(str::to_owned),
        is_guessed: false,
    }
}

#[test]
fn writes_a_list_as_its_elements() {
    let two = vec![object(0x100, Life::Allocated), object(0x200, Life::Freed)];
    let shown = show(see("Items", objects(two, 2, Life::Allocated, None)), 0);
    let rows: Vec<_> = shown.lines().collect();
    assert_eq!(
        rows,
        [
            "Items = lista TObjectList<TItem>, elementów 2",
            "  [0] obiekt TItem ($00000100)",
            "  [1] obiekt TItem ($00000200), pamięć już zwolniona, wartości mogą być stare",
        ]
    );
    let one = vec![object(0x100, Life::Allocated)];
    let shown = show(see("Items", objects(one, 150, Life::Allocated, None)), 0);
    assert!(
        shown.ends_with("Dalej: variables(name: \"Items\", from: 1)"),
        "{shown}"
    );
    let shown = show(see("Items", objects(vec![], 2, Life::Allocated, None)), 5);
    assert!(shown.ends_with("Items: lista ma 2 elementy."), "{shown}");
}

#[test]
fn says_what_a_list_cannot_show() {
    let brief = |life, strange| describe(&objects(vec![], 3, life, strange));
    let head = "lista TObjectList<TItem>, elementów 3";
    assert_eq!(brief(Life::Allocated, None), head);
    assert_eq!(
        brief(Life::Freed, None),
        format!("{head}, pamięć już zwolniona, wartości mogą być stare")
    );
    assert_eq!(
        brief(Life::Allocated, Some("Integer")),
        format!("{head}, elementy typu Integer jeszcze nieobsługiwane")
    );
    assert_eq!(
        brief(Life::Allocated, Some("")),
        format!("{head}, elementy nieznanego typu")
    );
    let strange = objects(vec![], 3, Life::Allocated, Some("Integer"));
    let shown = show(see("Items", strange), 0);
    assert!(!shown.contains("Dalej"), "{shown}");
}

#[test]
fn writes_dates_next_to_numbers() {
    // Only the type of a field proves that a number is a date.
    let double = describe(&Value::Double(45_000.5));
    assert_eq!(double, "45000.5 (jako data: 2023-03-15 12:00:00)");
    assert_eq!(describe(&Value::Double(13.77)), "13.77");
    let declared = |as_type| {
        describe(&Value::Declared {
            number: 45_000.5,
            as_type,
        })
    };
    assert_eq!(declared(session::Declared::Number), "45000.5");
    assert_eq!(declared(session::Declared::DateTime), "2023-03-15 12:00:00");
}

#[test]
fn short_names_of_classes_keep_what_tells_them_apart() {
    for (class, short) in [
        ("TItem", "TItem"),
        ("TList<System.Classes.TComponent>", "TList<TComponent>"),
        (
            "TDictionary<System.string,Shop.TPair<System.Integer,Shop.TItem>>",
            "TDictionary<string,TPair<Integer,TItem>>",
        ),
        ("TList<Shop.TItem>.TEnumerator", "TList<TItem>.TEnumerator"),
    ] {
        assert_eq!(shorten_class(class), short);
    }
}

#[test]
fn a_parameter_outside_the_stack_is_marked() {
    let price = || Value::Currency(85_000);
    let doubt = "(parametr prowadzi poza stos, nie potwierdzono, że ta pamięć jest nadal zajęta)";
    let row = |reached| {
        let variable = Named {
            reached,
            ..name("APrice", price())
        };
        describe_variables(&list(vec![variable], Vec::new()), 1)
    };
    assert_eq!(row(Life::Allocated), "Zmienne lokalne:\n  APrice = 8.5000");
    let marked = format!("Zmienne lokalne:\n  APrice = 8.5000 {doubt}");
    assert_eq!(row(Life::Unconfirmed), marked);
    let seen = Seen {
        reached: Life::Unconfirmed,
        ..see("APrice", price())
    };
    let expected = format!("APrice = 8.5000\nUwaga, APrice: {doubt}.");
    assert_eq!(show(seen, 0), expected);
}

#[test]
fn says_what_else_a_name_on_the_way_may_mean() {
    let (path, class) = ("Item.FTag".to_owned(), "TDiscount".to_owned());
    let same = |is_certain| Doubt::SameField {
        path: path.clone(),
        class: class.clone(),
        is_certain,
    };
    let hidden = |member| Doubt::Hidden {
        path: path.clone(),
        class: class.clone(),
        member,
    };
    let guessed = Doubt::Guessed {
        path: "Items[0]".to_owned(),
    };
    for (doubt, expected) in [
        (
            same(true),
            "Item.FTag: pole o tej nazwie ma w tym obiekcie też klasa TDiscount.",
        ),
        (
            same(false),
            "Item.FTag: pole o tej nazwie może mieć też klasa TDiscount, jej pola są nieznane. \
             Wtedy w kodzie może chodzić o tamto pole.",
        ),
        (
            hidden(Member::Property),
            "Item.FTag: w kodzie ta nazwa może znaczyć właściwość klasy TDiscount, a pokazano pole \
             innej klasy tego obiektu.",
        ),
        (
            hidden(Member::Method),
            "Item.FTag: w kodzie ta nazwa może znaczyć metodę klasy TDiscount, a pokazano pole \
             innej klasy tego obiektu.",
        ),
        (
            guessed,
            "Items[0]: ta lista nie podaje typu elementów, obiekt rozpoznano tylko po początku \
             jego pamięci.",
        ),
    ] {
        let seen = Seen {
            doubts: vec![doubt.clone()],
            ..see("Item.FTag", Value::Integer(1))
        };
        assert_eq!(show(seen, 0), format!("Item.FTag = 1\nUwaga, {expected}"));
        // A path that ends without a value goes the same way.
        let miss = Miss {
            doubts: vec![doubt],
            ..nil_item()
        };
        assert_eq!(
            describe_miss(&miss, 1),
            format!("Item jest nil, nie ma pola FTag.\nUwaga, {expected}")
        );
    }
}

fn nil_item() -> Miss {
    let why = PathError::NoObject {
        before: "Item".to_owned(),
        value: Box::new(Value::Nil),
        name: "FTag".to_owned(),
    };
    why.into()
}

#[test]
fn a_refusal_is_as_doubtful_as_what_it_was_read_from() {
    let ask = |reached| {
        let miss = Miss {
            reached,
            ..nil_item()
        };
        describe_detail(&detail(vec![Err(miss)]), 1, 0).unwrap_err()
    };
    let plain = "Item jest nil, nie ma pola FTag.";
    assert_eq!(ask(Life::Allocated), plain);
    assert_eq!(
        ask(Life::Freed),
        format!(
            "{plain}\nUwaga: pamięć, z której to odczytano, jest już zwolniona, odpowiedź może być \
             nieaktualna."
        )
    );
    assert_eq!(
        ask(Life::Unconfirmed),
        format!(
            "{plain}\nUwaga: nie potwierdzono, że pamięć, z której to odczytano, jest nadal zajęta."
        )
    );
}

#[test]
fn a_list_of_variables_has_remarks_about_names() {
    let named = |name: &str, number| Named {
        name: name.to_owned(),
        value: Value::Integer(number),
        reached: Life::Allocated,
    };
    let unknown = || NameDoubt::InSelf {
        meaning: InClass::Unknown,
        source: None,
        similar: None,
    };
    let doubts = [
        ("Local", NameDoubt::SeveralBlocks),
        ("Limit", NameDoubt::MaybeConstant),
        ("Step", NameDoubt::ConstantByCode),
        ("Limit", unknown()),
        ("Step", unknown()),
    ];
    let variables = Variables {
        doubts: doubts.map(|(name, doubt)| (name.to_owned(), doubt)).into(),
        ..list(
            vec![named("Local", 101), named("Local", 102)],
            vec![named("Limit", 900)],
        )
    };
    let expected = "\
Zmienne lokalne:
  Local = 101
  Local = 102
Zmienne modułu:
  Limit = 900
Uwaga, Local: kilka bloków ma zmienną o tej nazwie, nie wiadomo, która teraz obowiązuje.
Uwaga, Limit: w kodzie ta nazwa może znaczyć stałą z typem z wnętrza procedury.
Uwaga, Step: stała z typem z wnętrza procedury i coś innego mają tę samą nazwę. Kod tej procedury \
zawiera adres stałej.
Uwaga, Limit, Step: nie udało się sprawdzić, czy Self ma coś o tej nazwie. Wtedy w kodzie \
obowiązuje Self, a nie to, co pokazano.";
    assert_eq!(describe_variables(&variables, 1), expected);
}

#[test]
fn says_what_else_the_name_may_mean() {
    let in_self = |meaning, similar: Option<&str>| NameDoubt::InSelf {
        source: matches!(meaning, InClass::Member(..)).then(|| ValueSource::Method {
            name: "GetKind".to_owned(),
            class: Some("TItem".to_owned()),
            replaced_in: Vec::new(),
        }),
        meaning,
        similar: similar.map(str::to_owned),
    };
    let property = || InClass::Member("TItem".to_owned(), Member::Property);
    let outer = |procedure: Option<&str>, holder| Outer {
        procedure: procedure.map(str::to_owned),
        holder,
    };
    let first = |holder| NameDoubt::Outer(outer(Some("Shop.First"), holder));
    let go = "Podaj numer tej procedury ze stosu w frame. Pokazano co innego.";
    let from_first = |meaning: &str| {
        format!("w kodzie ta nazwa znaczy {meaning} z procedury zewnętrznej Shop.First. {go}")
    };
    for (doubt, expected) in [
        (
            in_self(InClass::Field, None),
            "w kodzie tej metody nazwa znaczy pole Self, a nie to, co pokazano.".to_owned(),
        ),
        (
            in_self(property(), Some("FKind")),
            "w kodzie tej metody nazwa znaczy właściwość klasy TItem, a nie to, co pokazano. To \
             właściwość, jej wartość liczy TItem.GetKind. Debugger jej nie uruchamia. Pole FKind \
             może mieć inną wartość: variables(name: \"Self.FKind\")"
                .to_owned(),
        ),
        (
            in_self(InClass::Unknown, None),
            "nie udało się sprawdzić, czy Self ma coś o tej nazwie. Wtedy w kodzie obowiązuje \
             Self, a nie to, co pokazano."
                .to_owned(),
        ),
        (first(Holder::Variable), from_first("zmienną")),
        (
            first(Holder::InSelf(InClass::Field)),
            from_first("pole Self"),
        ),
        (
            first(Holder::InSelf(property())),
            from_first("właściwość klasy TItem"),
        ),
        (
            NameDoubt::Outer(outer(None, Holder::InSelf(InClass::Unknown))),
            "nie udało się sprawdzić, czy ta nazwa znaczy coś w procedurze zewnętrznej. Wtedy w \
             kodzie obowiązuje tamto. Pokazano co innego."
                .to_owned(),
        ),
        (
            NameDoubt::ConstantByCode,
            "to stała z typem z wnętrza procedury. Tę samą nazwę ma tu też coś innego. Stałą \
             wybrano, bo kod tej procedury zawiera jej adres."
                .to_owned(),
        ),
        (
            NameDoubt::MaybeConstant,
            "stała z typem o tej nazwie jest wewnątrz którejś procedury tego modułu, nie wiadomo \
             której."
                .to_owned(),
        ),
    ] {
        let doubtful = Detail {
            doubts: vec![doubt],
            ..detail(vec![Ok(see("Kind", Value::Integer(6)))])
        };
        let shown = describe_detail(&doubtful, 1, 0).unwrap_or_default();
        assert_eq!(shown, format!("Kind = 6\nUwaga: {expected}"));
        let refused = Detail {
            found: vec![Err(nil_item())],
            ..doubtful
        };
        let shown = describe_detail(&refused, 1, 0).unwrap_err();
        assert!(shown.ends_with(&format!("\nUwaga: {expected}")), "{shown}");
    }
}

#[test]
fn a_missing_name_says_who_has_it() {
    let missing = |outer, users: &[&str], in_self: Option<Miss>| {
        let error = NotFound::Variable {
            name: "Sum".to_owned(),
            in_self: in_self.map(Box::new),
            outer,
            users: users.iter().map(|own| (*own).to_owned()).collect(),
        };
        describe_not_found(&error, 1)
    };
    assert_eq!(missing(None, &[], None), "Nie ma tu zmiennej Sum.");
    let outer = Outer {
        procedure: Some("Shop.First".to_owned()),
        holder: Holder::Variable,
    };
    assert_eq!(
        missing(Some(outer), &[], None),
        "Nie ma tu zmiennej Sum. Uwaga: w kodzie ta nazwa znaczy zmienną z procedury zewnętrznej \
         Shop.First. Podaj numer tej procedury ze stosu w frame."
    );
    assert_eq!(
        missing(None, &["Shop.Sell", "Shop.Buy"], None),
        "Nie ma tu zmiennej Sum. Stała z typem o tej nazwie jest w innej procedurze, używa jej: \
         Shop.Sell, Shop.Buy."
    );
    let freed = Miss {
        reached: Life::Freed,
        ..PathError::NoField(Box::new(MissingField {
            before: "Self".to_owned(),
            class: "TItem".to_owned(),
            name: "Sum".to_owned(),
            member: Some(Member::Method),
            source: None,
            similar: None,
            unknown: Vec::new(),
        }))
        .into()
    };
    assert_eq!(
        missing(None, &[], Some(freed)),
        "Nie ma tu zmiennej Sum. Sum to metoda, debugger odczytuje tylko pola.\nUwaga: pamięć, z \
         której to odczytano, jest już zwolniona, odpowiedź może być nieaktualna."
    );
    assert_eq!(
        missing(None, &[], Some(nil_item())),
        "Nie ma tu zmiennej Sum. Pól Self nie sprawdzono: Self = nil."
    );
}

#[test]
fn a_list_of_anything_says_that_it_guesses() {
    let items = |elements: Vec<Value>, is_guessed| Value::List {
        class: "TList".to_owned(),
        at: Address(0x5000),
        count: 1,
        elements,
        life: Life::Allocated,
        strange: None,
        is_guessed,
    };
    let item = || object(0x6000, Life::Allocated);
    let shown = show(see("Items", items(vec![item()], true)), 0);
    let expected = format!(
        "Items = lista TList, elementów 1\n  [0] obiekt TItem ($00006000)\nUwaga, Items: {GUESSED}"
    );
    assert_eq!(shown, expected);
    // Then there is nothing to guess.
    let number = Value::Pointer(Address(7));
    for list in [items(vec![item()], false), items(vec![number], true)] {
        let shown = show(see("Items", list), 0);
        assert!(!shown.contains("Uwaga"), "{shown}");
    }
}

#[test]
fn constants_of_procedures_stand_apart() {
    let one = |own: &str| vec![name(own, Value::Integer(1))];
    let variables = Variables {
        constants: one("Rate"),
        ..list(one("Count"), one("Total"))
    };
    assert_eq!(
        describe_variables(&variables, 1),
        "Zmienne lokalne:\n  Count = 1\nStałe z typem z wnętrza procedur, użyte w kodzie tej \
         procedury:\n  Rate = 1\nZmienne modułu:\n  Total = 1"
    );
}

#[test]
fn a_length_from_freed_memory_is_marked() {
    let note = Text {
        life: Life::Freed,
        from: 5000,
        length: 5000,
        ..text("")
    };
    let shown = show(see("Note", Value::Text(note)), 5000);
    assert!(
        shown.contains("5000 znaków, pamięć już zwolniona"),
        "{shown}"
    );
    let mut row = array(Vec::new(), 0, 3);
    if let Value::Array { life, .. } = &mut row {
        *life = Life::Freed;
    }
    let shown = show(see("Row", row), 3);
    assert!(
        shown.contains("3 elementy, pamięć już zwolniona"),
        "{shown}"
    );
}

#[test]
fn a_missing_field_or_element_is_not_overstated() {
    let field = PathError::NoField(Box::new(MissingField {
        before: "Item".to_owned(),
        class: "TOther".to_owned(),
        name: "FPercent".to_owned(),
        member: None,
        source: None,
        similar: None,
        unknown: vec!["TOther".to_owned()],
    }));
    let shown = describe_path_error(&field, 1);
    let start = "Nie znaleziono pola FPercent w znanych klasach. Nieznane pola klas: TOther.";
    assert!(shown.starts_with(start), "{shown}");
    let element = PathError::NoElement {
        before: "Items".to_owned(),
        index: "0".to_owned(),
        low: 0,
        count: 0,
    };
    assert_eq!(describe_path_error(&element, 1), "Items nie ma elementów.");
}

/// Two variables of one name, only one of them is long.
#[test]
fn a_part_of_one_value_does_not_hide_another() {
    let note = Text {
        from: 3,
        length: 9,
        ..text("abc")
    };
    let both = vec![
        Ok(see("Twice", Value::Integer(2))),
        Ok(see("Twice", Value::Text(note))),
    ];
    let shown = describe_detail(&detail(both), 1, 3).unwrap_or_default();
    assert!(shown.contains("to jedna wartość"), "{shown}");
    assert!(shown.contains("'abc…'"), "{shown}");
}
