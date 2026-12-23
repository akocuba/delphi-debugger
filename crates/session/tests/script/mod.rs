//! A program that only plays back what a test prepared.

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use fixtures::MemoryPieces;
use session::{
    Address, Debuggee, DebuggeeError, Event, Memory, Registers, Stepped, ThreadId, Unreadable,
};

pub const BASE: u32 = 0x40_0000;

pub struct Log {
    pub traps: BTreeSet<Address>,
    pub events: VecDeque<Event>,
    /// Where the thread stands after each instruction it runs alone.
    pub steps: VecDeque<Result<Stepped, DebuggeeError>>,
    pub places: VecDeque<Registers>,
    pub calls: Vec<&'static str>,
    pub registers: Registers,
    /// The second thread stands in Windows and has called nothing.
    pub other: Registers,
    pub threads: Vec<ThreadId>,
    pub broken_trap: Option<Address>,
    pub ignores_terminate: bool,
    pub is_killed: bool,
    pub refused_resumes: u32,
    pub refused_pauses: u32,
    pub refuses_registers: bool,
    pub refuses_ends: bool,
    /// Memory from here to the end of its page cannot be read.
    pub refused_page: Option<u32>,
    pub detached: Result<Option<u32>, DebuggeeError>,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            traps: BTreeSet::new(),
            events: VecDeque::new(),
            steps: VecDeque::new(),
            places: VecDeque::new(),
            calls: Vec::new(),
            registers: Registers {
                instruction: Address(0),
                frame: Address(0),
                stack: Address(0),
            },
            other: Registers {
                instruction: Address(0x7000_0000),
                frame: Address(0),
                stack: Address(0),
            },
            threads: vec![ThreadId(7), ThreadId(8)],
            broken_trap: None,
            ignores_terminate: false,
            is_killed: false,
            refused_resumes: 0,
            refused_pauses: 0,
            refuses_registers: false,
            refuses_ends: false,
            refused_page: None,
            detached: Ok(None),
        }
    }
}

/// Plays back events and writes down what it was asked for.
pub struct Script {
    pub log: Rc<RefCell<Log>>,
    pub memory: MemoryPieces,
}

impl Memory for Script {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        let refused = self.log.borrow().refused_page;
        if refused.is_some_and(|page| at.0 < page + 0x1000 && page < at.0 + into.len() as u32) {
            return Err(Unreadable(at));
        }
        let data = self.memory.get(at.0, into.len()).ok_or(Unreadable(at))?;
        into.copy_from_slice(&data);
        Ok(())
    }

    /// Like Windows, but every gap in memory ends a piece.
    fn find_end(&self, at: Address) -> Result<Address, Unreadable> {
        if self.log.borrow().refuses_ends || self.memory.get(at.0, 1).is_none() {
            return Err(Unreadable(at));
        }
        let mut end = (at.0 | 0xfff) + 1;
        while self.memory.get(end, 1).is_some() {
            end += 0x1000;
        }
        Ok(Address(end))
    }
}

impl Debuggee for Script {
    fn base(&self) -> Address {
        Address(BASE)
    }

    fn next_event(&mut self, _: Duration) -> Result<Option<Event>, DebuggeeError> {
        Ok(self.log.borrow_mut().events.pop_front())
    }

    fn pause(&mut self) -> Result<Option<Event>, DebuggeeError> {
        let mut log = self.log.borrow_mut();
        log.calls.push("pause");
        if log.refused_pauses > 0 {
            log.refused_pauses -= 1;
            return Err(DebuggeeError {
                operation: "pause",
                code: 5,
            });
        }
        Ok(log.events.pop_front())
    }

    /// Goes to the next prepared place, unless something else is prepared.
    fn step(&mut self) -> Result<Stepped, DebuggeeError> {
        let mut log = self.log.borrow_mut();
        log.calls.push("step");
        if let Some(prepared) = log.steps.pop_front() {
            return prepared;
        }
        if let Some(place) = log.places.pop_front() {
            log.registers = place;
        }
        Ok(Stepped::Done)
    }

    fn threads(&self) -> Vec<ThreadId> {
        self.log.borrow().threads.clone()
    }

    fn resume(&mut self) -> Result<(), DebuggeeError> {
        let mut log = self.log.borrow_mut();
        if log.refused_resumes > 0 {
            log.refused_resumes -= 1;
            return Err(DebuggeeError {
                operation: "resume",
                code: 5,
            });
        }
        log.calls.push("resume");
        Ok(())
    }

    fn registers(&self, thread: ThreadId) -> Result<Registers, DebuggeeError> {
        let log = self.log.borrow();
        if log.refuses_registers {
            return Err(DebuggeeError {
                operation: "read registers",
                code: 5,
            });
        }
        Ok(match thread {
            ThreadId(8) => log.other,
            _ => log.registers,
        })
    }

    fn insert_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        let mut log = self.log.borrow_mut();
        if log.broken_trap == Some(at) {
            return Err(DebuggeeError {
                operation: "insert trap",
                code: 5,
            });
        }
        log.traps.insert(at);
        Ok(())
    }

    fn remove_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        assert!(self.log.borrow_mut().traps.remove(&at), "no such trap");
        Ok(())
    }

    fn is_killed(&self) -> bool {
        self.log.borrow().is_killed
    }

    fn terminate(&mut self) -> Result<(), DebuggeeError> {
        let mut log = self.log.borrow_mut();
        log.calls.push("terminate");
        if !log.ignores_terminate {
            log.events.push_back(Event::Exited { code: 1 });
        }
        Ok(())
    }

    fn detach(&mut self) -> Result<Option<u32>, DebuggeeError> {
        let mut log = self.log.borrow_mut();
        log.calls.push("detach");
        log.detached
    }
}
