//! Rules of debugging one program: what is allowed when, and what an event means.

mod debuggee;
mod exceptions;
mod look_up;
mod stack;
mod step;

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::time::{Duration, Instant};

pub use debuggee::{Debuggee, DebuggeeError, Event, Registers, Stepped, ThreadId};
pub use exceptions::{Exception, KEPT_EXCEPTIONS, Nearest, Raised};
pub use look_up::{
    Detail, Holder, LONG_TEXT, MOST_ELEMENTS, MOST_FIELDS, MOST_VARIABLES, NameDoubt, NotFound,
    Outer, Seen,
};
pub use stack::{Call, Code, Stack, StackEnd};
pub use step::{How, StepNote, StepProgress};
pub use symbols::{
    CodePlace, Enumeration, ExeIdentity, InClass, LineError, Member, NearLine, Nearby, Symbols,
    TypeId,
};
pub use values::{
    Address, Declared, Doubt, Elements, Field, Fields, Life, Memory, Miss, MissingField, PathError,
    Reason, Text, Unreadable, Value, ValueSource,
};

use exceptions::Exceptions;
use stack::{OwnFilter, Walker};
use step::ActiveStep;
use symbols::{Passing, Rva, Scope, Storage, VariableInfo};
use values::{Place, Program};

/// How long a closed program may take to disappear.
const CLOSING_LIMIT: Duration = Duration::from_secs(5);
/// How many events may come between the wish to pause and the pause.
const MOST_EVENTS_BEFORE_PAUSE: usize = 100;

/// How the session began. It decides how it ends by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Launched,
    Attached,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Close what was launched, let go of what was already running.
    AsFound,
    Close,
    Detach,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Stopped(Stop),
    /// The program was told to end but has not disappeared yet.
    Closing,
    Ended(Ending),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    /// Counts stops in this session from 1.
    pub number: u32,
    pub reason: StopReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// Before the first instruction of the program.
    Start,
    Breakpoint {
        id: u32,
        thread: ThreadId,
        at: Address,
    },
    /// The latest one in [`Session::exceptions`].
    Exception,
    /// Somebody asked for it.
    Pause,
    /// A step is over.
    Step {
        thread: ThreadId,
        at: Address,
        /// The thread is back from a call. The line of the call is shown.
        is_return: bool,
        /// A jump led behind the beginning of another line, usually over a branch
        /// that was not taken. The shown line may not have run.
        skipped_beginning: bool,
        note: Option<StepNote>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Exited { code: u32 },
    Detached,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breakpoint {
    pub id: u32,
    pub file: String,
    pub requested_line: u32,
    /// The line where the program really stops.
    pub line: u32,
    /// One line can have code in several procedures.
    pub places: Vec<Address>,
    /// How many more places the requested line has whose address cannot be used.
    /// The program does not stop there.
    pub lost_places: usize,
    /// The program may really stop at another line, see [`CodePlace::lost_lines`].
    pub lost_lines: usize,
    pub hits: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variables {
    /// The line the procedure is at. In a caller that is the line of the call.
    pub place: CodePlace,
    /// Whether the call was found for certain, see [`Call::is_certain`].
    pub is_certain: bool,
    pub locals: Vec<Named>,
    /// Typed constants from inside procedures that the code of this one uses.
    pub constants: Vec<Named>,
    pub globals: Vec<Named>,
    pub hidden_temporaries: usize,
    /// Names that may mean something else in the source than what is listed. Only
    /// the first [`MOST_VARIABLES`] are examined.
    pub doubts: Vec<(String, NameDoubt)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub value: Value,
    /// Of the variable that a parameter refers to.
    pub reached: Life,
}

/// A call with line information.
struct OwnCall {
    place: CodePlace,
    is_certain: bool,
    frame: Option<Address>,
    at: Rva,
    scope: Scope,
    /// The procedures around this one, the nearest first. Found when first needed.
    outer: OnceCell<Vec<(Rva, Scope)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    NotStopped,
    /// The first instruction has not run yet.
    NotStarted,
    AlreadyRunning,
    Closing,
    Ended,
    Line(LineError),
    /// The program in memory differs from the file, so its lines cannot be
    /// trusted.
    DifferentCode,
    UnknownBreakpoint,
    /// A step needs a known line, so it begins at a breakpoint or another step.
    CannotStep,
    /// The program stands in a library after a refused step of this kind. Only
    /// the same kind can go on from there.
    OtherStep(How),
    /// Nothing on the stack has line information.
    NoSource,
    /// There are only so many calls with line information.
    NoSuchFrame(usize),
    /// Only these threads exist now.
    NoSuchThread(Vec<ThreadId>),
    Debuggee(DebuggeeError),
}

impl From<DebuggeeError> for Refused {
    fn from(error: DebuggeeError) -> Self {
        Self::Debuggee(error)
    }
}

/// One debugged program from launch or attach to its end.
pub struct Session<D> {
    debuggee: D,
    symbols: Symbols,
    origin: Origin,
    state: State,
    stops: u32,
    /// Also of breakpoints removed since.
    hits: u32,
    breakpoints: Vec<Breakpoint>,
    next_breakpoint: u32,
    arming: Arming,
    exceptions: Exceptions,
    /// Whether exceptions that the program may handle stop it as well.
    stops_on_exceptions: bool,
    step: Option<ActiveStep>,
    /// How the last step ended if it has not stopped the program.
    unstopped_step: Option<StepProgress>,
    /// What the last stop is about, if Windows refused to go on with a step.
    refused_step: Option<ActiveStep>,
    /// The program should run but Windows refused to let it.
    resuming: bool,
    /// Why the last attempt to move the program failed.
    problem: Option<DebuggeeError>,
}

/// Whether breakpoints stop the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arming {
    Armed,
    /// The program runs past them until somebody asks for something.
    Silenced,
    /// Like silenced, but because letting the program go failed. A question
    /// alone must not bring them back.
    Leaving,
}

impl<D: Debuggee> Session<D> {
    /// A launched program stands before its first instruction. An attached one runs.
    pub fn new(debuggee: D, symbols: Symbols, origin: Origin) -> Self {
        let start = Stop {
            number: 1,
            reason: StopReason::Start,
        };
        let (state, stops) = match origin {
            Origin::Launched => (State::Stopped(start), 1),
            Origin::Attached => (State::Running, 0),
        };
        Self {
            debuggee,
            symbols,
            origin,
            state,
            stops,
            hits: 0,
            breakpoints: Vec::new(),
            next_breakpoint: 1,
            arming: Arming::Armed,
            exceptions: Exceptions::default(),
            stops_on_exceptions: false,
            step: None,
            unstopped_step: None,
            refused_step: None,
            resuming: false,
            problem: None,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn symbols(&self) -> &Symbols {
        &self.symbols
    }

    /// How often the program stopped at any breakpoint.
    pub fn hits(&self) -> u32 {
        self.hits
    }

    /// The last few exceptions, the latest first.
    pub fn exceptions(&self) -> impl Iterator<Item = &Exception> {
        self.exceptions.iter().rev()
    }

    /// How many exceptions the program has raised in this session.
    pub fn exception_count(&self) -> u32 {
        self.exceptions.count
    }

    /// Whether the program runs past its breakpoints.
    pub fn is_silenced(&self) -> bool {
        self.arming != Arming::Armed
    }

    /// Whether the last attempt to end the session failed and left breakpoints
    /// off.
    pub fn is_leaving(&self) -> bool {
        self.arming == Arming::Leaving
    }

    /// Whether the program stands although it was told to run.
    pub fn is_resuming(&self) -> bool {
        self.resuming
    }

    /// Whether calling [`Session::turn`] and [`Session::retry_resume`] moves
    /// anything forward.
    pub fn is_moving(&self) -> bool {
        self.resuming || matches!(self.state, State::Running | State::Closing)
    }

    /// Why the last attempt to move the program failed. While there is a
    /// problem, the program may stand whatever the state says.
    pub fn problem(&self) -> Option<&DebuggeeError> {
        self.problem.as_ref()
    }

    pub fn breakpoints(&self) -> &[Breakpoint] {
        &self.breakpoints
    }

    /// Works on a stopped and on a running program.
    pub fn set_breakpoint(&mut self, file: &str, line: u32) -> Result<&Breakpoint, Refused> {
        self.require_alive()?;
        let found = self.symbols.find_line(file, line).map_err(Refused::Line)?;
        let base = self.debuggee.base().0;
        let breakpoint = Breakpoint {
            id: self.next_breakpoint,
            file: file.to_owned(),
            requested_line: line,
            line: found.first().map_or(line, |place| place.line),
            places: found
                .iter()
                .map(|place| Address(base.wrapping_add(place.at.0)))
                .collect(),
            lost_places: self.symbols.count_lost(file, line),
            lost_lines: found.first().map_or(0, |place| place.lost_lines),
            hits: 0,
        };
        for (place, at) in found.iter().zip(&breakpoint.places) {
            let mut code = [0];
            let read = self.debuggee.read(*at, &mut code);
            if read.is_err() || code != [place.code] {
                return Err(Refused::DifferentCode);
            }
        }
        if !self.is_silenced() {
            self.insert_traps(&breakpoint.places)?;
        }
        self.next_breakpoint += 1;
        self.breakpoints.push(breakpoint);
        Ok(&self.breakpoints[self.breakpoints.len() - 1])
    }

    pub fn remove_breakpoint(&mut self, id: u32) -> Result<(), Refused> {
        self.require_alive()?;
        let index = self.breakpoints.iter().position(|b| b.id == id);
        let removed = self
            .breakpoints
            .remove(index.ok_or(Refused::UnknownBreakpoint)?);
        if self.is_silenced() {
            return Ok(());
        }
        let needed = self.trap_places();
        let unused = removed.places.iter().filter(|p| !needed.contains(p));
        Ok(remove_traps(&mut self.debuggee, unused)?)
    }

    /// Lets the program pass all breakpoints without forgetting them. Even
    /// after an error no breakpoint stops the program.
    pub fn silence_breakpoints(&mut self) -> Result<(), Refused> {
        if !self.is_silenced() {
            self.arming = Arming::Silenced;
            let places = self.trap_places();
            remove_traps(&mut self.debuggee, &places)?;
        }
        Ok(())
    }

    /// Reverses [`Session::silence_breakpoints`].
    pub fn arm_breakpoints(&mut self) -> Result<(), Refused> {
        if self.is_silenced() && self.require_alive().is_ok() {
            // Also when it fails: somebody wants to go on debugging.
            self.arming = Arming::Silenced;
            let places: Vec<_> = self.trap_places().into_iter().collect();
            self.insert_traps(&places)?;
            self.arming = Arming::Armed;
        }
        Ok(())
    }

    /// With `stop_on_exceptions` the next exception that has an own line on its
    /// stack stops the program. One that nobody handles always does.
    ///
    /// A refusal by Windows does not change that the program should run. Call
    /// [`Session::retry_resume`] until it does.
    pub fn resume(&mut self, stop_on_exceptions: bool) -> Result<(), Refused> {
        self.require_alive()?;
        if self.state == State::Running {
            return Err(Refused::AlreadyRunning);
        }
        self.stops_on_exceptions = stop_on_exceptions;
        self.unstopped_step = None;
        self.let_go()
    }

    fn let_go(&mut self) -> Result<(), Refused> {
        let resumed = self.debuggee.resume();
        self.resuming = resumed.is_err();
        self.problem = resumed.err();
        if resumed.is_ok() {
            self.state = State::Running;
        }
        Ok(resumed?)
    }

    /// Repeats a refused [`Session::resume`]. Does nothing otherwise.
    pub fn retry_resume(&mut self) -> Result<(), Refused> {
        match self.resuming {
            true => self.let_go(),
            false => Ok(()),
        }
    }

    /// Lets the program go on by itself, past everything that would stop it,
    /// until [`Session::arm_breakpoints`]. After an error it goes on as soon as
    /// Windows allows.
    pub fn resume_silently(&mut self) -> Result<(), Refused> {
        // A trap that stays for a while is skipped.
        let silenced = self.silence_breakpoints();
        self.require_alive()?;
        self.let_go().and(silenced)
    }

    /// Stops a running program where it is, also in the middle of a step. A
    /// stopped one stays at its stop.
    pub fn pause(&mut self) -> Result<&State, Refused> {
        self.require_alive()?;
        if matches!(self.state, State::Stopped(_)) {
            // It may have waited to be let go.
            self.resuming = false;
            self.problem = None;
        }
        // Only a stop gives up the step, a refused pause does not.
        for _ in 0..MOST_EVENTS_BEFORE_PAUSE {
            if self.state != State::Running {
                break;
            }
            if self.step.as_ref().is_some_and(ActiveStep::is_walking) {
                self.stop(StopReason::Pause);
                break;
            }
            match self.debuggee.pause()? {
                Some(event) => self.handle_event(event)?,
                None => self.stop(StopReason::Pause),
            }
        }
        match self.state {
            State::Running => Err(Refused::NotStopped),
            _ => Ok(&self.state),
        }
    }

    /// Handles at most one event. Call it repeatedly while the program runs.
    pub fn turn(&mut self, wait: Duration) -> Result<&State, Refused> {
        if matches!(self.state, State::Running | State::Closing) {
            let handled = match self.step.as_ref().is_some_and(ActiveStep::is_walking) {
                true => self.walk(wait),
                false => self.wait_for_event(wait),
            };
            self.problem = handled.err();
            handled?;
            let thread = self.step.as_ref().map(|step| step.thread);
            if thread.is_some_and(|thread| !self.debuggee.threads().contains(&thread)) {
                self.lose_step(StepProgress::Lost);
            }
        }
        Ok(&self.state)
    }

    /// Lets a stopped program go when somebody has killed it. Only then can it
    /// disappear, and [`Session::turn`] finds the end.
    pub fn notice_kill(&mut self) -> Result<(), Refused> {
        match matches!(self.state, State::Stopped(_)) && self.debuggee.is_killed() {
            true => self.let_go(),
            false => Ok(()),
        }
    }

    /// The own line nearest to the current stop.
    pub fn place(&self) -> Option<Nearest> {
        let State::Stopped(stop) = &self.state else {
            return None;
        };
        match stop.reason {
            StopReason::Start => None,
            StopReason::Breakpoint { at, .. } => self.locate(at, false),
            StopReason::Exception => self.exceptions.latest()?.place.clone(),
            StopReason::Step { at, is_return, .. } if self.locate(at, is_return).is_some() => {
                self.locate(at, is_return)
            }
            // A refused step may stand in a library.
            StopReason::Step { .. } | StopReason::Pause => {
                let (registers, is_return) = self.find_stop().ok()?;
                self.find_nearest(registers, is_return)
            }
        }
    }

    fn locate(&self, at: Address, is_return: bool) -> Option<Nearest> {
        let place = self.symbols.locate(self.to_rva(at, is_return))?;
        Some(Nearest {
            place,
            is_certain: true,
        })
    }

    /// Calls of the given thread, or of the one that stopped the program. A
    /// pause shows the main thread.
    pub fn stack(&self, thread: Option<ThreadId>) -> Result<Stack, Refused> {
        let (registers, is_return) = match thread {
            Some(thread) => self.find_thread(thread)?,
            None => self.find_stop()?,
        };
        Ok(self.walker().collect(registers, is_return))
    }

    /// Every thread except the one shown by [`Session::stack`], with its nearest
    /// own line.
    pub fn other_threads(&self) -> Result<Vec<(ThreadId, Option<Nearest>)>, Refused> {
        let shown = self.stopped_thread()?;
        let others = self.debuggee.threads().into_iter();
        let look = |thread| {
            // A thread that cannot be read is still counted.
            let registers = self.debuggee.registers(thread).ok();
            let nearest = registers.and_then(|found| self.find_nearest(found, false));
            (thread, nearest)
        };
        Ok(others
            .filter(|thread| Some(*thread) != shown)
            .map(look)
            .collect())
    }

    /// Variables of one procedure and of its unit. Only calls with line
    /// information are counted, from 1 for the innermost.
    pub fn variables(&self, frame: usize) -> Result<Variables, Refused> {
        let own = self.find_call(frame)?;
        let read = |variables: &[VariableInfo]| {
            let named = variables.iter().map(|variable| {
                let found = self.find_place(variable, own.frame);
                let program = self.program(own.frame);
                let (value, reached) = match found {
                    Ok((place, life)) => (
                        program.show(place),
                        life.max(program.examine_reference(place)),
                    ),
                    Err(reason) => (Value::Unknown(reason), Life::Allocated),
                };
                Named {
                    name: variable.name.clone(),
                    value,
                    reached,
                }
            });
            named.collect()
        };
        let (locals, constants) = (&own.scope.locals, &own.scope.constants);
        let all = locals.iter().chain(constants).chain(&own.scope.globals);
        let names = all
            .take(MOST_VARIABLES)
            .map(|variable| variable.name.clone());
        Ok(Variables {
            doubts: self.find_name_doubts(&own, names),
            locals: read(&own.scope.locals),
            constants: read(&own.scope.constants),
            globals: read(&own.scope.globals),
            hidden_temporaries: own.scope.hidden_temporaries,
            place: own.place,
            is_certain: own.is_certain,
        })
    }

    fn find_call(&self, frame: usize) -> Result<OwnCall, Refused> {
        let stack = self.stack(None)?;
        let own = stack.calls.iter().filter_map(|call| match &call.code {
            Code::Own(place) => Some((call, place)),
            _ => None,
        });
        let own: Vec<_> = own.collect();
        if own.is_empty() {
            return Err(Refused::NoSource);
        }
        let found = frame.checked_sub(1).and_then(|index| own.get(index));
        let (call, place) = found.ok_or(Refused::NoSuchFrame(own.len()))?;
        Ok(OwnCall {
            place: (*place).clone(),
            is_certain: call.is_certain,
            frame: call.frame,
            at: call.at,
            scope: self.symbols.scope_at(call.at).ok_or(Refused::NoSource)?,
            outer: OnceCell::new(),
        })
    }

    /// The thread that stopped the program.
    fn stopped_thread(&self) -> Result<Option<ThreadId>, Refused> {
        let State::Stopped(stop) = &self.state else {
            self.require_alive()?;
            return Err(Refused::NotStopped);
        };
        match stop.reason {
            StopReason::Start => Err(Refused::NotStarted),
            StopReason::Breakpoint { thread, .. } | StopReason::Step { thread, .. } => {
                Ok(Some(thread))
            }
            StopReason::Exception => Ok(self.exceptions.latest().map(|latest| latest.thread)),
            StopReason::Pause => Ok(self.debuggee.threads().first().copied()),
        }
    }

    /// Where the stopped thread is, and whether that address follows a call.
    fn find_stop(&self) -> Result<(Registers, bool), Refused> {
        match self.stopped_thread()? {
            Some(thread) => self.find_thread(thread),
            None => Err(Refused::NoSuchThread(self.debuggee.threads())),
        }
    }

    fn find_thread(&self, thread: ThreadId) -> Result<(Registers, bool), Refused> {
        let is_stopped = self.stopped_thread()? == Some(thread);
        if let State::Stopped(stop) = &self.state
            && stop.reason == StopReason::Exception
            && let Some(latest) = self.exceptions.latest().filter(|_| is_stopped)
        {
            return Ok((latest.registers, latest.is_return));
        }
        let threads = self.debuggee.threads();
        if !threads.contains(&thread) {
            return Err(Refused::NoSuchThread(threads));
        }
        let is_return = matches!(&self.state, State::Stopped(stop)
            if is_stopped && matches!(stop.reason, StopReason::Step { is_return: true, .. }));
        Ok((self.debuggee.registers(thread)?, is_return))
    }

    fn find_nearest(&self, start: Registers, is_return: bool) -> Option<Nearest> {
        let mut nearest = None;
        let mut filter = OwnFilter::default();
        // A nearer call may be own code whose lines cannot be read.
        let mut has_lost = false;
        self.walker().walk(start, is_return, &mut |call| {
            has_lost |= call.lost_lines > 0;
            let is_own = filter.accepts(call);
            match &call.code {
                Code::Own(place) if is_own => {
                    nearest = Some(Nearest {
                        place: place.clone(),
                        is_certain: call.is_certain && !has_lost,
                    });
                    ControlFlow::Break(())
                }
                _ => ControlFlow::Continue(()),
            }
        });
        nearest
    }

    /// The line of a call is the one the address behind it has just left.
    fn to_rva(&self, at: Address, is_return: bool) -> Rva {
        let inside = at.0.wrapping_sub(u32::from(is_return));
        Rva(inside.wrapping_sub(self.debuggee.base().0))
    }

    fn walker(&self) -> Walker<'_> {
        Walker {
            memory: &self.debuggee,
            symbols: &self.symbols,
            base: self.debuggee.base(),
        }
    }

    /// Ends the session. After an error the session is still usable.
    pub fn end(&mut self, how: End) -> Result<&State, Refused> {
        let ended = self.finish(how);
        if !matches!(self.state, State::Stopped(_)) {
            self.resuming = false;
        }
        self.problem = ended.err();
        if ended.is_err() && self.is_silenced() {
            self.arming = Arming::Leaving;
        }
        ended?;
        Ok(&self.state)
    }

    fn finish(&mut self, how: End) -> Result<(), DebuggeeError> {
        let close = match how {
            End::Close => true,
            End::Detach => false,
            End::AsFound => self.origin == Origin::Launched,
        };
        self.forget_step();
        match self.state {
            State::Ended(_) => return Ok(()),
            State::Closing => {}
            _ if close => {
                self.debuggee.terminate()?;
                self.state = State::Closing;
            }
            _ => {
                let detached = self.debuggee.detach().inspect_err(|_| {
                    // Arming inserts whatever is missing.
                    self.arming = Arming::Silenced;
                    self.state = State::Running;
                })?;
                self.state = State::Ended(match detached {
                    Some(code) => Ending::Exited { code },
                    None => Ending::Detached,
                });
            }
        }
        let started = Instant::now();
        while self.state == State::Closing && started.elapsed() < CLOSING_LIMIT {
            self.wait_for_event(Duration::from_millis(50))?;
        }
        Ok(())
    }

    fn require_alive(&self) -> Result<(), Refused> {
        match self.state {
            State::Running | State::Stopped(_) => Ok(()),
            State::Closing => Err(Refused::Closing),
            State::Ended(_) => Err(Refused::Ended),
        }
    }

    /// Several breakpoints may share an address, a trap is there only once.
    fn trap_places(&self) -> BTreeSet<Address> {
        let places = self.breakpoints.iter().flat_map(|b| &b.places);
        let own = self
            .step
            .as_ref()
            .map(ActiveStep::traps)
            .unwrap_or_default();
        places.copied().chain(own).collect()
    }

    /// Either all traps are inserted or none.
    fn insert_traps(&mut self, places: &[Address]) -> Result<(), DebuggeeError> {
        let mut present = match self.is_silenced() {
            true => BTreeSet::new(),
            false => self.trap_places(),
        };
        let mut added = Vec::new();
        for place in places {
            // Also a known one: only the debuggee knows whether it is in place.
            let inserted = self.debuggee.insert_trap(*place);
            if let Err(error) = inserted {
                // The first error is the one to report.
                let _ = remove_traps(&mut self.debuggee, &added);
                return Err(error);
            }
            if present.insert(*place) {
                added.push(*place);
            }
        }
        Ok(())
    }

    fn wait_for_event(&mut self, wait: Duration) -> Result<(), DebuggeeError> {
        match self.debuggee.next_event(wait)? {
            Some(event) => self.handle_event(event),
            None => Ok(()),
        }
    }

    fn handle_event(&mut self, event: Event) -> Result<(), DebuggeeError> {
        match event {
            Event::Exited { code } => {
                self.step = None;
                self.state = State::Ended(Ending::Exited { code });
                Ok(())
            }
            Event::TrapHit { thread, at } => self.handle_trap(thread, at),
            Event::Raised(raised) => self.handle_exception(&raised),
        }
    }

    fn handle_exception(&mut self, raised: &Raised) -> Result<(), DebuggeeError> {
        // While closing, the program must run to its end whatever it meets.
        if self.state != State::Running {
            return self.debuggee.resume();
        }
        let exception = self.examine(raised);
        // One in the thread of a step may lead past the end of the step. During
        // a step others do not matter.
        let is_wanted = match &self.step {
            Some(step) => step.thread == raised.thread,
            None => self.stops_on_exceptions && exception.place.is_some(),
        };
        self.exceptions.add(exception);
        if self.is_silenced() || !(is_wanted || raised.is_unhandled) {
            return self.debuggee.resume();
        }
        self.stop(StopReason::Exception);
        Ok(())
    }

    fn examine(&self, raised: &Raised) -> Exception {
        let passed = exceptions::read_registers(raised);
        let own = || self.debuggee.registers(raised.thread).ok();
        let registers = passed.or_else(own).unwrap_or(Registers {
            instruction: raised.at,
            frame: Address(0),
            stack: Address(0),
        });
        let is_return = passed.is_some();
        let (class, message) = exceptions::read_object(&self.debuggee, raised);
        Exception {
            thread: raised.thread,
            code: raised.code,
            at: raised.at,
            class,
            message,
            place: self.find_nearest(registers, is_return),
            raised: Instant::now(),
            is_unhandled: raised.is_unhandled,
            registers,
            is_return,
        }
    }

    fn stop(&mut self, reason: StopReason) {
        self.forget_step();
        self.unstopped_step = None;
        self.refused_step = None;
        self.stops += 1;
        self.state = State::Stopped(Stop {
            number: self.stops,
            reason,
        });
    }

    fn handle_trap(&mut self, thread: ThreadId, at: Address) -> Result<(), DebuggeeError> {
        // A trap that could not be removed in time.
        if self.is_silenced() {
            return self.debuggee.resume();
        }
        // While closing, the program must run to its end whatever it meets.
        if self.state != State::Running {
            return self.debuggee.resume();
        }
        match self.count_hit(at) {
            Some(id) => {
                self.stop(StopReason::Breakpoint { id, thread, at });
                Ok(())
            }
            None => self.handle_step_trap(thread, at),
        }
    }

    fn has_breakpoint(&self, at: Address) -> bool {
        self.breakpoints.iter().any(|b| b.places.contains(&at))
    }

    /// Returns the first breakpoint at this address.
    fn count_hit(&mut self, at: Address) -> Option<u32> {
        let mut hit = None;
        for breakpoint in &mut self.breakpoints {
            if breakpoint.places.contains(&at) {
                breakpoint.hits += 1;
                hit = hit.or(Some(breakpoint.id));
            }
        }
        self.hits += u32::from(hit.is_some());
        hit
    }

    /// Also whether the place still belongs to somebody.
    fn find_place(
        &self,
        variable: &VariableInfo,
        frame: Option<Address>,
    ) -> Result<(Place, Life), Reason> {
        let at = match (variable.storage, frame) {
            (Storage::Global(rva), _) => self.debuggee.base().0.wrapping_add(rva.0),
            (Storage::Frame(distance), Some(frame)) => frame.0.wrapping_add_signed(distance),
            (Storage::Frame(_), None) => return Err(Reason::NoFrame),
            (Storage::Register, _) => return Err(Reason::InRegister),
        };
        let place = Place::new(Address(at), variable.ty);
        match variable.passing {
            Passing::Direct => Ok((place, Life::Allocated)),
            Passing::ByAddress => self.program(frame).follow_address(place),
            Passing::Unclear => Err(Reason::UnclearParameter),
        }
    }

    fn program(&self, frame: Option<Address>) -> Program<'_> {
        Program {
            memory: &self.debuggee,
            symbols: &self.symbols,
            base: self.debuggee.base(),
            frame,
        }
    }
}

/// Removes as many traps as possible and returns the first error.
fn remove_traps<'a>(
    debuggee: &mut impl Debuggee,
    places: impl IntoIterator<Item = &'a Address>,
) -> Result<(), DebuggeeError> {
    let mut result = Ok(());
    for place in places {
        result = result.and(debuggee.remove_trap(*place));
    }
    result
}
