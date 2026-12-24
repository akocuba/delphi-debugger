//! Texts of both kinds. Every number before the characters has to make sense.

use std::ops::RangeInclusive;

use crate::{Address, Life, Part, Program, Reason, Value, heap, read_array, to_units};

/// Before the first character of a text: its encoding, the size of a character,
/// the number of references and the length.
const TEXT_HEADER: u32 = 12;
const UTF_16: u16 = 1200;
const UTF_8: u16 = 65001;
const POLISH: u16 = 1250;
/// Every byte is one character, and the ones below 0x80 are ASCII. Number 0 and
/// 65535 stand for bytes without an encoding.
const EXTENDED_ASCII: [RangeInclusive<u16>; 13] = [
    0..=0,
    437..=437,
    737..=775,
    850..=858,
    860..=863,
    865..=869,
    874..=874,
    1250..=1258,
    20127..=20127,
    20866..=20866,
    21866..=21866,
    28591..=28605,
    65535..=65535,
];
/// Here the second byte of a character may look like a letter.
const DOUBLE_BYTES: [u16; 4] = [932, 936, 949, 950];
const UNKNOWN_CHARACTER: char = char::REPLACEMENT_CHARACTER;

/// A part of a text. Lengths count what `Length` in Delphi does: UTF-16 units,
/// or bytes in an `AnsiString`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    /// Characters that cannot be read are U+FFFD.
    pub units: Vec<u16>,
    /// The Windows number of the encoding, for a text of bytes.
    pub code_page: Option<u16>,
    /// How many come before the read ones.
    pub from: u32,
    pub read: u32,
    pub length: u32,
    pub life: Life,
}

impl Program<'_> {
    pub(crate) fn show_text(
        &self,
        at: Address,
        is_ansi: bool,
        part: Part,
    ) -> Result<Value, Reason> {
        let from = part.from;
        if at.0 == 0 {
            return Ok(Value::Text(Text {
                units: Vec::new(),
                code_page: None,
                from,
                read: 0,
                length: 0,
                life: Life::Allocated,
            }));
        }
        let Some(start) = at.0.checked_sub(TEXT_HEADER).map(Address) else {
            return Err(Reason::NotText(at));
        };
        let block = heap::examine(self.memory, &self.image(), start);
        let wrong = match block.life {
            Life::Freed => Reason::Freed(at),
            _ => Reason::NotText(at),
        };
        let header: [u8; TEXT_HEADER as usize] = read_array(self.memory, start)?;
        let [encoding, _, size, _, a, b, c, d, e, f, g, h] = header;
        let encoding = u16::from_le_bytes([encoding, header[1]]);
        let size = u16::from_le_bytes([size, header[3]]);
        let references = i32::from_le_bytes([a, b, c, d]);
        let length = u32::from_le_bytes([e, f, g, h]);
        let is_kind = match is_ansi {
            true => size == 1 && encoding != UTF_16,
            false => (encoding, size) == (UTF_16, 2),
        };
        let size = u32::from(size);
        let end = length
            .checked_mul(size)
            .and_then(|bytes| at.0.checked_add(bytes))
            .and_then(|end| Some((end, end.checked_add(size)?)));
        let Some((zero, end)) = end.filter(|_| is_kind && length > 0) else {
            return Err(wrong);
        };
        let fits = block.life != Life::Allocated || end - start.0 <= block.room;
        if !fits || !self.is_zero(zero, end) {
            return Err(wrong);
        }
        let first = from.min(length);
        let read = (length - first).min(part.characters);
        let mut bytes = vec![0; (size * read) as usize];
        self.memory.read(Address(at.0 + size * first), &mut bytes)?;
        Ok(Value::Text(Text {
            units: match is_ansi {
                true => decode(&bytes, encoding, first > 0).encode_utf16().collect(),
                false => to_units(&bytes),
            },
            code_page: is_ansi.then_some(encoding),
            from,
            read,
            length,
            // Without references Delphi gives the memory back.
            life: match references {
                0 => Life::Freed,
                _ => block.life,
            },
        }))
    }

    fn is_zero(&self, from: u32, to: u32) -> bool {
        (from..to).all(|at| read_array(self.memory, Address(at)) == Ok([0]))
    }
}

/// A part may begin inside a character.
fn decode(bytes: &[u8], encoding: u16, is_part: bool) -> String {
    if encoding == UTF_8 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let is_extended = EXTENDED_ASCII.iter().any(|own| own.contains(&encoding));
    let readable = match DOUBLE_BYTES.contains(&encoding) && !is_part {
        _ if is_extended => bytes.len(),
        true => bytes.iter().take_while(|byte| byte.is_ascii()).count(),
        false => 0,
    };
    let decode = |(index, byte): (usize, &u8)| match (byte.checked_sub(0x80), encoding) {
        _ if index >= readable => UNKNOWN_CHARACTER,
        (None, _) => char::from(*byte),
        (Some(index), POLISH) => POLISH_CHARACTERS
            .get(usize::from(index))
            .and_then(|unit| char::from_u32((*unit).into()))
            .unwrap_or(UNKNOWN_CHARACTER),
        _ => UNKNOWN_CHARACTER,
    };
    bytes.iter().enumerate().map(decode).collect()
}

/// Windows-1250 from 0x80 on.
#[rustfmt::skip]
const POLISH_CHARACTERS: [u16; 128] = [
    0x20ac, 0xfffd, 0x201a, 0xfffd, 0x201e, 0x2026, 0x2020, 0x2021,
    0xfffd, 0x2030, 0x0160, 0x2039, 0x015a, 0x0164, 0x017d, 0x0179,
    0xfffd, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
    0xfffd, 0x2122, 0x0161, 0x203a, 0x015b, 0x0165, 0x017e, 0x017a,
    0x00a0, 0x02c7, 0x02d8, 0x0141, 0x00a4, 0x0104, 0x00a6, 0x00a7,
    0x00a8, 0x00a9, 0x015e, 0x00ab, 0x00ac, 0x00ad, 0x00ae, 0x017b,
    0x00b0, 0x00b1, 0x02db, 0x0142, 0x00b4, 0x00b5, 0x00b6, 0x00b7,
    0x00b8, 0x0105, 0x015f, 0x00bb, 0x013d, 0x02dd, 0x013e, 0x017c,
    0x0154, 0x00c1, 0x00c2, 0x0102, 0x00c4, 0x0139, 0x0106, 0x00c7,
    0x010c, 0x00c9, 0x0118, 0x00cb, 0x011a, 0x00cd, 0x00ce, 0x010e,
    0x0110, 0x0143, 0x0147, 0x00d3, 0x00d4, 0x0150, 0x00d6, 0x00d7,
    0x0158, 0x016e, 0x00da, 0x0170, 0x00dc, 0x00dd, 0x0162, 0x00df,
    0x0155, 0x00e1, 0x00e2, 0x0103, 0x00e4, 0x013a, 0x0107, 0x00e7,
    0x010d, 0x00e9, 0x0119, 0x00eb, 0x011b, 0x00ed, 0x00ee, 0x010f,
    0x0111, 0x0144, 0x0148, 0x00f3, 0x00f4, 0x0151, 0x00f6, 0x00f7,
    0x0159, 0x016f, 0x00fa, 0x0171, 0x00fc, 0x00fd, 0x0163, 0x02d9,
];
