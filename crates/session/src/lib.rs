//! Rules of debugging one program: what is allowed when, and what an event means.

mod debuggee;
mod stack;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub use debuggee::{Debuggee, DebuggeeError, Event, Registers, ThreadId};
pub use stack::{Call, Code, Stack, StackEnd};
pub use symbols::{CodePlace, ExeIdentity, LineError, Symbols, TypeId};
pub use values::{Address, Memory, Reason, Unreadable, Value};

use stack::Walker;
use symbols::{Rva, Storage, VariableInfo};
use values::Place;

/// How long a closed program may take to disappear.
const CLOSING_LIMIT: Duration = Duration::from_secs(5);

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
    pub hits: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variables {
    /// The line the procedure is at. In a caller that is the line of the call.
    pub place: CodePlace,
    /// Whether the call was found for certain, see [`Call::is_certain`].
    pub is_certain: bool,
    pub locals: Vec<Named>,
    pub globals: Vec<Named>,
    pub hidden_temporaries: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub value: Value,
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
    /// Nothing on the stack has line information.
    NoSource,
    /// There are only so many calls with line information.
    NoSuchFrame(usize),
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

    /// A refusal by Windows does not change that the program should run. Call
    /// [`Session::retry_resume`] until it does.
    pub fn resume(&mut self) -> Result<(), Refused> {
        self.require_alive()?;
        if self.state == State::Running {
            return Err(Refused::AlreadyRunning);
        }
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
            true => self.resume(),
            false => Ok(()),
        }
    }

    /// Handles at most one event. Call it repeatedly while the program runs.
    pub fn turn(&mut self, wait: Duration) -> Result<&State, Refused> {
        if matches!(self.state, State::Running | State::Closing) {
            let handled = self.handle_event(wait);
            self.problem = handled.err();
            handled?;
        }
        Ok(&self.state)
    }

    /// The source position of the current stop, if it has one.
    pub fn place(&self) -> Option<CodePlace> {
        self.symbols.locate(self.stop_address()?)
    }

    /// Calls of the stopped thread.
    pub fn stack(&self) -> Result<Stack, Refused> {
        let (registers, is_return) = self.find_stop()?;
        Ok(self.walker().collect(registers, is_return))
    }

    /// Variables of one procedure and of its unit. Only calls with line
    /// information are counted, from 1 for the innermost.
    pub fn variables(&self, frame: usize) -> Result<Variables, Refused> {
        let stack = self.stack()?;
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
        let scope = self.symbols.scope_at(call.at).ok_or(Refused::NoSource)?;
        let read = |variables: &[VariableInfo]| {
            let named = variables.iter().map(|variable| Named {
                name: variable.name.clone(),
                value: self.read_variable(variable, call.frame),
            });
            named.collect()
        };
        Ok(Variables {
            place: (*place).clone(),
            is_certain: call.is_certain,
            locals: read(&scope.locals),
            globals: read(&scope.globals),
            hidden_temporaries: scope.hidden_temporaries,
        })
    }

    /// Where the stopped thread is, and whether that address follows a call.
    fn find_stop(&self) -> Result<(Registers, bool), Refused> {
        let State::Stopped(stop) = &self.state else {
            self.require_alive()?;
            return Err(Refused::NotStopped);
        };
        match stop.reason {
            StopReason::Start => Err(Refused::NotStarted),
            StopReason::Breakpoint { thread, .. } => Ok((self.debuggee.registers(thread)?, false)),
        }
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
            self.handle_event(Duration::from_millis(50))?;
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
        places.copied().collect()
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

    fn handle_event(&mut self, wait: Duration) -> Result<(), DebuggeeError> {
        match self.debuggee.next_event(wait)? {
            Some(Event::Exited { code }) => self.state = State::Ended(Ending::Exited { code }),
            Some(Event::TrapHit { thread, at }) => self.handle_trap(thread, at)?,
            None => {}
        }
        Ok(())
    }

    fn handle_trap(&mut self, thread: ThreadId, at: Address) -> Result<(), DebuggeeError> {
        // A trap that could not be removed in time.
        if self.is_silenced() {
            return self.debuggee.resume();
        }
        let mut hit = None;
        for breakpoint in &mut self.breakpoints {
            if breakpoint.places.contains(&at) {
                breakpoint.hits += 1;
                hit = hit.or(Some(breakpoint.id));
            }
        }
        // While closing, the program must run to its end whatever it meets.
        let Some(id) = hit.filter(|_| self.state == State::Running) else {
            return self.debuggee.resume();
        };
        self.stops += 1;
        self.hits += 1;
        self.state = State::Stopped(Stop {
            number: self.stops,
            reason: StopReason::Breakpoint { id, thread, at },
        });
        Ok(())
    }

    fn stop_address(&self) -> Option<Rva> {
        match &self.state {
            State::Stopped(Stop {
                reason: StopReason::Breakpoint { at, .. },
                ..
            }) => at.0.checked_sub(self.debuggee.base().0).map(Rva),
            _ => None,
        }
    }

    fn read_variable(&self, variable: &VariableInfo, frame: Option<Address>) -> Value {
        let at = match (variable.storage, frame) {
            (Storage::Global(rva), _) => self.debuggee.base().0.wrapping_add(rva.0),
            (Storage::Frame(distance), Some(frame)) => frame.0.wrapping_add_signed(distance),
            (Storage::Frame(_), None) => return Value::Unknown(Reason::NoFrame),
            (Storage::Register, _) => return Value::Unknown(Reason::InRegister),
        };
        let place = Place {
            at: Address(at),
            ty: variable.ty,
        };
        values::show(&self.debuggee, &self.symbols, place)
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
