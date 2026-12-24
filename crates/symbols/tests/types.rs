//! Types with parts, and parameters that may be an address.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DebugInfo, INTEGER, METHOD, Procedure};
use symbols::{InClass, Member, Passing, Rva, Shape, Symbols, TypeId};

const BYTE: u32 = 0x20;
const WORD: u32 = 0x73;
const START: u32 = 0x1010;
const FRAME_READY: u32 = START + 6;

fn read(mut info: DebugInfo) -> Symbols {
    info.line(1, 0, 1);
    Symbols::read(info.build_exe()).unwrap()
}

/// Reads one type described by the test.
fn shape(describe: impl FnOnce(&mut DebugInfo) -> u32) -> Shape {
    let mut info = DebugInfo::new("Shop.pas");
    let ty = describe(&mut info);
    read(info).shape(TypeId(ty))
}

#[test]
fn a_range_is_as_large_as_it_says() {
    let integer = |bytes, is_signed| Shape::Integer { bytes, is_signed };
    for (name, base, low, high, bytes, expected) in [
        ("", INTEGER, 0, 13, 1, integer(1, false)),
        ("", INTEGER, -5, 5, 1, integer(1, true)),
        ("", INTEGER, 0, 259, 2, integer(2, false)),
        ("THandle", 0x75, 0, -1, 4, integer(4, false)),
        ("LongBool", INTEGER, -5, 5, 4, Shape::Boolean { bytes: 4 }),
        (
            "@System@ByteBool",
            0x10,
            -5,
            5,
            1,
            Shape::Boolean { bytes: 1 },
        ),
        ("", INTEGER, 0, 13, 3, Shape::Unsupported),
        ("", CURRENCY, 0, 13, 1, Shape::Unsupported),
    ] {
        let found = shape(|info| info.range(name, base, low, high, bytes));
        assert_eq!(found, expected, "{name} {base:x} {low}..{high}");
    }
    let of_range = shape(|info| {
        let handle = info.range("THandle", 0x75, 0, -1, 4);
        info.range("HWND", handle, 0, -1, 4)
    });
    assert_eq!(of_range, integer(4, false));
}

#[test]
fn an_array_starts_where_its_index_does() {
    let low = |describe: &dyn Fn(&mut DebugInfo) -> u32, count: i64| {
        let found = shape(|info| {
            let index = describe(info);
            info.array(INTEGER, index, 4 * count, count)
        });
        match found {
            Shape::Array {
                low,
                count: own,
                stride: 4,
                ..
            } if i64::from(own) == count => Some(low),
            Shape::Unsupported => None,
            other => panic!("{other:?}"),
        }
    };
    let range = |low, high| move |info: &mut DebugInfo| info.range("", INTEGER, low, high, 1);
    assert_eq!(low(&range(2, 4), 3), Some(2));
    assert_eq!(low(&range(-3, 0), 4), Some(-3));
    assert_eq!(low(&range(2, 4), 4), None, "one element too many");
    // `0..127` is written as the type `ShortInt`.
    assert_eq!(low(&|_| 0x10, 128), Some(0));
    assert_eq!(low(&|_| 0x10, 256), Some(-128));
    assert_eq!(low(&|_| 0x72, 0x8000), Some(0));
    assert_eq!(low(&|_| 0x72, 0x1_0000), Some(-0x8000));
    assert_eq!(low(&|_| BYTE, 256), Some(0));
    assert_eq!(low(&|_| 0x30, 2), Some(0));
    assert_eq!(low(&|_| CURRENCY, 2), None);
    let kinds = |values: &'static [(&str, u16)]| {
        move |info: &mut DebugInfo| info.enumeration("TKind", 0x10, values)
    };
    assert_eq!(low(&kinds(&[("knA", 1), ("knB", 2)]), 2), Some(1));
    assert_eq!(low(&kinds(&[("knA", 1), ("knB", 3)]), 2), None);
}

#[test]
fn elements_may_take_more_room_than_their_type_says() {
    let found = shape(|info| {
        let kind = info.enumeration("TKind", 0x10, &[("knA", 0), ("knB", 1)]);
        info.array(kind, kind, 8, 2)
    });
    assert!(matches!(found, Shape::Array { stride: 4, .. }), "{found:?}");
    let uneven = shape(|info| info.array(BYTE, 0x30, 5, 2));
    assert_eq!(uneven, Shape::Unsupported);
    let empty = shape(|info| info.array(BYTE, 0x30, 0, 0));
    assert_eq!(empty, Shape::Unsupported);
}

#[test]
fn tells_arrays_of_unknown_length_apart() {
    let element = TypeId(INTEGER);
    let dynamic = shape(|info| info.dynamic_array(INTEGER));
    assert_eq!(dynamic, Shape::DynamicArray { element });
    let mut info = DebugInfo::new("Shop.pas");
    let open = info.open_array(INTEGER);
    let symbols = read(info);
    let Shape::Reference(target) = symbols.shape(TypeId(open)) else {
        panic!("{:?}", symbols.shape(TypeId(open)));
    };
    assert_eq!(symbols.shape(target), Shape::OpenArray);
}

#[test]
fn reads_names_of_enumerations_and_records() {
    let mut info = DebugInfo::new("Shop.pas");
    let small = info.enumeration("@Shop@TKind", 0x10, &[("knNone", 0), ("knCash", 1)]);
    let large = info.enumeration("TLevel", WORD, &[("lvHigh", 0xa000)]);
    let part = info.range("", small, 1, 1, 1);
    let set = info.set(small, 0, 1);
    let price = info.record_with(
        "@Shop@TPrice",
        16,
        &[("Id", 0, INTEGER), ("Sum", 8, CURRENCY)],
    );
    let symbols = read(info);
    let kind = symbols.enumeration(TypeId(small)).unwrap();
    assert_eq!(kind.name, "TKind");
    let named = |name: &str, number| (name.to_owned(), number);
    assert_eq!(kind.values, [named("knNone", 0), named("knCash", 1)]);
    let level = symbols.enumeration(TypeId(large)).unwrap();
    assert_eq!(level.values, [named("lvHigh", 0xa000)]);
    let enumeration = |ty, bytes| Shape::Enumeration {
        ty: TypeId(ty),
        bytes,
    };
    assert_eq!(symbols.shape(TypeId(small)), enumeration(small, 1));
    assert_eq!(symbols.shape(TypeId(large)), enumeration(large, 2));
    assert_eq!(symbols.shape(TypeId(part)), enumeration(small, 1));
    let expected = Shape::Set {
        element: TypeId(small),
        first_byte: 0,
        bytes: 1,
    };
    assert_eq!(symbols.shape(TypeId(set)), expected);
    assert_eq!(symbols.shape(TypeId(price)), Shape::Record { bytes: 16 });
    assert_eq!(symbols.type_name(TypeId(price)).unwrap(), "TPrice");
    let fields = symbols.class(TypeId(price)).unwrap().fields;
    assert_eq!(fields[1].offset, 8);
    assert_eq!(symbols.skipped_records(), 0);
    // A record is never taken for a class of the same name.
    let found = symbols.find_classes("Shop", "TPrice");
    assert_eq!(found, symbols::FoundClasses::ByName(vec![]));
}

/// How the last of `locals` is passed to a procedure that starts with `code`.
/// The type 1 stands for a record of 24 bytes, 2 for one of 4 bytes, 3 for 8.
fn pass(locals: &[(&str, i32, u32)], parameters: &[u32], code: &[u8]) -> Passing {
    let mut info = DebugInfo::new("Shop.pas");
    let big = info.record_with("TBig", 24, &[("Id", 0, INTEGER)]);
    let small = info.record_with("TSmall", 4, &[("Id", 0, INTEGER)]);
    let pair = info.record_with("TPair", 8, &[("Id", 0, INTEGER)]);
    let resolve = |ty: u32| match ty {
        1 => big,
        2 => small,
        3 => pair,
        ty => ty,
    };
    let parameters: Vec<_> = parameters.iter().map(|ty| resolve(*ty)).collect();
    let ty = info.routine(&parameters);
    let locals: Vec<_> = locals
        .iter()
        .map(|(n, at, ty)| (*n, *at, resolve(*ty)))
        .collect();
    let procedure = Procedure {
        name: "@Shop@Take",
        section: 1,
        distance: START - 0x1000,
        length: 0x60,
        frame_start: FRAME_READY - START,
        frame_end: 0x50,
        locals: &locals,
        registers: &[],
    };
    info.procedure_with_code(&procedure, ty, code);
    let scope = read(info).scope_at(Rva(FRAME_READY)).unwrap();
    scope.locals.last().unwrap().passing
}

const STORE_AT_8: &[u8] = &[0x89, 0x55, 0xf8];
const STORE_AT_32: &[u8] = &[0x89, 0x4d, 0xe0];
const COPY_AT_32: &[u8] = &[0x8d, 0x7d, 0xe0];

#[test]
fn a_record_that_was_copied_is_in_its_place() {
    let locals = [("Item", -4, INTEGER), ("Big", -32, 1)];
    let types = [INTEGER, 1];
    assert_eq!(pass(&locals, &types, COPY_AT_32), Passing::Direct);
    // Later code may write into the copy.
    let both = [COPY_AT_32, STORE_AT_32].concat();
    assert_eq!(pass(&locals, &types, &both), Passing::Direct);
    let far = [0x8d, 0xbd, 0x00, 0xfe, 0xff, 0xff];
    assert_eq!(pass(&[("Big", -512, 1)], &[1], &far), Passing::Direct);
}

#[test]
fn a_record_whose_address_was_stored_is_elsewhere() {
    let locals = [("Item", -4, INTEGER), ("Big", -8, 1)];
    let types = [INTEGER, 1];
    assert_eq!(pass(&locals, &types, STORE_AT_8), Passing::ByAddress);
    // The place alone would not tell: the record would fit there.
    let deep = [("Item", -4, INTEGER), ("Big", -32, 1)];
    assert_eq!(pass(&deep, &types, STORE_AT_32), Passing::ByAddress);
    // Without the instruction there is still no room for a record.
    assert_eq!(pass(&locals, &types, &[]), Passing::ByAddress);
    assert_eq!(pass(&[("Big", -8, 1)], &[1], &[]), Passing::ByAddress);
    let on_stack = [("Tail", 12, INTEGER), ("Big", 8, 1)];
    assert_eq!(pass(&on_stack, &[INTEGER, 1], &[]), Passing::ByAddress);
}

/// Delphi copies 8 bytes with `mov ecx,[eax]`, `mov [ebp-32],ecx` and the same
/// for the second half.
#[test]
fn a_stored_half_of_a_small_record_is_not_its_address() {
    let locals = [("Item", -4, INTEGER), ("Pair", -32, 3)];
    let types = [INTEGER, 3];
    let half = [&[0x8b, 0x08], STORE_AT_32].concat();
    assert_eq!(pass(&locals, &types, &half), Passing::Direct);
    // An address, or a half that was read earlier.
    assert_eq!(pass(&locals, &types, STORE_AT_32), Passing::Unclear);
    for before in [
        [0x8b, 0x10],
        [0x8b, 0x4d],
        [0x8b, 0x0d],
        [0x89, 0x08],
        // `mov ecx,eax` keeps an address.
        [0x8b, 0xc8],
    ] {
        let other = [&before, STORE_AT_32].concat();
        assert_eq!(pass(&locals, &types, &other), Passing::Unclear);
    }
    let no_room = [("Item", -4, INTEGER), ("Next", -28, INTEGER), locals[1]];
    let types = [INTEGER, INTEGER, 3];
    assert_eq!(pass(&no_room, &types, STORE_AT_32), Passing::ByAddress);
}

#[test]
fn the_unit_that_lists_a_class_tells_its_unit() {
    use symbols::FoundClasses::{ByName, InUnit};
    let find = |is_listed: bool, name: &str, unit: &str| {
        let mut info = DebugInfo::new("Shop.pas");
        info.unit("Shop.Goods");
        let class = info.class(name);
        if is_listed {
            info.type_of_unit(name, class);
        }
        let symbols = read(info);
        let is_own = |found: &[TypeId]| {
            // A variable has the type of a pointer to the class.
            let own = found.first().map(|ty| Shape::Class(*ty));
            own == Some(symbols.shape(TypeId(class)))
        };
        match symbols.find_classes(unit, "TItem") {
            InUnit(found) => (true, is_own(&found)),
            ByName(found) => (false, is_own(&found)),
        }
    };
    assert_eq!(find(true, "TItem", "shop.goods"), (true, true));
    assert_eq!(find(true, "TItem", "Other"), (false, false));
    assert_eq!(find(false, "TItem", "Other"), (false, true));
    assert_eq!(find(true, "TItem", ""), (false, true));
    assert_eq!(find(true, "@Shop@Goods@TItem", "Shop.Goods"), (true, true));
}

/// The compiler lists a class made from a generic one wherever it is used.
#[test]
fn the_unit_of_a_generic_class_stays_open() {
    let mut info = DebugInfo::new("Shop.pas");
    info.unit("Shop");
    let class = info.class("%TList__1$i%");
    info.type_of_unit("%TList__1$i%", class);
    let symbols = read(info);
    let find = |unit| symbols.find_classes(unit, "%TList__1$i%");
    assert!(matches!(find("Lists"), symbols::FoundClasses::ByName(found) if found.len() == 1));
    assert!(matches!(find("Shop"), symbols::FoundClasses::ByName(_)));
}

#[test]
fn an_interface_is_no_class() {
    let mut info = DebugInfo::new("Shop.pas");
    let root = info.class("@System@IInterface");
    let own = info.class_with("IService", Some(root), 4, &[]);
    let class = info.class_with("TInterfaced", None, 4, &[]);
    let symbols = read(info);
    for ty in [root, own] {
        assert_eq!(symbols.shape(TypeId(ty)), Shape::Interface);
        assert_eq!(symbols.size(TypeId(ty)), Some(4));
    }
    assert!(matches!(symbols.shape(TypeId(class)), Shape::Class(_)));
}

#[test]
fn a_procedure_knows_that_it_is_inside_another_one() {
    let own = Procedure {
        name: "Inner",
        section: 1,
        distance: START - 0x1000,
        length: 0x60,
        frame_start: FRAME_READY - START,
        frame_end: 0x50,
        locals: &[],
        registers: &[],
    };
    let start = |distance| Procedure {
        distance: START - 0x1000 + distance,
        ..own
    };
    let mut info = DebugInfo::new("Shop.pas");
    let outer = info.procedure(&start(0));
    let inner = info.nested_procedure(&start(0x60), outer);
    info.nested_procedure(&start(0xc0), inner);
    info.nested_procedure(&start(0x120), 3);
    let symbols = read(info);
    let outer = |at| symbols.scope_at(Rva(START + at)).unwrap().outer;
    assert_eq!(outer(0), None);
    assert_eq!(outer(0x60), Some(Rva(START)));
    assert_eq!(outer(0xc0), Some(Rva(START + 0x60)));
    // Damage: no procedure stands there. It is still known to be inside one.
    assert!(symbols.scope_at(outer(0x120).unwrap()).is_none());
}

/// Two procedures of one unit, and a constant with the given name and place in the
/// data. The code of the first one has the address `used`.
fn use_constant(names: [&str; 2], used: u32, ty: impl Fn(&mut DebugInfo) -> u32) -> Symbols {
    let mut info = DebugInfo::new("Shop.pas");
    let ty = ty(&mut info);
    let own = Procedure {
        name: "@Shop@Sell",
        section: 1,
        distance: START - 0x1000,
        length: 0x20,
        frame_start: 6,
        frame_end: 0x18,
        locals: &[],
        registers: &[],
    };
    // `mov eax,[address]`
    let code = [&[0xa1][..], &DebugInfo::address_of_data(used)].concat();
    info.procedure_with_code(&own, 0, &code);
    let other = Procedure {
        name: "@Shop@Other",
        distance: START - 0x1000 + 0x20,
        ..own
    };
    info.procedure(&other);
    info.global(names[0], 2, 0x40, ty);
    info.global(names[1], 2, 0x80, INTEGER);
    read(info)
}

#[test]
fn a_constant_belongs_to_the_procedure_with_its_address() {
    let shown = |symbols: &Symbols, at| {
        let scope = symbols.scope_at(Rva(at)).unwrap();
        let names = |own: Vec<symbols::VariableInfo>| -> Vec<_> {
            own.into_iter().map(|own| own.name).collect()
        };
        (names(scope.constants), names(scope.globals))
    };
    let both = |constants: &[&str], globals: &[&str]| {
        let own = |names: &[&str]| -> Vec<_> { names.iter().map(|n| (*n).to_owned()).collect() };
        (own(constants), own(globals))
    };
    const OTHER: u32 = START + 0x20;
    for (constant, global) in [("Rate", "@Shop@Total"), ("Rate", "_Total")] {
        let symbols = use_constant([constant, global], 0x40, |_| INTEGER);
        assert_eq!(shown(&symbols, FRAME_READY), both(&["Rate"], &["Total"]));
        assert_eq!(shown(&symbols, OTHER + 6), both(&[], &["Total"]));
        assert_eq!(symbols.find_inner_constants(Rva(START), "rate"), []);
        let elsewhere = symbols.find_inner_constants(Rva(OTHER), "rate");
        let [found] = &elsewhere[..] else {
            panic!("{elsewhere:?}");
        };
        assert_eq!(found.variable.name, "Rate");
        assert_eq!(found.users, ["Shop.Sell"]);
        assert_eq!(symbols.find_inner_constants(Rva(OTHER), "Total"), []);
    }
    // The code reads a part of it, or counts the elements 3 and 4 from 0.
    let numbers = |info: &mut DebugInfo| {
        let index = info.range("", INTEGER, 3, 4, 1);
        info.array(INTEGER, index, 8, 2)
    };
    for (used, is_used) in [
        (0x33, false),
        (0x34, true),
        (0x44, true),
        (0x47, true),
        (0x48, false),
    ] {
        let symbols = use_constant(["Rates", "@Shop@Total"], used, numbers);
        let constants = symbols.scope_at(Rva(FRAME_READY)).unwrap().constants;
        assert_eq!(!constants.is_empty(), is_used, "{used:x}");
        let lost = symbols.find_inner_constants(Rva(OTHER), "Rates");
        assert_eq!(lost[0].users.is_empty(), !is_used, "{used:x}");
    }
}

/// Code counts the elements 1 to 3 from 0, so it has the address of what lies before
/// the array. The same address may mean just that.
#[test]
fn an_address_that_means_two_things_proves_nothing() {
    let numbers = |info: &mut DebugInfo| {
        let index = info.range("", INTEGER, 1, 3, 4);
        info.array(INTEGER, index, 12, 3)
    };
    for (before, distance, used, is_sure) in [
        ("@Shop@Total", 0x3c, 0x3c, false),
        ("Fee", 0x3c, 0x3c, false),
        ("Fee", 0x3c, 0x40, true),
        ("Fee", 0x38, 0x3c, true),
    ] {
        let mut info = DebugInfo::new("Shop.pas");
        let ty = numbers(&mut info);
        let sell = Procedure {
            name: "@Shop@Sell",
            section: 1,
            distance: START - 0x1000,
            length: 0x20,
            frame_start: 6,
            frame_end: 0x18,
            locals: &[],
            registers: &[],
        };
        let code = [&[0xa1][..], &DebugInfo::address_of_data(used)].concat();
        info.procedure_with_code(&sell, 0, &code);
        info.global("Rates", 2, 0x40, ty);
        info.global(before, 2, distance, INTEGER);
        let symbols = read(info);
        let constants = symbols.scope_at(Rva(FRAME_READY)).unwrap().constants;
        let names: Vec<_> = constants.iter().map(|own| &*own.name).collect();
        let expected: &[&str] = if is_sure { &["Rates"] } else { &[] };
        assert_eq!(names, expected, "{before} {used:x}");
        let elsewhere = symbols.find_inner_constants(Rva(START), "Rates");
        let seen: Vec<_> = elsewhere.iter().map(|own| own.may_be_seen).collect();
        let expected: &[bool] = if is_sure { &[] } else { &[true] };
        assert_eq!(seen, expected);
    }
}

#[test]
fn a_class_says_what_a_name_means_in_its_methods() {
    let mut info = DebugInfo::new("Shop.pas");
    let property = info.property(INTEGER);
    let members = [
        ("FId", 4, INTEGER),
        ("Id", 4, property),
        ("Tag", 8, INTEGER),
    ];
    let root = info.class_with("@Shop@TRoot", None, 12, &members);
    let members = [("Sell", 0, METHOD), ("Tag", 0, METHOD)];
    let item = info.class_with("@Shop@TItem", Some(root), 12, &members);
    let symbols = read(info);
    let Shape::Class(item) = symbols.shape(TypeId(item)) else {
        panic!();
    };
    let find = |name| symbols.find_in_class(item, name);
    let member = |class: &str, member| InClass::Member(class.to_owned(), member);
    assert_eq!(find("fid"), InClass::Field);
    assert_eq!(find("ID"), member("TRoot", Member::Property));
    assert_eq!(find("Sell"), member("TItem", Member::Method));
    // The closest class decides.
    assert_eq!(find("Tag"), member("TItem", Member::Method));
    assert_eq!(find("Nothing"), InClass::Nothing);
    assert_eq!(symbols.find_in_class(TypeId(1), "Tag"), InClass::Unknown);
}

#[test]
fn without_a_proof_a_record_is_unclear() {
    let deep = [("Item", -4, INTEGER), ("Big", -32, 1)];
    let types = [INTEGER, 1];
    assert_eq!(pass(&deep, &types, &[]), Passing::Unclear);
    let both = [STORE_AT_32, COPY_AT_32].concat();
    assert_eq!(pass(&deep, &types, &both), Passing::Unclear);
    assert_eq!(pass(&[("Big", 8, 1)], &[1], &[]), Passing::Unclear);
    let no_room = [("Item", -4, INTEGER), ("Big", -8, 1)];
    assert_eq!(
        pass(&no_room, &types, &[0x8d, 0x7d, 0xf8]),
        Passing::Unclear
    );
}

#[test]
fn only_a_parameter_may_be_an_address() {
    // The second record of the type is a local variable.
    let locals = [("Big", -4, 1), ("Copy", -32, 1)];
    assert_eq!(pass(&locals, &[1], STORE_AT_32), Passing::Direct);
    assert_eq!(pass(&locals, &[1, 1], STORE_AT_32), Passing::ByAddress);
    assert_eq!(pass(&[("Copy", -32, 1)], &[INTEGER], &[]), Passing::Direct);
    // Four bytes travel in a register.
    assert_eq!(pass(&[("Small", -4, 2)], &[2], &[]), Passing::Direct);
}

/// Damage may change what a type means, but no question may crash.
#[test]
fn survives_every_single_byte_change() {
    let mut info = DebugInfo::new("Shop.pas");
    let kind = info.enumeration("TKind", 0x10, &[("knNone", 0), ("knCash", 1)]);
    let range = info.range("", kind, 0, 1, 1);
    let record = info.record_with("TBig", 24, &[("Id", 0, INTEGER), ("Kind", 4, range)]);
    let types = [
        info.array(record, range, 48, 2),
        info.set(kind, 0, 1),
        info.dynamic_array(record),
        info.open_array(kind),
        info.ansi_text(),
        range,
    ];
    let ty = info.routine(&[record, INTEGER]);
    let procedure = Procedure {
        name: "@Shop@Take",
        section: 1,
        distance: START - 0x1000,
        length: 0x60,
        frame_start: FRAME_READY - START,
        frame_end: 0x50,
        locals: &[("Big", -4, record)],
        registers: &[],
    };
    info.procedure_with_code(&procedure, ty, STORE_AT_8);
    info.line(1, START - 0x1000, 1);
    let whole = info.build_exe();
    // Only the debug information, other tests damage the headers.
    for index in 0x400..whole.len() {
        for value in [0x00, 0x01, 0x7f, 0x80, 0xff] {
            let mut damaged = whole.clone();
            damaged[index] = value;
            let Ok(symbols) = Symbols::read(damaged) else {
                continue;
            };
            drop(symbols.scope_at(Rva(FRAME_READY)));
            for ty in types.iter().copied().chain([kind, record]).map(TypeId) {
                let _ = symbols.size(ty);
                drop(symbols.enumeration(ty));
                drop(symbols.class(ty));
                drop(symbols.type_name(ty));
            }
        }
    }
}
