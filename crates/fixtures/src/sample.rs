//! Debug information for the Win32 sample program.
//!
//! The sample keeps a table right before its interesting procedures. It
//! starts with a mark, so no address has to be written down here.

use crate::{DOUBLE, DebugInfo, INTEGER, Procedure};

const MARK: &[u8] = b"DELPHI-DBG-TEST:";
/// The length of the table behind the mark.
const WORDS: usize = 29;
pub const SAMPLE_FILE: &str = "Sample.pas";
pub const SAMPLE_CLASS: &str = "@Sample@TSample";

/// Line numbers given to the procedure `Sample.TSample.Compute`.
pub struct SampleLines;

impl SampleLines {
    pub const BEGIN: u16 = 10;
    /// `Doubled := Count * 2`
    pub const DOUBLE_COUNT: u16 = 11;
    /// `Product := Product * 2`
    pub const DOUBLE_PRODUCT: u16 = 12;
    pub const END: u16 = 14;
    /// `begin` of `Sample.TSample.Total`, which calls `Compute` through a library.
    pub const TOTAL: u16 = 30;
    pub const APPLY: u16 = 31;
    pub const TOTAL_END: u16 = 32;
    /// `begin` of `Sample.TSample.Fail`, which raises an exception.
    pub const FAIL: u16 = 40;
    pub const RAISE: u16 = 41;
    pub const FAIL_END: u16 = 42;
    /// `begin` of `Sample.TSample.Descend`, which calls itself.
    pub const DESCEND: u16 = 50;
    pub const DEEPER: u16 = 51;
    pub const COUNT_LEVEL: u16 = 52;
    pub const DESCEND_END: u16 = 53;
    /// `begin` of `Sample.TSample.Rest`, which waits in Windows.
    pub const REST: u16 = 60;
    pub const WAIT: u16 = 61;
    pub const REST_END: u16 = 62;
    /// `begin` of `Sample.TSample.Spin`, which calls itself.
    pub const SPIN: u16 = 70;
    /// A whole loop and the call.
    pub const LOOP: u16 = 71;
    pub const LOOP_LEVEL: u16 = 72;
    pub const SPIN_END: u16 = 73;
}

/// Returns the sample with debug information, or `None` if it has no table.
pub fn add_debug_info(sample: &[u8]) -> Option<Vec<u8>> {
    let mark = sample.windows(MARK.len()).position(|bytes| bytes == MARK)?;
    let word = |index: usize| read32(sample, mark + MARK.len() + 4 * index);
    let [line11, line12, line14, length, product] =
        [word(0)?, word(1)?, word(2)?, word(3)?, word(4)?];
    let [apply, total, line31, line32, total_length] =
        [word(5)?, word(6)?, word(7)?, word(8)?, word(9)?];
    let [raise, fail, line41, line42, fail_length] =
        [word(10)?, word(11)?, word(12)?, word(13)?, word(14)?];
    let [descend, line51, line52, line53, descend_length] =
        [word(15)?, word(16)?, word(17)?, word(18)?, word(19)?];
    let [rest, line61, line62, rest_length] = [word(20)?, word(21)?, word(22)?, word(23)?];
    let [spin, line71, line72, line73, spin_length] =
        [word(24)?, word(25)?, word(26)?, word(27)?, word(28)?];
    let code = u32::try_from(mark + MARK.len() + 4 * WORDS).ok()?;
    let sections = read_sections(sample)?;
    let find = |matches: &dyn Fn(&Section) -> bool| {
        let index = sections.iter().position(matches)?;
        Some((u16::try_from(index + 1).ok()?, &sections[index]))
    };
    let (text, section) =
        find(&|section| (section.start..section.start + section.size).contains(&code))?;
    let start = code - section.start;
    let pe = usize::try_from(read32(sample, 0x3c)?).ok()?;
    let product = product - read32(sample, pe + 52)?;
    let (data, data_section) =
        find(&|section| (section.rva..section.rva + section.virtual_size).contains(&product))?;

    let mut info = DebugInfo::new(SAMPLE_FILE);
    let class = info.class(SAMPLE_CLASS);
    info.procedure(&Procedure {
        name: "@Sample@TSample@Compute$qqri",
        section: text,
        distance: start,
        length,
        frame_start: line11,
        frame_end: line14,
        locals: &[
            ("Self", -4, class),
            ("Count", -8, INTEGER),
            ("Doubled", -12, INTEGER),
            ("$1", -12, INTEGER),
        ],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Lists@Apply$qqrv",
        section: text,
        distance: start + apply,
        length: total - apply,
        frame_start: 0,
        frame_end: 0,
        locals: &[],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Sample@TSample@Total$qqri",
        section: text,
        distance: start + total,
        length: total_length,
        frame_start: line31,
        frame_end: line32,
        locals: &[("Amount", -4, INTEGER)],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@System@@RaiseExcept$qqrv",
        section: text,
        distance: start + raise,
        length: fail - raise,
        frame_start: 0,
        frame_end: 0,
        locals: &[],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Sample@TSample@Fail$qqri",
        section: text,
        distance: start + fail,
        length: fail_length,
        frame_start: line41,
        frame_end: line42,
        locals: &[("Reason", -4, INTEGER)],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Sample@TSample@Descend$qqri",
        section: text,
        distance: start + descend,
        length: descend_length,
        frame_start: line51,
        frame_end: line53,
        locals: &[("Depth", -4, INTEGER)],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Sample@TSample@Rest$qqrv",
        section: text,
        distance: start + rest,
        length: rest_length,
        frame_start: line61,
        frame_end: line62,
        locals: &[],
        registers: &[],
    });
    info.procedure(&Procedure {
        name: "@Sample@TSample@Spin$qqrii",
        section: text,
        distance: start + spin,
        length: spin_length,
        frame_start: line71,
        frame_end: line73,
        locals: &[("Depth", -4, INTEGER), ("Rounds", -8, INTEGER)],
        registers: &[],
    });
    info.global("@Sample@Product", data, product - data_section.rva, DOUBLE);
    info.line(text, start, SampleLines::BEGIN);
    info.line(text, start + line11, SampleLines::DOUBLE_COUNT);
    info.line(text, start + line12, SampleLines::DOUBLE_PRODUCT);
    info.line(text, start + line14, SampleLines::END);
    info.line(text, start + total, SampleLines::TOTAL);
    info.line(text, start + total + line31, SampleLines::APPLY);
    info.line(text, start + total + line32, SampleLines::TOTAL_END);
    info.line(text, start + fail, SampleLines::FAIL);
    info.line(text, start + fail + line41, SampleLines::RAISE);
    info.line(text, start + fail + line42, SampleLines::FAIL_END);
    info.line(text, start + descend, SampleLines::DESCEND);
    info.line(text, start + descend + line51, SampleLines::DEEPER);
    info.line(text, start + descend + line52, SampleLines::COUNT_LEVEL);
    info.line(text, start + descend + line53, SampleLines::DESCEND_END);
    info.line(text, start + rest, SampleLines::REST);
    info.line(text, start + rest + line61, SampleLines::WAIT);
    info.line(text, start + rest + line62, SampleLines::REST_END);
    info.line(text, start + spin, SampleLines::SPIN);
    info.line(text, start + spin + line71, SampleLines::LOOP);
    info.line(text, start + spin + line72, SampleLines::LOOP_LEVEL);
    info.line(text, start + spin + line73, SampleLines::SPIN_END);
    let mut exe = sample.to_vec();
    exe.extend(info.build());
    Some(exe)
}

struct Section {
    rva: u32,
    virtual_size: u32,
    start: u32,
    size: u32,
}

fn read_sections(exe: &[u8]) -> Option<Vec<Section>> {
    let pe = usize::try_from(read32(exe, 0x3c)?).ok()?;
    let count = read32(exe, pe + 4)? >> 16;
    let table = pe + 24 + usize::try_from(read32(exe, pe + 20)? & 0xffff).ok()?;
    (0..usize::try_from(count).ok()?)
        .map(|index| {
            let at = table + 40 * index;
            Some(Section {
                virtual_size: read32(exe, at + 8)?,
                rva: read32(exe, at + 12)?,
                size: read32(exe, at + 16)?,
                start: read32(exe, at + 20)?,
            })
        })
        .collect()
}

fn read32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}
