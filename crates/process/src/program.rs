//! Traps, threads and the order in which Windows events are answered.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use session::{Address, Debuggee, DebuggeeError, Event, ExeIdentity, Memory, ThreadId, Unreadable};

use crate::win32::{self, DebugEvent, EventKind, Handle};

/// The instruction that stops a thread.
const TRAP: u8 = 0xcc;
/// Tells the processor to stop after one instruction.
const STEP_FLAG: u32 = 0x100;

/// Raised by Windows itself when a program starts or gets attached.
const SYSTEM_BREAK: i32 = 0x8000_0003_u32.cast_signed();
/// A trap or a finished step in 32-bit code.
const TRAP_REACHED: i32 = 0x4000_001f;
const STEP_DONE: i32 = 0x4000_001e;

const START_LIMIT: Duration = Duration::from_secs(30);
const STEP_LIMIT: Duration = Duration::from_secs(5);
/// Events already on their way arrive within this time.
const QUIET: Duration = Duration::from_millis(50);

const ACCESS_DENIED: u32 = 5;
const NO_SUCH_PROCESS: u32 = 87;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachError {
    NotRunning,
    /// The program runs with higher rights than the debugger.
    AccessDenied,
    NotWin32,
    AlreadyDebugged,
    /// The running program was built from other sources than the given file.
    DifferentBuild,
    Debuggee(DebuggeeError),
}

impl From<DebuggeeError> for AttachError {
    fn from(error: DebuggeeError) -> Self {
        Self::Debuggee(error)
    }
}

pub struct WindowsProgram {
    process: Handle,
    id: u32,
    base: u32,
    threads: BTreeMap<u32, Handle>,
    /// Original bytes under the traps.
    traps: BTreeMap<u32, u8>,
    /// Places without a trap now. A thread may have run into one earlier and
    /// its event may still be waiting.
    former_traps: BTreeSet<u32>,
    /// The thread whose event has not been answered. The program stands.
    stopped: Option<u32>,
    exit_code: Option<u32>,
    /// A step that took too long and may still finish.
    late_step: Option<u32>,
}

impl WindowsProgram {
    /// Starts a program and stops it before its first instruction.
    pub fn start(exe: &Path, folder: &Path) -> Result<Self, DebuggeeError> {
        let (process, id) = win32::launch(exe, folder)?;
        let mut program = Self::new(process, id);
        let prepared = win32::end_programs_with_debugger()
            .and_then(|()| program.run_to_first_break(TRAP_REACHED));
        if prepared.is_err() {
            // The first error says more than a failed cleanup.
            let _ = win32::terminate(&program.process);
        }
        prepared.map(|()| program)
    }

    /// Takes over a running program. It keeps running.
    pub fn attach(id: u32, expected: ExeIdentity) -> Result<Self, AttachError> {
        let process = open_for_debugging(id).map_err(|error| match error.code {
            ACCESS_DENIED => AttachError::AccessDenied,
            NO_SUCH_PROCESS => AttachError::NotRunning,
            _ => AttachError::Debuggee(error),
        })?;
        if win32::has_exited(&process) {
            return Err(AttachError::NotRunning);
        }
        if !win32::is_win32(&process)? {
            return Err(AttachError::NotWin32);
        }
        if win32::is_debugged(&process)? {
            return Err(AttachError::AlreadyDebugged);
        }
        if read_identity(&process)? != expected {
            return Err(AttachError::DifferentBuild);
        }
        win32::attach(id)?;
        let mut program = Self::new(process, id);
        let prepared = win32::end_programs_with_debugger()
            .and_then(|()| program.run_to_first_break(SYSTEM_BREAK))
            .and_then(|()| program.answer_stop(true));
        if let Err(error) = prepared {
            // Nothing was changed yet, so the program can go on without us.
            let _ = win32::detach(id);
            return Err(error.into());
        }
        Ok(program)
    }

    fn new(process: Handle, id: u32) -> Self {
        Self {
            process,
            id,
            base: 0,
            threads: BTreeMap::new(),
            traps: BTreeMap::new(),
            former_traps: BTreeSet::new(),
            stopped: None,
            exit_code: None,
            late_step: None,
        }
    }

    fn run_to_first_break(&mut self, wanted: i32) -> Result<(), DebuggeeError> {
        let deadline = Instant::now() + START_LIMIT;
        while let Some(event) = self.wait_until(deadline)? {
            match event.kind {
                EventKind::Exception { code, .. } if code == wanted => {
                    self.stopped = Some(event.thread);
                    return Ok(());
                }
                EventKind::ProcessExited { .. } => break,
                EventKind::Exception { code, .. } => {
                    self.answer(event.thread, code == SYSTEM_BREAK)?;
                }
                _ => self.answer(event.thread, true)?,
            }
        }
        Err(DebuggeeError {
            operation: "wait for the program to start",
            code: 0,
        })
    }

    /// Waits for one event and keeps the list of threads current.
    fn wait_until(&mut self, deadline: Instant) -> Result<Option<DebugEvent>, DebuggeeError> {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(event) = win32::wait_event(left)? else {
            return Ok(None);
        };
        match event.kind {
            EventKind::ProcessCreated { base } => {
                self.base = base;
                self.add_thread(event.thread)?;
            }
            EventKind::ThreadCreated => self.add_thread(event.thread)?,
            EventKind::ThreadExited => {
                self.threads.remove(&event.thread);
            }
            EventKind::ProcessExited { code } => {
                self.exit_code = Some(code);
                self.answer(event.thread, true)?;
            }
            EventKind::Exception { .. } | EventKind::Other => {}
        }
        Ok(Some(event))
    }

    fn add_thread(&mut self, thread: u32) -> Result<(), DebuggeeError> {
        self.threads.insert(thread, win32::open_thread(thread)?);
        Ok(())
    }

    fn thread(&self, thread: u32) -> Result<&Handle, DebuggeeError> {
        self.threads.get(&thread).ok_or(DebuggeeError {
            operation: "find a thread",
            code: 0,
        })
    }

    fn answer(&self, thread: u32, handled: bool) -> Result<(), DebuggeeError> {
        win32::continue_event(self.id, thread, handled)
    }

    fn answer_stop(&mut self, handled: bool) -> Result<(), DebuggeeError> {
        match self.stopped.take() {
            Some(thread) => self.answer(thread, handled),
            None => Ok(()),
        }
    }

    /// The processor has already passed the trap. Moves the thread back to the
    /// instruction that belongs there.
    fn move_back(&self, thread: u32, at: u32) -> Result<(), DebuggeeError> {
        let thread = self.thread(thread)?;
        let mut context = win32::read_context(thread)?;
        context.Eip = at;
        win32::write_context(thread, &context)
    }

    fn set_step_flag(&self, thread: u32, on: bool) -> Result<(), DebuggeeError> {
        let thread = self.thread(thread)?;
        let mut context = win32::read_context(thread)?;
        context.EFlags = match on {
            true => context.EFlags | STEP_FLAG,
            false => context.EFlags & !STEP_FLAG,
        };
        win32::write_context(thread, &context)
    }

    fn is_own_trap(&self, at: u32) -> bool {
        self.traps.contains_key(&at) || self.former_traps.contains(&at)
    }

    /// Runs the original instruction under a trap. Other threads must not run
    /// meanwhile, because they would pass the place without stopping.
    fn step_over_trap(&mut self, thread: u32, at: u32, original: u8) -> Result<(), DebuggeeError> {
        let others = self.threads.iter().filter(|(id, _)| **id != thread);
        let mut suspended: Vec<u32> = others
            .filter(|(_, handle)| win32::suspend(handle))
            .map(|(id, _)| *id)
            .collect();
        let stepped = self.step(thread, at, original, &mut suspended);
        for id in suspended {
            if let Some(handle) = self.threads.get(&id) {
                win32::unsuspend(handle);
            }
        }
        // The trap is back and every thread is free. Only now the stepped
        // thread goes on.
        match stepped? {
            Some(handled) => self.answer(thread, handled),
            None => Ok(()),
        }
    }

    /// Returns how to answer the event that ended the step, if one is waiting.
    fn step(
        &mut self,
        thread: u32,
        at: u32,
        original: u8,
        suspended: &mut Vec<u32>,
    ) -> Result<Option<bool>, DebuggeeError> {
        self.set_step_flag(thread, true)?;
        win32::write_code(&self.process, at, original)?;
        self.answer_stop(true)?;
        let ended = self.wait_for_step(thread, suspended);
        if self.exit_code.is_none() {
            win32::write_code(&self.process, at, TRAP)?;
        }
        ended
    }

    fn wait_for_step(
        &mut self,
        thread: u32,
        suspended: &mut Vec<u32>,
    ) -> Result<Option<bool>, DebuggeeError> {
        let deadline = Instant::now() + STEP_LIMIT;
        while let Some(event) = self.wait_until(deadline)? {
            match event.kind {
                EventKind::ProcessExited { .. } => return Ok(None),
                EventKind::ThreadExited if event.thread == thread => return Ok(Some(true)),
                EventKind::Exception { code, .. } if event.thread == thread => {
                    if code != STEP_DONE {
                        // The instruction failed. That is the program's business.
                        self.set_step_flag(thread, false)?;
                    }
                    return Ok(Some(code == STEP_DONE));
                }
                EventKind::Exception { code, at } => {
                    // Another thread reached a trap just before it was
                    // suspended. Moved back, it will reach the trap again.
                    let own = code == TRAP_REACHED && self.is_own_trap(at);
                    if own {
                        self.move_back(event.thread, at)?;
                    }
                    self.answer(event.thread, own || code == SYSTEM_BREAK)?;
                }
                EventKind::ThreadCreated => {
                    if win32::suspend(self.thread(event.thread)?) {
                        suspended.push(event.thread);
                    }
                    self.answer(event.thread, true)?;
                }
                _ => self.answer(event.thread, true)?,
            }
        }
        self.late_step = Some(thread);
        Ok(None)
    }

    /// Answers one event of a running program. Returns what the session needs.
    fn handle(&mut self, event: &DebugEvent) -> Result<Option<Event>, DebuggeeError> {
        let handled = match event.kind {
            EventKind::ProcessExited { code } => return Ok(Some(Event::Exited { code })),
            EventKind::Exception {
                code: TRAP_REACHED,
                at,
            } if self.is_own_trap(at) => {
                self.move_back(event.thread, at)?;
                if self.traps.contains_key(&at) {
                    self.stopped = Some(event.thread);
                    return Ok(Some(Event::TrapHit {
                        thread: ThreadId(event.thread),
                        at: Address(at),
                    }));
                }
                true
            }
            EventKind::Exception {
                code: STEP_DONE, ..
            } if self.late_step == Some(event.thread) => {
                self.late_step = None;
                true
            }
            EventKind::Exception { code, .. } => code == SYSTEM_BREAK,
            _ => true,
        };
        self.answer(event.thread, handled)?;
        Ok(None)
    }

    /// Answers events until none arrives for a moment.
    fn drain(&mut self) -> Result<(), DebuggeeError> {
        while let Some(event) = self.wait_until(Instant::now() + QUIET)? {
            if self.handle(&event)?.is_some() {
                break;
            }
        }
        Ok(())
    }

    /// Finds a thread that ran into a trap but whose event is not there yet.
    /// Windows can hold a thread between the two, so an empty queue is no proof.
    fn is_hit_on_its_way(&self) -> bool {
        self.threads.values().any(|thread| {
            if !win32::suspend(thread) {
                return false;
            }
            let context = win32::read_context(thread);
            win32::unsuspend(thread);
            context.is_ok_and(|context| {
                let trap = context.Eip.checked_sub(1);
                trap.is_some_and(|trap| self.former_traps.contains(&trap))
            })
        })
    }
}

impl Memory for WindowsProgram {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        win32::read_memory(&self.process, at.0, into).map_err(|_| Unreadable(at))?;
        for (offset, byte) in (0_u32..).zip(into.iter_mut()) {
            let place = at.0.checked_add(offset);
            if let Some(original) = place.and_then(|place| self.traps.get(&place)) {
                *byte = *original;
            }
        }
        Ok(())
    }
}

impl Debuggee for WindowsProgram {
    fn base(&self) -> Address {
        Address(self.base)
    }

    fn next_event(&mut self, wait: Duration) -> Result<Option<Event>, DebuggeeError> {
        // The program may have ended while a trap was being passed.
        if let Some(code) = self.exit_code {
            return Ok(Some(Event::Exited { code }));
        }
        let deadline = Instant::now() + wait;
        while let Some(event) = self.wait_until(deadline)? {
            if let Some(event) = self.handle(&event)? {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }

    fn resume(&mut self) -> Result<(), DebuggeeError> {
        let Some(thread) = self.stopped else {
            return Ok(());
        };
        let at = win32::read_context(self.thread(thread)?)?.Eip;
        match self.traps.get(&at).copied() {
            Some(original) => self.step_over_trap(thread, at, original),
            None => self.answer_stop(true),
        }
    }

    fn frame(&self, thread: ThreadId) -> Result<Address, DebuggeeError> {
        let context = win32::read_context(self.thread(thread.0)?)?;
        Ok(Address(context.Ebp))
    }

    fn insert_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        let mut original = [0];
        win32::read_memory(&self.process, at.0, &mut original)?;
        if original == [TRAP] {
            return Err(DebuggeeError {
                operation: "insert a trap where the program already has one",
                code: 0,
            });
        }
        win32::write_code(&self.process, at.0, TRAP)?;
        self.traps.insert(at.0, original[0]);
        self.former_traps.remove(&at.0);
        Ok(())
    }

    fn remove_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        if let Some(original) = self.traps.get(&at.0) {
            win32::write_code(&self.process, at.0, *original)?;
            self.traps.remove(&at.0);
            self.former_traps.insert(at.0);
        }
        Ok(())
    }

    fn terminate(&mut self) -> Result<(), DebuggeeError> {
        if self.exit_code.is_none() {
            win32::terminate(&self.process)?;
        }
        self.answer_stop(true)
    }

    /// Threads keep running, so that late hits can arrive and be undone. A hit
    /// delivered after detaching would end the program.
    fn detach(&mut self) -> Result<(), DebuggeeError> {
        let places: Vec<u32> = self.traps.keys().copied().collect();
        for at in places {
            self.remove_trap(Address(at))?;
        }
        self.answer_stop(true)?;
        self.drain()?;
        // A thread may also stand right behind a former trap in the ordinary
        // way. Then the limit ends the waiting.
        let deadline = Instant::now() + STEP_LIMIT;
        while self.exit_code.is_none() && self.is_hit_on_its_way() && Instant::now() < deadline {
            self.drain()?;
        }
        match self.exit_code {
            Some(_) => Ok(()),
            None => win32::detach(self.id),
        }
    }
}

/// The special right is used only for a program that is out of reach otherwise.
fn open_for_debugging(id: u32) -> Result<Handle, DebuggeeError> {
    win32::open_process(id, true).or_else(|error| {
        if error.code != ACCESS_DENIED {
            return Err(error);
        }
        win32::enable_debug_right()?;
        win32::open_process(id, true)
    })
}

/// Reads from memory what [`session::Symbols::identity`] reads from the file.
fn read_identity(process: &Handle) -> Result<ExeIdentity, DebuggeeError> {
    let base = win32::find_base(process)?;
    let read = |at: u32| {
        let mut bytes = [0; 4];
        win32::read_memory(process, at, &mut bytes).map(|()| u32::from_le_bytes(bytes))
    };
    let headers = base.wrapping_add(read(base.wrapping_add(0x3c))?);
    Ok(ExeIdentity {
        linked_at: read(headers.wrapping_add(8))?,
        image_size: read(headers.wrapping_add(80))?,
    })
}
