//! Traps, threads and the order in which Windows events are answered.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use session::{
    Address, Debuggee, DebuggeeError, Event, ExeIdentity, Memory, Registers, ThreadId, Unreadable,
};

use crate::win32::{self, DebugEvent, EventKind, Handle, ThreadHandle};

/// The instruction that stops a thread.
const TRAP: u8 = 0xcc;
/// Tells the processor to stop after one instruction.
const STEP_FLAG: u32 = 0x100;

/// Raised by Windows itself when a program starts or gets attached.
const SYSTEM_BREAK: i32 = 0x8000_0003_u32.cast_signed();
/// A trap or a finished step in 32-bit code.
const TRAP_REACHED: i32 = 0x4000_001f;
const STEP_DONE: i32 = 0x4000_001e;

/// Exceptions that exist only because a debugger is present, among them closing
/// a wrong or a protected handle. Alone, the program would never see them.
const RAISED_BY_WINDOWS: [i32; 3] = [
    SYSTEM_BREAK,
    0xc000_0008_u32.cast_signed(),
    0xc000_0235_u32.cast_signed(),
];

const START_LIMIT: Duration = Duration::from_secs(30);
const STEP_LIMIT: Duration = Duration::from_secs(5);
const DETACH_LIMIT: Duration = Duration::from_secs(5);
/// Events already on their way usually arrive within this time.
const QUIET: Duration = Duration::from_millis(50);

const NO_SUCH_PROCESS: u32 = 87;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachError {
    NotRunning,
    /// The program runs with higher rights than the debugger.
    AccessDenied,
    NotWin32,
    AlreadyDebugged,
    /// The running program was built from other sources than the given file.
    DifferentBuild {
        running: ExeIdentity,
    },
    /// Attaching failed halfway and so did letting the program go. It may stand
    /// until the debugger ends, and then Windows ends it too.
    NotReleased(DebuggeeError),
    Debuggee(DebuggeeError),
}

impl From<DebuggeeError> for AttachError {
    fn from(error: DebuggeeError) -> Self {
        Self::Debuggee(error)
    }
}

/// An event Windows delivered and we have not answered. The whole program
/// stands until the answer, so every event is written down the moment it comes.
struct Owed {
    thread: u32,
    /// False lets the program deal with its own exception.
    handled: bool,
    /// The trap the thread has just passed and must be moved back to.
    trap: Option<u32>,
}

/// One instruction that a thread should run.
struct Step {
    /// Where the instruction is.
    from: u32,
    /// The flag was taken back in time. The step stays known, because a
    /// repeated instruction reports each round from the same place.
    is_cancelled: bool,
}

/// What the memory holds at the address of a trap.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TrapState {
    /// The trap is there.
    Set,
    /// The trap belongs there, but the original byte is there for now.
    Lifted,
    /// The trap is no longer wanted, but may still be there.
    Leaving,
}

struct Trap {
    original: u8,
    state: TrapState,
}

pub struct WindowsProgram {
    process: Handle,
    id: u32,
    base: u32,
    threads: BTreeMap<u32, ThreadHandle>,
    traps: BTreeMap<u32, Trap>,
    /// Places without a trap now. A thread may have run into one earlier and
    /// its event may still be waiting.
    former_traps: BTreeSet<u32>,
    owed: Option<Owed>,
    /// Threads told to stop after one instruction. A flag left behind would
    /// end the program once nobody debugs it.
    steps: BTreeMap<u32, Step>,
    exit_code: Option<u32>,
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
            let _ = program.terminate();
            let _ = program.next_event(QUIET);
        }
        prepared.map(|()| program)
    }

    /// Takes over a running program. It keeps running.
    pub fn attach(id: u32, expected: ExeIdentity) -> Result<Self, AttachError> {
        let process = win32::open_process(id, true).map_err(|error| match error.code {
            win32::ACCESS_DENIED => AttachError::AccessDenied,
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
        let running = read_identity(&process)?;
        if running != expected {
            return Err(AttachError::DifferentBuild { running });
        }
        win32::attach(id)?;
        let mut program = Self::new(process, id);
        let prepared = win32::end_programs_with_debugger()
            .and_then(|()| program.run_to_first_break(SYSTEM_BREAK))
            .and_then(|()| program.answer());
        if let Err(error) = prepared {
            // Nothing was changed yet, so the program can go on without us.
            program.detach().map_err(AttachError::NotReleased)?;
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
            owed: None,
            steps: BTreeMap::new(),
            exit_code: None,
        }
    }

    fn run_to_first_break(&mut self, wanted: i32) -> Result<(), DebuggeeError> {
        let deadline = Instant::now() + START_LIMIT;
        while let Some(event) = self.wait_until(deadline)? {
            match event.kind {
                EventKind::Exception { code, .. } if code == wanted => {
                    if let Some(owed) = &mut self.owed {
                        owed.handled = true;
                    }
                    return Ok(());
                }
                EventKind::ProcessExited { .. } => break,
                _ => self.answer()?,
            }
        }
        Err(DebuggeeError {
            operation: "wait for the program to start",
            code: 0,
        })
    }

    /// Waits for one event and writes down that it needs an answer.
    fn wait_until(&mut self, deadline: Instant) -> Result<Option<DebugEvent>, DebuggeeError> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(event) = win32::wait_event(left)? else {
                return Ok(None);
            };
            if event.process == self.id {
                return Ok(Some(self.note(event)));
            }
            // Left over from a program whose start has failed.
            let handled = !matches!(event.kind, EventKind::Exception { .. });
            win32::continue_event(event.process, event.thread, handled)?;
        }
    }

    fn note(&mut self, mut event: DebugEvent) -> DebugEvent {
        let mut owed = Owed {
            thread: event.thread,
            handled: true,
            trap: None,
        };
        match &mut event.kind {
            EventKind::ProcessCreated { base, thread } => {
                self.base = *base;
                self.threads
                    .extend(thread.take().map(|own| (event.thread, own)));
            }
            EventKind::ThreadCreated { thread } => {
                self.threads
                    .extend(thread.take().map(|own| (event.thread, own)));
            }
            EventKind::ThreadExited => {
                self.threads.remove(&event.thread);
                self.steps.remove(&event.thread);
            }
            EventKind::Exception {
                code: TRAP_REACHED,
                at,
            } if self.is_own_trap(*at) => owed.trap = Some(*at),
            EventKind::Exception { code, .. } => {
                let own_step = *code == STEP_DONE && self.steps.remove(&event.thread).is_some();
                owed.handled = own_step || RAISED_BY_WINDOWS.contains(code);
            }
            EventKind::ProcessExited { code } => {
                self.exit_code = Some(*code);
                self.threads.clear();
            }
            EventKind::Other => {}
        }
        self.owed = Some(owed);
        if self.exit_code.is_some() {
            // Nothing is left that could go wrong in the program.
            let _ = self.answer();
        }
        event
    }

    fn thread(&self, thread: u32) -> Result<&ThreadHandle, DebuggeeError> {
        self.threads.get(&thread).ok_or(DebuggeeError {
            operation: "find a thread",
            code: 0,
        })
    }

    /// Lets the program go on after the event that stopped it. After an error
    /// the answer is still owed and can be tried again.
    fn answer(&mut self) -> Result<(), DebuggeeError> {
        self.move_back()?;
        if let Some(owed) = &self.owed {
            win32::continue_event(self.id, owed.thread, owed.handled)?;
            self.owed = None;
        }
        Ok(())
    }

    /// The processor has already passed the trap. Moves the thread back to the
    /// instruction that belongs there.
    fn move_back(&mut self) -> Result<(), DebuggeeError> {
        let Some((thread, at)) = self.owed.as_ref().and_then(|o| Some((o.thread, o.trap?))) else {
            return Ok(());
        };
        let handle = self.thread(thread)?;
        let mut context = win32::read_context(handle)?;
        context.Eip = at;
        win32::write_context(handle, &context)?;
        if let Some(owed) = &mut self.owed {
            owed.trap = None;
        }
        Ok(())
    }

    fn set_step_flag(&mut self, thread: u32, on: bool) -> Result<(), DebuggeeError> {
        let handle = self.thread(thread)?;
        let mut context = win32::read_context(handle)?;
        context.EFlags = match on {
            true => context.EFlags | STEP_FLAG,
            false => context.EFlags & !STEP_FLAG,
        };
        if on {
            let begun = Step {
                from: context.Eip,
                is_cancelled: false,
            };
            // Before the change, because it may happen despite an error.
            self.steps.insert(thread, begun);
        }
        win32::write_context(self.thread(thread)?, &context)?;
        if !on {
            self.steps.remove(&thread);
        }
        Ok(())
    }

    fn is_own_trap(&self, at: u32) -> bool {
        self.traps.contains_key(&at) || self.former_traps.contains(&at)
    }

    /// Runs the original instruction under a trap. Other threads must not run
    /// meanwhile, because they would pass the place without stopping.
    ///
    /// Returns an error only while the program still stands at the trap. What
    /// fails later is tried again by [`Debuggee::next_event`].
    fn step_over_trap(&mut self, thread: u32, at: u32) -> Result<(), DebuggeeError> {
        let others = self.threads.iter().filter(|(id, _)| **id != thread);
        let mut suspended: Vec<u32> = others
            .filter(|(_, handle)| win32::suspend(handle))
            .map(|(id, _)| *id)
            .collect();
        let begun = self.begin_step(thread, at);
        if begun.is_ok() {
            let _ = self.wait_for_step(thread, &mut suspended);
        }
        // The second attempt is still in time: nobody has passed the place yet.
        let _ = self.put_trap_back(at).or_else(|_| self.put_trap_back(at));
        for id in suspended {
            if let Some(handle) = self.threads.get(&id) {
                win32::unsuspend(handle);
            }
        }
        begun?;
        // Every thread is free. Only now the stepped thread goes on.
        let _ = self.answer();
        Ok(())
    }

    fn begin_step(&mut self, thread: u32, at: u32) -> Result<(), DebuggeeError> {
        let begun = self
            .set_step_flag(thread, true)
            .and_then(|()| self.lift_trap(at))
            .and_then(|()| self.answer());
        if begun.is_err() {
            // If this fails too, the thread stays on the list of `steps`.
            let _ = self.set_step_flag(thread, false);
        }
        begun
    }

    fn lift_trap(&mut self, at: u32) -> Result<(), DebuggeeError> {
        if let Some(trap) = self.traps.get_mut(&at) {
            win32::write_code(&self.process, at, trap.original)?;
            if trap.state == TrapState::Set {
                trap.state = TrapState::Lifted;
            }
        }
        Ok(())
    }

    fn put_trap_back(&mut self, at: u32) -> Result<(), DebuggeeError> {
        if self.exit_code.is_none()
            && let Some(trap) = self.traps.get_mut(&at)
            && trap.state == TrapState::Lifted
        {
            win32::write_code(&self.process, at, TRAP)?;
            trap.state = TrapState::Set;
        }
        Ok(())
    }

    /// Finishes changes to the code that failed before. Tries all of them and
    /// returns the first error.
    fn repair_traps(&mut self) -> Result<(), DebuggeeError> {
        let mut result = Ok(());
        let broken = self
            .traps
            .iter()
            .filter(|(_, trap)| trap.state != TrapState::Set);
        for (at, state) in broken
            .map(|(at, trap)| (*at, trap.state))
            .collect::<Vec<_>>()
        {
            result = result.and(match state {
                TrapState::Leaving => self.remove_trap(Address(at)),
                _ => self.put_trap_back(at),
            });
        }
        result
    }

    fn wait_for_step(
        &mut self,
        thread: u32,
        suspended: &mut Vec<u32>,
    ) -> Result<(), DebuggeeError> {
        let deadline = Instant::now() + STEP_LIMIT;
        while let Some(event) = self.wait_until(deadline)? {
            match event.kind {
                EventKind::ProcessExited { .. } => return Ok(()),
                EventKind::ThreadExited if event.thread == thread => return Ok(()),
                EventKind::Exception { code, .. } if event.thread == thread => {
                    return match code {
                        STEP_DONE => Ok(()),
                        // The instruction failed. That is the program's business.
                        _ => self.set_step_flag(thread, false),
                    };
                }
                EventKind::ThreadCreated { .. }
                    if self.threads.get(&event.thread).is_some_and(win32::suspend) =>
                {
                    suspended.push(event.thread);
                }
                // Also another thread that reached a trap just before it was
                // suspended. Moved back, it will reach the trap again.
                _ => {}
            }
            self.answer()?;
        }
        Ok(())
    }

    /// Answers one event of a running program. Returns what the session needs.
    fn handle(&mut self, event: &DebugEvent) -> Result<Option<Event>, DebuggeeError> {
        match event.kind {
            EventKind::ProcessExited { code } => {
                // Tried again, because Windows keeps the program until then.
                let _ = self.answer();
                return Ok(Some(Event::Exited { code }));
            }
            EventKind::Exception {
                code: TRAP_REACHED,
                at,
            } if self.traps.contains_key(&at) => {
                self.move_back()?;
                return Ok(Some(Event::TrapHit {
                    thread: ThreadId(event.thread),
                    at: Address(at),
                }));
            }
            _ => self.answer()?,
        }
        Ok(None)
    }

    /// Takes back every change made to the program and lets it run. Does as
    /// much as possible and returns the first error.
    fn clean(&mut self) -> Result<(), DebuggeeError> {
        let mut result = Ok(());
        for at in self.traps.keys().copied().collect::<Vec<_>>() {
            result = result.and(self.remove_trap(Address(at)));
        }
        for thread in self.steps.keys().copied().collect::<Vec<_>>() {
            result = result.and(self.cancel_step(thread));
        }
        result.and(self.answer())
    }

    /// Takes a step flag back. The registers of a thread may still show the flag
    /// although the instruction has run and the event is on its way. Only the
    /// place of the thread tells, and then the event must be awaited.
    fn cancel_step(&mut self, thread: u32) -> Result<(), DebuggeeError> {
        let Some(handle) = self.threads.get(&thread) else {
            self.steps.remove(&thread);
            return Ok(());
        };
        if !win32::suspend(handle) {
            return Err(DebuggeeError {
                operation: "suspend a thread",
                code: 0,
            });
        }
        let cancelled = win32::read_context(handle).and_then(|mut context| {
            if context.EFlags & STEP_FLAG == 0 {
                return Ok(());
            }
            context.EFlags &= !STEP_FLAG;
            win32::write_context(handle, &context)?;
            if let Some(step) = self.steps.get_mut(&thread) {
                step.is_cancelled = step.from == context.Eip;
            }
            Ok(())
        });
        if let Some(handle) = self.threads.get(&thread) {
            win32::unsuspend(handle);
        }
        cancelled
    }

    /// Finds a thread that ran into a trap or finished a step but whose event
    /// has not been answered. Windows can hold a thread before it sends the
    /// event, so waiting for silence proves nothing.
    fn is_event_on_its_way(&self) -> bool {
        self.steps.values().any(|step| !step.is_cancelled)
            || self.threads.values().any(|thread| {
                // A thread that is just ending cannot be suspended.
                if !win32::suspend(thread) {
                    return true;
                }
                let context = win32::read_context(thread);
                win32::unsuspend(thread);
                context.is_ok_and(|context| {
                    let trap = context.Eip.checked_sub(1);
                    trap.is_some_and(|trap| self.former_traps.contains(&trap))
                })
            })
    }

    /// Answers events for a moment.
    fn drain(&mut self) -> Result<(), DebuggeeError> {
        let deadline = Instant::now() + QUIET;
        while let Some(event) = self.wait_until(deadline)? {
            // A program that never stops reporting must not hold us here.
            if self.handle(&event)?.is_some() || Instant::now() >= deadline {
                break;
            }
        }
        Ok(())
    }
}

impl Memory for WindowsProgram {
    fn read(&self, at: Address, into: &mut [u8]) -> Result<(), Unreadable> {
        win32::read_memory(&self.process, at.0, into).map_err(|_| Unreadable(at))?;
        for (offset, byte) in (0_u32..).zip(into.iter_mut()) {
            let place = at.0.checked_add(offset);
            if let Some(trap) = place.and_then(|place| self.traps.get(&place)) {
                *byte = trap.original;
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
            // Windows keeps the program until the answer.
            let _ = self.answer();
            return Ok(Some(Event::Exited { code }));
        }
        // Still owed after an earlier error.
        self.answer()?;
        let repaired = self.repair_traps();
        let deadline = Instant::now() + wait;
        while let Some(event) = self.wait_until(deadline)? {
            if let Some(event) = self.handle(&event)? {
                return Ok(Some(event));
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        // Reported last: without answers to events the program would stand.
        repaired.map(|()| None)
    }

    fn resume(&mut self) -> Result<(), DebuggeeError> {
        self.move_back()?;
        let Some(thread) = self.owed.as_ref().map(|owed| owed.thread) else {
            return Ok(());
        };
        let at = win32::read_context(self.thread(thread)?)?.Eip;
        match self.traps.contains_key(&at) {
            true => self.step_over_trap(thread, at),
            false => self.answer(),
        }
    }

    fn registers(&self, thread: ThreadId) -> Result<Registers, DebuggeeError> {
        let context = win32::read_context(self.thread(thread.0)?)?;
        Ok(Registers {
            instruction: Address(context.Eip),
            frame: Address(context.Ebp),
            stack: Address(context.Esp),
        })
    }

    fn insert_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        if self
            .traps
            .get(&at.0)
            .is_some_and(|trap| trap.state == TrapState::Set)
        {
            return Ok(());
        }
        let is_new = !self.traps.contains_key(&at.0);
        if is_new {
            let mut original = [0];
            win32::read_memory(&self.process, at.0, &mut original)?;
            if original == [TRAP] {
                return Err(DebuggeeError {
                    operation: "insert a trap where the program already has one",
                    code: 0,
                });
            }
            // Known before it exists: an error does not prove that nothing was
            // written.
            let trap = Trap {
                original: original[0],
                state: TrapState::Leaving,
            };
            self.traps.insert(at.0, trap);
            self.former_traps.remove(&at.0);
        }
        let written = win32::write_code(&self.process, at.0, TRAP);
        match self.traps.get_mut(&at.0) {
            Some(trap) if written.is_ok() => trap.state = TrapState::Set,
            // If this fails too, it is tried again later.
            _ if is_new => drop(self.remove_trap(at)),
            _ => {}
        }
        written
    }

    fn remove_trap(&mut self, at: Address) -> Result<(), DebuggeeError> {
        if let Some(trap) = self.traps.get_mut(&at.0) {
            trap.state = TrapState::Leaving;
            win32::write_code(&self.process, at.0, trap.original)?;
            self.traps.remove(&at.0);
            self.former_traps.insert(at.0);
        }
        Ok(())
    }

    fn terminate(&mut self) -> Result<(), DebuggeeError> {
        if self.exit_code.is_none() {
            win32::terminate(&self.process)?;
        }
        // Where its threads stand no longer matters.
        if let Some(owed) = &mut self.owed {
            owed.trap = None;
        }
        // After an error `next_event` answers.
        let _ = self.answer();
        Ok(())
    }

    /// Threads keep running, so that late hits can arrive and be undone. A hit
    /// delivered after detaching would end the program.
    fn detach(&mut self) -> Result<Option<u32>, DebuggeeError> {
        let deadline = Instant::now() + DETACH_LIMIT;
        loop {
            let cleaned = self.clean();
            // Also in the first round: the program may be ending already, and
            // it reports that only after the answer. Errors come back in the
            // next round.
            let _ = self.drain();
            if self.exit_code.is_some() {
                let _ = self.answer();
                return Ok(self.exit_code);
            }
            let is_late = Instant::now() >= deadline;
            // An event may have come meanwhile. A thread may also stand right
            // behind a former trap in the ordinary way. Then the limit ends the
            // waiting.
            let released = match cleaned.and_then(|()| self.answer()) {
                Ok(()) if !is_late && self.is_event_on_its_way() => None,
                Ok(()) => Some(win32::detach(self.id)),
                Err(error) => Some(Err(error)),
            };
            match released {
                Some(Ok(())) if win32::has_exited(&self.process) => {
                    return win32::read_exit_code(&self.process).map(Some);
                }
                Some(Ok(())) => return Ok(None),
                Some(Err(error)) if is_late => return Err(error),
                _ => {}
            }
        }
    }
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

#[cfg(test)]
mod tests;
