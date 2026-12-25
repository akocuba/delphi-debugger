//! One rule for every program and every damage: a value is right, or it is
//! marked, or it is unknown. Nobody would notice a wrong value without a mark.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;

use fixtures::{CURRENCY, DOUBLE, DebugInfo, DelphiHeap, INTEGER, MemoryPieces};
use symbols::{Symbols, TypeId};
use values::{
    Address, Declared, Life, Memory, Miss, Part, PathError, Place, Program, Reason, Step, Text,
    Unreadable, Value,
};

const CLASS: u32 = 0x1400;
const PARENT: u32 = 0x1800;
/// A generic list and one that may hold anything.
const LISTS: [u32; 2] = [0x2c00, 0x3000];
const ARRAY_TYPE: u32 = 0x3400;
const FIELD_TYPES: u32 = 0x3800;
const BLOCK_OF_OBJECT: u32 = 36;
/// Variables of the program: objects, texts, arrays of numbers, arrays of
/// names from an enumeration, lists, as many of each.
const VARIABLES: u32 = 0x100;
/// `var` parameters that refer to the price of every object.
const PRICES: u32 = 0x200;
const COUNT: u32 = 6;
const KINDS: u32 = 5;
const TEXT_HEADER: u32 = 12;
const ARRAY_HEADER: u32 = 8;
/// The second is as large as the ones made for Windows.
const NAME_SIZES: [u32; 2] = [1, 4];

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

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from((self.0 >> 20) % u64::from(sides)).unwrap()
    }
}

/// What the program itself knows about its living blocks.
#[derive(Clone)]
enum Block {
    Object {
        price: i64,
        name: u32,
        next: u32,
        sold: f64,
    },
    /// The block of its array, if it has one, and the elements in use.
    List {
        array: u32,
        items: Vec<u32>,
        is_generic: bool,
    },
    /// The array of a list, with room for so many.
    Room(u32),
    Text(Vec<u16>),
    Numbers(Vec<i32>),
    Names(Vec<u8>),
}

impl Block {
    /// How many bytes the program uses.
    fn size(&self, name_size: u32) -> u32 {
        let count = |length: usize| u32::try_from(length).unwrap();
        match self {
            Self::Object { .. } | Self::List { .. } => BLOCK_OF_OBJECT,
            Self::Room(room) => ARRAY_HEADER + 4 * room,
            Self::Text(units) => TEXT_HEADER + 2 * count(units.len()) + 2,
            Self::Numbers(numbers) => ARRAY_HEADER + 4 * count(numbers.len()),
            Self::Names(names) => ARRAY_HEADER + name_size * count(names.len()),
        }
    }
}

struct World {
    dice: Dice,
    heap: DelphiHeap,
    blocks: HashMap<u32, Block>,
    variables: Vec<u32>,
    name_size: u32,
}

impl World {
    fn new(seed: u64) -> Self {
        let mut heap = DelphiHeap::default();
        heap.memory.put_class(PARENT, "Shop", "TItem", 28, 0);
        heap.memory
            .put_class(CLASS, "Shop", "TDiscount", 36, PARENT);
        let unit = "System.Generics.Collections";
        heap.memory
            .put_class(LISTS[0], unit, "TList<Shop.TDiscount>", 32, 0);
        heap.memory
            .put_class(LISTS[1], "System.Classes", "TList", 20, 0);
        heap.memory.put_array_type(ARRAY_TYPE, CLASS + 0x140);
        let types = [("FSold", 24, "TDateTime")];
        heap.memory.put_field_types(CLASS, FIELD_TYPES, &types);
        Self {
            dice: Dice((seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)),
            heap,
            blocks: HashMap::new(),
            variables: vec![0; (KINDS * COUNT) as usize],
            name_size: NAME_SIZES[usize::from(seed % 8 > 3)],
        }
    }

    /// What some variable holds, even when that block is free.
    fn pick(&mut self, is_text: bool) -> u32 {
        let first = if is_text { COUNT } else { 0 };
        self.variables[(first + self.dice.roll(COUNT)) as usize]
    }

    fn play(&mut self) {
        match self.dice.roll(12) {
            0 | 1 => self.create_object(),
            2 | 3 => self.create_text(),
            4 => self.create_numbers(),
            5 => self.create_names(),
            6 => self.create_list(),
            7 => self.shorten_list(),
            _ if !self.blocks.is_empty() => self.free_one(),
            _ => {}
        }
    }

    fn create_object(&mut self) {
        let at = self.heap.allocate(BLOCK_OF_OBJECT);
        let price = i64::from(self.dice.roll(1_000_000)) - 500_000;
        let (name, next) = (self.pick(true), self.pick(false));
        let sold = 40_000.0 + f64::from(self.dice.roll(100_000)) / 8.0;
        let memory = &mut self.heap.memory;
        memory.put_word(at, CLASS);
        memory.put_word(at + 4, name);
        memory.put(at + 8, &price.to_le_bytes());
        memory.put_word(at + 16, next);
        memory.put(at + 24, &sold.to_le_bytes());
        let object = Block::Object {
            price,
            name,
            next,
            sold,
        };
        self.blocks.insert(at, object);
        self.remember(0, at);
    }

    /// Behind its last element a list keeps whatever was there before.
    fn create_list(&mut self) {
        let class = LISTS[self.dice.roll(2) as usize];
        let room = self.dice.roll(14);
        let words: Vec<_> = (0..room).map(|_| self.pick(false)).collect();
        let count = self.dice.roll(room + 1) as usize;
        let bytes: Vec<_> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let array = match room {
            0 => 0,
            _ => self.heap.allocate(ARRAY_HEADER + 4 * room),
        };
        if array != 0 {
            let memory = &mut self.heap.memory;
            memory.put_array(array + ARRAY_HEADER, 1, room, &bytes);
            self.blocks.insert(array, Block::Room(room));
        }
        let at = self.heap.allocate(BLOCK_OF_OBJECT);
        let first = if array == 0 { 0 } else { array + ARRAY_HEADER };
        let used = u32::try_from(count).unwrap();
        for (distance, word) in [(0, class), (4, first), (8, used), (12, ARRAY_TYPE)] {
            self.heap.memory.put_word(at + distance, word);
        }
        let items = words[..count].to_vec();
        self.blocks.insert(
            at,
            Block::List {
                array,
                items,
                is_generic: class == LISTS[0],
            },
        );
        self.remember(4 * COUNT, at);
    }

    fn shorten_list(&mut self) {
        let at = self.variables[(4 * COUNT + self.dice.roll(COUNT)) as usize];
        if let Some(Block::List { items, .. }) = self.blocks.get_mut(&at) {
            items.pop();
            let count = u32::try_from(items.len()).unwrap();
            self.heap.memory.put_word(at + 8, count);
        }
    }

    fn create_text(&mut self) {
        // From tiny to large ones, which Windows takes back.
        let limit = [6, 12, 60, 1200, 1600][self.dice.roll(5) as usize];
        let length = 1 + self.dice.roll(limit);
        let units: Vec<_> = (0..length)
            .map(|_| 97 + self.dice.roll(26) as u16)
            .collect();
        let at = self.heap.allocate(TEXT_HEADER + 2 * length + 2);
        let text = String::from_utf16(&units).unwrap();
        self.heap.memory.put_text(at + TEXT_HEADER, 1, &text);
        self.blocks.insert(at, Block::Text(units));
        self.remember(COUNT, at + TEXT_HEADER);
    }

    fn create_numbers(&mut self) {
        let count = 1 + self.dice.roll(12);
        let numbers: Vec<_> = (0..count)
            .map(|_| self.dice.roll(u32::MAX).cast_signed())
            .collect();
        let bytes: Vec<_> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        self.create_array(2, count, &bytes, Block::Numbers(numbers));
    }

    fn create_names(&mut self) {
        let count = 1 + self.dice.roll(40);
        let names: Vec<_> = (0..count).map(|_| self.dice.roll(3) as u8).collect();
        let size = self.name_size as usize;
        let bytes: Vec<_> = names
            .iter()
            .flat_map(|name| u32::from(*name).to_le_bytes()[..size].to_vec())
            .collect();
        self.create_array(3, count, &bytes, Block::Names(names));
    }

    fn create_array(&mut self, kind: u32, count: u32, bytes: &[u8], block: Block) {
        let at = self
            .heap
            .allocate(ARRAY_HEADER + u32::try_from(bytes.len()).unwrap());
        self.heap
            .memory
            .put_array(at + ARRAY_HEADER, 1, count, bytes);
        self.blocks.insert(at, block);
        self.remember(kind * COUNT, at + ARRAY_HEADER);
    }

    fn remember(&mut self, first: u32, value: u32) {
        let index = first + self.dice.roll(COUNT);
        self.variables[index as usize] = value;
        self.heap.memory.put_word(VARIABLES + 4 * index, value);
        self.heap.memory.put_word(PRICES + 4 * index, value + 8);
    }

    /// Variables keep the address, as in every program that forgets one.
    fn free_one(&mut self) {
        // The array of a list goes together with the list.
        let is_own = |block: &Block| !matches!(block, Block::Room(_));
        let own = self.blocks.iter().filter(|(_, block)| is_own(block));
        let mut all: Vec<_> = own.map(|(at, _)| *at).collect();
        all.sort_unstable();
        let at = all[self.dice.roll(u32::try_from(all.len()).unwrap()) as usize];
        // Delphi counts references down before it frees a text or an array.
        let place = match self.blocks.remove(&at) {
            Some(Block::Text(_)) => Some(at + 4),
            Some(Block::Numbers(_) | Block::Names(_)) => Some(at),
            Some(Block::List { array, .. }) if array != 0 => {
                self.blocks.remove(&array);
                self.heap.memory.put_word(array, 0);
                self.heap.free(array);
                None
            }
            _ => None,
        };
        if let Some(place) = place {
            let is_counted = self.dice.roll(2) == 0;
            let references = u32::from(!is_counted);
            self.heap.memory.put_word(place, references);
        }
        self.heap.free(at);
    }

    fn damage(&mut self) {
        match self.dice.roll(8) {
            0 => self.damage_count(),
            1 => {
                let index = self.dice.roll(KINDS * COUNT);
                let value = self.variables[index as usize] ^ (4 << self.dice.roll(24));
                self.variables[index as usize] = value;
                self.heap.memory.put_word(VARIABLES + 4 * index, value);
                self.heap.memory.put_word(PRICES + 4 * index, value + 8);
            }
            // Windows takes memory back in whole pages.
            2 => {
                let at = self.variables[self.dice.roll(KINDS * COUNT) as usize];
                let page = (at & !0xfff) + 0x1000 * self.dice.roll(2);
                if page >= 0x1_0000 {
                    self.heap.memory.remove(page, 0x1000);
                }
            }
            _ => self.damage_word(),
        }
    }

    /// A list that says it has more elements than its array.
    fn damage_count(&mut self) {
        let at = self.variables[(4 * COUNT + self.dice.roll(COUNT)) as usize];
        let array = match self.blocks.get(&at) {
            Some(Block::List { array, .. }) => *array,
            _ => return,
        };
        let room = match self.blocks.get(&array) {
            Some(Block::Room(room)) => *room,
            _ => 0,
        };
        let count = room + 1 + self.dice.roll(1000);
        self.heap.memory.put_word(at + 8, count);
    }

    /// Writes nonsense into one word that describes a class or a block.
    fn damage_word(&mut self) {
        let class = [CLASS, PARENT, LISTS[0], LISTS[1]][self.dice.roll(4) as usize];
        let place = match self.dice.roll(6) {
            0 => class - [88, 72, 68, 56, 52, 48][self.dice.roll(6) as usize],
            4 => FIELD_TYPES + 4 * self.dice.roll(12),
            5 => ARRAY_TYPE + 4 * self.dice.roll(17),
            1 => self.variables[self.dice.roll(COUNT) as usize].wrapping_sub(4),
            2 => self.variables[(2 * COUNT + self.dice.roll(2 * COUNT)) as usize]
                .wrapping_sub(ARRAY_HEADER + 4),
            _ => self.variables[(COUNT + self.dice.roll(COUNT)) as usize]
                .wrapping_sub(TEXT_HEADER + 4),
        };
        let old = self.heap.memory.word(place);
        let new = match self.dice.roll(3) {
            0 => old ^ (1 << self.dice.roll(32)),
            1 => self.variables[self.dice.roll(2 * COUNT) as usize],
            _ => self.dice.roll(u32::MAX),
        };
        // A forgotten address may point into a new block. What a program writes
        // into its own block is the truth, not damage.
        let is_content = self.blocks.iter().any(|(at, block)| {
            (at.saturating_sub(3)..at + block.size(self.name_size)).contains(&place)
        });
        if !is_content && self.heap.memory.get(place, 4).is_some() {
            self.heap.memory.put_word(place, new);
        }
    }
}

#[derive(Default, Debug)]
struct Tally {
    right: u32,
    marked: u32,
    unknown: u32,
    /// Marked or unknown, though the block lives and nothing is damaged.
    needless: u32,
    /// Nobody can tell that these arrays have another type.
    other_array: u32,
    /// Answers that say why there is no value.
    refused: u32,
}

/// How the debug information writes the names of classes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Names {
    WithUnits,
    Bare,
    /// Another library has a generic list of the same name and other fields. The
    /// unit lists its classes, as in real programs.
    BesideForeign,
}

const NAMES: [Names; 3] = [Names::WithUnits, Names::Bare, Names::BesideForeign];

struct Judge<'a> {
    world: &'a World,
    program: Program<'a>,
    types: [u32; KINDS as usize],
    price: u32,
    is_damaged: bool,
    names: Names,
    tally: Tally,
}

impl Judge<'_> {
    /// Without the names of units a plain list is only an object. A generic one is
    /// known by its layout.
    fn knows_list(&self, at: u32) -> bool {
        let block = self.world.blocks.get(&at);
        self.names == Names::WithUnits
            || matches!(
                block,
                Some(Block::List {
                    is_generic: true,
                    ..
                })
            )
    }

    fn place(&self, index: u32) -> Place {
        Place::new(
            Address(VARIABLES + 4 * index),
            TypeId(self.types[(index / COUNT) as usize]),
        )
    }

    fn check_all(&mut self) {
        for index in 0..KINDS * COUNT {
            let at = self.world.variables[index as usize];
            let part = Part {
                long_elements: 100,
                ..Part::BRIEF
            };
            let value = self.program.show_part(self.place(index), part);
            match index / COUNT {
                0 => {
                    self.check_object(&value, at);
                    self.check_date(index, at);
                    self.check_price(index, at);
                    for path in [
                        &["FPrice"][..],
                        &["FNext", "FPrice"],
                        &["FNext", "FNext", "FPrice"],
                        &["FName"],
                    ] {
                        self.check_path(index, path, at);
                    }
                }
                1 => self.check_text(&value, at, Life::Allocated),
                4 => {
                    self.check_object(&value, at);
                    self.check_last_price(index, at);
                    self.check_missing_element(index, at);
                }
                _ => {
                    self.check_array(index, &value, at);
                    self.check_missing_element(index, at);
                }
            }
        }
    }

    fn check_object(&mut self, value: &Value, at: u32) {
        let block = self.world.blocks.get(&at);
        let is_alive = matches!(block, Some(Block::Object { .. } | Block::List { .. }));
        match value {
            Value::Nil => assert_eq!(at, 0),
            Value::List {
                elements,
                count,
                life,
                strange,
                ..
            } => {
                let items = match block {
                    Some(Block::List { items, .. }) => Some(items),
                    _ => None,
                };
                let is_right = items.is_some_and(|items| items.len() == *count as usize);
                self.count(is_right, *life);
                // Something else may lie where the list was. Then it has a mark.
                let is_marked = *life != Life::Allocated;
                assert!(strange.is_none() || is_marked || self.is_damaged);
                for (element, item) in elements.iter().zip(items.into_iter().flatten()) {
                    self.check_object(element, *item);
                }
            }
            // An element that is no object any more.
            Value::Pointer(shown) => {
                assert_eq!(shown.0, at);
                self.count_unknown(is_alive);
            }
            Value::Object {
                class,
                at: shown,
                life,
            } => {
                assert_eq!(shown.0, at);
                if !self.is_damaged {
                    let is_list = matches!(block, Some(Block::List { .. }));
                    assert!(!(is_list && self.knows_list(at)), "a list is an object");
                    let is_right = class.starts_with("TList") == is_list;
                    assert!(is_right || block.is_none(), "{class}");
                }
                self.count(is_alive, *life);
            }
            Value::Unknown(_) => self.count_unknown(is_alive),
            other => panic!("{other:?}"),
        }
    }

    /// Nothing proves that a price in the middle of a block is alive.
    fn check_price(&mut self, index: u32, from: u32) {
        // A damaged address of a variable in the program file looks like any other.
        if self.is_damaged && from < 0x1_0000 {
            return;
        }
        let place = Place::new(Address(PRICES + 4 * index), TypeId(self.price));
        let life = self.program.examine_reference(place);
        let truth = match self.world.blocks.get(&from) {
            Some(Block::Object { price, .. }) => Some(Value::Currency(*price)),
            _ => None,
        };
        let is_right = truth == Some(self.program.show(place));
        let is_known = !matches!(self.program.show(place), Value::Unknown(_));
        assert!(!is_known || is_right || life != Life::Allocated, "a price");
    }

    fn check_date(&mut self, index: u32, from: u32) {
        let truth = match self.world.blocks.get(&from) {
            Some(Block::Object { sold, .. }) => Some(*sold),
            _ => None,
        };
        let steps = [Step::Field("FSold")];
        match self.program.walk(self.place(index), "Item", &steps) {
            Ok(found) => match self.program.show(found.place) {
                Value::Declared { number, as_type } => {
                    assert!(as_type == Declared::DateTime || self.is_damaged);
                    self.count(truth == Some(number), found.reached);
                }
                Value::Double(number) if self.is_damaged => {
                    self.count(truth == Some(number), found.reached);
                }
                Value::Unknown(_) => self.count_unknown(truth.is_some()),
                other => panic!("{other:?}"),
            },
            Err(_) => self.count_unknown(truth.is_some()),
        }
    }

    fn check_last_price(&mut self, index: u32, from: u32) {
        let blocks = &self.world.blocks;
        let items = match blocks.get(&from) {
            Some(Block::List { items, .. }) => &items[..],
            _ => &[],
        };
        let price = match items.last().and_then(|item| blocks.get(item)) {
            Some(Block::Object { price, .. }) => Some(Value::Currency(*price)),
            _ => None,
        };
        let last = items.len().max(1) - 1;
        let last = last.to_string();
        let steps = [Step::Element(&last), Step::Field("FPrice")];
        match self.program.walk(self.place(index), "List", &steps) {
            Ok(found) => {
                let value = self.program.show(found.place);
                self.count(price == Some(value), found.reached);
            }
            Err(miss) if miss.reached != Life::Allocated || self.knows_list(from) => {
                // Nothing proves whose class an element has when no unit lists it.
                let is_known = self.names != Names::Bare;
                self.check_miss(&miss, from, price.is_some() && is_known);
            }
            Err(_) => self.count_unknown(false),
        }
    }

    fn check_missing_element(&mut self, index: u32, from: u32) {
        let steps = [Step::Element("999")];
        match self.program.walk(self.place(index), "Table", &steps) {
            Err(miss) if index / COUNT != 4 || self.knows_list(from) => {
                self.check_miss(&miss, from, false);
            }
            Err(_) => {}
            Ok(found) => panic!("{found:?}"),
        }
    }

    fn check_text(&mut self, value: &Value, at: u32, reached: Life) {
        let truth = self.world.blocks.get(&at.wrapping_sub(TEXT_HEADER));
        match value {
            Value::Text(Text { length: 0, .. }) if at == 0 => {}
            Value::Text(text) => {
                let life = reached.max(text.life);
                let is_right = matches!(truth, Some(Block::Text(units))
                    if units[..units.len().min(200)] == text.units
                        && units.len() == text.length as usize);
                self.count(is_right, life);
            }
            Value::Unknown(_) => {
                self.count_unknown(
                    matches!(truth, Some(Block::Text(_))) && reached == Life::Allocated,
                );
            }
            other => panic!("{other:?}"),
        }
    }

    fn check_array(&mut self, index: u32, value: &Value, at: u32) {
        let truth = self.world.blocks.get(&at.wrapping_sub(ARRAY_HEADER));
        // An array does not say what it holds. A forgotten address of an array
        // that now leads to one of another type looks like any other.
        let is_array = matches!(
            truth,
            Some(Block::Numbers(_) | Block::Names(_) | Block::Room(_))
        );
        let truth = truth.filter(|block| {
            matches!(block, Block::Numbers(_)) && index / COUNT == 2
                || matches!(block, Block::Names(_)) && index / COUNT == 3
        });
        if is_array && truth.is_none() {
            self.tally.other_array += 1;
            return;
        }
        let expected: Vec<i64> = match truth {
            Some(Block::Numbers(numbers)) => numbers.iter().map(|n| i64::from(*n)).collect(),
            Some(Block::Names(names)) => names.iter().map(|n| i64::from(*n)).collect(),
            _ => Vec::new(),
        };
        let read = |value: &Value| match value {
            Value::Integer(number) => i64::try_from(*number).unwrap(),
            Value::Enumeration { number, .. } => *number,
            // Never right. What is left of a block may seem to reach over a gap.
            Value::Unknown(Reason::Unreadable(_)) => i64::MIN,
            other => panic!("{other:?}"),
        };
        match value {
            Value::Array { count: 0, .. } => assert_eq!(at, 0),
            Value::Array {
                elements,
                count,
                life,
                ..
            } => {
                let shown: Vec<_> = elements.iter().map(read).collect();
                let is_right =
                    *count as usize == expected.len() && shown == expected[..shown.len()];
                self.count(is_right, *life);
            }
            Value::Unknown(_) => self.count_unknown(truth.is_some()),
            other => panic!("{other:?}"),
        }
        let last = expected.len().max(1) - 1;
        let step = [Step::Element(&last.to_string())];
        match self.program.walk(self.place(index), "Table", &step) {
            Ok(found) => {
                let value = read(&self.program.show(found.place));
                self.count(expected.get(last) == Some(&value), found.reached);
            }
            // Nothing proves how large names are. The count is still right.
            Err(miss) => self.check_miss(&miss, at, truth.is_some() && index / COUNT != 3),
        }
    }

    fn check_path(&mut self, index: u32, path: &[&str], from: u32) {
        let blocks = &self.world.blocks;
        let mut holder = blocks.get(&from);
        for _ in 1..path.len() {
            holder = match holder {
                Some(Block::Object { next, .. }) => blocks.get(next),
                _ => None,
            };
        }
        let truth = match holder {
            Some(Block::Object { price, name, .. }) => Some((*price, *name)),
            _ => None,
        };
        let steps: Vec<_> = path.iter().copied().map(Step::Field).collect();
        let found = match self.program.walk(self.place(index), "Item", &steps) {
            Ok(found) => found,
            Err(miss) => return self.check_miss(&miss, from, truth.is_some()),
        };
        match (self.program.show(found.place), truth) {
            (value @ (Value::Text(_) | Value::Unknown(_)), Some((_, name)))
                if path == ["FName"] =>
            {
                self.check_text(&value, name, found.reached);
            }
            (value, truth) => {
                let price = truth.map(|(price, _)| Value::Currency(price));
                self.count(price == Some(value), found.reached);
            }
        }
    }

    /// Why there is no value is an answer too, right or marked.
    fn check_miss(&mut self, miss: &Miss, from: u32, is_alive: bool) {
        let blocks = &self.world.blocks;
        let is_right = match &miss.why {
            PathError::NoObject { before, value, .. } if **value == Value::Nil => {
                let element = before.strip_suffix(']').and_then(|b| b.split_once('['));
                let mut at = match (element, blocks.get(&from)) {
                    (None, _) => Some(from),
                    (Some((_, index)), Some(Block::List { items, .. })) => {
                        items.get(index.parse::<usize>().unwrap()).copied()
                    }
                    _ => None,
                };
                for _ in before.matches('.') {
                    at = match at.and_then(|at| blocks.get(&at)) {
                        Some(Block::Object { next, .. }) => Some(*next),
                        _ => None,
                    };
                }
                at == Some(0)
            }
            PathError::NoArray { value, .. } if matches!(**value, Value::Array { .. }) => from == 0,
            PathError::NoElement { count, .. } => {
                let held = blocks
                    .get(&from)
                    .or(blocks.get(&from.wrapping_sub(ARRAY_HEADER)));
                let length = match held {
                    Some(Block::List { items, .. }) => Some(items.len()),
                    Some(Block::Numbers(numbers)) => Some(numbers.len()),
                    Some(Block::Names(names)) => Some(names.len()),
                    Some(Block::Room(room)) => Some(*room as usize),
                    _ => None,
                };
                length == Some(*count as usize)
            }
            _ => return self.count_unknown(is_alive),
        };
        self.tally.refused += 1;
        self.count(is_right, miss.reached);
    }

    fn count(&mut self, is_right: bool, life: Life) {
        assert!(is_right || life != Life::Allocated, "wrong and not marked");
        match (life, is_right) {
            (Life::Allocated, _) => self.tally.right += 1,
            (_, is_right) => {
                self.tally.marked += 1;
                self.tally.needless += u32::from(is_right && !self.is_damaged);
            }
        }
    }

    fn count_unknown(&mut self, is_alive: bool) {
        self.tally.unknown += 1;
        self.tally.needless += u32::from(is_alive && !self.is_damaged);
    }
}

/// The last type is a `var` parameter.
fn read_symbols(written: Names) -> (Symbols, [u32; KINDS as usize], u32) {
    let mut info = DebugInfo::new("Shop.pas");
    let text = info.text();
    let is_whole = written == Names::WithUnits;
    let name = |unit: &str, class: &str| match is_whole {
        true => format!("@{unit}@{class}"),
        false => class.to_owned(),
    };
    let fields = [
        ("FName", 4, text),
        ("FPrice", 8, CURRENCY),
        ("FNext", 16, 0),
    ];
    let item = info.class_with(&name("Shop", "TItem"), None, 24, &fields);
    let fields = [("FSold", 24, DOUBLE)];
    let class = info.class_with(&name("Shop", "TDiscount"), Some(item), 32, &fields);
    if written == Names::BesideForeign {
        info.unit("Shop");
        info.type_of_unit("TItem", item - 1);
        info.type_of_unit("TDiscount", class - 1);
    }
    let numbers = info.dynamic_array(INTEGER);
    let kinds = [("knNone", 0), ("knCash", 1), ("knCard", 2)];
    let kind = info.enumeration("TKind", 0x10, &kinds);
    let names = info.dynamic_array(kind);
    info.class_with(&name("System", "TObject"), None, 4, &[]);
    let pointer = info.visible_pointer(INTEGER);
    let parts = ["FItems", "FCount", "FTypeInfo"].into_iter().zip([0, 4, 8]);
    let parts: Vec<_> = parts
        .zip([pointer, INTEGER, pointer])
        .map(|((name, offset), ty)| (name, offset, ty))
        .collect();
    let helper = info.record_with("TListHelper", 24, &parts);
    let arguments = if is_whole {
        "14Shop@TDiscount"
    } else {
        "9TDiscount"
    };
    let generic = format!("%TList__1$p{arguments}%");
    let generic = name("System@Generics@Collections", &generic);
    if written == Names::BesideForeign {
        let fields = [("FCount", 4, INTEGER), ("FFirst", 8, pointer)];
        info.class_with("%TList__1$i%", None, 28, &fields);
    }
    let list = info.class_with(&generic, None, 28, &[("FListHelper", 4, helper)]);
    let items = info.dynamic_array(pointer);
    let fields = [("FList", 4, items), ("FCount", 8, INTEGER)];
    info.class_with(&name("System@Classes", "TList"), None, 16, &fields);
    let price = info.reference(CURRENCY);
    info.line(1, 0, 1);
    let exe = info.build_exe();
    let types = [class, text, numbers, names, list];
    (Symbols::read(exe).unwrap(), types, price)
}

fn read_number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |number| number.parse().unwrap())
}

#[test]
fn a_value_is_right_or_marked_or_unknown() {
    let seed = read_number("SEED", 0);
    let known = NAMES.map(read_symbols);
    let mut whole = Tally::default();
    for round in seed..seed + read_number("ROUNDS", 400) {
        let mut world = World::new(round);
        for step in 0..60 {
            world.play();
            let is_damaged = step == 59 && round % 2 == 1;
            if is_damaged {
                world.damage();
            }
            if step % 6 != 5 {
                continue;
            }
            let names = usize::try_from(round / 2 % 3).unwrap();
            let (symbols, types, price) = &known[names];
            let pieces = Pieces(&world.heap.memory);
            let mut judge = Judge {
                world: &world,
                program: Program {
                    memory: &pieces,
                    symbols,
                    base: Address(0),
                    frame: None,
                },
                types: *types,
                price: *price,
                is_damaged,
                names: NAMES[names],
                tally: Tally::default(),
            };
            let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                judge.check_all();
                judge.tally
            }));
            let tally = checked.unwrap_or_else(|_| panic!("SEED={round}, step {step}"));
            whole.right += tally.right;
            whole.marked += tally.marked;
            whole.unknown += tally.unknown;
            whole.needless += tally.needless;
            whole.other_array += tally.other_array;
            whole.refused += tally.refused;
        }
    }
    println!("{whole:?}");
    assert_eq!(whole.needless, 0);
    assert!(whole.other_array < whole.right / 20);
    // The rule must not hold because nothing is shown.
    assert!(whole.right > whole.marked / 2 && whole.marked > 0 && whole.refused > 0);
}

struct Counted<'a> {
    bytes: &'a [u8],
    reads: std::cell::Cell<u32>,
}

impl Memory for Counted<'_> {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        self.reads.set(self.reads.get() + 1);
        let start = usize::try_from(at.0).unwrap();
        let end = start.saturating_add(into.len());
        into.copy_from_slice(self.bytes.get(start..end).ok_or(Unreadable(at))?);
        Ok(())
    }

    fn find_end(&self, at: Address) -> Result<Address, Unreadable> {
        Err(Unreadable(at))
    }
}

/// Nothing here means anything. Half of the words lead to other words.
#[test]
fn random_bytes_end_every_question_soon() {
    const SIZE: u32 = 0x8000;
    let (symbols, types, price) = read_symbols(Names::WithUnits);
    for seed in 0..60 {
        let mut dice = Dice((seed + 1) * 0x9e37_79b9);
        let mut words = Vec::new();
        for _ in 0..SIZE / 4 {
            words.push(match dice.roll(4) {
                0 | 1 => 4 * dice.roll(SIZE / 4),
                2 => dice.roll(40),
                _ => dice.roll(u32::MAX),
            });
        }
        let bytes: Vec<_> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let memory = Counted {
            bytes: &bytes,
            reads: 0.into(),
        };
        let program = Program {
            memory: &memory,
            symbols: &symbols,
            base: Address(0),
            frame: None,
        };
        let steps = [
            Step::Field("FNext"),
            Step::Element("0"),
            Step::Field("FName"),
        ];
        for at in (0x100..0x900).step_by(4) {
            for ty in types.iter().chain([&price]) {
                let place = Place::new(Address(at), TypeId(*ty));
                memory.reads.set(0);
                let part = Part {
                    characters: 2000,
                    elements: 100,
                    long_elements: 100,
                    ..Part::BRIEF
                };
                program.show_part(place, part);
                let _ = program.walk(place, "Item", &steps);
                program.list_fields(place, 0, 100);
                assert!(memory.reads.get() < 20_000, "SEED={seed}, {at:x}");
            }
        }
    }
}
