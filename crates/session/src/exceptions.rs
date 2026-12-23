//! What the program raised lately. An error shown in a message box is long gone
//! from the stack when somebody asks, so its place is written down at once.

use std::collections::VecDeque;
use std::time::Instant;

use symbols::CodePlace;
use values::{Address, Memory};

use crate::{Registers, ThreadId};

pub const KEPT_EXCEPTIONS: usize = 5;

/// Raised by `raise` in Delphi. Any other code comes from Windows.
const DELPHI_EXCEPTION: u32 = 0x0eed_fade;

/// An exception as Windows reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised {
    pub thread: ThreadId,
    pub code: u32,
    pub at: Address,
    pub arguments: Vec<u32>,
    /// Nobody handled it, so the program is about to end.
    pub is_unhandled: bool,
}

/// An exception as the agent sees it.
#[derive(Clone, Debug)]
pub struct Exception {
    pub thread: ThreadId,
    pub code: u32,
    pub at: Address,
    /// Only known for exceptions of Delphi.
    pub class: Option<String>,
    pub message: Option<String>,
    /// The nearest own line.
    pub place: Option<Nearest>,
    pub raised: Instant,
    pub is_unhandled: bool,
    pub(crate) registers: Registers,
    /// Whether the registers show the place behind the call that raised it.
    pub(crate) is_return: bool,
}

/// The nearest procedure with line information on a stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearest {
    pub place: CodePlace,
    /// See [`crate::Call::is_certain`].
    pub is_certain: bool,
}

/// Only the last ones, the latest at the end.
#[derive(Default)]
pub(crate) struct Exceptions {
    kept: VecDeque<Exception>,
    pub count: u32,
}

impl Exceptions {
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Exception> {
        self.kept.iter()
    }

    pub fn latest(&self) -> Option<&Exception> {
        self.kept.back()
    }

    pub fn add(&mut self, exception: Exception) {
        // Windows reports an exception again when nobody has handled it.
        let is_same = |known: &Exception| {
            known.thread == exception.thread
                && known.code == exception.code
                && known.at == exception.at
                && known.registers == exception.registers
        };
        let known = match exception.is_unhandled {
            true => self.kept.iter().rposition(is_same),
            false => None,
        };
        match known {
            Some(index) => drop(self.kept.remove(index)),
            None => self.count = self.count.saturating_add(1),
        }
        if self.kept.len() == KEPT_EXCEPTIONS {
            self.kept.pop_front();
        }
        self.kept.push_back(exception);
    }
}

/// Where it was raised, if the exception itself tells that. Delphi raises from
/// a helper, which passes the registers of its caller along.
pub(crate) fn read_registers(raised: &Raised) -> Option<Registers> {
    match (raised.code, raised.arguments.as_slice()) {
        (DELPHI_EXCEPTION, [instruction, _, _, _, _, frame, stack, ..]) => Some(Registers {
            instruction: Address(*instruction),
            frame: Address(*frame),
            stack: Address(*stack),
        }),
        _ => None,
    }
}

/// The class and the message of an exception raised by Delphi.
pub(crate) fn read_object(
    memory: &dyn Memory,
    raised: &Raised,
) -> (Option<String>, Option<String>) {
    match (raised.code, raised.arguments.as_slice()) {
        (DELPHI_EXCEPTION, [_, object, ..]) => {
            let object = Address(*object);
            (
                values::read_class_name(memory, object),
                values::read_message(memory, object),
            )
        }
        _ => (None, None),
    }
}
