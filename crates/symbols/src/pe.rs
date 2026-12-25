//! Headers of a 32-bit Windows program.

use crate::bytes::{Bytes, offset, overflow, to_count};
use crate::{Damage, Rva, SymbolsError};

const I386: u16 = 0x14c;
const PE32: u16 = 0x10b;
const SECTION_SIZE: usize = 40;
const IMPORT_SIZE: usize = 20;

/// Compilation time and size of a program, the same in the file and in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExeIdentity {
    /// Seconds since 1970, UTC.
    pub linked_at: u32,
    pub image_size: u32,
}

#[derive(Debug)]
pub(crate) struct Headers {
    pub identity: ExeIdentity,
    pub sections: Vec<Section>,
    /// Where the code expects the program to be loaded.
    pub image_base: u32,
    imports: u32,
}

#[derive(Debug)]
pub(crate) struct Section {
    pub is_debug: bool,
    pub rva: u32,
    pub virtual_size: u32,
    pub start: usize,
    pub end: usize,
}

pub(crate) fn read_headers(file: Bytes) -> Result<Headers, SymbolsError> {
    let is_program = file.take(0, 2).is_ok_and(|mark| mark == b"MZ");
    if !is_program {
        return Err(SymbolsError::NotWin32Program);
    }
    let pe = file.size(0x3c)?;
    let field = |distance| offset(pe, 1, distance);
    if file.take(pe, 4)? != b"PE\0\0" {
        return Err(SymbolsError::NotWin32Program);
    }
    let optional = field(24)?;
    if file.u16(field(4)?)? != I386 || file.u16(optional)? != PE32 {
        return Err(SymbolsError::NotWin32Program);
    }
    let count = usize::from(file.u16(field(6)?)?);
    let table = offset(optional, 1, usize::from(file.u16(field(20)?)?))?;
    let sections = (0..count)
        .map(|index| read_section(file, offset(table, index, SECTION_SIZE)?))
        .collect::<Result<_, Damage>>()?;
    Ok(Headers {
        identity: ExeIdentity {
            linked_at: file.u32(field(8)?)?,
            image_size: file.u32(field(80)?)?,
        },
        sections,
        image_base: file.u32(field(52)?)?,
        imports: file.u32(field(128)?)?,
    })
}

fn read_section(file: Bytes, at: usize) -> Result<Section, Damage> {
    let start = file.size(offset(at, 1, 20)?)?;
    let end = offset(start, 1, file.size(offset(at, 1, 16)?)?)?;
    if end > file.len() {
        let reason = "the file is incomplete, a section ends past the end of the file";
        return Err(Damage::new(at, reason).because(end, file.len()));
    }
    Ok(Section {
        is_debug: file.take(at, 8)? == b".debug\0\0",
        virtual_size: file.u32(offset(at, 1, 8)?)?,
        rva: file.u32(offset(at, 1, 12)?)?,
        start,
        end,
    })
}

impl Headers {
    /// Turns the section number and distance used by debug records into an address.
    pub fn to_rva(&self, section: u16, distance: u32, at: usize) -> Result<Rva, Damage> {
        self.find_section(section, at)?.to_rva(distance, at)
    }

    pub fn find_section(&self, number: u16, at: usize) -> Result<&Section, Damage> {
        let number = usize::from(number);
        number
            .checked_sub(1)
            .and_then(|index| self.sections.get(index))
            .ok_or_else(|| {
                Damage::new(at, "section number outside the program")
                    .because(number, self.sections.len())
            })
    }

    pub fn to_position(&self, rva: u32) -> Result<usize, Damage> {
        self.sections
            .iter()
            .filter_map(|section| {
                let distance = usize::try_from(rva.checked_sub(section.rva)?).ok()?;
                let position = section.start.checked_add(distance)?;
                (position < section.end).then_some(position)
            })
            .next()
            .ok_or(overflow(0))
    }
}

impl Section {
    pub fn to_rva(&self, distance: u32, at: usize) -> Result<Rva, Damage> {
        Some(distance)
            .filter(|distance| *distance <= self.virtual_size)
            .and_then(|distance| self.rva.checked_add(distance))
            .map(Rva)
            .ok_or_else(|| {
                Damage::new(at, "address outside its section")
                    .because(to_count(distance), to_count(self.virtual_size))
            })
    }
}

/// Counts imported libraries whose name ends with `.bpl`.
pub(crate) fn count_packages(file: Bytes, headers: &Headers) -> Result<usize, Damage> {
    if headers.imports == 0 {
        return Ok(0);
    }
    let table = headers.to_position(headers.imports)?;
    let mut packages = 0_usize;
    for index in 0.. {
        let name = file.u32(offset(offset(table, index, IMPORT_SIZE)?, 1, 12)?)?;
        if name == 0 {
            break;
        }
        if read_text(file, headers.to_position(name)?)?
            .to_ascii_lowercase()
            .ends_with(b".bpl")
        {
            packages = packages.saturating_add(1);
        }
    }
    Ok(packages)
}

fn read_text(file: Bytes, at: usize) -> Result<Vec<u8>, Damage> {
    let mut text = Vec::new();
    for index in 0..260 {
        match file.u8(offset(at, index, 1)?)? {
            0 => break,
            byte => text.push(byte),
        }
    }
    Ok(text)
}
