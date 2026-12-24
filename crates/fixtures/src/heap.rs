//! The memory of a Delphi program as its memory manager writes it.
//!
//! Written from observations of real programs, apart from the reader. Only what
//! the manager writes itself is here, a test fills the blocks.

use std::collections::BTreeMap;

use crate::MemoryPieces;

/// Type records of small blocks lie in the program file.
const KINDS: u32 = 0x2000;
const PIECE: u32 = 0x0800_0000;
const PIECE_SIZE: u32 = 0x14_0000;
const LARGE: u32 = 0x1000_0000;
const LARGE_SIZE: u32 = 0x10_0000;
const SMALL_SIZES: [u32; 10] = [16, 24, 32, 40, 48, 104, 256, 512, 1040, 2608];
const BLOCKS_IN_POOL: u32 = 4;
const SMALLEST_MEDIUM: u32 = 2864;

pub struct DelphiHeap {
    pub memory: MemoryPieces,
    /// Medium blocks in order: address, size with the header, is it free.
    medium: Vec<(u32, u32, bool)>,
    pools: BTreeMap<u32, Pool>,
    large_blocks: u32,
}

struct Pool {
    kind: usize,
    first_free: u32,
    in_use: u32,
    given_out: u32,
}

impl Default for DelphiHeap {
    fn default() -> Self {
        let mut heap = Self {
            memory: MemoryPieces::default(),
            medium: vec![(PIECE + 32, PIECE_SIZE - 32, true)],
            pools: BTreeMap::new(),
            large_blocks: 0,
        };
        for (kind, size) in SMALL_SIZES.into_iter().enumerate() {
            let size = size << 16;
            heap.memory.put(kind_at(kind), &[0; 32]);
            heap.memory.put_word(kind_at(kind), size);
        }
        heap.write_medium();
        heap
    }
}

impl DelphiHeap {
    pub fn allocate(&mut self, size: u32) -> u32 {
        let at = self.find_block(size);
        // The rest of an empty block stays unreadable to keep tests fast.
        self.memory.put_word(at, 0);
        at
    }

    fn find_block(&mut self, size: u32) -> u32 {
        if let Some(kind) = SMALL_SIZES.iter().position(|room| size + 4 <= *room) {
            return self.allocate_small(kind);
        }
        if size < 0x4_0000 {
            return self.allocate_medium((size + 4).next_multiple_of(16), 2);
        }
        let at = LARGE + LARGE_SIZE * self.large_blocks + 16;
        let whole = (size + 20).next_multiple_of(0x1_0000);
        self.memory.put_word(at - 4, whole | 4);
        self.large_blocks += 1;
        at
    }

    pub fn free(&mut self, at: u32) {
        if at >= LARGE {
            self.memory.remove(at - 16, LARGE_SIZE);
            return;
        }
        let pool = self.pools.range(..at).next_back().map(|(pool, _)| *pool);
        match pool.filter(|pool| at < pool + self.medium_size(*pool)) {
            Some(pool) => self.free_small(pool, at),
            None => self.free_medium(at),
        }
    }

    /// Marks blocks of this size as being worked on by a stopped thread.
    pub fn lock(&mut self, size: u32) {
        let kind = SMALL_SIZES.iter().position(|room| size + 4 <= *room);
        self.memory.put(kind_at(kind.unwrap_or(0)), &[1]);
    }

    fn allocate_small(&mut self, kind: usize) -> u32 {
        let size = SMALL_SIZES[kind];
        let open = self.pools.iter().find(|(_, pool)| {
            pool.kind == kind && (pool.first_free != 0 || pool.given_out < BLOCKS_IN_POOL)
        });
        let at = match open.map(|(at, _)| *at) {
            Some(at) => at,
            None => {
                let whole = (32 + size * BLOCKS_IN_POOL + 4).next_multiple_of(16);
                let at = self.allocate_medium(whole, 6);
                let pool = Pool {
                    kind,
                    first_free: 0,
                    in_use: 0,
                    given_out: 0,
                };
                self.pools.insert(at, pool);
                at
            }
        };
        let Some(pool) = self.pools.get_mut(&at) else {
            return 0;
        };
        pool.in_use += 1;
        let block = match pool.first_free {
            0 => {
                pool.given_out += 1;
                at + 32 + size * (pool.given_out - 1)
            }
            free => {
                pool.first_free = self.memory.word(free - 4) - 1;
                free
            }
        };
        self.memory.put_word(block - 4, at);
        self.write_pool(at);
        block
    }

    /// The last block of a pool keeps its header, because the pool goes away.
    fn free_small(&mut self, at: u32, block: u32) {
        let Some(pool) = self.pools.get_mut(&at) else {
            return;
        };
        pool.in_use -= 1;
        if pool.in_use > 0 {
            self.memory.put_word(block - 4, pool.first_free + 1);
            pool.first_free = block;
            self.write_pool(at);
            return;
        }
        let kind = kind_at(pool.kind);
        self.memory.put_word(at + 20, 0);
        self.pools.remove(&at);
        // Only the last pool is written there, and most of it stays.
        if self.memory.word(kind + 24) == at {
            self.memory.put_word(kind + 20, 0);
        }
        self.free_medium(at);
    }

    fn allocate_medium(&mut self, whole: u32, flags: u32) -> u32 {
        let whole = whole.max(SMALLEST_MEDIUM);
        let fits = |block: &(u32, u32, bool)| block.2 && block.1 >= whole;
        let Some(index) = self.medium.iter().position(fits) else {
            panic!("the test needs too much memory");
        };
        let (at, size, _) = self.medium[index];
        self.medium[index] = (at, whole, false);
        if size > whole {
            self.medium
                .insert(index + 1, (at + whole, size - whole, true));
        }
        self.memory.put_word(at - 4, whole | flags);
        self.write_medium();
        at
    }

    /// Joins free neighbours. A joined block keeps its old header.
    fn free_medium(&mut self, at: u32) {
        let Some(mut index) = self.medium.iter().position(|block| block.0 == at) else {
            return;
        };
        self.medium[index].2 = true;
        if self.medium.get(index + 1).is_some_and(|next| next.2) {
            self.medium[index].1 += self.medium.remove(index + 1).1;
        }
        if index > 0 && self.medium[index - 1].2 {
            let joined = self.medium.remove(index);
            index -= 1;
            self.medium[index].1 += joined.1;
        }
        self.write_medium();
    }

    /// Flags of all blocks. The end of the piece counts as a block in use.
    fn write_medium(&mut self) {
        let mut after_free = 0;
        for (at, size, is_free) in &self.medium {
            let kind = match is_free {
                true => 3,
                false => self.memory.word(at - 4) & 6,
            };
            self.memory.put_word(at - 4, size | kind | after_free);
            after_free = 0;
            if *is_free {
                self.memory.put_word(at + size - 8, *size);
                after_free = 8;
            }
        }
        self.memory.put_word(PIECE + PIECE_SIZE - 4, 2 | after_free);
    }

    fn medium_size(&self, at: u32) -> u32 {
        self.memory.word(at - 4) & 0x7fff_fff0
    }

    fn write_pool(&mut self, at: u32) {
        let Some(pool) = self.pools.get(&at) else {
            return;
        };
        let (kind, size) = (kind_at(pool.kind), SMALL_SIZES[pool.kind]);
        self.memory.put_word(at, kind);
        self.memory.put_word(at + 16, pool.first_free);
        self.memory.put_word(at + 20, pool.in_use);
        let next = at + 32 + size * pool.given_out;
        let last = at + 32 + size * (BLOCKS_IN_POOL - 1);
        let is_new = pool.given_out == 1 && pool.in_use == 1;
        if is_new || self.memory.word(kind + 24) == at {
            self.memory.put_word(kind, size << 16);
            self.memory.put_word(kind + 16, next);
            self.memory.put_word(kind + 20, last);
            self.memory.put_word(kind + 24, at);
        }
    }
}

fn kind_at(kind: usize) -> u32 {
    KINDS + 32 * u32::try_from(kind).unwrap_or(0)
}
