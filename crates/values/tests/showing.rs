//! Reads values from memory put together by the tests.
#![allow(clippy::unwrap_used)]

use fixtures::{CURRENCY, DOUBLE, DebugInfo, INTEGER, MemoryPieces, build_empty_exe};
use symbols::{Symbols, TypeId};
use values::{Address, Memory, Place, Reason, Unreadable, Value, read_message, show};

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

/// Shows what is at address 0x100.
fn show_at(ty: u32, fill: impl FnOnce(&mut MemoryPieces)) -> Value {
    let mut memory = MemoryPieces::default();
    fill(&mut memory);
    let place = Place {
        at: Address(0x100),
        ty: TypeId(ty),
    };
    show(&Pieces(memory), &read_symbols().0, place)
}

fn read_symbols() -> (Symbols, u32) {
    let mut info = DebugInfo::new("Unit1.pas");
    let class = info.class("@Unit1@TBase");
    info.line(1, 0, 1);
    let mut exe = build_empty_exe();
    exe.extend(info.build());
    (Symbols::read(exe).unwrap(), class)
}

#[test]
fn shows_numbers() {
    let integer = show_at(INTEGER, |m| m.put(0x100, &(-5_i32).to_le_bytes()));
    assert_eq!(integer, Value::Integer(-5));
    let double = show_at(DOUBLE, |m| m.put(0x100, &1.5_f64.to_le_bytes()));
    assert_eq!(double, Value::Double(1.5));
}

#[test]
fn shows_the_actual_class_of_an_object() {
    let class = read_symbols().1;
    let value = show_at(class, |memory| {
        memory.put_word(0x100, 0x5000);
        memory.put_object(0x5000, 0x8000, "TDescendant");
    });
    let expected = Value::Object {
        class: "TDescendant".to_owned(),
        at: Address(0x5000),
    };
    assert_eq!(value, expected);
}

#[test]
fn tells_nil_from_a_stray_reference() {
    let class = read_symbols().1;
    assert_eq!(show_at(class, |m| m.put_word(0x100, 0)), Value::Nil);
    let stray = show_at(class, |m| m.put_word(0x100, 0x10));
    assert_eq!(stray, Value::Unknown(Reason::NotAnObject(Address(0x10))));
    let freed = show_at(class, |memory| {
        memory.put_word(0x100, 0x5000);
        memory.put_object(0x5000, 0x8000, "TItem");
        memory.put_word(0x5000, 0x5000);
    });
    assert_eq!(freed, Value::Unknown(Reason::NotAnObject(Address(0x5000))));
}

#[test]
fn never_invents_a_value() {
    let missing = show_at(DOUBLE, |m| m.put_word(0x100, 0));
    assert_eq!(missing, Value::Unknown(Reason::Unreadable(Address(0x100))));
    let unsupported = show_at(CURRENCY, |m| m.put(0x100, &[0; 8]));
    let reason = Reason::UnsupportedType(TypeId(CURRENCY));
    assert_eq!(unsupported, Value::Unknown(reason));
}

#[test]
fn reads_messages_of_exceptions_only() {
    let mut memory = MemoryPieces::default();
    memory.put_exception(0x10_0000, "EConvertError", "'abc' is wrong, żółw");
    let read = |memory: &MemoryPieces, at| read_message(&Pieces(memory.clone()), Address(at));
    let message = Some("'abc' is wrong, żółw".to_owned());
    assert_eq!(read(&memory, 0x10_0000), message);
    // Another class may keep anything in the same place.
    memory.put_object(0x20_0000, 0x21_0000, "TItem");
    memory.put_word(0x21_0000 - 48, 0);
    memory.put_word(0x20_0004, 0x10_3100);
    assert_eq!(read(&memory, 0x20_0000), None);
    // A class that is its own ancestor.
    memory.put_word(0x21_0000 - 48, 0x22_0000);
    memory.put_word(0x22_0000, 0x21_0000);
    assert_eq!(read(&memory, 0x20_0000), None);
    memory.put_word(0x10_0004, 0);
    assert_eq!(read(&memory, 0x10_0000), Some(String::new()));
}

#[test]
fn cuts_long_messages() {
    for (length, shown) in [(200, 200), (201, 201)] {
        let mut memory = MemoryPieces::default();
        memory.put_exception(0x10_0000, "EError", &"x".repeat(length));
        let message = read_message(&Pieces(memory), Address(0x10_0000)).unwrap();
        assert_eq!(message.chars().count(), shown);
        assert_eq!(message.ends_with('…'), length > 200);
    }
}
