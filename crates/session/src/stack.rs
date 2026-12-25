//! Who called whom.
//!
//! A procedure with a frame leads to its caller for certain. Libraries have
//! many procedures without one. Their callers must be searched for among the
//! words on the stack, where old addresses lie too, so a found one is only
//! probable.

use std::ops::ControlFlow;

use symbols::{CodePlace, ProcedureInfo, Rva, Symbols};
use values::{Address, Memory};

use crate::Registers;

/// More only happens in endless recursion.
const MOST_CALLS: usize = 1000;
/// How far to search for the caller of a procedure without a frame.
const SEARCH_LIMIT: u32 = 0x1_0000;
/// The longest call instruction.
const CALL_LENGTH: u32 = 7;
const PAGE: u32 = 4096;
/// The main block of a program is there.
const MAIN_FILE: &str = ".dpr";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stack {
    /// The innermost first.
    pub calls: Vec<Call>,
    pub end: StackEnd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub code: Code,
    /// False when it was only found among the words on the stack.
    pub is_certain: bool,
    /// Something may be missing between the previous call and this one.
    pub follows_gap: bool,
    /// For a library: how many lines of its unit have an address that cannot be
    /// used. Then the procedure may have a source after all.
    pub lost_lines: usize,
    /// Something led straight to it, even if that was only a probable frame.
    /// Otherwise its address just lies on the stack.
    pub(crate) is_linked: bool,
    /// Where its variables are, if that is known.
    pub(crate) frame: Option<Address>,
    /// An address inside the instruction that runs now or made the call.
    pub(crate) at: Rva,
    /// Where the address behind the call lies on the stack.
    pub(crate) slot: Option<Address>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Code {
    /// Has line information.
    Own(CodePlace),
    /// The name of a procedure without line information.
    Library(String),
    /// Outside the program: Windows, another DLL or a package.
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackEnd {
    Complete,
    /// The rest cannot be followed from here.
    Broken(Address),
    TooDeep,
}

/// The instruction before a return address.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallKind {
    Direct(Address),
    /// The target was in a register or in memory and is not known any more.
    Indirect,
}

/// A call together with what is needed to find the next one.
#[derive(Clone)]
struct WalkedCall {
    call: Call,
    procedure: Option<ProcedureInfo>,
    /// The current frame belongs to this procedure.
    owns_frame: bool,
}

impl WalkedCall {
    fn own_frame(&mut self, walker: &Walker, frame: Address) {
        self.owns_frame = walker.has_frame(self);
        self.call.frame = self.owns_frame.then_some(frame);
    }
}

/// A caller found among the words on the stack.
struct Found {
    /// Where its return address lies.
    slot: Address,
    caller: WalkedCall,
    /// The next frame, if it is known.
    frame: Option<Address>,
    /// Whether that frame certainly belongs to the caller.
    is_proven: bool,
    /// That frame may be the one of an older call.
    is_guessed: bool,
}

/// Where a thread may come back to own code.
#[derive(Clone)]
pub(crate) struct Callers {
    /// Ordered by their place on the stack.
    pub own: Vec<Return>,
    /// A library procedure further out. Back there, nothing in `own` is left.
    pub last: Option<Return>,
    /// A nearer own caller may be missing.
    pub has_gap: bool,
    /// One of the callers looks like a library, but may be own code whose lines
    /// cannot be read.
    pub passes_lost: bool,
}

#[derive(Clone)]
pub(crate) struct Return {
    /// The address behind the call.
    pub at: Address,
    pub slot: Address,
    /// See [`Call::is_linked`].
    pub is_linked: bool,
}

/// Which of the callers a thread has come back to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arrival {
    Linked,
    Probable,
    Last,
}

impl Callers {
    pub fn places(&self) -> impl Iterator<Item = Address> {
        self.own.iter().chain(&self.last).map(|place| place.at)
    }

    /// Deeper calls may come by the same address with a lower stack.
    pub fn arrive(&self, at: Address, stack: Address) -> Option<Arrival> {
        let is_here = |place: &&Return| place.at == at && stack > place.slot;
        match self.own.iter().find(is_here) {
            Some(place) if place.is_linked => Some(Arrival::Linked),
            Some(_) => Some(Arrival::Probable),
            None => self.last.iter().find(is_here).map(|_| Arrival::Last),
        }
    }
}

/// Recognizes own calls. The main block does not count when Windows stands
/// between: the message loop of a Delphi program is there, below everything the
/// program does.
#[derive(Default)]
pub(crate) struct OwnFilter {
    is_behind_system: bool,
}

impl OwnFilter {
    /// Must see all calls in order.
    pub fn accepts(&mut self, call: &Call) -> bool {
        match &call.code {
            Code::Own(place) => !(self.is_behind_system && is_main(place)),
            Code::Library(_) => false,
            Code::System => {
                self.is_behind_system = true;
                false
            }
        }
    }
}

pub(crate) struct Walker<'a> {
    pub memory: &'a dyn Memory,
    pub symbols: &'a Symbols,
    pub base: Address,
}

impl Walker<'_> {
    /// `is_return` tells that the first address follows a call instruction.
    pub fn collect(&self, start: Registers, is_return: bool) -> Stack {
        let mut calls = Vec::new();
        let end = self.walk(start, is_return, &mut |call| {
            calls.push(call.clone());
            match calls.len() < MOST_CALLS {
                true => ControlFlow::Continue(()),
                false => ControlFlow::Break(()),
            }
        });
        Stack {
            calls,
            end: end.unwrap_or(StackEnd::TooDeep),
        }
    }

    /// Shows calls one by one. Returns nothing when `visit` did not want more.
    pub fn walk(
        &self,
        start: Registers,
        is_return: bool,
        visit: &mut dyn FnMut(&Call) -> ControlFlow<()>,
    ) -> Option<StackEnd> {
        let mut frame = start.frame;
        let mut from = start.stack;
        let mut current = self.describe(start.instruction, is_return);
        // Just before its return a procedure has given its frame back.
        if is_return || !self.is_at_return(start) {
            current.own_frame(self, frame);
        }
        // Something may be missing before the next call.
        let mut is_lost = false;
        // The current frame was only found among the words on the stack, so it
        // may be the one of an older call.
        let mut is_guessed = false;
        loop {
            if visit(&current.call).is_break() {
                return None;
            }
            // Procedures without a frame up to the one the frame belongs to.
            while !current.owns_frame {
                // Such procedures may use the frame register for something else.
                let known = Some(frame).filter(|frame| self.is_next_frame(from, *frame));
                let Some(found) = self.find_caller(&current, from, known) else {
                    if known.is_none() {
                        return Some(StackEnd::Broken(frame));
                    }
                    is_lost |= current.procedure.is_some();
                    break;
                };
                from = offset(found.slot, 4);
                is_guessed |= found.is_guessed;
                is_lost = !found.is_proven;
                current = found.caller;
                frame = found.frame.unwrap_or(frame);
                if visit(&current.call).is_break() {
                    return None;
                }
            }
            let (Some(next), Some(back)) = (self.read(frame), self.read(offset(frame, 4))) else {
                return Some(StackEnd::Broken(frame));
            };
            // Windows starts every thread, so zeros end no other procedure.
            if back.0 == 0 && current.procedure.is_none() {
                return Some(StackEnd::Complete);
            }
            let Some(kind) = self.read_call(back) else {
                return Some(StackEnd::Broken(frame));
            };
            let mut caller = self.describe(back, true);
            caller.call.slot = Some(offset(frame, 4));
            caller.call.is_certain = !is_guessed;
            caller.call.follows_gap = is_lost || is_guessed || !self.can_lead_to(kind, &current);
            from = offset(frame, 8);
            is_lost = false;
            is_guessed = false;
            frame = next;
            if self.is_on_stack(from, next) && self.is_frame(next) {
                caller.own_frame(self, next);
            } else if self.has_frame(&caller)
                && let Some((found, is_proven)) = self.find_frame(&caller, from, None)
            {
                // A procedure without a frame has used the register.
                caller.call.is_certain = false;
                caller.call.is_linked = current.owns_frame;
                is_guessed = true;
                caller.own_frame(self, found);
                frame = found;
                if !is_proven {
                    caller.call.frame = None;
                }
            }
            current = caller;
        }
    }

    /// Finds everything in own code that this place may return to. An address
    /// too many does no harm, because the thread never comes back there. Any
    /// code address on a stack is the beginning of an instruction.
    pub fn find_callers(&self, start: Registers, is_return: bool) -> Callers {
        let mut calls: Vec<Call> = Vec::new();
        let mut owners = Vec::new();
        let mut filter = OwnFilter::default();
        self.walk(start, is_return, &mut |call| {
            let is_own = filter.accepts(call) && !calls.is_empty();
            calls.push(call.clone());
            if is_own {
                owners.extend(
                    call.slot
                        .map(|slot| (slot, call.is_linked, call.is_certain)),
                );
            }
            match (is_own && call.is_certain) || calls.len() >= MOST_CALLS {
                true => ControlFlow::Break(()),
                false => ControlFlow::Continue(()),
            }
        });
        let has_certain = owners.last().is_some_and(|(.., is_certain)| *is_certain);
        // Behind Windows only what the walk has found counts.
        let system = calls.iter().skip(1).find(|call| call.code == Code::System);
        let system = system.and_then(|call| call.slot);
        let end = calls.last().and_then(|call| call.slot);
        let nearest_end = owners.last().map(|(slot, ..)| *slot).or(system).or(end);
        let from = match calls.first().and_then(|call| call.frame) {
            Some(frame) => offset(frame, 4),
            None => start.stack,
        };
        let mut own: Vec<Return> = Vec::new();
        let to = nearest_end.map_or(from, |slot| offset(slot, 4));
        // What the walk has found counts at any distance.
        let known = owners.iter().map(|(slot, ..)| *slot);
        let known = known.filter_map(|slot| Some((slot, self.read(slot)?)));
        for (slot, at) in self.read_words(from, to).into_iter().chain(known) {
            let is_linked = owners
                .iter()
                .any(|(own, is_linked, _)| *own == slot && *is_linked);
            let code = self.describe(at, true).call.code;
            let is_own = matches!(&code, Code::Own(place) if is_linked || !is_main(place));
            // The lowest place on the stack is enough for each address.
            if is_own && self.follows_call(at) && own.iter().all(|known| known.at != at) {
                own.push(Return {
                    at,
                    slot,
                    is_linked,
                });
            }
        }
        let highest = own.last().map(|place| place.slot);
        let last = calls.iter().skip(1).find_map(|call| {
            let slot = call.slot.filter(|slot| Some(*slot) > highest)?;
            let is_usable = call.is_certain && matches!(call.code, Code::Library(_));
            is_usable.then(|| Return {
                at: self.to_address(Rva(call.at.0.wrapping_add(1))),
                slot,
                is_linked: true,
            })
        });
        Callers {
            own,
            last: last.filter(|_| !has_certain),
            has_gap: calls.iter().any(|call| call.follows_gap),
            passes_lost: calls.iter().skip(1).any(|call| call.lost_lines > 0),
        }
    }

    pub fn follows_call(&self, at: Address) -> bool {
        self.read_call(at).is_some()
    }

    /// Whether the call before this place may have called the procedure.
    pub fn follows_call_of(&self, procedure: Rva, at: Address) -> bool {
        match self.read_call(at) {
            Some(CallKind::Direct(target)) => target == self.to_address(procedure),
            Some(CallKind::Indirect) => true,
            None => false,
        }
    }

    fn is_at_return(&self, now: Registers) -> bool {
        let mut code = [0];
        self.memory.read(now.instruction, &mut code).is_ok()
            && matches!(code, [0xc2 | 0xc3])
            && self
                .read(now.stack)
                .is_some_and(|back| self.follows_call(back))
    }

    fn describe(&self, at: Address, is_return: bool) -> WalkedCall {
        // The line of a call is the one the return address has just left.
        let inside = at.0.wrapping_sub(u32::from(is_return));
        let at = Rva(inside.wrapping_sub(self.base.0));
        let procedure = self.symbols.describe_procedure(at);
        let code = match (self.symbols.locate(at), &procedure) {
            (Some(place), _) => Code::Own(place),
            (None, Some(procedure)) => Code::Library(procedure.name.clone()),
            (None, None) => Code::System,
        };
        let lost_lines = match (&code, &procedure) {
            (Code::Library(_), Some(procedure)) => procedure.lost_lines,
            _ => 0,
        };
        WalkedCall {
            call: Call {
                code,
                lost_lines,
                is_certain: true,
                follows_gap: false,
                is_linked: true,
                frame: None,
                at,
                slot: None,
            },
            procedure,
            owns_frame: false,
        }
    }

    /// Whether the frame of this procedure exists at the place it is in.
    fn has_frame(&self, walked: &WalkedCall) -> bool {
        let Some(procedure) = &walked.procedure else {
            return false;
        };
        match walked.call.code {
            Code::Own(_) => self.symbols.is_frame_ready(walked.call.at),
            // The frame is ready after the first three bytes.
            _ => procedure.builds_frame && walked.call.at.0 >= procedure.start.0.saturating_add(3),
        }
    }

    fn is_in_program(&self, back: Address) -> bool {
        let inside = Rva(back.0.wrapping_sub(1).wrapping_sub(self.base.0));
        self.symbols.describe_procedure(inside).is_some()
    }

    /// Searches the stack for a return address into the program. The nearest one
    /// whose call leads here wins. An indirect call may lead anywhere, so it
    /// only counts when there is no better one. `frame` is the next frame, if it
    /// is known.
    fn find_caller(
        &self,
        callee: &WalkedCall,
        from: Address,
        frame: Option<Address>,
    ) -> Option<Found> {
        let to = frame.unwrap_or(offset(from, SEARCH_LIMIT));
        let mut indirect = None;
        for (slot, back) in self.read_words(from, to) {
            if !self.is_in_program(back) {
                continue;
            }
            let Some(kind) = self.read_call(back) else {
                continue;
            };
            if !self.can_lead_to(kind, callee) {
                continue;
            }
            let Some(found) = self.accept(slot, back, frame) else {
                continue;
            };
            // Windows calls back so often that its part of the stack is full of
            // old addresses.
            if callee.procedure.is_none() && !self.reaches_frame(&found, frame) {
                continue;
            }
            match kind {
                CallKind::Direct(_) => return Some(found),
                CallKind::Indirect => indirect = indirect.or(Some(found)),
            }
        }
        indirect
    }

    fn accept(&self, slot: Address, back: Address, frame: Option<Address>) -> Option<Found> {
        let mut caller = self.describe(back, true);
        caller.call.is_certain = false;
        caller.call.is_linked = false;
        caller.call.follows_gap = true;
        caller.call.slot = Some(slot);
        let mut owned = frame;
        let mut is_frame_proven = true;
        let mut is_guessed = false;
        if self.has_frame(&caller) {
            match frame {
                Some(frame) if self.fits_frame(&caller, frame) => {
                    caller.own_frame(self, frame);
                    // The register may lead to an older call of the procedure.
                    let nearest = self.find_frame(&caller, offset(slot, 4), Some(frame));
                    if nearest.is_some_and(|(nearest, _)| nearest < frame) {
                        caller.call.frame = None;
                        is_frame_proven = false;
                    }
                }
                Some(_) => return None,
                None => {
                    let (frame, is_proven) = self.find_frame(&caller, offset(slot, 4), None)?;
                    caller.own_frame(self, frame);
                    if !is_proven {
                        caller.call.frame = None;
                    }
                    owned = Some(frame);
                    is_frame_proven = is_proven;
                    is_guessed = true;
                }
            }
        }
        Some(Found {
            slot,
            caller,
            frame: owned,
            is_proven: is_frame_proven,
            is_guessed,
        })
    }

    /// Whether the callers found one after another end at the known frame.
    fn reaches_frame(&self, found: &Found, frame: Option<Address>) -> bool {
        let mut slot = found.slot;
        let mut caller = found.caller.clone();
        // Rows of procedures without a frame are short.
        for _ in 0..16 {
            if caller.owns_frame {
                return true;
            }
            let Some(next) = self.find_caller(&caller, offset(slot, 4), frame) else {
                return false;
            };
            slot = next.slot;
            caller = next.caller;
        }
        false
    }

    /// Finds the frame of a procedure when the frame register does not lead to
    /// it: a word followed by a return address behind a call of this procedure.
    /// A direct call proves it. The word itself proves nothing, because the
    /// caller may have used the register for something else.
    fn find_frame(
        &self,
        owner: &WalkedCall,
        from: Address,
        to: Option<Address>,
    ) -> Option<(Address, bool)> {
        let words = self.read_words(from, to.unwrap_or(offset(from, SEARCH_LIMIT)));
        let read_way_back = |(_, back): &(Address, Address)| {
            let kind = self.read_call(*back)?;
            self.can_lead_to(kind, owner).then_some(kind)
        };
        (1..words.len()).find_map(|index| {
            let kind = read_way_back(&words[index])?;
            // Of two in a row, one is a number left in the register.
            let is_single = words
                .get(index + 1)
                .is_none_or(|word| read_way_back(word).is_none());
            let is_proven = kind != CallKind::Indirect && is_single;
            Some((words[index - 1].0, is_proven))
        })
    }

    /// Whether the frame register still tells the next frame above `from`, when
    /// the procedure has none of its own.
    fn is_next_frame(&self, from: Address, frame: Address) -> bool {
        self.is_on_stack(from, frame)
            && self.is_frame(frame)
            && (self.read(offset(frame, 4)) != Some(Address(0)) || self.is_last_frame(from))
    }

    /// Whether zeros above `from` are the end of the stack. Any other zeros have
    /// calls of the program above them.
    fn is_last_frame(&self, from: Address) -> bool {
        self.memory.find_end(from).is_ok_and(|end| {
            // Windows leaves only a few words above its last frame, so the limit
            // of the search is no obstacle.
            let words = self.read_words(from, end);
            let is_read = words.len() == ((end.0 - from.0) / 4) as usize;
            let is_call = |back| self.is_in_program(back) && self.follows_call(back);
            is_read && !words.into_iter().any(|(_, back)| is_call(back))
        })
    }

    /// Whether a frame above `from` may be there.
    fn is_on_stack(&self, from: Address, frame: Address) -> bool {
        frame >= from && self.memory.find_end(from).is_ok_and(|end| frame < end)
    }

    /// Whether a return address follows, like in every frame. The outermost one
    /// has zeros instead.
    fn is_frame(&self, at: Address) -> bool {
        let back = self.read(offset(at, 4));
        back.is_some_and(|back| back.0 == 0 || self.read_call(back).is_some())
    }

    /// Words with their addresses, as many as can be read.
    fn read_words(&self, from: Address, to: Address) -> Vec<(Address, Address)> {
        let length = to.0.saturating_sub(from.0).min(SEARCH_LIMIT);
        let end = from.0.saturating_add(length);
        let mut words = Vec::new();
        let mut at = from.0;
        while at < end {
            // Memory is readable or not in whole pages.
            let page_end = (at | (PAGE - 1)).saturating_add(1).min(end);
            let mut page = vec![0; (page_end - at) as usize];
            if self.memory.read(Address(at), &mut page).is_err() {
                break;
            }
            let page = page.as_chunks::<4>().0.iter();
            words.extend(
                (at..)
                    .step_by(4)
                    .zip(page)
                    .map(|(at, word)| (Address(at), Address(u32::from_le_bytes(*word)))),
            );
            at = page_end;
        }
        words
    }

    /// A procedure with a frame must own the next one. Whoever called the owner
    /// must have called this procedure, also Windows.
    fn fits_frame(&self, caller: &WalkedCall, frame: Address) -> bool {
        if !self.has_frame(caller) {
            return true;
        }
        match self.read(offset(frame, 4)) {
            Some(back) => self
                .read_call(back)
                .is_some_and(|kind| self.can_lead_to(kind, caller)),
            None => false,
        }
    }

    fn can_lead_to(&self, call: CallKind, callee: &WalkedCall) -> bool {
        match (call, &callee.procedure) {
            (CallKind::Indirect, _) => true,
            (CallKind::Direct(target), Some(procedure)) => {
                target == self.to_address(procedure.start)
            }
            (CallKind::Direct(target), None) => {
                let inside = Rva(target.0.wrapping_sub(self.base.0));
                self.symbols.describe_procedure(inside).is_none() || self.is_import(target)
            }
        }
    }

    /// Programs call Windows through a jump of their own.
    fn is_import(&self, at: Address) -> bool {
        let mut code = [0; 2];
        self.memory.read(at, &mut code).is_ok() && code == [0xff, 0x25]
    }

    fn read_call(&self, back: Address) -> Option<CallKind> {
        let mut code = [0; CALL_LENGTH as usize];
        let start = Address(back.0.checked_sub(CALL_LENGTH)?);
        self.memory.read(start, &mut code).ok()?;
        let [_, _, call, distance @ ..] = code;
        if call == 0xe8 {
            let target = back.0.wrapping_add(u32::from_le_bytes(distance));
            return Some(CallKind::Direct(Address(target)));
        }
        // Lengths of a call through a register or memory.
        let is_indirect = |length: usize| {
            let code = &code[code.len() - length..];
            code[0] == 0xff && code[1] & 0x38 == 0x10
        };
        [2, 3, 4, 6, 7]
            .into_iter()
            .any(is_indirect)
            .then_some(CallKind::Indirect)
    }

    fn read(&self, at: Address) -> Option<Address> {
        let mut word = [0; 4];
        self.memory.read(at, &mut word).ok()?;
        Some(Address(u32::from_le_bytes(word)))
    }

    fn to_address(&self, at: Rva) -> Address {
        offset(self.base, at.0)
    }
}

fn is_main(place: &CodePlace) -> bool {
    let start = place.file.len().saturating_sub(MAIN_FILE.len());
    let ending = place.file.get(start..);
    ending.is_some_and(|ending| ending.eq_ignore_ascii_case(MAIN_FILE))
}

fn offset(at: Address, distance: u32) -> Address {
    Address(at.0.wrapping_add(distance))
}
