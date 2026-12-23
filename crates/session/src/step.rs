//! When a step is over.
//!
//! A step runs the own procedure one instruction after another. Everything it
//! calls runs freely up to a trap behind the call, because holding the other
//! threads that long could hang the program.

use std::time::{Duration, Instant};

use symbols::{CodePlace, Rva};
use values::Address;

use crate::debuggee::Stepped;
use crate::stack::Callers;
use crate::{Debuggee, DebuggeeError, Refused, Registers, Session, State, StopReason, ThreadId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// To the next line of this procedure.
    Over,
    /// Also into an own procedure called directly from this line.
    Into,
    /// To the nearest own caller.
    Out,
}

/// What an agent should know about a finished step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepNote {
    /// It could not go on from here and can be repeated.
    Refused(DebuggeeError),
    /// The line called only procedures without source.
    NotEntered,
    /// A nearer own caller may have been passed.
    MissedCaller,
}

/// A step while the program runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepProgress {
    /// An uncertain one may never end.
    Going { is_uncertain: bool },
    /// Over without a stop: only libraries and Windows are left on the stack.
    NoCaller,
    /// Over without a stop: its thread has ended or cannot be followed.
    Lost,
}

#[derive(Clone)]
pub(crate) struct ActiveStep {
    how: How,
    pub thread: ThreadId,
    /// Where the thread stood, and whether that address follows a call.
    start: (Address, bool),
    line: CodePlace,
    procedure: Rva,
    goal: Goal,
    /// It has run an instruction, so it may come by a breakpoint again.
    has_moved: bool,
    missed_library: bool,
}

/// What the step does next.
#[derive(Clone)]
enum Goal {
    /// The program stands and runs one instruction at a time.
    Walk,
    /// Back from a call in the same line. Deeper calls of the same procedure
    /// have a lower stack.
    Return {
        at: Address,
        stack: Address,
    },
    /// The first line of a procedure just called.
    Entry(Address),
    Callers(Callers),
}

impl Goal {
    fn traps(&self) -> Vec<Address> {
        match self {
            Goal::Walk => Vec::new(),
            Goal::Return { at, .. } | Goal::Entry(at) => vec![*at],
            Goal::Callers(callers) => {
                let places = callers.own.iter().chain(&callers.last);
                places.map(|place| place.at).collect()
            }
        }
    }
}

impl ActiveStep {
    pub fn traps(&self) -> Vec<Address> {
        self.goal.traps()
    }

    pub fn is_walking(&self) -> bool {
        matches!(self.goal, Goal::Walk)
    }

    fn progress(&self) -> StepProgress {
        let is_uncertain = match &self.goal {
            Goal::Callers(callers) => {
                !callers.own.is_empty() && callers.own.iter().all(|place| !place.is_certain)
            }
            _ => false,
        };
        StepProgress::Going { is_uncertain }
    }
}

impl<D: Debuggee> Session<D> {
    /// Begins a step from a breakpoint or an earlier step. The program counts as
    /// running until [`Session::turn`] finds the end of the step.
    pub fn step(&mut self, how: How) -> Result<(), Refused> {
        let thread = self.stopped_thread()?;
        let is_possible = matches!(&self.state, State::Stopped(stop)
            if matches!(stop.reason, StopReason::Breakpoint { .. } | StopReason::Step { .. }));
        let Some(thread) = thread.filter(|_| is_possible) else {
            return Err(Refused::CannotStep);
        };
        self.arm_breakpoints()?;
        if let Some(step) = self.refused_step.take_if(|step| step.how == how) {
            self.repeat_step(step);
            return Ok(());
        }
        let (registers, is_return) = self.find_thread(thread)?;
        let at = self.to_rva(registers.instruction, is_return);
        let (Some(line), Some(procedure)) =
            (self.symbols.locate(at), self.symbols.describe_procedure(at))
        else {
            return Err(match &self.refused_step {
                Some(step) => Refused::OtherStep(step.how),
                None => Refused::CannotStep,
            });
        };
        self.begin_step(ActiveStep {
            how,
            thread,
            start: (registers.instruction, is_return),
            line,
            procedure: procedure.start,
            goal: Goal::Walk,
            has_moved: false,
            missed_library: false,
        });
        if how == How::Out {
            // The rest of the procedure still belongs to the step.
            let callers = self.walker().find_callers(registers, is_return);
            self.run_to_callers(callers);
        }
        Ok(())
    }

    fn begin_step(&mut self, step: ActiveStep) {
        self.step = Some(step);
        self.refused_step = None;
        self.unstopped_step = None;
        self.resuming = false;
        self.problem = None;
        self.state = State::Running;
    }

    /// Goes on with a step that Windows refused. It may have left own code, where
    /// no new step can begin.
    fn repeat_step(&mut self, mut step: ActiveStep) {
        // A breakpoint set here since then has nothing to stop again.
        step.has_moved = false;
        let goal = std::mem::replace(&mut step.goal, Goal::Walk);
        self.begin_step(step);
        if !matches!(goal, Goal::Walk) {
            self.run_to(goal);
        }
    }

    /// Nothing when the last step stopped the program or there was none.
    pub fn step_progress(&self) -> Option<StepProgress> {
        self.step
            .as_ref()
            .map(ActiveStep::progress)
            .or(self.unstopped_step)
    }

    /// Runs single instructions until the step is over, has to wait or the time
    /// is up.
    pub(crate) fn walk(&mut self, wait: Duration) -> Result<(), DebuggeeError> {
        let deadline = Instant::now() + wait;
        while let Some(step) = self.step.as_ref().filter(|step| step.is_walking()) {
            let registers = match self.debuggee.registers(step.thread) {
                Ok(registers) => registers,
                Err(error) => {
                    self.refuse_step(error);
                    return Ok(());
                }
            };
            let at = self.to_rva(registers.instruction, false);
            let procedure = self.symbols.describe_procedure(at);
            if step.has_moved && self.has_breakpoint(registers.instruction) {
                self.finish_step(registers.instruction, false, None);
            } else if procedure.is_none_or(|procedure| procedure.start != step.procedure) {
                self.leave_procedure(registers);
            } else if self
                .symbols
                .locate(at)
                .is_some_and(|place| is_other_line(&place, &step.line))
            {
                let note = step.missed_library.then_some(StepNote::NotEntered);
                self.finish_step(registers.instruction, false, note);
            } else {
                match self.classify(registers.instruction) {
                    Kind::Skipped(call) => self.pass_call(registers, &call)?,
                    Kind::Return => self.pass_return()?,
                    Kind::Other => {
                        self.run_instruction()?;
                    }
                }
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        Ok(())
    }

    /// Returns whether the thread stands behind the instruction.
    fn run_instruction(&mut self) -> Result<bool, DebuggeeError> {
        match self.debuggee.step() {
            Ok(Stepped::Done) => {
                if let Some(step) = &mut self.step {
                    step.has_moved = true;
                }
                return Ok(true);
            }
            Ok(Stepped::Event(event)) => self.handle_event(event)?,
            Ok(Stepped::Running) => self.lose_step(StepProgress::Lost),
            Err(error) => self.refuse_step(error),
        }
        Ok(false)
    }

    /// Lets the call run and waits behind it, or in the procedure it calls.
    fn pass_call(&mut self, from: Registers, call: &Skipped) -> Result<(), DebuggeeError> {
        let back = Goal::Return {
            at: Address(from.instruction.0.wrapping_add(call.length)),
            stack: from.stack,
        };
        let enters = self.step.as_ref().is_some_and(|step| step.how == How::Into);
        if !(enters && call.is_call) {
            self.run_to(back);
            return Ok(());
        }
        // Only the processor knows where an indirect call leads.
        if !self.run_instruction()? {
            return Ok(());
        }
        let Some(step) = &mut self.step else {
            return Ok(());
        };
        let inside = match self.debuggee.registers(step.thread) {
            Ok(registers) => registers.instruction,
            Err(error) => {
                self.refuse_goal(error, back);
                return Ok(());
            }
        };
        let base = self.debuggee.base().0;
        let entry = self
            .symbols
            .enter_procedure(Rva(inside.0.wrapping_sub(base)));
        match entry.map(|entry| Address(base.wrapping_add(entry.at.0))) {
            Some(first) if first == inside => self.finish_step(first, false, None),
            Some(first) => self.run_to(Goal::Entry(first)),
            None => {
                step.missed_library = true;
                self.run_to(back);
            }
        }
        Ok(())
    }

    /// A recursive procedure returns into itself. Behind `finally` the same
    /// instruction only jumps inside the procedure.
    fn pass_return(&mut self) -> Result<(), DebuggeeError> {
        if !self.run_instruction()? {
            return Ok(());
        }
        let Some(step) = &self.step else {
            return Ok(());
        };
        let (thread, procedure) = (step.thread, step.procedure);
        match self.debuggee.registers(thread) {
            Ok(registers)
                if self
                    .walker()
                    .follows_call_of(procedure, registers.instruction) =>
            {
                self.leave_procedure(registers);
            }
            Ok(_) => {}
            Err(error) => self.refuse_step(error),
        }
        Ok(())
    }

    /// The last instruction of the procedure has led somewhere else.
    fn leave_procedure(&mut self, registers: Registers) {
        let is_return = self.walker().follows_call(registers.instruction);
        let at = self.to_rva(registers.instruction, is_return);
        match self.symbols.locate(at) {
            Some(_) => self.finish_step(registers.instruction, is_return, None),
            None => {
                let mut callers = self.walker().find_callers(registers, is_return);
                callers.last = callers.last.filter(|_| !callers.own.is_empty());
                self.run_to_callers(callers);
            }
        }
    }

    fn run_to_callers(&mut self, callers: Callers) {
        if !(callers.own.is_empty() && callers.last.is_none()) {
            self.run_to(Goal::Callers(callers));
            return;
        }
        match self.debuggee.resume() {
            Ok(()) => self.lose_step(StepProgress::NoCaller),
            Err(error) => self.refuse_step(error),
        }
    }

    fn run_to(&mut self, goal: Goal) {
        let started = self.insert_traps(&goal.traps()).and_then(|()| {
            if let Some(step) = &mut self.step {
                step.goal = goal.clone();
            }
            self.debuggee.resume()
        });
        if let Err(error) = started {
            self.refuse_goal(error, goal);
        }
    }

    fn refuse_goal(&mut self, error: DebuggeeError, goal: Goal) {
        self.refuse_step(error);
        if let Some(step) = &mut self.refused_step {
            step.goal = goal;
        }
    }

    /// Decides about a trap that is not a breakpoint.
    pub(crate) fn handle_step_trap(
        &mut self,
        thread: ThreadId,
        at: Address,
    ) -> Result<(), DebuggeeError> {
        let Some(step) = self.step.as_ref().filter(|step| step.thread == thread) else {
            return self.debuggee.resume();
        };
        let stack = match self.debuggee.registers(thread) {
            Ok(registers) => registers.stack,
            Err(error) => {
                self.refuse_step(error);
                return Ok(());
            }
        };
        match &step.goal {
            Goal::Return {
                at: back,
                stack: own,
            } if *back == at && stack >= *own => {
                self.walk_on();
                return Ok(());
            }
            Goal::Entry(first) if *first == at => {
                self.finish_step(at, false, None);
                return Ok(());
            }
            Goal::Callers(callers) => {
                let is_back = |slot: Address| stack > slot;
                if let Some(caller) = callers.own.iter().find(|c| c.at == at && is_back(c.slot)) {
                    let has_missed = caller.is_certain && callers.has_gap;
                    let note = has_missed.then_some(StepNote::MissedCaller);
                    self.finish_step(at, true, note);
                    return Ok(());
                }
                if callers
                    .last
                    .as_ref()
                    .is_some_and(|c| c.at == at && is_back(c.slot))
                {
                    self.debuggee.resume()?;
                    self.lose_step(StepProgress::NoCaller);
                    return Ok(());
                }
            }
            _ => {}
        }
        self.debuggee.resume()
    }

    fn walk_on(&mut self) {
        let places = self
            .step
            .as_ref()
            .map(ActiveStep::traps)
            .unwrap_or_default();
        if let Some(step) = &mut self.step {
            step.goal = Goal::Walk;
        }
        self.remove_step_traps(&places);
    }

    fn finish_step(&mut self, at: Address, is_return: bool, note: Option<StepNote>) {
        let Some(thread) = self.step.as_ref().map(|step| step.thread) else {
            return;
        };
        // The instruction under a breakpoint here will not report it again.
        let reason = match self.count_hit(at) {
            Some(id) => StopReason::Breakpoint { id, thread, at },
            None => StopReason::Step {
                thread,
                at,
                is_return,
                note,
            },
        };
        self.stop(reason);
    }

    /// Windows did not let the step go on, so the program stands.
    fn refuse_step(&mut self, error: DebuggeeError) {
        let Some(step) = &self.step else {
            return;
        };
        let (thread, start) = (step.thread, step.start);
        let refused = Some(step.clone());
        let registers = self.debuggee.registers(thread);
        let at = registers.map_or(start.0, |registers| registers.instruction);
        self.stop(StopReason::Step {
            thread,
            at,
            is_return: start == (at, true),
            note: Some(StepNote::Refused(error)),
        });
        self.refused_step = refused;
    }

    /// Ends the step while the program runs on.
    pub(crate) fn lose_step(&mut self, progress: StepProgress) {
        self.forget_step();
        self.unstopped_step = Some(progress);
    }

    pub(crate) fn forget_step(&mut self) {
        if let Some(step) = self.step.take() {
            self.remove_step_traps(&step.traps());
        }
    }

    /// A trap that stays because of an error stops nothing, and the debuggee
    /// tries again to remove it.
    fn remove_step_traps(&mut self, places: &[Address]) {
        let needed = self.trap_places();
        for place in places.iter().filter(|place| !needed.contains(place)) {
            let _ = self.debuggee.remove_trap(*place);
        }
    }

    fn classify(&self, at: Address) -> Kind {
        let mut code = [0; 7];
        match self.debuggee.read(at, &mut code) {
            Ok(()) => classify(code),
            Err(_) => Kind::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Skipped(Skipped),
    Return,
    Other,
}

/// An instruction that is not worth following.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Skipped {
    length: u32,
    is_call: bool,
}

/// Skips calls and copying of whole blocks, which the processor reports once
/// for every element.
fn classify(code: [u8; 7]) -> Kind {
    let [first, second, third, ..] = code;
    match (first, second) {
        (0xc2 | 0xc3, _) => Kind::Return,
        (0xe8, _) => Kind::Skipped(Skipped {
            length: 5,
            is_call: true,
        }),
        (0xf2 | 0xf3, 0xa4..=0xa7 | 0xaa..=0xaf) => Kind::Skipped(Skipped {
            length: 2,
            is_call: false,
        }),
        (0xff, target) if target & 0x38 == 0x10 => {
            let (mode, register) = (target >> 6, target & 7);
            let has_index = mode != 3 && register == 4;
            let base = if has_index { third & 7 } else { register };
            let distance = match mode {
                1 => 1,
                2 => 4,
                0 if base == 5 => 4,
                _ => 0,
            };
            Kind::Skipped(Skipped {
                length: 2 + u32::from(has_index) + distance,
                is_call: true,
            })
        }
        _ => Kind::Other,
    }
}

fn is_other_line(place: &CodePlace, line: &CodePlace) -> bool {
    (place.line, &place.file) != (line.line, &line.file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_every_form_of_a_call() {
        for (code, length) in [
            (vec![0xe8, 1, 2, 3, 4], 5),
            (vec![0xff, 0xd0], 2),                   // call eax
            (vec![0xff, 0x10], 2),                   // call [eax]
            (vec![0xff, 0x52, 8], 3),                // call [edx+8]
            (vec![0xff, 0x92, 0, 1, 0, 0], 6),       // call [edx+256]
            (vec![0xff, 0x15, 1, 2, 3, 4], 6),       // call [address]
            (vec![0xff, 0x14, 0x24], 3),             // call [esp]
            (vec![0xff, 0x54, 0x24, 8], 4),          // call [esp+8]
            (vec![0xff, 0x14, 0x85, 1, 2, 3, 4], 7), // call [eax*4+address]
        ] {
            let mut bytes = [0x90; 7];
            bytes[..code.len()].copy_from_slice(&code);
            let call = Skipped {
                length,
                is_call: true,
            };
            assert_eq!(classify(bytes), Kind::Skipped(call), "{code:x?}");
        }
        let push = [0xff, 0x30, 0, 0, 0, 0, 0];
        assert_eq!(classify(push), Kind::Other, "push [eax]");
        let movss = [0xf3, 0x0f, 0x10, 0, 0, 0, 0];
        assert_eq!(classify(movss), Kind::Other, "movss");
        let copy = classify([0xf3, 0xa5, 0, 0, 0, 0, 0]);
        assert!(matches!(copy, Kind::Skipped(copy) if copy.length == 2 && !copy.is_call));
    }
}
