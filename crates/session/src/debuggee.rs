//! What debugging rules need from a running program.

use std::time::Duration;

use values::{Address, Memory};

use crate::Raised;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadId(pub u32);

/// Where a stopped thread is and where its stack begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registers {
    pub instruction: Address,
    pub frame: Address,
    pub stack: Address,
}

/// A failed request to the operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DebuggeeError {
    pub operation: &'static str,
    pub code: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A thread reached a trap. The instruction under the trap has not run yet.
    TrapHit {
        thread: ThreadId,
        at: Address,
    },
    /// The program raised an exception and has not dealt with it yet.
    Raised(Raised),
    Exited {
        code: u32,
    },
}

/// What came of one instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stepped {
    /// The program stands behind it.
    Done,
    /// Something else happened, as in [`Debuggee::next_event`].
    Event(Event),
    /// It did not finish in time, so the program runs.
    Running,
}

/// A program under control of the debugger.
///
/// There is deliberately no way to write memory or registers. Traps are the
/// only change this interface can express, and [`Memory::read`] shows the
/// original bytes under them.
pub trait Debuggee: Memory {
    /// Where the program is loaded.
    fn base(&self) -> Address;

    /// Returns after an event or when the time is up. After an event the whole
    /// program stands until [`Debuggee::resume`].
    fn next_event(&mut self, wait: Duration) -> Result<Option<Event>, DebuggeeError>;

    /// Stops all threads without waiting for an event. An event that was faster
    /// is returned instead, and then the program stands because of it.
    fn pause(&mut self) -> Result<Option<Event>, DebuggeeError>;

    /// Lets the program run, also from an instruction under a trap. An exception
    /// goes to the program.
    fn resume(&mut self) -> Result<(), DebuggeeError>;

    /// Runs one instruction of the thread that stopped the program, while the
    /// others stand. After an error nothing has run.
    fn step(&mut self) -> Result<Stepped, DebuggeeError>;

    /// Threads that exist now, the main one first.
    fn threads(&self) -> Vec<ThreadId>;

    /// Of a stopped thread.
    fn registers(&self, thread: ThreadId) -> Result<Registers, DebuggeeError>;

    /// Inserting a trap twice is the same as once. A change that fails is
    /// undone or finished by later calls of `next_event`.
    fn insert_trap(&mut self, at: Address) -> Result<(), DebuggeeError>;

    fn remove_trap(&mut self, at: Address) -> Result<(), DebuggeeError>;

    /// Whether somebody has ended the program while it was stopped. It stays
    /// until [`Debuggee::resume`].
    fn is_killed(&self) -> bool;

    /// Ends the program. [`Event::Exited`] follows.
    fn terminate(&mut self) -> Result<(), DebuggeeError>;

    /// Removes every trap and leaves the program running on its own. Returns the
    /// exit code if the program ended meanwhile. After an error the program runs,
    /// is still debugged and may have lost some traps.
    fn detach(&mut self) -> Result<Option<u32>, DebuggeeError>;
}
