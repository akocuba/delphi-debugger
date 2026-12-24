//! Reads values from memory put together by the tests.
#![allow(clippy::unwrap_used, clippy::panic)]

use fixtures::{CURRENCY, DOUBLE, DebugInfo, DelphiHeap, INTEGER, MemoryPieces};
use symbols::{Symbols, TypeId};
use values::{Address, Life, Memory, Place, Program, Reason, Unreadable, Value, read_message};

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
    let program = Program {
        memory: &Pieces(memory),
        symbols: &read_symbols().0,
        base: Address(0),
    };
    program.show(place)
}

fn read_symbols() -> (Symbols, u32) {
    let mut info = DebugInfo::new("Unit1.pas");
    let class = info.class("@Unit1@TBase");
    info.line(1, 0, 1);
    let exe = info.build_exe();
    (Symbols::read(exe).unwrap(), class)
}

#[test]
fn shows_numbers() {
    let integer = show_at(INTEGER, |m| m.put(0x100, &(-5_i32).to_le_bytes()));
    assert_eq!(integer, Value::Integer(-5));
    let double = show_at(DOUBLE, |m| m.put(0x100, &1.5_f64.to_le_bytes()));
    assert_eq!(double, Value::Double(1.5));
    let show = |ty, bytes: &[u8]| show_at(ty, |m| m.put(0x100, bytes));
    let full = [0xff; 8];
    for (ty, expected) in [
        (0x20, 0xff),
        (0x72, -1),
        (0x73, 0xffff),
        (0x74, -1),
        (0x75, 0xffff_ffff),
        (0x76, -1),
        (0x77, 0xffff_ffff_ffff_ffff),
    ] {
        assert_eq!(show(ty, &full), Value::Integer(expected), "{ty:x}");
    }
    assert_eq!(
        show(0x76, &i64::MIN.to_le_bytes()),
        Value::Integer(i64::MIN.into())
    );
    assert_eq!(show(CURRENCY, &full), Value::Currency(-1));
    assert_eq!(show(0x40, &1.5_f32.to_le_bytes()), Value::Single(1.5));
    assert_eq!(show(0x30, &[5]), Value::Boolean(5));
    assert_eq!(show(0x71, &[0x42, 0x01]), Value::Char(0x142));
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
        life: Life::Unconfirmed,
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

    // Something else is written in the memory of a freed object.
    let mut heap = DelphiHeap::default();
    let block = heap.allocate(12);
    heap.allocate(12);
    heap.free(block);
    let reused = show_at(class, |memory| {
        *memory = heap.memory.clone();
        memory.put_word(0x100, block);
        memory.put_word(block, 0x10);
    });
    assert_eq!(reused, Value::Unknown(Reason::Freed(Address(block))));
}

const CLASS: u32 = 0x1800;

/// Puts an object of the given size into a block and shows it from 0x100, which
/// belongs to the program file.
fn show_life(heap: &DelphiHeap, at: u32, size: u32) -> Life {
    let class = read_symbols().1;
    let value = show_at(class, |memory| {
        *memory = heap.memory.clone();
        memory.put_word(0x100, at);
        memory.put_object(at, CLASS, "TItem");
        memory.put_word(CLASS - 52, size);
    });
    match value {
        Value::Object { life, .. } => life,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_object_is_alive_until_it_is_freed() {
    for size in [12, 40, 1000, 2600, 3000, 100_000, 300_000] {
        let mut heap = DelphiHeap::default();
        let blocks: Vec<_> = (0..6).map(|_| heap.allocate(size)).collect();
        let mut alive = [true; 6];
        // The last one is alone in its pool, others have free neighbours.
        for freed in [1, 3, 2, 5, 0, 4] {
            for (index, at) in blocks.iter().enumerate() {
                // Windows takes large blocks back.
                if heap.memory.get(at - 4, 4).is_none() {
                    assert!(!alive[index]);
                    continue;
                }
                let life = show_life(&heap, *at, size);
                let is_alive = life == Life::Allocated;
                assert_eq!(is_alive, alive[index], "{size}, block {index}: {life:?}");
            }
            heap.free(blocks[freed]);
            alive[freed] = false;
        }
    }
}

#[test]
fn a_freed_object_is_called_freed() {
    for size in [12, 3000] {
        let mut heap = DelphiHeap::default();
        let blocks = [
            heap.allocate(size),
            heap.allocate(size),
            heap.allocate(size),
        ];
        heap.free(blocks[0]);
        heap.free(blocks[2]);
        for (block, life) in blocks
            .into_iter()
            .zip([Life::Freed, Life::Allocated, Life::Freed])
        {
            assert_eq!(show_life(&heap, block, size), life);
        }
    }
}

#[test]
fn old_marks_do_not_make_a_block_alive() {
    // Both neighbours are free, so the middle one loses its own mark.
    let mut heap = DelphiHeap::default();
    let blocks: Vec<_> = (0..4).map(|_| heap.allocate(3000)).collect();
    heap.free(blocks[0]);
    heap.free(blocks[1]);
    assert_eq!(heap.memory.word(blocks[1] - 4) & 1, 0);
    assert_eq!(show_life(&heap, blocks[1], 3000), Life::Freed);

    // The last block of a pool keeps the address of the pool.
    let mut heap = DelphiHeap::default();
    let blocks: Vec<_> = (0..4).map(|_| heap.allocate(12)).collect();
    let pool = heap.memory.word(blocks[3] - 4);
    for block in &blocks {
        heap.free(*block);
    }
    assert_eq!(heap.memory.word(blocks[3] - 4), pool);
    heap.memory.put_word(pool + 20, 5);
    assert_eq!(show_life(&heap, blocks[3], 12), Life::Freed);
    // A new pool in the same place has not reached that block yet.
    let first = heap.allocate(12);
    assert_eq!(first, blocks[0]);
    assert_eq!(show_life(&heap, first, 12), Life::Allocated);
    assert_eq!(show_life(&heap, blocks[3], 12), Life::Unconfirmed);
}

/// A block of another size took the place, and its text is where the word before
/// the old block was.
#[test]
fn a_letter_is_not_a_size() {
    let mut heap = DelphiHeap::default();
    let old = [heap.allocate(36), heap.allocate(36)][1];
    // The word before the block, then the one before the next block.
    let mut look = |own: u32, next: u32| {
        heap.memory.put_word(old - 4, own);
        heap.memory.put_word(old + (own & !15) - 4, next);
        show_life(&heap, old, 36)
    };
    let (letter, sign) = (u32::from('b'), u32::from('\u{4e02}'));
    let block = 2864 | 2;
    assert_eq!(look(letter, block), Life::Unconfirmed, "too small");
    assert_eq!(look(sign, 0), Life::Unconfirmed, "nothing follows");
    assert_eq!(look(sign, letter), Life::Unconfirmed, "a letter follows");
    // Everything agrees here, also with the last block of a piece.
    assert_eq!(look(sign, block), Life::Allocated);
    assert_eq!(look(sign, 2), Life::Allocated);
}

#[test]
fn an_unclear_block_is_not_called_alive() {
    // Such a block has room for 12 bytes.
    let mut heap = DelphiHeap::default();
    let small = heap.allocate(12);
    assert_eq!(show_life(&heap, small, 12), Life::Allocated);
    assert_eq!(show_life(&heap, small, 13), Life::Unconfirmed);
    // Never given out.
    assert_eq!(show_life(&heap, small + 16, 12), Life::Unconfirmed);
    // Inside a block, behind a number that looks like the word before a block.
    let pool = heap.memory.word(small - 4);
    heap.memory.put_word(small + 4, pool);
    assert_eq!(show_life(&heap, small + 8, 4), Life::Unconfirmed);
    // A thread stopped while it makes the pool. A pool in use stays clear.
    heap.lock(12);
    assert_eq!(show_life(&heap, small, 12), Life::Unconfirmed);
    let second = heap.allocate(12);
    heap.lock(12);
    assert_eq!(show_life(&heap, second, 12), Life::Allocated);
    // Another memory manager.
    let mut foreign = DelphiHeap::default();
    foreign.memory = MemoryPieces::default();
    assert_eq!(show_life(&foreign, 0x5000, 12), Life::Unconfirmed);
    // Everything in the program file stays.
    assert_eq!(show_life(&foreign, 0x1f00, 12), Life::Allocated);
}

#[test]
fn never_invents_a_value() {
    let missing = show_at(DOUBLE, |m| m.put_word(0x100, 0));
    assert_eq!(missing, Value::Unknown(Reason::Unreadable(Address(0x100))));
    // A type number that nobody uses.
    let unsupported = show_at(0x7f, |m| m.put(0x100, &[0; 10]));
    let reason = Reason::UnsupportedType(TypeId(0x7f));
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
