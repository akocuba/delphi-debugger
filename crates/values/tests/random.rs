//! One rule for every program and every damage: a value is right, or it is
//! marked, or it is unknown. Nobody would notice a wrong value without a mark.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;

use fixtures::{CURRENCY, DebugInfo, DelphiHeap, INTEGER, MemoryPieces};
use symbols::{Symbols, TypeId};
use values::{Address, Life, Memory, PathError, Place, Program, Text, Unreadable, Value};

const CLASS: u32 = 0x1400;
const PARENT: u32 = 0x1800;
/// Variables of the program, objects first, then as many texts.
const VARIABLES: u32 = 0x100;
const COUNT: u32 = 6;
const TEXT_HEADER: u32 = 12;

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
    Object { price: i64, name: u32, next: u32 },
    Text(Vec<u16>),
}

struct World {
    dice: Dice,
    heap: DelphiHeap,
    blocks: HashMap<u32, Block>,
    variables: Vec<u32>,
}

impl World {
    fn new(seed: u64) -> Self {
        let mut heap = DelphiHeap::default();
        heap.memory.put_class(PARENT, "Shop", "TItem", 28, 0);
        heap.memory
            .put_class(CLASS, "Shop", "TDiscount", 32, PARENT);
        Self {
            dice: Dice((seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)),
            heap,
            blocks: HashMap::new(),
            variables: vec![0; 2 * COUNT as usize],
        }
    }

    /// What some variable holds, even when that block is free.
    fn pick(&mut self, is_text: bool) -> u32 {
        let first = if is_text { COUNT } else { 0 };
        self.variables[(first + self.dice.roll(COUNT)) as usize]
    }

    fn play(&mut self) {
        match self.dice.roll(6) {
            0 | 1 => self.create_object(),
            2 | 3 => self.create_text(),
            _ if !self.blocks.is_empty() => self.free_one(),
            _ => {}
        }
    }

    fn create_object(&mut self) {
        let at = self.heap.allocate(32);
        let price = i64::from(self.dice.roll(1_000_000)) - 500_000;
        let (name, next) = (self.pick(true), self.pick(false));
        let memory = &mut self.heap.memory;
        memory.put_word(at, CLASS);
        memory.put_word(at + 4, name);
        memory.put(at + 8, &price.to_le_bytes());
        memory.put_word(at + 16, next);
        self.blocks.insert(at, Block::Object { price, name, next });
        self.remember(0, at);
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

    fn remember(&mut self, first: u32, value: u32) {
        let index = first + self.dice.roll(COUNT);
        self.variables[index as usize] = value;
        self.heap.memory.put_word(VARIABLES + 4 * index, value);
    }

    /// Variables keep the address, as in every program that forgets one.
    fn free_one(&mut self) {
        let mut all: Vec<_> = self.blocks.keys().copied().collect();
        all.sort_unstable();
        let at = all[self.dice.roll(u32::try_from(all.len()).unwrap()) as usize];
        if let Some(Block::Text(_)) = self.blocks.remove(&at) {
            // Delphi counts references down before it frees a text.
            let is_counted = self.dice.roll(2) == 0;
            let references = u32::from(!is_counted);
            self.heap.memory.put_word(at + 4, references);
        }
        self.heap.free(at);
    }

    /// Writes nonsense into one word that describes a class or a block.
    fn damage(&mut self) {
        let class = [CLASS, PARENT][self.dice.roll(2) as usize];
        let place = match self.dice.roll(3) {
            0 => class - [88, 72, 56, 52, 48][self.dice.roll(5) as usize],
            1 => self.variables[self.dice.roll(COUNT) as usize].wrapping_sub(4),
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
            let size = match block {
                Block::Object { .. } => 32,
                Block::Text(units) => TEXT_HEADER + 2 * u32::try_from(units.len()).unwrap() + 2,
            };
            (at.saturating_sub(3)..at + size).contains(&place)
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
}

struct Judge<'a> {
    world: &'a World,
    program: Program<'a>,
    types: [u32; 2],
    is_damaged: bool,
    tally: Tally,
}

impl Judge<'_> {
    fn place(&self, index: u32) -> Place {
        Place {
            at: Address(VARIABLES + 4 * index),
            ty: TypeId(self.types[usize::from(index >= COUNT)]),
        }
    }

    fn check_all(&mut self) {
        for index in 0..2 * COUNT {
            let at = self.world.variables[index as usize];
            let value = self.program.show(self.place(index));
            match index < COUNT {
                true => {
                    self.check_object(&value, at);
                    for path in [&["FPrice"][..], &["FNext", "FPrice"], &["FName"]] {
                        self.check_path(index, path, at);
                    }
                }
                false => self.check_text(&value, at, Life::Allocated),
            }
        }
    }

    fn check_object(&mut self, value: &Value, at: u32) {
        let is_alive = matches!(self.world.blocks.get(&at), Some(Block::Object { .. }));
        match value {
            Value::Nil => assert_eq!(at, 0),
            Value::Object {
                class,
                at: shown,
                life,
            } => {
                assert_eq!(shown.0, at);
                assert!(class == "TDiscount" || self.is_damaged, "{class}");
                self.count(is_alive, *life);
            }
            Value::Unknown(_) => self.count_unknown(is_alive),
            other => panic!("{other:?}"),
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

    fn check_path(&mut self, index: u32, path: &[&str], from: u32) {
        let blocks = &self.world.blocks;
        let holder = match path {
            [_, _] => match blocks.get(&from) {
                Some(Block::Object { next, .. }) => blocks.get(next),
                _ => None,
            },
            _ => blocks.get(&from),
        };
        let truth = match holder {
            Some(Block::Object { price, name, .. }) => Some((*price, *name)),
            _ => None,
        };
        let found = match self.program.walk(self.place(index), "Item", path) {
            Ok(found) => found,
            Err(PathError::NoObject {
                value: Value::Nil, ..
            }) => {
                return assert!(truth.is_none(), "an object became nil");
            }
            Err(_) => return self.count_unknown(truth.is_some()),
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

fn read_symbols(prefix: &str) -> (Symbols, [u32; 2]) {
    let mut info = DebugInfo::new("Shop.pas");
    let text = info.text();
    let name = |class: &str| format!("{prefix}{class}");
    let fields = [
        ("FName", 4, text),
        ("FPrice", 8, CURRENCY),
        ("FNext", 16, 0),
    ];
    let item = info.class_with(&name("TItem"), None, 24, &fields);
    let fields = [("FPercent", 24, INTEGER)];
    let class = info.class_with(&name("TDiscount"), Some(item), 28, &fields);
    info.line(1, 0, 1);
    let exe = info.build_exe();
    (Symbols::read(exe).unwrap(), [class, text])
}

fn read_number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |number| number.parse().unwrap())
}

#[test]
fn a_value_is_right_or_marked_or_unknown() {
    let seed = read_number("SEED", 0);
    let known = [read_symbols("@Shop@"), read_symbols("")];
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
            let (symbols, types) = &known[usize::from(round % 4 < 2)];
            let pieces = Pieces(&world.heap.memory);
            let mut judge = Judge {
                world: &world,
                program: Program {
                    memory: &pieces,
                    symbols,
                    base: Address(0),
                },
                types: *types,
                is_damaged,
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
        }
    }
    println!("{whole:?}");
    assert_eq!(whole.needless, 0);
    // The rule must not hold because nothing is shown.
    assert!(whole.right > whole.marked / 2 && whole.marked > 0);
}
