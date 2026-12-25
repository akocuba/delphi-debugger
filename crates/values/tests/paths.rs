//! Goes through objects and reads texts from memory put together by the tests.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DebugInfo, DelphiHeap, INTEGER, METHOD, MemoryPieces};
use symbols::{Member, Symbols, TypeId};
use values::{
    Address, Doubt, Found, Life, Memory, Miss, Part, PathError, Place, Program, Reason, Step, Text,
    Unreadable, Value, ValueSource,
};

struct Pieces(MemoryPieces);

impl Memory for Pieces {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        let data = self.0.get(at.0, into.len()).ok_or(Unreadable(at))?;
        into.copy_from_slice(&data);
        Ok(())
    }

    fn find_end(&self, at: Address) -> Result<Address, Unreadable> {
        Err(Unreadable(at))
    }
}

/// Classes lie in the program file, a variable is at `ITEM`.
const ITEM: u32 = 0x100;
const ROOT: u32 = 0x1400;
const GOODS: u32 = 0x1c00;
const DISCOUNT: u32 = 0x1800;
/// Kinds of members that are no types.
const PROPERTY: u32 = METHOD - 1;
const NOTHING: u32 = METHOD - 2;

/// `TRoot`, then `TItem = class(TRoot)`, then `TDiscount = class(TItem)`.
struct Shop {
    symbols: Symbols,
    memory: MemoryPieces,
    item: u32,
    discount: u32,
    text: u32,
}

impl Shop {
    fn open(prefix: &str) -> Self {
        Self::describe(prefix, |_| ())
    }

    fn describe(prefix: &str, more: impl FnOnce(&mut DebugInfo)) -> Self {
        let mut info = DebugInfo::new("Shop.pas");
        let text = info.text();
        let property = info.property(CURRENCY);
        let name = |class: &str| format!("{prefix}{class}");
        let root = info.class(&name("TRoot"));
        let fields = [
            ("FName", 4, text),
            ("FPrice", 8, CURRENCY),
            ("Price", 0, property),
            ("FNext", 16, 0),
            ("FTag", 20, INTEGER),
        ];
        let item = info.class_with(&name("TItem"), Some(root), 24, &fields);
        let fields = [("FPercent", 24, INTEGER), ("FTag", 28, INTEGER)];
        let discount = info.class_with(&name("TDiscount"), Some(item), 32, &fields);
        more(&mut info);
        info.line(1, 0, 1);
        let exe = info.build_exe();

        let mut memory = MemoryPieces::default();
        memory.put_class(ROOT, "Shop", "TRoot", 8, 0);
        memory.put_class(GOODS, "Shop", "TItem", 28, ROOT);
        memory.put_class(DISCOUNT, "Shop", "TDiscount", 36, GOODS);
        Self {
            symbols: Symbols::read(exe).unwrap(),
            memory,
            item,
            discount,
            text,
        }
    }

    /// An object with price 8.5, percent 10, tags 1 and 2.
    fn put(&mut self, at: u32) {
        self.memory.put_word(at, DISCOUNT);
        self.memory.put_word(at + 4, 0);
        self.memory.put(at + 8, &85_000_i64.to_le_bytes());
        for (distance, value) in [(16, 0), (20, 1), (24, 10), (28, 2)] {
            self.memory.put_word(at + distance, value);
        }
    }

    fn ask<T>(&self, question: impl FnOnce(&Program) -> T) -> T {
        question(&Program {
            memory: &Pieces(self.memory.clone()),
            symbols: &self.symbols,
            base: Address(0),
            frame: None,
        })
    }

    fn walk(&self, ty: u32, path: &str) -> Result<(Found, Value), Miss> {
        let fields: Vec<_> = path.split('.').map(Step::Field).collect();
        self.ask(|program| {
            let found = program.walk(place(ty), "Item", &fields)?;
            let value = program.show(found.place);
            Ok((found, value))
        })
    }

    fn value(&self, path: &str) -> Value {
        self.walk(self.item, path).unwrap().1
    }
}

fn place(ty: u32) -> Place {
    Place::new(Address(ITEM), TypeId(ty))
}

#[test]
fn walks_through_fields_of_the_actual_class() {
    for prefix in ["@Shop@", ""] {
        let mut shop = Shop::open(prefix);
        shop.put(0x5000);
        shop.put(0x6000);
        shop.memory.put_word(ITEM, 0x5000);
        shop.memory.put_word(0x5010, 0x6000);
        shop.memory.put_word(0x6018, 25);
        assert_eq!(shop.value("FPrice"), Value::Currency(85_000));
        // The variable is of the class `TItem`, which has no percent.
        assert_eq!(shop.value("FPercent"), Value::Integer(10));
        assert_eq!(shop.value("FNext.FPercent"), Value::Integer(25));
        assert_eq!(shop.value("FNext.FNext"), Value::Nil);
        let (found, _) = shop.walk(shop.item, "fnext.fprice").unwrap();
        assert_eq!(found.path, "Item.FNext.FPrice");
        assert_eq!((found.reached, found.doubts), (Life::Unconfirmed, vec![]));
    }
}

#[test]
fn takes_the_field_that_the_declared_class_sees() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    for (ty, value, other) in [(shop.item, 1, "TDiscount"), (shop.discount, 2, "TItem")] {
        let (found, shown) = shop.walk(ty, "FTag").unwrap();
        assert_eq!(shown, Value::Integer(value));
        assert_eq!(found.doubts, [same_name("Item.FTag", other, true)]);
    }
}

fn same_name(path: &str, class: &str, is_certain: bool) -> Doubt {
    Doubt::SameField {
        path: path.to_owned(),
        class: class.to_owned(),
        is_certain,
    }
}

#[test]
fn a_class_without_known_fields_may_have_the_field() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    shop.memory.put_word(0x5010, 0x5000);
    // Then nobody knows the fields of `TDiscount`.
    shop.memory.put_word(DISCOUNT - 52, 40);
    let list_doubts = |ty, path| shop.walk(ty, path).unwrap().0.doubts;
    let doubt = |path| same_name(path, "TDiscount", false);
    assert_eq!(list_doubts(shop.discount, "FTag"), [doubt("Item.FTag")]);
    // The variable is a `TItem`, which has the field.
    assert_eq!(list_doubts(shop.item, "FTag"), []);
    // The type of `FNext` tells nothing about its class. A doubt stays on the way.
    let both = [doubt("Item.FNext"), doubt("Item.FNext.FTag")];
    let found = list_doubts(shop.discount, "FNext.FTag");
    assert_eq!(found[..1], both[..1]);
}

/// `TItem` has no percent, so the source cannot mean one without a cast.
#[test]
fn a_field_below_the_declared_class_may_be_hidden_too() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    let list_doubts = |shop: &Shop| shop.walk(shop.item, "FPercent").unwrap().0.doubts;
    assert_eq!(list_doubts(&shop), []);
    // Its own class has no debug information.
    const PLUGIN: u32 = 0x2400;
    shop.memory
        .put_class(PLUGIN, "Plugin", "TSale", 40, DISCOUNT);
    shop.memory.put_word(0x5000, PLUGIN);
    let expected = [same_name("Item.FPercent", "TSale", false)];
    assert_eq!(list_doubts(&shop), expected);
}

/// Without the unit a class of a library may share the name and the size.
#[test]
fn an_object_of_any_class_needs_a_proof_of_its_unit() {
    let open = |is_listed: bool| {
        let mut info = DebugInfo::new("Shop.pas");
        info.unit("Shop");
        let root = info.class("TObject");
        let item = info.class_with("TItem", Some(root), 8, &[("FId", 4, INTEGER)]);
        if is_listed {
            info.type_of_unit("TItem", item);
        }
        info.line(1, 0, 1);
        (Symbols::read(info.build_exe()).unwrap(), root, item)
    };
    for (is_listed, unit, declared_as_item, is_known) in [
        (true, "Shop", false, true),
        (true, "Other", false, false),
        (true, "Other", true, false),
        (false, "Shop", false, false),
        (false, "Shop", true, true),
    ] {
        let (symbols, root, item) = open(is_listed);
        let mut memory = MemoryPieces::default();
        memory.put_class(ROOT, "System", "TObject", 8, 0);
        memory.put_class(GOODS, unit, "TItem", 12, ROOT);
        memory.put_word(ITEM, 0x5000);
        memory.put_word(0x5000, GOODS);
        memory.put_word(0x5004, 7);
        let program = Program {
            memory: &Pieces(memory),
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        let ty = if declared_as_item { item } else { root };
        let found = program.walk(place(ty), "Sender", &[Step::Field("FId")]);
        let case = (is_listed, unit, declared_as_item);
        assert_eq!(found.is_ok(), is_known, "{case:?}");
    }
}

/// The word before the address is a field of the object, here its number of
/// references. For the memory manager 1 would mean a free block.
#[test]
fn an_interface_is_never_called_freed() {
    let mut info = DebugInfo::new("Shop.pas");
    let service = info.class("IInterface");
    info.line(1, 0, 1);
    let symbols = Symbols::read(info.build_exe()).unwrap();
    let show = |at: u32| {
        let mut memory = MemoryPieces::default();
        memory.put_word(ITEM, at);
        memory.put_word(0x5004, 1);
        memory.put_word(0x5008, 0x300);
        let program = Program {
            memory: &Pieces(memory),
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        program.show(place(service))
    };
    let unknown = Reason::Interface(Address(0x5008));
    assert_eq!(show(0x5008), Value::Unknown(unknown));
    assert_eq!(show(0), Value::Nil);
}

#[test]
fn says_why_a_path_ends() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    let missing = |path| match shop.walk(shop.item, path).map_err(|miss| miss.why) {
        Err(PathError::NoField(missing)) => *missing,
        other => panic!("{other:?}"),
    };
    let price = missing("price");
    assert_eq!(price.member, Some(Member::Property));
    assert_eq!(price.similar.as_deref(), Some("FPrice"));
    assert_eq!((&*price.class, price.unknown.len()), ("TDiscount", 0));
    let other = missing("Nothing");
    assert_eq!((other.member, other.similar), (None, None));

    let stopped = |path| match shop.walk(shop.item, path).map_err(|miss| miss.why) {
        Err(PathError::NoObject { before, value, .. }) => (before, *value),
        other => panic!("{other:?}"),
    };
    let nil = stopped("FNext.FPrice");
    assert_eq!(nil, ("Item.FNext".to_owned(), Value::Nil));
    let number = stopped("FPrice.Value");
    let price = Value::Currency(85_000);
    assert_eq!(number, ("Item.FPrice".to_owned(), price));
}

/// A wrong class would give wrong values that look right.
#[test]
fn fields_of_another_class_are_not_taken() {
    let unknown = |shop: &Shop| match shop.walk(shop.item, "FPercent").map_err(|miss| miss.why) {
        Err(PathError::NoField(missing)) => missing.unknown,
        other => panic!("{other:?}"),
    };
    let open = |prefix: &str| {
        let mut shop = Shop::open(prefix);
        shop.put(0x5000);
        shop.memory.put_word(ITEM, 0x5000);
        shop
    };
    for prefix in ["@Shop@", ""] {
        // The size in memory is not the size in the debug information.
        let mut shop = open(prefix);
        shop.memory.put_word(DISCOUNT - 52, 40);
        assert_eq!(unknown(&shop), ["TDiscount"]);
        // Its ancestor is still known.
        assert_eq!(shop.value("FPrice"), Value::Currency(85_000));
        // A class without debug information.
        let mut shop = open(prefix);
        shop.memory.put_class(DISCOUNT, "Shop", "TOther", 36, GOODS);
        assert_eq!(unknown(&shop), ["TOther"]);
        assert_eq!(shop.value("FPrice"), Value::Currency(85_000));
    }
    // The same name in another unit.
    let mut shop = open("@Shop@");
    shop.memory
        .put_class(DISCOUNT, "Other", "TDiscount", 36, GOODS);
    assert_eq!(unknown(&shop), ["TDiscount"]);

    // Two classes with one name, no units and different fields.
    for (field, is_known) in [("FPercent", true), ("FOther", false)] {
        let mut shop = Shop::describe("", |info| {
            // Types are numbered in order, so this is `TItem` of the shop.
            let item = 0x1000 + 7;
            let fields = [(field, 24, INTEGER), ("FTag", 28, INTEGER)];
            info.class_with("TDiscount", Some(item), 32, &fields);
        });
        shop.put(0x5000);
        shop.memory.put_word(ITEM, 0x5000);
        assert_eq!(
            shop.walk(shop.item, "FPercent").is_ok(),
            is_known,
            "{field}"
        );
    }
    // Without units a stranger with the same name does not count.
    let mut shop = Shop::describe("", |info| {
        info.class_with("TDiscount", None, 32, &[("FStrange", 24, INTEGER)]);
    });
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    assert_eq!(shop.value("FPercent"), Value::Integer(10));
}

#[test]
fn a_loop_of_classes_ends() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    shop.memory.put_class(ROOT, "Shop", "TRoot", 8, DISCOUNT);
    assert!(shop.walk(shop.item, "Nothing").is_err());
}

#[test]
fn lists_fields_in_parts() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x5000);
    shop.memory.put_word(ITEM, 0x5000);
    let list = |from, most| shop.ask(|program| program.list_fields(place(shop.item), from, most));
    let all = list(0, 100).unwrap();
    let names: Vec<_> = all.shown.iter().map(|f| (&*f.class, &*f.name)).collect();
    let expected = [
        ("TDiscount", "FPercent"),
        ("TDiscount", "FTag"),
        ("TItem", "FName"),
        ("TItem", "FPrice"),
        ("TItem", "FNext"),
        ("TItem", "FTag"),
    ];
    assert_eq!(names, expected);
    let count = |class: &str, count| (class.to_owned(), Some(count));
    let classes = [count("TDiscount", 2), count("TItem", 4), count("TRoot", 0)];
    assert_eq!(all.classes, classes);
    assert_eq!(all.count(), 6);
    let part = list(1, 3).unwrap();
    assert_eq!((part.from, part.count()), (1, 6));
    assert_eq!(part.shown, all.shown[1..4]);
    assert!(list(6, 3).unwrap().shown.is_empty());
}

#[test]
fn a_value_is_as_doubtful_as_the_way_to_it() {
    let mut shop = Shop::open("@Shop@");
    let mut heap = DelphiHeap::default();
    let blocks = [heap.allocate(36), heap.allocate(36), heap.allocate(36)];
    heap.free(blocks[1]);
    shop.memory.put_pieces(&heap.memory);
    // The word before the block belongs to the manager.
    for block in blocks {
        shop.put(block);
    }
    shop.memory.put_word(ITEM, blocks[0]);
    shop.memory.put_word(blocks[0] + 16, blocks[1]);
    shop.memory.put_word(blocks[1] + 16, blocks[2]);
    let reached = |path| shop.walk(shop.item, path).unwrap().0.reached;
    assert_eq!(reached("FPrice"), Life::Allocated);
    assert_eq!(reached("FNext"), Life::Allocated);
    assert_eq!(reached("FNext.FPrice"), Life::Freed);
    // The last object is alive, but only a freed one leads to it.
    assert_eq!(reached("FNext.FNext.FPrice"), Life::Freed);
    // Why there is no value is read from the same memory.
    let missed = |path| shop.walk(shop.item, path).unwrap_err().reached;
    assert_eq!(missed("Nothing"), Life::Allocated);
    assert_eq!(missed("FNext.Nothing"), Life::Freed);
    assert_eq!(missed("FNext.FNext.FNext.FPrice"), Life::Freed);
    let path = [Step::Field("FNext"), Step::Element("0")];
    let element = shop.ask(|program| program.walk(place(shop.item), "Item", &path));
    assert_eq!(element.unwrap_err().reached, Life::Freed);
}

/// `FWidth` keeps the width without a margin, `GetWidth` computes it.
#[test]
fn a_property_says_where_its_value_comes_from() {
    const WIDEST: u32 = 0x4000;
    let mut info = DebugInfo::new("Shop.pas");
    let members = [
        (
            "Width",
            0,
            info.property_by(CURRENCY, "@Shapes@TBase@GetWidth"),
        ),
        ("Alias", 0, info.property_of(CURRENCY, 8)),
        // Another type, so this is not the field but something else that begins there.
        ("Part", 0, info.property_of(INTEGER, 8)),
        ("Behind", 0, info.property_of(CURRENCY, 0x500)),
        ("Lost", 0, info.property(CURRENCY)),
        ("FWidth", 8, CURRENCY),
        ("GetWidth", 0, METHOD),
    ];
    let base = info.class_with("@Shapes@TBase", None, 16, &members);
    let members = [
        ("Outer", 0, info.property_by(CURRENCY, "TBase@getwidth")),
        ("Kept", 0, info.property_of(CURRENCY, 8)),
        (
            "Foreign",
            0,
            info.property_by(CURRENCY, "%TBox__1$p10Shop@TItem%@Unlisted"),
        ),
    ];
    let middle = info.class_with("@Shapes@TMiddle", Some(base), 20, &members);
    let members = [("GetWidth", 0, METHOD)];
    let last = info.class_with("@Shapes@TLast", Some(middle), 24, &members);
    // It has a field and a method with the names from `TBase`.
    let members = [("FWidth", 24, CURRENCY), ("GetWidth", 0, METHOD)];
    let widest = info.class_with("@Shapes@TWidest", Some(last), 32, &members);
    info.line(1, 0, 1);
    let symbols = Symbols::read(info.build_exe()).unwrap();
    let mut memory = MemoryPieces::default();
    memory.put_class(ROOT, "Shapes", "TBase", 20, 0);
    memory.put_class(GOODS, "Shapes", "TMiddle", 24, ROOT);
    memory.put_class(DISCOUNT, "Shapes", "TLast", 28, GOODS);
    memory.put_class(WIDEST, "Shapes", "TWidest", 36, DISCOUNT);
    memory.put_word(ITEM, 0x5000);
    let mut pieces = Pieces(memory);
    let mut ask_declared = |declared, class, name: &str| {
        pieces.0.put_word(0x5000, class);
        let program = Program {
            memory: &pieces,
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        let found = program.walk(place(declared), "Item", &[Step::Field(name)]);
        match found.map_err(|miss| miss.why) {
            Err(PathError::NoField(missing)) => {
                assert_eq!(missing.member, Some(Member::Property), "{name}");
                missing.source
            }
            other => panic!("{other:?}"),
        }
    };
    let path = |hidden: Option<(&str, &str)>| {
        hidden.map(|(own, other)| (own.to_owned(), other.to_owned()))
    };
    let hidden = ValueSource::Field {
        name: "FWidth".to_owned(),
        hidden: path(Some(("TBase", "TWidest"))),
    };
    assert_eq!(ask_declared(widest, WIDEST, "Alias"), Some(hidden));
    let mut ask = |class, name: &str| ask_declared(middle, class, name);
    let method = |name: &str, class: Option<&str>, replaced_in: &[&str]| {
        Some(ValueSource::Method {
            name: name.to_owned(),
            class: class.map(str::to_owned),
            replaced_in: replaced_in.iter().map(|own| (*own).to_owned()).collect(),
        })
    };
    let field = |hidden: Option<(&str, &str)>| {
        Some(ValueSource::Field {
            name: "FWidth".to_owned(),
            hidden: path(hidden),
        })
    };
    let base = Some("TBase");
    assert_eq!(ask(GOODS, "width"), method("GetWidth", base, &[]));
    assert_eq!(ask(GOODS, "Outer"), method("getwidth", base, &[]));
    // The class of the object has a method of this name too.
    let replaced = method("GetWidth", base, &["TLast"]);
    assert_eq!(ask(DISCOUNT, "Width"), replaced);
    // Both may replace it, and only the program knows which one does.
    let replaced = method("GetWidth", base, &["TWidest", "TLast"]);
    assert_eq!(ask(WIDEST, "Width"), replaced);
    // The variable is a `TMiddle`, which sees only the field of `TBase`.
    assert_eq!(ask(WIDEST, "Alias"), field(None));
    assert_eq!(ask(GOODS, "Foreign"), method("Unlisted", None, &[]));
    assert_eq!(ask(GOODS, "Alias"), field(None));
    assert_eq!(ask(GOODS, "Kept"), field(None));
    for name in ["Part", "Behind", "Lost"] {
        assert_eq!(ask(GOODS, name), None, "{name}");
    }
}

/// A property of a record that is only written has the same zero as one that reads
/// the first field.
#[test]
fn nothing_proves_that_a_property_reads_the_first_field_of_a_record() {
    let mut info = DebugInfo::new("Shapes.pas");
    let members = [
        ("Low", 0, INTEGER),
        ("High", 4, INTEGER),
        ("First", 0, info.property_of(INTEGER, 0)),
        ("Second", 0, info.property_of(INTEGER, 4)),
    ];
    let record = info.record_with("@Shapes@TPair", 8, &members);
    info.line(1, 0, 1);
    let symbols = Symbols::read(info.build_exe()).unwrap();
    let program = Program {
        memory: &Pieces(MemoryPieces::default()),
        symbols: &symbols,
        base: Address(0),
        frame: None,
    };
    let ask = |name| match program.walk(place(record), "Item", &[Step::Field(name)]) {
        Err(Miss {
            why: PathError::NoField(missing),
            ..
        }) => missing.source,
        other => panic!("{other:?}"),
    };
    assert_eq!(ask("First"), None);
    let second = ValueSource::Field {
        name: "High".to_owned(),
        hidden: None,
    };
    assert_eq!(ask("Second"), Some(second));
}

/// Every class has its own meaning of `Tag`: a field, a property or a method.
#[test]
fn a_property_or_a_method_hides_a_field_of_an_ancestor() {
    const FIELD: u32 = INTEGER;
    let ask = |kinds: [u32; 3], declared: usize| {
        let mut info = DebugInfo::new("Shop.pas");
        let property = info.property(INTEGER);
        let mut classes: Vec<u32> = Vec::new();
        for (kind, (name, size)) in kinds.into_iter().zip([("TA", 8), ("TB", 12), ("TC", 16)]) {
            let ty = if kind == PROPERTY { property } else { kind };
            let fields = [("Tag", size - 4, ty)];
            let fields = if kind == NOTHING { &[][..] } else { &fields };
            let parent = classes.last().copied();
            classes.push(info.class_with(&format!("@Shop@{name}"), parent, size.into(), fields));
        }
        info.line(1, 0, 1);
        let symbols = Symbols::read(info.build_exe()).unwrap();
        let mut memory = MemoryPieces::default();
        memory.put_class(ROOT, "Shop", "TA", 12, 0);
        memory.put_class(GOODS, "Shop", "TB", 16, ROOT);
        memory.put_class(DISCOUNT, "Shop", "TC", 20, GOODS);
        for (at, word) in [(ITEM, 0x5000), (0x5000, DISCOUNT), (0x5004, 1)] {
            memory.put_word(at, word);
        }
        memory.put_word(0x5008, 2);
        memory.put_word(0x500c, 3);
        let program = Program {
            memory: &Pieces(memory),
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        let found = program.walk(place(classes[declared]), "Item", &[Step::Field("tag")]);
        let found = found.map_err(|miss| miss.why)?;
        let hidden = found.doubts.into_iter().filter_map(|doubt| match doubt {
            Doubt::Hidden { class, member, .. } => Some((class, member)),
            _ => None,
        });
        Ok::<_, PathError>((program.show(found.place), hidden.collect::<Vec<_>>()))
    };
    let hidden =
        |value, class: &str, member| Ok((Value::Integer(value), vec![(class.to_owned(), member)]));
    let plain = |value| Ok((Value::Integer(value), Vec::new()));
    let (property, method) = (Member::Property, Member::Method);
    assert_eq!(
        ask([FIELD, PROPERTY, NOTHING], 2),
        hidden(1, "TB", property)
    );
    assert_eq!(ask([FIELD, NOTHING, METHOD], 2), hidden(1, "TC", method));
    // The closest one decides.
    assert_eq!(ask([FIELD, METHOD, PROPERTY], 2), hidden(1, "TC", property));
    assert_eq!(ask([FIELD, METHOD, PROPERTY], 1), hidden(1, "TB", method));
    // The declared class does not see what its descendants add.
    assert_eq!(ask([FIELD, PROPERTY, NOTHING], 0), plain(1));
    assert_eq!(ask([PROPERTY, FIELD, NOTHING], 1), plain(2));
    // It sees the property, only the value has the field.
    assert_eq!(
        ask([PROPERTY, FIELD, NOTHING], 0),
        hidden(2, "TA", property)
    );
    let missing = ask([METHOD, NOTHING, NOTHING], 2);
    let Err(PathError::NoField(missing)) = missing else {
        panic!("{missing:?}");
    };
    assert_eq!(missing.member, Some(method));
}

#[test]
fn follows_var_parameters() {
    let mut info = DebugInfo::new("Shop.pas");
    let number = info.reference(INTEGER);
    let twice = info.reference(number);
    let itself = info.reference(0x1002);
    info.line(1, 0, 1);
    let exe = info.build_exe();
    let symbols = Symbols::read(exe).unwrap();
    let mut memory = MemoryPieces::default();
    memory.put_word(ITEM, 0x200);
    memory.put_word(0x200, 0x300);
    memory.put_word(0x300, 0x300);
    let show = |ty| {
        let program = Program {
            memory: &Pieces(memory.clone()),
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        program.show(place(ty))
    };
    assert_eq!(show(number), Value::Integer(0x300));
    assert_eq!(show(twice), Value::Integer(0x300));
    let endless = Value::Unknown(Reason::UnsupportedType(TypeId(itself)));
    assert_eq!(show(itself), endless);
}

fn show_text(shop: &Shop, from: u32, most: u32) -> Value {
    let part = Part {
        from,
        characters: most,
        ..Part::BRIEF
    };
    shop.ask(|program| program.show_part(place(shop.text), part))
}

fn text(units: &str, from: u32, length: u32, life: Life) -> Value {
    Value::Text(Text {
        units: units.encode_utf16().collect(),
        code_page: None,
        read: u32::try_from(units.chars().count()).unwrap(),
        from,
        length,
        life,
    })
}

#[test]
fn reads_texts_in_parts() {
    let mut shop = Shop::open("");
    shop.memory.put_word(ITEM, 0);
    assert_eq!(show_text(&shop, 0, 9), text("", 0, 0, Life::Allocated));
    // A constant lies in the program file.
    shop.memory.put_word(ITEM, 0x210);
    shop.memory.put_text(0x210, -1, "Zażółć");
    assert_eq!(
        show_text(&shop, 0, 6),
        text("Zażółć", 0, 6, Life::Allocated)
    );
    assert_eq!(show_text(&shop, 0, 2), text("Za", 0, 6, Life::Allocated));
    assert_eq!(show_text(&shop, 4, 9), text("łć", 4, 6, Life::Allocated));
    assert_eq!(show_text(&shop, 6, 9), text("", 6, 6, Life::Allocated));
    assert_eq!(
        show_text(&shop, u32::MAX, 9),
        text("", u32::MAX, 6, Life::Allocated)
    );
}

#[test]
fn a_text_that_makes_no_sense_is_unknown() {
    const AT: u32 = 0x7010;
    let show = |change: &dyn Fn(&mut MemoryPieces)| {
        let mut shop = Shop::open("");
        shop.memory.put_word(ITEM, AT);
        shop.memory.put_text(AT, 1, "coffee");
        change(&mut shop.memory);
        show_text(&shop, 0, 200)
    };
    let unknown = Value::Unknown(Reason::NotText(Address(AT)));
    assert_eq!(show(&|_| ()), text("coffee", 0, 6, Life::Unconfirmed));
    assert_eq!(
        show(&|m| m.put(AT - 12, &[0xe2, 0x04])),
        unknown,
        "encoding"
    );
    assert_eq!(
        show(&|m| m.put(AT - 10, &[1])),
        unknown,
        "size of characters"
    );
    assert_eq!(show(&|m| m.put_word(AT - 4, 0)), unknown, "no characters");
    assert_eq!(show(&|m| m.put_word(AT - 4, 5)), unknown, "wrong end");
    assert_eq!(
        show(&|m| m.put_word(AT - 4, u32::MAX)),
        unknown,
        "no memory"
    );
    let small = show(&|m| m.put_word(ITEM, 4));
    assert_eq!(small, Value::Unknown(Reason::NotText(Address(4))));
    // Nobody refers to it any more.
    let freed = show(&|m| m.put_word(AT - 8, 0));
    assert_eq!(freed, text("coffee", 0, 6, Life::Freed));
}

#[test]
fn a_text_lives_as_long_as_its_block() {
    let mut heap = DelphiHeap::default();
    // 12 bytes before the text, 6 characters and the final zero.
    let blocks = [heap.allocate(26), heap.allocate(26)];
    let show = |heap: &DelphiHeap, change: &dyn Fn(&mut MemoryPieces)| {
        let mut shop = Shop::open("");
        shop.memory.put_pieces(&heap.memory);
        shop.memory.put_word(ITEM, blocks[0] + 12);
        shop.memory.put_text(blocks[0] + 12, 1, "coffee");
        change(&mut shop.memory);
        show_text(&shop, 0, 200)
    };
    assert_eq!(show(&heap, &|_| ()), text("coffee", 0, 6, Life::Allocated));
    // Longer than its block.
    let long = show(&heap, &|m| m.put_text(blocks[0] + 12, 1, &"x".repeat(9)));
    let unknown = Reason::NotText(Address(blocks[0] + 12));
    assert_eq!(long, Value::Unknown(unknown));
    heap.free(blocks[0]);
    assert_eq!(show(&heap, &|_| ()), text("coffee", 0, 6, Life::Freed));
    let reused = show(&heap, &|m| m.put_word(blocks[0], 0));
    let freed = Reason::Freed(Address(blocks[0] + 12));
    assert_eq!(reused, Value::Unknown(freed));
}

#[test]
fn a_parent_is_never_larger_than_its_child() {
    let mut shop = Shop::open("@Shop@");
    shop.put(0x200);
    shop.memory.put_word(ITEM, 0x200);
    shop.memory.put_word(0x200, GOODS);
    // Damage: the parent of a smaller class is a larger one with more fields.
    shop.memory.put_word(GOODS - 0x100, DISCOUNT);
    assert!(shop.walk(shop.item, "FPrice").is_ok());
    assert!(shop.walk(shop.item, "FPercent").is_err());
}
