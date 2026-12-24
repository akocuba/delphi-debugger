//! Whether a piece of memory still belongs to somebody.
//!
//! Delphi keeps the bytes of a freed object, so they look alive. Its memory
//! manager, FastMM, writes down which blocks are in use. A block counts as
//! allocated only when everything written about it agrees. A clear mark of a
//! free block is not enough to look for: the last block of a group and a block
//! joined with its neighbour lose it.
//!
//! The word before a block says what it is:
//! - small: the address of its pool, or of the next free block plus 1,
//! - medium: its size and flags. A pool of small blocks is a medium block,
//! - large: its size and flags. After `FreeMem` Windows takes the memory back.

use std::ops::Range;

use crate::{Address, Memory, Unreadable, read_address, read_array};

/// From the best to the worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Life {
    Allocated,
    /// Another memory manager, or this one was stopped in the middle of its work.
    Unconfirmed,
    /// The bytes may be old.
    Freed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub life: Life,
    /// How many bytes fit. Only known for an allocated block.
    pub room: u32,
}

const FREE: u32 = 1;
const MEDIUM: u32 = 2;
const LARGE: u32 = 4;
const POOL: u32 = 6;
const KIND: u32 = 7;
/// The medium block before this one is free, its size is right before this one.
const AFTER_FREE: u32 = 8;
const MEDIUM_SIZE: u32 = 0x7fff_fff0;
/// Medium blocks are cut from pieces of this size.
const MEDIUM_PIECE: u32 = 0x14_0000;
const SMALLEST_MEDIUM: u32 = 2864;

const POOL_HEADER: u32 = 32;
const LARGE_HEADER: u32 = 16;
/// Windows gives out memory in these steps.
const WINDOWS_STEP: u32 = 0x1_0000;

/// Examines the block that begins at `at`. Everything inside the program file
/// itself lives as long as the program.
pub(crate) fn examine(memory: &dyn Memory, image: &Range<u32>, at: Address) -> Block {
    if image.contains(&at.0) {
        return Block {
            life: Life::Allocated,
            room: image.end.saturating_sub(at.0),
        };
    }
    examine_block(memory, at.0).unwrap_or(UNCONFIRMED)
}

const UNCONFIRMED: Block = Block {
    life: Life::Unconfirmed,
    room: 0,
};
const FREED: Block = Block {
    life: Life::Freed,
    room: 0,
};

fn allocated(room: u32) -> Block {
    Block {
        life: Life::Allocated,
        room,
    }
}

fn examine_block(memory: &dyn Memory, at: u32) -> Result<Block, Unreadable> {
    let header = read_before(memory, at, 4)?;
    Ok(match header & KIND {
        0 => examine_small(memory, at, header)?,
        MEDIUM => examine_medium(memory, at, header)?,
        LARGE if at % WINDOWS_STEP == LARGE_HEADER => {
            allocated((header & MEDIUM_SIZE).saturating_sub(LARGE_HEADER))
        }
        // The last free block of a pool has no next one.
        _ if header == FREE => FREED,
        1 => match read_address(memory, Address(header - FREE)) {
            Ok(_) => FREED,
            Err(_) => UNCONFIRMED,
        },
        kind if kind == MEDIUM | FREE => FREED,
        _ => UNCONFIRMED,
    })
}

fn examine_small(memory: &dyn Memory, at: u32, pool: u32) -> Result<Block, Unreadable> {
    let header = read_before(memory, pool, 4)?;
    let whole = match header & KIND {
        POOL => examine_medium(memory, pool, header)?,
        kind if kind == MEDIUM | FREE => FREED,
        _ => UNCONFIRMED,
    };
    if whole.life != Life::Allocated {
        return Ok(whole);
    }
    let kind = read_word(memory, pool)?;
    let in_use = read_before(memory, pool.wrapping_add(24), 4)?;
    let [is_locked, _, low, high] = read_array(memory, Address(kind))?;
    let size = u32::from(u16::from_le_bytes([low, high]));
    let next_unused = read_word(memory, kind.wrapping_add(16))?;
    let current_pool = read_word(memory, kind.wrapping_add(24))?;
    let distance = at.checked_sub(pool.wrapping_add(POOL_HEADER));
    let fits = distance.is_some_and(|distance| {
        size >= 8
            && size.is_multiple_of(8)
            && distance.is_multiple_of(size)
            && distance.saturating_add(size) <= whole.room
    });
    let was_given_out = current_pool != pool || at < next_unused;
    // A thread may have been stopped while it makes this pool. Its first block
    // is counted before the rest is written.
    let is_settled = in_use > 1 || in_use == 1 && is_locked == 0;
    Ok(match fits && was_given_out && is_settled {
        true => allocated(size - 4),
        false => UNCONFIRMED,
    })
}

/// Both neighbours have to agree. A new block may have anything where the word
/// before an old one was, one letter of a text is enough to look like a size.
fn examine_medium(memory: &dyn Memory, at: u32, header: u32) -> Result<Block, Unreadable> {
    let size = header & MEDIUM_SIZE;
    if !(SMALLEST_MEDIUM..=MEDIUM_PIECE).contains(&size) {
        return Ok(UNCONFIRMED);
    }
    let next = read_before(memory, at.wrapping_add(size), 4)?;
    if next & AFTER_FREE != 0 {
        return Ok(match next & MEDIUM {
            0 => UNCONFIRMED,
            _ => FREED,
        });
    }
    let is_last = next == MEDIUM;
    let is_block = match next & KIND {
        MEDIUM | POOL => (SMALLEST_MEDIUM..=MEDIUM_PIECE).contains(&(next & MEDIUM_SIZE)),
        kind => kind == MEDIUM | FREE,
    };
    if !is_last && !is_block {
        return Ok(UNCONFIRMED);
    }
    if header & AFTER_FREE != 0 {
        let distance = read_before(memory, at, 8)?;
        let is_plausible = distance != 0 && distance & 15 == 0 && distance <= MEDIUM_PIECE;
        let previous = match is_plausible {
            true => read_before(memory, at.wrapping_sub(distance), 4)?,
            false => return Ok(UNCONFIRMED),
        };
        if previous & (MEDIUM | FREE) != MEDIUM | FREE || previous & MEDIUM_SIZE != distance {
            return Ok(UNCONFIRMED);
        }
    }
    Ok(allocated(size - 4))
}

fn read_before(memory: &dyn Memory, at: u32, distance: u32) -> Result<u32, Unreadable> {
    read_word(memory, at.wrapping_sub(distance))
}

fn read_word(memory: &dyn Memory, at: u32) -> Result<u32, Unreadable> {
    read_address(memory, Address(at)).map(|word| word.0)
}
