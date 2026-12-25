//! Values with parts and rare numbers, from memory put together by the tests.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DOUBLE, DebugInfo, DelphiHeap, EXTENDED, INTEGER, MemoryPieces};
use symbols::{Symbols, TypeId};
use values::{
    Address, Elements, Life, Memory, Miss, Part, PathError, Place, Program, Reason, Step,
    Unreadable, Value,
};

const AT: u32 = 0x100;
const NAMES: [(&str, u16); 3] = [("knNone", 0), ("knCash", 1), ("knCard", 2)];

struct Pieces<'a>(&'a MemoryPieces);

impl Memory for Pieces<'_> {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        let data = self.0.get(at.0, into.len()).ok_or(Unreadable(at))?;
        into.copy_from_slice(&data);
        Ok(())
    }

    fn find_end(&self, at: Address) -> Result<Address, Unreadable> {
        Err(Unreadable(at))
    }
}

/// A variable at `AT` of the type that `describe` returns.
struct Shown {
    symbols: Symbols,
    ty: u32,
    memory: MemoryPieces,
}

fn show(describe: impl FnOnce(&mut DebugInfo) -> u32) -> Shown {
    let mut info = DebugInfo::new("Shop.pas");
    let ty = describe(&mut info);
    info.line(1, 0, 1);
    Shown {
        symbols: Symbols::read(info.build_exe()).unwrap(),
        ty,
        memory: MemoryPieces::default(),
    }
}

impl Shown {
    fn ask<T>(&self, question: impl FnOnce(&Program, Place) -> T) -> T {
        let program = Program {
            memory: &Pieces(&self.memory),
            symbols: &self.symbols,
            base: Address(0),
            frame: None,
        };
        let place = Place::new(Address(AT), TypeId(self.ty));
        question(&program, place)
    }

    fn value(&self) -> Value {
        self.ask(|program, place| program.show(place))
    }

    fn with(mut self, bytes: &[u8]) -> Value {
        self.memory.put(AT, bytes);
        self.value()
    }

    fn walk(&self, steps: &[Step]) -> Result<Value, Miss> {
        self.ask(|program, place| {
            let found = program.walk(place, "It", steps)?;
            Ok(program.show(found.place))
        })
    }
}

fn numbers(value: &Value) -> Vec<i128> {
    let Value::Array { elements, .. } = value else {
        panic!("{value:?}");
    };
    let numbers = elements.iter().map(|element| match element {
        Value::Integer(number) => *number,
        other => panic!("{other:?}"),
    });
    numbers.collect()
}

#[test]
fn rounds_ten_byte_numbers_and_says_so() {
    let show = |digits: u64, top: u16| {
        let bytes = [&digits.to_le_bytes()[..], &top.to_le_bytes()].concat();
        match show(|_| EXTENDED).with(&bytes) {
            Value::Extended { value, is_rounded } => (value, is_rounded),
            other => panic!("{other:?}"),
        }
    };
    const FIRST: u64 = 1 << 63;
    assert_eq!(show(0xc8 << 56, 0x4000), (3.125, false));
    assert_eq!(show(FIRST, 0xbfff), (-1.0, false));
    assert_eq!(show(0, 0), (0.0, false));
    assert!(show(0, 0x8000).0.is_sign_negative());
    // The closest one to 0.1 has more digits than fit.
    assert_eq!(show(0xcccc_cccc_cccc_cccd, 0x3ffb), (0.1, true));
    assert_eq!(show(FIRST, 0x7fff), (f64::INFINITY, false));
    assert_eq!(show(FIRST, 0xffff), (f64::NEG_INFINITY, false));
    assert!(show(FIRST | 1, 0x7fff).0.is_nan());
    assert!(show(1, 0x3fff).0.is_nan(), "no first digit");
    // On both sides of what `Double` holds.
    assert_eq!(show(FIRST, 0x3fff + 1023), (2_f64.powi(1023), false));
    assert_eq!(show(FIRST, 0x3fff + 1024), (f64::INFINITY, true));
    assert_eq!(show(FIRST, 0x3fff - 1022), (f64::MIN_POSITIVE, false));
    assert_eq!(show(FIRST, 0x3fff - 1100), (0.0, true));
    assert_eq!(show(FIRST, 1), (0.0, true));
    assert_eq!(show(FIRST, 0x7ffe), (f64::INFINITY, true));
}

#[test]
fn names_values_of_an_enumeration() {
    let named = |base, bytes: &[u8]| {
        let kind = show(|info| info.enumeration("TKind", base, &NAMES));
        match kind.with(bytes) {
            Value::Enumeration { number, of } => (number, of.unwrap().name),
            other => panic!("{other:?}"),
        }
    };
    let kind = || "TKind".to_owned();
    assert_eq!(named(0x10, &[2]), (2, kind()));
    assert_eq!(named(0x10, &[200]), (200, kind()));
    assert_eq!(named(0x73, &[1, 1]), (0x101, kind()));
    // Written as -1, stored in one byte.
    let negative = show(|info| info.enumeration("TKind", 0x10, &[("knNo", 0xffff)]));
    let Value::Enumeration { number, .. } = negative.with(&[0xff]) else {
        panic!();
    };
    assert_eq!(number, 0xffff);
}

#[test]
fn lists_what_is_in_a_set() {
    let set = |element: u32, first, bytes: &[u8]| {
        let size = u16::try_from(bytes.len()).unwrap();
        show(|info| info.set(element, first, size)).with(bytes)
    };
    let present = |value: &Value| match value {
        Value::Set { present, .. } => present.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(present(&set(0x20, 0, &[0b110, 0x80])), [1, 2, 15]);
    // The set begins with the element 8.
    assert_eq!(present(&set(0x20, 1, &[1])), [8]);
    let letters = set(0x61, 0, &[0; 32]);
    let Value::Set { present, of } = letters else {
        panic!();
    };
    assert_eq!((present, of), (vec![], Elements::Characters));
    let kinds = show(|info| {
        let kind = info.enumeration("TKind", 0x10, &NAMES);
        info.set(kind, 0, 1)
    });
    let Value::Set { present, of } = kinds.with(&[0b10_0110]) else {
        panic!();
    };
    assert_eq!(present, [1, 2, 5]);
    assert!(matches!(of, Elements::Named(names) if names.values.len() == 3));
}

#[test]
fn reads_characters_and_booleans_of_other_sizes() {
    assert_eq!(show(|_| 0x61).with(&[200]), Value::AnsiChar(200));
    let long = |bytes: &[u8]| show(|i| i.range("LongBool", INTEGER, -9, 9, 4)).with(bytes);
    assert_eq!(long(&[0; 4]), Value::Boolean(0));
    assert_eq!(long(&[0xff; 4]), Value::Boolean(1));
    assert_eq!(long(&[0, 1, 0, 0]), Value::Boolean(1));
    let pointer = |bytes: &[u8]| show(|i| i.visible_pointer(INTEGER)).with(bytes);
    assert_eq!(pointer(&[0; 4]), Value::Nil);
    assert_eq!(pointer(&[1, 2, 0, 0]), Value::Pointer(Address(0x201)));
    let open = show(|info| info.open_array(INTEGER)).with(&[0, 1, 0, 0]);
    assert_eq!(open, Value::Unknown(Reason::UnknownLength));
}

#[test]
fn reads_records_in_place() {
    let mut order = show(|info| {
        let price = info.record_with("TPrice", 16, &[("Sum", 8, CURRENCY)]);
        let fields = [("Id", 0, INTEGER), ("Price", 8, price)];
        info.record_with("@Shop@TOrder", 24, &fields)
    });
    order.memory.put(AT, &7_u32.to_le_bytes());
    order.memory.put(AT + 16, &123_400_i64.to_le_bytes());
    let price = Value::Record {
        name: "TPrice".to_owned(),
        fields: Some(vec![]),
        count: 1,
    };
    let expected = Value::Record {
        name: "TOrder".to_owned(),
        fields: Some(vec![
            ("Id".to_owned(), Value::Integer(7)),
            ("Price".to_owned(), price),
        ]),
        count: 2,
    };
    assert_eq!(order.value(), expected);
    let path = [Step::Field("price"), Step::Field("SUM")];
    assert_eq!(order.walk(&path), Ok(Value::Currency(123_400)));
    let missing = order.walk(&[Step::Field("Name")]).unwrap_err();
    let PathError::NoField(missing) = missing.why else {
        panic!();
    };
    assert_eq!(
        (missing.class.as_str(), missing.unknown.len()),
        ("TOrder", 0)
    );
}

#[test]
fn an_element_has_the_number_from_the_source() {
    let mut table = show(|info| {
        let index = info.range("", INTEGER, 2, 4, 1);
        let row = info.array(INTEGER, index, 12, 3);
        let kind = info.enumeration("TKind", 0x10, &NAMES);
        info.array(row, kind, 36, 3)
    });
    for number in 0..9 {
        table.memory.put_word(AT + 4 * number, number);
    }
    let pick = |steps: &[&'static str]| {
        let steps: Vec<_> = steps.iter().map(|step| Step::Element(step)).collect();
        table.walk(&steps)
    };
    assert_eq!(pick(&["0", "2"]), Ok(Value::Integer(0)));
    assert_eq!(pick(&["2", "4"]), Ok(Value::Integer(8)));
    assert_eq!(pick(&["KNCARD", "3"]), Ok(Value::Integer(7)));
    assert_eq!(numbers(&pick(&["1"]).unwrap()), [3, 4, 5]);
    for index in ["1", "5", "-1", "knCash", "99999999999"] {
        let expected = PathError::NoElement {
            before: "It[1]".to_owned(),
            index: index.to_owned(),
            low: 2,
            count: 3,
        };
        assert_eq!(pick(&["1", index]), Err(expected.into()), "{index}");
    }
    let deeper = pick(&["1", "2", "0"]);
    assert!(
        matches!(
            deeper.as_ref().map_err(|miss| &miss.why),
            Err(PathError::NoArray { .. })
        ),
        "{deeper:?}"
    );
}

#[test]
fn a_dynamic_array_lives_as_long_as_its_block() {
    let bytes: Vec<_> = [7_u32, 0, 9].iter().flat_map(|n| n.to_le_bytes()).collect();
    let mut heap = DelphiHeap::default();
    let blocks = [heap.allocate(20), heap.allocate(20)];
    let at = blocks[0] + 8;
    let ask = |heap: &DelphiHeap, change: &dyn Fn(&mut MemoryPieces)| {
        let mut array = show(|info| info.dynamic_array(INTEGER));
        array.memory = heap.memory.clone();
        array.memory.put_word(AT, at);
        array.memory.put_array(at, 1, 3, &bytes);
        change(&mut array.memory);
        array.value()
    };
    let life = |value: &Value| match value {
        Value::Array { life, .. } => *life,
        other => panic!("{other:?}"),
    };
    let array = ask(&heap, &|_| ());
    assert_eq!(
        (numbers(&array), life(&array)),
        (vec![7, 0, 9], Life::Allocated)
    );
    let empty = ask(&heap, &|m| m.put_word(AT, 0));
    assert!(matches!(empty, Value::Array { count: 0, .. }));
    let unknown = Value::Unknown(Reason::NotArray(Address(at)));
    assert_eq!(ask(&heap, &|m| m.put_word(at - 4, 0)), unknown, "empty");
    assert_eq!(ask(&heap, &|m| m.put_word(at - 4, 4)), unknown, "too long");
    let huge = ask(&heap, &|m| m.put_word(at - 4, u32::MAX));
    assert_eq!(huge, unknown);
    let negative = ask(&heap, &|m| m.put(at - 8, &(-2_i32).to_le_bytes()));
    assert_eq!(negative, unknown);
    // The start of a text, and of an object.
    for word in [0x0002_04b0, 0x0040_1000] {
        assert_eq!(ask(&heap, &|m| m.put_word(at - 8, word)), unknown);
    }
    // Nobody refers to it any more.
    assert_eq!(life(&ask(&heap, &|m| m.put_word(at - 8, 0))), Life::Freed);
    heap.free(blocks[0]);
    assert_eq!(life(&ask(&heap, &|_| ())), Life::Freed);
    let reused = ask(&heap, &|m| m.put_word(at - 4, u32::MAX));
    assert_eq!(reused, Value::Unknown(Reason::Freed(Address(at))));
}

/// From 32768 bytes on the size of a record is written in another way.
#[test]
fn elements_of_large_records_are_where_they_should_be() {
    let mut dice = Dice(0x9e37_79b9);
    let around = (0x7ffd..0x8006).chain(0xfffe..0x1_0002);
    let sizes = around.chain((0..200).map(|_| 4 + dice.roll(0x30_0000)));
    for size in sizes.collect::<Vec<_>>() {
        let mut heap = DelphiHeap::default();
        let block = heap.allocate(8 + 2 * size);
        let mut array = show(|info| {
            let record = info.record_with("TBig", size, &[("FId", 0, INTEGER)]);
            info.dynamic_array(record)
        });
        array.memory = heap.memory.clone();
        array.memory.put_word(AT, block + 8);
        array.memory.put_array(block + 8, 1, 2, &[7, 0, 0, 0]);
        array.memory.put_word(block + 8 + size, 9);
        let second = array.walk(&[Step::Element("1"), Step::Field("FId")]);
        assert_eq!(second, Ok(Value::Integer(9)), "{size} bytes");
    }
}

/// An enumeration made for Windows takes four bytes, and nothing says so.
#[test]
fn elements_need_a_proof_of_their_size() {
    let ask = |count: u32, room: u32| {
        let mut heap = DelphiHeap::default();
        let block = heap.allocate(room);
        let mut array = show(|info| {
            let kind = info.enumeration("TKind", 0x10, &NAMES);
            info.dynamic_array(kind)
        });
        array.memory = heap.memory.clone();
        array.memory.put_word(AT, block + 8);
        array
            .memory
            .put_array(block + 8, 1, count, &vec![1; count as usize]);
        let Value::Array {
            elements,
            count: shown,
            ..
        } = array.value()
        else {
            panic!("{:?}", array.value());
        };
        assert_eq!(shown, count);
        let first = array.walk(&[Step::Element("0")]);
        let is_unclear = |miss: &Miss| {
            let reason = Value::Unknown(Reason::UnclearElements);
            matches!(&miss.why, PathError::NoArray { value, .. } if **value == reason)
        };
        assert!(first.as_ref().err().is_none_or(is_unclear), "{first:?}");
        (elements.len(), first.is_ok())
    };
    // A block for 12 bytes has no room for four elements of four bytes.
    assert_eq!(ask(4, 12), (4, true));
    assert_eq!(ask(4, 28), (0, false));
    assert_eq!(ask(1, 28), (1, true));
}

#[test]
fn shows_a_part_of_a_long_array() {
    let mut array = show(|info| {
        let index = info.range("", INTEGER, 1, 30, 1);
        info.array(INTEGER, index, 120, 30)
    });
    for number in 0..30 {
        array.memory.put_word(AT + 4 * number, number + 1);
    }
    let part = |from, elements| {
        let part = Part {
            from,
            elements,
            ..Part::BRIEF
        };
        numbers(&array.ask(|program, place| program.show_part(place, part)))
    };
    assert_eq!(part(0, 10), (1..=10).collect::<Vec<_>>());
    assert_eq!(part(28, 10), [29, 30]);
    assert_eq!(part(30, 10), [] as [i128; 0]);
    assert_eq!(part(u32::MAX, 10), [] as [i128; 0]);
}

#[test]
fn reads_texts_of_bytes() {
    let ask = |encoding, bytes: &[u8]| {
        let mut text = show(DebugInfo::ansi_text);
        text.memory.put_word(AT, 0x210);
        text.memory.put_ansi_text(0x210, encoding, bytes);
        match text.value() {
            Value::Text(text) => (String::from_utf16(&text.units).unwrap(), text.length),
            Value::Unknown(Reason::NotText(_)) => ("?".to_owned(), 0),
            other => panic!("{other:?}"),
        }
    };
    let expect = |text: &str, length| (text.to_owned(), length);
    assert_eq!(ask(1250, b"Za\xbf\xf3\xb3\xe6"), expect("Zażółć", 6));
    assert_eq!(ask(65001, "Zażółć".as_bytes()), expect("Zażółć", 10));
    // Only ASCII is the same everywhere.
    assert_eq!(ask(852, b"Za\xbe"), expect("Za\u{fffd}", 3));
    assert_eq!(ask(1200, b"Za"), expect("?", 0));
    // The bytes have no encoding.
    assert_eq!(ask(65535, b"Za\xbf"), expect("Za\u{fffd}", 3));
    // In Japanese 0x5c may be the second half of a character. Behind the first
    // strange one nobody knows where characters begin.
    assert_eq!(ask(932, b"Cena 12"), expect("Cena 12", 7));
    assert_eq!(
        ask(932, b"A\x83\x5cB"),
        expect("A\u{fffd}\u{fffd}\u{fffd}", 4)
    );
    // Letters are elsewhere, or a sign begins something else.
    for encoding in [37, 20924, 21025, 65000] {
        assert_eq!(ask(encoding, b"A+"), expect("\u{fffd}\u{fffd}", 2));
    }
    let mut middle = show(DebugInfo::ansi_text);
    middle.memory.put_word(AT, 0x210);
    middle.memory.put_ansi_text(0x210, 932, b"\x83\x5cB");
    let part = Part {
        from: 1,
        ..Part::BRIEF
    };
    let shown = middle.ask(|program, place| program.show_part(place, part));
    assert!(matches!(shown, Value::Text(text) if text.units == [0xfffd; 2]));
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

/// One value inside a larger one: the way to it, its distance and what it is.
struct Leaf {
    path: Vec<Result<String, i64>>,
    distance: u32,
    value: Value,
}

/// Makes a type with parts, writes a value and remembers every part. Returns the
/// type and its size.
fn grow(
    info: &mut DebugInfo,
    dice: &mut Dice,
    memory: &mut Vec<u8>,
    depth: u32,
) -> (u32, u32, Vec<Leaf>) {
    let start = u32::try_from(memory.len()).unwrap();
    let mut leaf = |ty, bytes: &[u8], value| {
        memory.extend(bytes);
        let leaf = Leaf {
            path: Vec::new(),
            distance: 0,
            value,
        };
        (ty, u32::try_from(bytes.len()).unwrap(), vec![leaf])
    };
    let number = dice.roll(u32::MAX);
    match dice.roll(if depth > 2 { 6 } else { 10 }) {
        0 => {
            let value = Value::Integer(number.cast_signed().into());
            leaf(INTEGER, &number.to_le_bytes(), value)
        }
        1 => {
            let value = i64::from(number) - 0x8000_0000;
            leaf(CURRENCY, &value.to_le_bytes(), Value::Currency(value))
        }
        2 => {
            let value = f64::from(number) / 7.0;
            leaf(DOUBLE, &value.to_le_bytes(), Value::Double(value))
        }
        3 => leaf(
            0x30,
            &[(number & 1) as u8],
            Value::Boolean((number & 1) as u8),
        ),
        4 => leaf(0x71, &[65, 1], Value::Char(0x141)),
        5 => leaf(
            0x20,
            &number.to_le_bytes()[..1],
            Value::Integer((number & 255).into()),
        ),
        6 | 7 => {
            let (mut fields, mut leaves) = (Vec::new(), Vec::new());
            for index in 0..=dice.roll(4) {
                memory.extend(vec![0xcc; dice.roll(4) as usize]);
                let distance = u32::try_from(memory.len()).unwrap() - start;
                let (ty, _, inner) = grow(info, dice, memory, depth + 1);
                let name = format!("F{index}");
                leaves.extend(inner.into_iter().map(|mut leaf| {
                    leaf.path.insert(0, Ok(name.clone()));
                    leaf.distance += distance;
                    leaf
                }));
                fields.push((name, u16::try_from(distance).unwrap(), ty));
            }
            let size = u32::try_from(memory.len()).unwrap() - start;
            let fields: Vec<_> = fields
                .iter()
                .map(|(n, at, ty)| (n.as_str(), *at, *ty))
                .collect();
            let ty = info.record_with("TPart", size, &fields);
            (ty, size, leaves)
        }
        _ => {
            // All elements have one type, so the bytes repeat.
            let (element, size, inner) = grow(info, dice, memory, depth + 1);
            let count = 1 + dice.roll(4);
            let low = i64::from(dice.roll(9)) - 4;
            let bytes = memory[start as usize..].to_vec();
            for _ in 1..count {
                memory.extend(&bytes);
            }
            let index = info.range("", INTEGER, low, low + i64::from(count) - 1, 1);
            let whole = i64::from(size * count);
            let ty = info.array(element, index, whole, count.into());
            let leaves = (0..count).flat_map(|number| {
                inner.iter().map(move |leaf| {
                    let mut path = leaf.path.clone();
                    path.insert(0, Err(low + i64::from(number)));
                    Leaf {
                        path,
                        distance: leaf.distance + size * number,
                        value: leaf.value.clone(),
                    }
                })
            });
            (ty, size * count, leaves.collect())
        }
    }
}

/// Every part of any type is where its type says.
#[test]
fn finds_every_part_of_a_random_type() {
    let rounds = std::env::var("ROUNDS").map_or(300, |rounds| rounds.parse().unwrap());
    let mut parts = 0;
    for seed in 1..=rounds {
        let mut dice = Dice(u64::wrapping_mul(seed, 0x9e37_79b9_7f4a_7c15));
        let mut bytes = Vec::new();
        let mut leaves = Vec::new();
        let mut shown = show(|info| {
            let (ty, _, found) = grow(info, &mut dice, &mut bytes, 0);
            leaves = found;
            ty
        });
        shown.memory.put(AT, &bytes);
        for leaf in leaves {
            let texts: Vec<_> = leaf
                .path
                .iter()
                .map(|step| step.clone().map_err(|number| number.to_string()))
                .collect();
            let steps: Vec<_> = texts
                .iter()
                .map(|step| match step {
                    Ok(name) => Step::Field(name),
                    Err(index) => Step::Element(index),
                })
                .collect();
            let found = shown.ask(|program, place| program.walk(place, "It", &steps));
            let found = found.unwrap_or_else(|error| panic!("{seed}: {error:?}"));
            assert_eq!(
                found.place.at.0,
                AT + leaf.distance,
                "{seed}: {}",
                found.path
            );
            assert_eq!(shown.walk(&steps), Ok(leaf.value), "{seed}");
            parts += 1;
        }
        drop(shown.value());
    }
    println!("parts: {parts}");
    assert!(parts > rounds);
}
