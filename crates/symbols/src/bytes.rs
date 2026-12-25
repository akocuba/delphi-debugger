//! Bounds-checked access to an untrusted file.

use crate::Damage;

#[derive(Clone, Copy)]
pub(crate) struct Bytes<'a> {
    data: &'a [u8],
}

impl<'a> Bytes<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    pub fn len(self) -> usize {
        self.data.len()
    }

    pub fn take(self, at: usize, length: usize) -> Result<&'a [u8], Damage> {
        at.checked_add(length)
            .and_then(|end| self.data.get(at..end))
            .ok_or_else(|| {
                Damage::new(at, "data reaches past the end of the file")
                    .because(at.saturating_add(length), self.data.len())
            })
    }

    pub fn u8(self, at: usize) -> Result<u8, Damage> {
        self.array::<1>(at).map(u8::from_le_bytes)
    }

    pub fn u16(self, at: usize) -> Result<u16, Damage> {
        self.array(at).map(u16::from_le_bytes)
    }

    pub fn u32(self, at: usize) -> Result<u32, Damage> {
        self.array(at).map(u32::from_le_bytes)
    }

    pub fn i32(self, at: usize) -> Result<i32, Damage> {
        self.array(at).map(i32::from_le_bytes)
    }

    /// A 32-bit value used as a size or position.
    pub fn size(self, at: usize) -> Result<usize, Damage> {
        to_size(self.u32(at)?, at)
    }

    fn array<const N: usize>(self, at: usize) -> Result<[u8; N], Damage> {
        self.take(at, N)?
            .try_into()
            .map_err(|_| Damage::new(at, "data reaches past the end of the file"))
    }
}

pub(crate) fn to_size(value: u32, at: usize) -> Result<usize, Damage> {
    usize::try_from(value).map_err(|_| overflow(at))
}

/// `base + index * width`
pub(crate) fn offset(base: usize, index: usize, width: usize) -> Result<usize, Damage> {
    index
        .checked_mul(width)
        .and_then(|distance| base.checked_add(distance))
        .ok_or(overflow(base))
}

/// For a description, where a number that does not fit may be cut.
pub(crate) fn to_count(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

pub(crate) fn overflow(at: usize) -> Damage {
    Damage::new(at, "position is too large")
}
