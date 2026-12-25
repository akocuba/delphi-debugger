//! Lists of objects, and what the program says about the types of its fields.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DOUBLE, DebugInfo, DelphiHeap, INTEGER, MemoryPieces};
use symbols::{Symbols, TypeId};
use values::{
    Address, Declared, Doubt, Life, Memory, Miss, Part, PathError, Place, Program, Reason, Step,
    Unreadable, Value,
};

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

const UNIT: &str = "System.Generics.Collections";
const VARIABLE: u32 = 0x100;
const ITEM: u32 = 0x1400;
const GENERIC: u32 = 0x1800;
const OWNER: u32 = 0x1c00;
const PLAIN: u32 = 0x2000;
const OBJECTS: u32 = 0x3000;
const ARRAY_TYPE: u32 = 0x2400;
const FIELD_TYPES: u32 = 0x2800;
const CAPACITY: u32 = 4;

/// How the debug information writes the names of generic classes. Memory always
/// has the units, also inside the arguments.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Written {
    WithUnits,
    /// `%TList__1$p5TItem%`, as in some programs.
    Bare,
    /// Like the one before, and another library has a list of the same name.
    BesideForeign,
    /// The foreign one looks the same from outside, but not inside.
    BesideTwin,
}

struct Shop {
    symbols: Symbols,
    heap: DelphiHeap,
    /// The declared type of the variable.
    ty: u32,
    list: u32,
    array: u32,
    items: Vec<u32>,
}

impl Shop {
    /// A list with two items and room for four.
    fn open(class: u32) -> Self {
        Self::open_written(class, Written::WithUnits)
    }

    fn open_written(class: u32, written: Written) -> Self {
        let mut info = DebugInfo::new("Shop.pas");
        let item = info.class_with("@Shop@TItem", None, 12, &[("FPrice", 4, CURRENCY)]);
        info.class_with("@System@TObject", None, 4, &[]);
        let pointer = info.visible_pointer(INTEGER);
        let helper = [
            ("FItems", 0, pointer),
            ("FCount", 4, INTEGER),
            ("FTypeInfo", 8, pointer),
        ];
        let helper = info.record_with("TListHelper", 24, &helper);
        let twin = [
            ("FCount", 0, INTEGER),
            ("FItems", 4, pointer),
            ("FTypeInfo", 8, pointer),
        ];
        let twin = info.record_with("TListHelper", 24, &twin);
        match written {
            Written::BesideForeign => {
                let fields = [("FFirst", 4, pointer), ("FLength", 8, INTEGER)];
                info.class_with("%TList__1$i%", None, 28, &fields);
            }
            Written::BesideTwin => {
                info.class_with("%TList__1$i%", None, 28, &[("FListHelper", 4, twin)]);
            }
            _ => {}
        }
        let name = match written {
            Written::WithUnits => "@System@Generics@Collections@%TList__1$p10Shop@TItem%",
            _ => "%TList__1$p5TItem%",
        };
        let generic = info.class_with(name, None, 28, &[("FListHelper", 4, helper)]);
        info.class_with("@Shop@TItems", Some(generic), 32, &[("FNote", 28, INTEGER)]);
        let array = info.dynamic_array(pointer);
        let fields = [("FList", 4, array), ("FCount", 8, INTEGER)];
        info.class_with("@System@Classes@TList", None, 16, &fields);
        info.line(1, 0, 1);
        let mut shop = Self {
            symbols: Symbols::read(info.build_exe()).unwrap(),
            heap: DelphiHeap::default(),
            ty: item,
            list: 0,
            array: 0,
            items: Vec::new(),
        };
        let memory = &mut shop.heap.memory;
        memory.put_class(ITEM, "Shop", "TItem", 16, 0);
        memory.put_class(GENERIC, UNIT, "TList<Shop.TItem>", 32, 0);
        memory.put_class(OWNER, "Shop", "TItems", 36, GENERIC);
        memory.put_class(PLAIN, "System.Classes", "TList", 20, 0);
        memory.put_class(OBJECTS, "System.Contnrs", "TObjectList", 24, PLAIN);
        memory.put_array_type(ARRAY_TYPE, ITEM + 0x140);
        for price in [85_000, 120_000] {
            let at = shop.heap.allocate(16);
            shop.heap.memory.put_word(at, ITEM);
            shop.heap.memory.put(at + 4, &i64::to_le_bytes(price));
            shop.items.push(at);
        }
        shop.array = shop.heap.allocate(8 + 4 * CAPACITY) + 8;
        let words = [shop.items[0], shop.items[1], shop.items[0], 0xdead];
        let elements: Vec<_> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let memory = &mut shop.heap.memory;
        memory.put_array(shop.array, 1, CAPACITY, &elements);
        shop.list = shop.heap.allocate(36);
        let memory = &mut shop.heap.memory;
        for (distance, word) in [(0, class), (4, shop.array), (8, 2), (12, ARRAY_TYPE)] {
            memory.put_word(shop.list + distance, word);
        }
        memory.put_word(shop.list + 28, 7);
        memory.put_word(VARIABLE, shop.list);
        shop
    }

    fn set_count(&mut self, count: u32) {
        self.heap.memory.put_word(self.list + 8, count);
    }

    fn ask<T>(&self, question: impl FnOnce(&Program, Place) -> T) -> T {
        let program = Program {
            memory: &Pieces(&self.heap.memory),
            symbols: &self.symbols,
            base: Address(0),
            frame: None,
        };
        question(&program, Place::new(Address(VARIABLE), TypeId(self.ty)))
    }

    /// The addresses of the shown objects, the count and the life of the list.
    fn show(&self) -> (Vec<u32>, u32, Life) {
        let part = Part {
            long_elements: 100,
            ..Part::BRIEF
        };
        match self.ask(|program, place| program.show_part(place, part)) {
            Value::List {
                elements,
                count,
                life,
                strange: None,
                ..
            } => {
                let at = |element: &Value| match element {
                    Value::Object { at, .. } | Value::Pointer(at) => at.0,
                    other => panic!("{other:?}"),
                };
                (elements.iter().map(at).collect(), count, life)
            }
            other => panic!("{other:?}"),
        }
    }

    fn refuse(&self) -> Reason {
        match self.ask(|program, place| program.show(place)) {
            Value::Unknown(reason) => reason,
            other => panic!("{other:?}"),
        }
    }

    fn walk(&self, steps: &[Step]) -> Result<(Value, Life), Miss> {
        self.ask(|program, place| {
            let found = program.walk(place, "Items", steps)?;
            Ok((program.show(found.place), found.reached))
        })
    }
}

#[test]
fn shows_objects_of_every_kind_of_list() {
    for class in [GENERIC, OWNER, PLAIN, OBJECTS] {
        let shop = Shop::open(class);
        assert_eq!(shop.show(), (shop.items.clone(), 2, Life::Allocated));
        let price = shop.walk(&[Step::Element("1"), Step::Field("fprice")]);
        assert_eq!(price, Ok((Value::Currency(120_000), Life::Allocated)));
        // What lies behind the last element is old.
        let behind = shop.walk(&[Step::Element("2")]);
        assert!(matches!(
            behind.map_err(|miss| miss.why),
            Err(PathError::NoElement { count: 2, .. })
        ));
        // In a list of variables only the count is shown.
        let brief = shop.ask(|program, place| program.show(place));
        assert!(matches!(brief, Value::List { elements, .. } if elements.is_empty()));
        let fields = shop.ask(|program, place| program.list_fields(place, 0, 100));
        assert_eq!(fields, None);
    }
    let own = Shop::open(OWNER).walk(&[Step::Field("FNote")]);
    assert_eq!(own, Ok((Value::Integer(7), Life::Allocated)));
}

/// The variable is declared as an object, so its type tells nothing about a list.
#[test]
fn a_list_is_found_however_its_name_is_written() {
    for written in [Written::WithUnits, Written::Bare, Written::BesideForeign] {
        for class in [GENERIC, OWNER] {
            let shop = Shop::open_written(class, written);
            let shown = shop.show();
            let expected = (shop.items.clone(), 2, Life::Allocated);
            assert_eq!(shown, expected, "{written:?}, {class:x}");
            let price = shop.walk(&[Step::Element("1"), Step::Field("FPrice")]);
            assert_eq!(price, Ok((Value::Currency(120_000), Life::Allocated)));
        }
        let mut empty = Shop::open_written(GENERIC, written);
        empty.set_count(0);
        empty.heap.memory.put_word(empty.list + 4, 0);
        assert_eq!(empty.show(), (vec![], 0, Life::Allocated), "{written:?}");
    }
}

/// Nothing tells which of the two layouts is the one of Delphi.
#[test]
fn lists_that_differ_inside_prove_no_layout() {
    let shop = Shop::open_written(GENERIC, Written::BesideTwin);
    let value = shop.ask(|program, place| program.show(place));
    assert!(matches!(value, Value::Object { .. }), "{value:?}");
}

/// A record may begin with the address of a class, and then it looks like an
/// object. Nothing in memory tells them apart.
#[test]
fn a_list_of_anything_only_guesses_its_objects() {
    for (class, is_expected) in [(PLAIN, true), (OBJECTS, false), (GENERIC, false)] {
        let shop = Shop::open(class);
        let guessed = shop.ask(|program, place| match program.show(place) {
            Value::List { is_guessed, .. } => is_guessed,
            other => panic!("{other:?}"),
        });
        assert_eq!(guessed, is_expected, "{class:x}");
        let path = [Step::Element("0"), Step::Field("FPrice")];
        let found = shop.ask(|program, place| program.walk(place, "Items", &path));
        let guess = Doubt::Guessed {
            path: "Items[0]".to_owned(),
        };
        let expected = if is_expected { vec![guess] } else { Vec::new() };
        assert_eq!(found.unwrap().doubts, expected, "{class:x}");
    }
    // Neither a number nor a freed object without its class is an object.
    let mut shop = Shop::open(PLAIN);
    shop.heap.memory.put_word(shop.array, 7);
    shop.heap.free(shop.items[1]);
    shop.heap.memory.put_word(shop.items[1], 0);
    let part = Part {
        long_elements: 100,
        ..Part::BRIEF
    };
    let Value::List { elements, .. } = shop.ask(|program, place| program.show_part(place, part))
    else {
        panic!();
    };
    let pointers = [7, shop.items[1]].map(|at| Value::Pointer(Address(at)));
    assert_eq!(elements, pointers);
}

/// Another thread may stop inside a method of the list. The steps are the ones of
/// the code in Delphi, in its order.
#[test]
fn a_list_in_the_middle_of_a_change_shows_what_memory_has() {
    for class in [GENERIC, PLAIN] {
        let open = || {
            let shop = Shop::open(class);
            let items = [shop.items[0], shop.items[1]];
            (shop, items)
        };
        // Add writes the element first, then counts it.
        let (mut shop, [a, b]) = open();
        shop.heap.memory.put_word(shop.array + 8, a);
        assert_eq!(shop.show().0, [a, b]);
        shop.set_count(3);
        assert_eq!(shop.show().0, [a, b, a]);
        // Insert moves the others first, so one is there twice for a moment.
        let (mut shop, [a, b]) = open();
        shop.heap.memory.put_word(shop.array + 8, b);
        shop.heap.memory.put_word(shop.array + 4, a);
        assert_eq!(shop.show().0, [a, a]);
        // Delete counts down first and moves the others then.
        let (mut shop, [a, _]) = open();
        shop.set_count(1);
        assert_eq!(shop.show().0, [a]);
        // A longer array is somewhere else, and the list still has the old address.
        let (mut shop, [a, b]) = open();
        let old = shop.array;
        shop.heap.free(old - 8);
        assert_eq!(shop.refuse(), Reason::FreedElements);
        let elements: Vec<_> = [a, b, 0, 0, 0, 0, 0, 0]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let new = shop.heap.allocate(8 + 32) + 8;
        shop.heap.memory.put_array(new, 1, 8, &elements);
        shop.heap.memory.put_word(shop.list + 4, new);
        assert_eq!(shop.show(), (vec![a, b], 2, Life::Allocated));
    }
}

#[test]
fn a_list_never_has_more_elements_than_its_array() {
    for class in [GENERIC, PLAIN] {
        let mut shop = Shop::open(class);
        shop.set_count(CAPACITY + 1);
        assert_eq!(shop.refuse(), Reason::ImpossibleCount);
        shop.set_count(u32::MAX);
        assert_eq!(shop.refuse(), Reason::ImpossibleCount);
        shop.set_count(CAPACITY - 1);
        assert_eq!(shop.show().1, CAPACITY - 1);
        shop.set_count(0);
        assert_eq!(shop.show(), (vec![], 0, Life::Allocated));
        // A new list has no array.
        shop.heap.memory.put_word(shop.list + 4, 0);
        assert_eq!(shop.show(), (vec![], 0, Life::Allocated));
        shop.set_count(1);
        assert_eq!(shop.refuse(), Reason::ImpossibleCount);
    }
}

#[test]
fn every_part_of_a_list_has_its_own_life() {
    let mut shop = Shop::open(GENERIC);
    shop.heap.free(shop.items[1]);
    shop.heap.memory.put_word(shop.items[1], ITEM);
    assert_eq!(shop.show(), (shop.items.clone(), 2, Life::Allocated));
    let price = shop.walk(&[Step::Element("1"), Step::Field("FPrice")]);
    assert_eq!(price.unwrap().1, Life::Freed);

    let mut shop = Shop::open(GENERIC);
    shop.heap.free(shop.array - 8);
    assert_eq!(shop.refuse(), Reason::FreedElements);
    let element = shop.walk(&[Step::Element("0")]).unwrap_err().why;
    let PathError::NoArray { value, .. } = element else {
        panic!("{element:?}");
    };
    assert_eq!(*value, Value::Unknown(Reason::FreedElements));

    // Delphi counts references down first.
    let mut shop = Shop::open(GENERIC);
    shop.heap.memory.put_word(shop.array - 8, 0);
    assert_eq!(shop.refuse(), Reason::FreedElements);

    let mut shop = Shop::open(GENERIC);
    shop.heap.free(shop.list);
    shop.heap.memory.put_word(shop.list, GENERIC);
    assert_eq!(shop.show().2, Life::Freed);
    let element = shop.walk(&[Step::Element("0")]).unwrap();
    assert_eq!(element.1, Life::Freed);
    let behind = shop.walk(&[Step::Element("2")]).unwrap_err();
    assert_eq!(behind.reached, Life::Freed);
}

#[test]
fn other_elements_are_only_counted() {
    let strange = |change: &dyn Fn(&mut MemoryPieces)| {
        let mut shop = Shop::open(GENERIC);
        change(&mut shop.heap.memory);
        let element = shop.walk(&[Step::Element("0")]);
        match shop.ask(|program, place| program.show(place)) {
            Value::List { count, strange, .. } => (count, strange, element.is_ok()),
            other => panic!("{other:?}"),
        }
    };
    let number = [&[1, 7][..], b"Integer"].concat();
    let numbers = strange(&|m| m.put(ITEM + 0x140, &number));
    assert_eq!(numbers, (2, Some("Integer".to_owned()), false));
    let unknown = strange(&|m| m.put_word(ARRAY_TYPE + 0x40, 0));
    assert_eq!(unknown, (2, Some(String::new()), false));
    // A class without debug information is still an object.
    let foreign = strange(&|m| m.put(ITEM + 0x142, b"TElse"));
    assert_eq!(foreign, (2, None, true));
}

#[test]
fn a_plain_list_may_hold_anything() {
    let mut shop = Shop::open(PLAIN);
    shop.heap.memory.put_word(shop.array, 0x1234);
    let first = shop.walk(&[Step::Element("0")]).unwrap().0;
    assert_eq!(first, Value::Pointer(Address(0x1234)));
    assert_eq!(shop.show().0, [0x1234, shop.items[1]]);
}

#[test]
fn an_unknown_class_with_the_name_of_a_list_is_an_object() {
    let is_object = |unit, name, size| {
        let mut shop = Shop::open(GENERIC);
        shop.heap.memory.put_class(GENERIC, unit, name, size, 0);
        let value = shop.ask(|program, place| program.show(place));
        matches!(value, Value::Object { .. })
    };
    assert!(!is_object(UNIT, "TList<System.Integer>", 32));
    assert!(is_object(UNIT, "TList<System.Integer>", 36), "other size");
    assert!(is_object("Shop", "TList<Shop.TItem>", 32), "other unit");
    assert!(is_object(UNIT, "TList<Shop.TItem>.TEnumerator", 32));
    assert!(is_object(UNIT, "TStack<Shop.TItem>", 32));
}

#[test]
fn the_program_tells_dates_from_numbers() {
    let mut info = DebugInfo::new("Shop.pas");
    let names = ["FTotal", "FAdded", "FDay", "FHour", "FMoved", "FOwn"];
    let offsets = (8_u16..).step_by(8);
    let fields: Vec<_> = names
        .iter()
        .zip(offsets)
        .map(|(name, offset)| (*name, offset, DOUBLE))
        .collect();
    let ty = info.class_with("@Shop@TSale", None, 56, &fields);
    info.line(1, 0, 1);
    let symbols = Symbols::read(info.build_exe()).unwrap();
    let mut memory = MemoryPieces::default();
    memory.put_class(ITEM, "Shop", "TSale", 60, 0);
    let types = [
        ("FTotal", 8, "Double"),
        ("FAdded", 16, "TDateTime"),
        ("FDay", 24, "TDate"),
        ("FHour", 32, "TTime"),
        // Another place than the debug information says.
        ("FMoved", 41, "TDateTime"),
        ("FOwn", 48, "TOwnDate"),
    ];
    memory.put_field_types(ITEM, FIELD_TYPES, &types);
    memory.put_word(VARIABLE, 0x200);
    memory.put_word(0x200, ITEM);
    for (_, offset, _) in fields {
        memory.put(0x200 + u32::from(offset), &45_000.5_f64.to_le_bytes());
    }
    let ask = |memory: &MemoryPieces| {
        let program = Program {
            memory: &Pieces(memory),
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        let place = Place::new(Address(VARIABLE), TypeId(ty));
        let listed = program.list_fields(place, 0, 100).unwrap().shown;
        let listed: Vec<_> = listed.into_iter().map(|field| field.value).collect();
        let walked = names.map(|name| {
            let found = program.walk(place, "Sale", &[Step::Field(name)]).unwrap();
            program.show(found.place)
        });
        assert_eq!(listed, walked);
        listed
    };
    let number = 45_000.5;
    let declared = |as_type| Value::Declared { number, as_type };
    let expected = [
        declared(Declared::Number),
        declared(Declared::DateTime),
        declared(Declared::Date),
        declared(Declared::Time),
        Value::Double(number),
        Value::Double(number),
    ];
    assert_eq!(ask(&memory), expected);
    // Built without the table, and with nonsense instead of it.
    memory.put_word(ITEM - 68, 0);
    assert_eq!(ask(&memory), vec![Value::Double(number); 6]);
    memory.put_word(ITEM - 68, 0x9000);
    assert_eq!(ask(&memory), vec![Value::Double(number); 6]);
}
