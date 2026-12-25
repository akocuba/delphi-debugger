//! The conversation with the agent and the program at the same time.
//!
//! One thread reads requests. The other owns the session, because Windows ties
//! debugging to a thread, and alternates between requests and events.

// It panics when the client is gone, and the debugged program would end with it.
#![deny(clippy::print_stderr)]

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use process::WindowsProgram;
use serde_json::Value;
use session::{
    Code, CodePlace, Detail, End, How, LineError, NotFound, Origin, Refused, Seen, Session, State,
    StepProgress, StopReason, ThreadId,
};

use crate::check_exe;
use crate::gaps::{self, Finder, Gap, Gaps};
use crate::options::{self, Options};
use crate::protocol::{self, Incoming};
use crate::sources::Sources;
use crate::target::{self, Opened};
use crate::text;
use crate::tools::{self, Request};
use crate::unknown::UnknownValues;
use crate::values;

/// The longest delay of an answer while the program runs.
const TURN: Duration = Duration::from_millis(20);
const IDLE: Duration = Duration::from_millis(200);
/// How long an answer may wait for the end of a step.
const STEP_WAIT: Duration = Duration::from_secs(5);
/// Each attempt already repeats what fails for a few seconds.
const CLOSE_ATTEMPTS: u32 = 3;
/// How long the client may still read answers after closing the input.
const LAST_ANSWERS: Duration = Duration::from_secs(3);
/// How many procedures with source are kept when the program goes on by itself.
const RECORDED_FRAMES: usize = 5;

/// Serves requests until the client closes the input or the launcher ends.
pub fn serve(options: Options, launcher: Option<u32>) -> std::io::Result<()> {
    let mut server = Server::new(options, launcher.is_none());
    let (answers, writer) = write_answers();
    converse(&mut server, &answers, launcher);
    // First of all, or Windows would close a program somebody works in.
    server.close();
    drop(answers);
    let started = Instant::now();
    while !writer.is_finished() {
        // A client that does not read must not keep us alive.
        if started.elapsed() > LAST_ANSWERS {
            return Ok(());
        }
        std::thread::sleep(TURN);
    }
    writer.join().unwrap_or(Ok(()))
}

/// Works until the client closes the input, stops accepting answers or kills the
/// launcher.
fn converse(server: &mut Server, answers: &Sender<Value>, launcher: Option<u32>) {
    let is_abandoned = Arc::new(AtomicBool::new(false));
    let lines = read_lines(launcher, &is_abandoned);
    loop {
        let input = receive(&lines, server.is_program_running());
        // Requests that still wait are of no use to anybody.
        if is_abandoned.load(Ordering::Relaxed) {
            return;
        }
        match input {
            Ok(Some(Input::End)) | Err(Disconnected) => return,
            Ok(Some(Input::Line(line))) => {
                for answer in server.handle_line(&line) {
                    if answers.send(answer).is_err() {
                        return;
                    }
                }
            }
            Ok(None) => {}
        }
        for answer in server.advance() {
            if answers.send(answer).is_err() {
                return;
            }
        }
    }
}

struct Disconnected;

enum Input {
    Line(String),
    End,
}

fn read_lines(launcher: Option<u32>, is_abandoned: &Arc<AtomicBool>) -> Receiver<Input> {
    let (sender, lines) = mpsc::channel();
    if let Some(launcher) = launcher {
        let sender = sender.clone();
        let is_abandoned = Arc::clone(is_abandoned);
        std::thread::spawn(move || {
            // An error means that it is already gone.
            if process::is_own_copy(launcher).unwrap_or(true) {
                let _ = process::wait_for_exit(launcher);
            }
            is_abandoned.store(true, Ordering::Relaxed);
            let _ = sender.send(Input::End);
        });
    }
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if !line.trim().is_empty() && sender.send(Input::Line(line)).is_err() {
                break;
            }
        }
        let _ = sender.send(Input::End);
    });
    lines
}

/// While the program runs, waiting happens in its events instead.
fn receive(lines: &Receiver<Input>, running: bool) -> Result<Option<Input>, Disconnected> {
    if running {
        return match lines.try_recv() {
            Ok(line) => Ok(Some(line)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Disconnected),
        };
    }
    match lines.recv_timeout(IDLE) {
        Ok(line) => Ok(Some(line)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(Disconnected),
    }
}

/// A client that does not read must not stop the debugged program, so writing
/// has its own thread.
fn write_answers() -> (Sender<Value>, JoinHandle<std::io::Result<()>>) {
    let (sender, answers) = mpsc::channel::<Value>();
    let writer = std::thread::spawn(move || {
        let mut output = std::io::stdout().lock();
        for answer in answers {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
        Ok(())
    });
    (sender, writer)
}

struct Server {
    options: Options,
    /// Whether the client started this very process and may kill it.
    is_known_to_client: bool,
    sources: Sources,
    opened: Option<Opened>,
    waiting: Option<Waiting>,
    /// The current stop, except the one at the start.
    stop: Option<Watch>,
    /// What the program showed before it went on by itself.
    missed: Option<Missed>,
    /// How long the last session took, once it is over.
    lasted: Option<Duration>,
    numbers: Numbers,
    gaps: Gaps,
}

/// The place of a call with source, counted from 1 as in the answers. Empty when there
/// is none.
fn find_place(session: &Session<WindowsProgram>, frame: usize) -> CodePlace {
    let calls = session.stack(None).map_or(Vec::new(), |stack| stack.calls);
    let mut own = calls.into_iter().filter_map(|call| match call.code {
        Code::Own(place) => Some(place),
        _ => None,
    });
    let place = frame.checked_sub(1).and_then(|index| own.nth(index));
    place.unwrap_or_default()
}

struct Watch {
    since: Instant,
    /// Any call counts. After it the program stands until the agent resumes it.
    noticed: bool,
    /// Whether `wait` has already told about this stop.
    reported: bool,
}

struct Missed {
    record: String,
    since: Instant,
    /// How long it stood before the record was made.
    stood: Duration,
    outcome: Outcome,
}

/// What came of letting the program go without being asked.
enum Outcome {
    /// Windows refuses. The server tries again.
    Refused,
    /// After this time, counted from the stop.
    WentOn(Duration),
    /// The agent was faster and has decided what to do.
    Stayed,
}

struct Waiting {
    id: Value,
    deadline: Instant,
    /// Set when a step waits: how many exceptions there were before it.
    step: Option<u32>,
    /// A pause has come between and has its own answer.
    is_older_than_pause: bool,
}

/// Numbers for a report that says nothing about the debugged program.
#[derive(Default)]
struct Numbers {
    stops: u32,
    resumed_unattended: u32,
    last_until_wait: Duration,
    longest_until_wait: Duration,
    /// In answers of `variables`.
    unknown: UnknownValues,
}

impl Numbers {
    fn count_wait(&mut self, since_stop: Duration) {
        self.last_until_wait = since_stop;
        self.longest_until_wait = self.longest_until_wait.max(since_stop);
    }
}

impl Server {
    fn new(options: Options, is_known_to_client: bool) -> Self {
        let sources = options.sources.as_deref().map(Sources::list);
        Self {
            sources: sources.unwrap_or_default(),
            options,
            is_known_to_client,
            opened: None,
            waiting: None,
            stop: None,
            missed: None,
            lasted: None,
            numbers: Numbers::default(),
            gaps: Gaps::new(),
        }
    }

    fn is_program_running(&self) -> bool {
        self.session()
            .is_some_and(|session| matches!(session.state(), State::Running | State::Closing))
    }

    fn session(&self) -> Option<&Session<WindowsProgram>> {
        self.opened.as_ref().map(|opened| &opened.session)
    }

    fn require_session(&mut self) -> Result<&mut Session<WindowsProgram>, String> {
        let session = self.opened.as_mut().map(|opened| &mut opened.session);
        session.ok_or_else(|| "Nie ma sesji. Użyj start albo attach.".to_owned())
    }

    fn handle_line(&mut self, line: &str) -> Vec<Value> {
        match protocol::read_message(line) {
            Incoming::Answer(answer) => vec![answer],
            Incoming::Nothing => Vec::new(),
            Incoming::Cancelled(id) => {
                self.waiting.take_if(|waiting| waiting.id == id);
                Vec::new()
            }
            Incoming::Call {
                id,
                tool,
                arguments,
            } => {
                let stops = self.numbers.stops;
                let result = self.call(&id, &tool, &arguments).transpose();
                self.note_end();
                let result = result.map(|result| self.add_state(&tool, result));
                // The answer has just told about the stop. One made by this very
                // call still needs somebody who comes back.
                let is_new = self.numbers.stops != stops;
                if let Some(stop) = self.stop.as_mut().filter(|_| !is_new) {
                    stop.noticed = true;
                }
                let answer = result.map(|result| protocol::answer_call(&id, &result));
                answer.into_iter().collect()
            }
        }
    }

    /// Every answer tells whether the program stands, because every call turns
    /// off the limit for the stop.
    fn add_state(&self, tool: &str, result: Result<String, String>) -> Result<String, String> {
        if self.opened.is_none() {
            return result;
        }
        let is_told = match tool {
            "set_breakpoint" | "remove_breakpoint" => false,
            // Only the first answer after a stop needs it.
            "stack" | "variables" => self.stop.as_ref().is_none_or(|stop| stop.noticed),
            _ => true,
        };
        let is_told = is_told && result.is_ok();
        let mut addition = String::new();
        if !is_told {
            addition = format!("\n{}", self.describe_state());
        }
        if tool != "status" {
            addition.push_str(self.mention_missed());
        }
        match result {
            Ok(text) => Ok(text + &addition),
            Err(text) => Err(text + &addition),
        }
    }

    fn mention_missed(&self) -> &'static str {
        match &self.missed {
            None => "",
            Some(Missed {
                outcome: Outcome::Refused | Outcome::Stayed,
                ..
            }) => "\nProgram miał sam ruszyć, ale Windows odmówił. Zapis odda wait.",
            Some(_) => "\nProgram wcześniej stał i sam ruszył. Zapis odda wait.",
        }
    }

    /// Remembers what only matters once, when the program ends or is let go.
    fn note_end(&mut self) {
        if let Some(opened) = &mut self.opened
            && self.lasted.is_none()
            && matches!(opened.session.state(), State::Ended(_))
        {
            self.lasted = Some(opened.since.elapsed());
            opened.release_file();
        }
    }

    /// Returns nothing when the answer comes later.
    fn call(
        &mut self,
        id: &Value,
        tool: &str,
        arguments: &Value,
    ) -> Result<Option<String>, String> {
        let request = tools::read_request(tool, arguments)?;
        // Leaving and asking must work even when Windows refuses the traps.
        match request {
            // `status` tries it by itself and tells the result.
            Request::End(_) | Request::Status => {}
            _ => self.arm_breakpoints()?,
        }
        match request {
            Request::Start { program } => self.start(program.as_deref()),
            Request::Attach { program, id } => self.attach(program.as_deref(), id),
            Request::Status => Ok(self.describe_status()),
            Request::SetBreakpoint { file, line } => self.set_breakpoint(&file, line),
            Request::RemoveBreakpoint { id } => self.remove_breakpoint(id),
            Request::Continue { stop_on_exception } => self.resume(stop_on_exception),
            Request::Pause => self.pause(),
            Request::Step(how) => return self.step(id, how).map(|()| None),
            Request::Wait { seconds } => return self.wait(id, seconds).map(|()| None),
            Request::Stack { thread } => self.show_stack(thread),
            Request::Variables {
                name: Some(name),
                frame,
                from,
            } => self.show_value(&name, frame, from),
            Request::Variables { frame, .. } => self.show_variables(frame),
            Request::End(how) => self.end(how),
        }
        .map(Some)
    }

    fn start(&mut self, program: Option<&str>) -> Result<String, String> {
        self.require_no_session()?;
        let exe = target::choose_program(&self.options.programs, program)?;
        let opened = target::start(exe)?;
        self.open(opened);
        Ok(
            "Program jest uruchomiony i stoi przed pierwszą instrukcją. \
            Ustaw breakpointy i wywołaj continue."
                .to_owned(),
        )
    }

    fn attach(&mut self, program: Option<&str>, id: Option<u32>) -> Result<String, String> {
        self.require_no_session()?;
        let exe = target::choose_program(&self.options.programs, program)?;
        let opened = target::attach(exe, id)?;
        self.open(opened);
        let mut answer = "Debugger jest podłączony, program działa dalej. Ustaw breakpointy. \
            Gdyby debugger padł, Windows zamknie też program."
            .to_owned();
        if self.is_known_to_client || process::is_in_job() {
            answer.push_str(text::TIED_TO_CLIENT);
        }
        Ok(answer)
    }

    fn require_no_session(&self) -> Result<(), String> {
        match self.session().map(Session::state) {
            None | Some(State::Ended(_)) => Ok(()),
            Some(State::Closing) => {
                Err("Poprzedni program jest jeszcze zamykany. Spróbuj za chwilę.".to_owned())
            }
            Some(_) => Err("Sesja już trwa. Najpierw ją zakończ przez end.".to_owned()),
        }
    }

    fn open(&mut self, opened: Opened) {
        self.opened = Some(opened);
        self.stop = None;
        self.missed = None;
        self.lasted = None;
        self.gaps.begin_session();
    }

    fn set_breakpoint(&mut self, file: &str, line: u32) -> Result<String, String> {
        let session = self.require_session()?;
        let breakpoint = session.set_breakpoint(file, line);
        if let Err(Refused::Line(refused @ LineError::Lost(_))) = breakpoint {
            // The rest of the path may have the name of the user.
            let file = file.rsplit(['\\', '/']).next().unwrap_or_default();
            let place = CodePlace {
                file: file.to_owned(),
                line,
                ..CodePlace::default()
            };
            let found = vec![Gap::new(gaps::LOST_LINE, file, &line.to_string())];
            self.gaps.record("set_breakpoint", "", &place, found);
            return Err(text::describe_refusal(&Refused::Line(refused)));
        }
        let breakpoint = breakpoint.map_err(|refused| text::describe_refusal(&refused))?;
        let mut answer = text::describe_breakpoint(breakpoint);
        let built_at = session.symbols().identity().linked_at;
        let freshness = self.sources.compare(file, built_at);
        if let Some(warning) = text::describe_freshness(&freshness) {
            answer.push('\n');
            answer.push_str(&warning);
        }
        Ok(answer)
    }

    fn remove_breakpoint(&mut self, id: u32) -> Result<String, String> {
        let removed = self.require_session()?.remove_breakpoint(id);
        removed.map_err(|refused| text::describe_refusal(&refused))?;
        Ok(format!("Breakpoint {id} jest usunięty."))
    }

    fn resume(&mut self, stop_on_exception: bool) -> Result<String, String> {
        let session = self.require_session()?;
        let resumed = session.resume(stop_on_exception);
        let is_resuming = session.is_resuming();
        self.settle_missed(|_| Outcome::Stayed);
        self.note_running();
        match resumed {
            Ok(()) if stop_on_exception => {
                Ok("Program działa. Zatrzyma go też wyjątek w naszym kodzie.".to_owned())
            }
            Ok(()) => Ok("Program działa.".to_owned()),
            Err(Refused::AlreadyRunning) if stop_on_exception => {
                Err("Aby włączyć stop_on_exception, najpierw wywołaj pause.".to_owned())
            }
            // The state that follows tells the reason.
            Err(_) if is_resuming => Err("Program jeszcze nie ruszył.".to_owned()),
            Err(refused) => Err(text::describe_refusal(&refused)),
        }
    }

    fn pause(&mut self) -> Result<String, String> {
        let session = self.require_session()?;
        let was_running = *session.state() == State::Running;
        let paused = session.pause().map(|_| ());
        if paused.is_ok() {
            self.settle_missed(|_| Outcome::Stayed);
        }
        // Also after an error: a breakpoint may have been faster.
        if was_running {
            self.note_stop();
        }
        self.note_end();
        paused.map_err(|refused| text::describe_refusal(&refused))?;
        // Its answer comes after ours, but nobody has asked about this stop.
        if let Some(waiting) = &mut self.waiting {
            waiting.is_older_than_pause = was_running;
        }
        let mut parts = vec![self.describe_state()];
        if let Some(session) = self.session()
            && matches!(session.state(), State::Stopped(stop) if stop.reason == StopReason::Pause)
        {
            let threads = session.other_threads();
            parts.push(describe_calls(session));
            parts.push(match threads {
                Ok(threads) => text::describe_threads(&threads),
                Err(refused) => text::describe_refusal(&refused),
            });
        }
        // Asking again is already an answer to this stop.
        if was_running && self.stop.is_some() {
            parts.push(format!(
                "Jeśli przez {} nikt o nic nie zapyta, program ruszy sam.",
                text::describe_time(self.options.unattended)
            ));
        }
        parts.extend(self.describe_exceptions());
        Ok(parts.join("\n"))
    }

    /// Begins to count how long the program stands.
    fn note_stop(&mut self) {
        let state = self.session().map(Session::state);
        if matches!(state, Some(State::Stopped(_))) {
            self.stop = Some(Watch {
                since: Instant::now(),
                noticed: false,
                reported: false,
            });
            self.numbers.stops += 1;
        }
    }

    /// Forgets the stop once the program has left it.
    fn note_running(&mut self) {
        if !self.is_program_running() {
            return;
        }
        self.stop = None;
    }

    /// Told apart, because the agent should know who let the program go.
    fn settle_missed(&mut self, settle: impl Fn(&Missed) -> Outcome) {
        if let Some(missed) = &mut self.missed
            && matches!(missed.outcome, Outcome::Refused)
        {
            missed.outcome = settle(missed);
        }
    }

    fn wait(&mut self, id: &Value, seconds: u32) -> Result<(), String> {
        self.require_session()?;
        if self.waiting.is_some() {
            return Err("Poprzednie wait jeszcze trwa.".to_owned());
        }
        self.waiting = Some(Waiting {
            id: id.clone(),
            deadline: Instant::now() + Duration::from_secs(u64::from(seconds)),
            step: None,
            is_older_than_pause: false,
        });
        Ok(())
    }

    fn step(&mut self, id: &Value, how: How) -> Result<(), String> {
        let is_waiting = self.waiting.is_some();
        let session = self.require_session()?;
        if is_waiting {
            return Err("Poprzednie wait jeszcze trwa.".to_owned());
        }
        let before = session.exception_count();
        let begun = session.step(how);
        if begun == Err(Refused::CannotStep) {
            let place = find_place(session, 1);
            let found = vec![Gap::new(gaps::NO_STEP, &place.procedure, "")];
            self.gaps.record("step", "", &place, found);
        }
        begun.map_err(|refused| text::describe_refusal(&refused))?;
        // It may stand again at once, because Windows has refused.
        self.stop = None;
        self.settle_missed(|_| Outcome::Stayed);
        self.note_running();
        self.note_stop();
        self.waiting = Some(Waiting {
            id: id.clone(),
            deadline: Instant::now() + STEP_WAIT,
            step: Some(before),
            is_older_than_pause: false,
        });
        Ok(())
    }

    fn show_stack(&mut self, thread: Option<u32>) -> Result<String, String> {
        let stack = self.require_session()?.stack(thread.map(ThreadId));
        let stack = stack.map_err(|refused| text::describe_refusal(&refused))?;
        Ok(text::describe_stack(&stack))
    }

    fn show_variables(&mut self, frame: usize) -> Result<String, String> {
        let session = self.require_session()?;
        let variables = session.variables(frame);
        let variables = variables.map_err(|refused| text::describe_refusal(&refused))?;
        let mut finder = Finder {
            symbols: session.symbols(),
            found: Vec::new(),
        };
        finder.add_variables(&variables);
        let found = finder.found;
        self.gaps.record("variables", "", &variables.place, found);
        self.numbers.unknown.add_variables(&variables);
        Ok(format!(
            "{}\n{}{}",
            text::describe_call(&variables.place, variables.is_certain),
            values::describe_variables(&variables, frame),
            values::suggest_object(&variables, frame)
        ))
    }

    fn show_value(&mut self, name: &str, frame: usize, from: u32) -> Result<String, String> {
        let detail = self.require_session()?.look_up(frame, name, from);
        self.record_value(name, frame, &detail);
        let detail = detail.map_err(|error| values::describe_not_found(&error, frame))?;
        self.numbers.unknown.add_detail(&detail);
        let shown = values::describe_detail(&detail, frame, from)?;
        let place = text::describe_call(&detail.place, detail.is_certain);
        Ok(format!("{place}\n{shown}"))
    }

    fn record_value(&mut self, path: &str, frame: usize, detail: &Result<Detail, NotFound>) {
        let Some(session) = self.session() else {
            return;
        };
        let place = match detail {
            Ok(detail) => detail.place.clone(),
            Err(_) => find_place(session, frame),
        };
        let owner = &place.procedure;
        let mut finder = Finder {
            symbols: session.symbols(),
            found: Vec::new(),
        };
        match detail {
            Ok(detail) => {
                // Only to name the class. Its value goes nowhere, and reading a large
                // object takes time.
                let is_unknown = |seen: &Seen| matches!(seen.value, session::Value::Unknown(_));
                let is_needed = detail.found.iter().flatten().any(is_unknown);
                let above = path.rsplit_once('.').filter(|_| is_needed);
                let above = above.map(|(above, _)| above);
                let above = above.and_then(|above| session.look_up(frame, above, 0).ok());
                let above = above.and_then(|above| above.found.into_iter().next()?.ok());
                let class = above.map_or(String::new(), |above| gaps::name_class(above.value));
                for found in &detail.found {
                    match found {
                        Ok(seen) => finder.add_seen(seen, owner, &class),
                        Err(miss) => finder.add_miss(miss, owner),
                    }
                }
            }
            Err(NotFound::Variable {
                in_self: Some(miss),
                ..
            }) => finder.add_miss(miss, owner),
            Err(NotFound::Variable { name, .. }) => {
                finder.found.push(Gap::new(gaps::NO_NAME, owner, name));
            }
            Err(_) => return,
        }
        let found = finder.found;
        self.gaps.record("variables", path, &place, found);
    }

    fn end(&mut self, how: End) -> Result<String, String> {
        let ended = self.require_session()?.end(how).map(|_| ());
        let is_stopped = matches!(self.session().map(Session::state), Some(State::Stopped(_)));
        if !is_stopped {
            self.stop = None;
        }
        // The state that follows tells the reason.
        if ended.is_err() {
            return Err("Sesja jeszcze trwa, spróbuj ponownie.".to_owned());
        }
        self.missed = None;
        self.note_end();
        Ok(self.describe_state())
    }

    /// Moves the program and pending answers forward by one step.
    fn advance(&mut self) -> Vec<Value> {
        if self.is_program_running() {
            let moved = self.take_turn();
            if moved.is_err() {
                // The same error may return at once.
                std::thread::sleep(TURN);
            }
        } else if let Some(opened) = &mut self.opened {
            // The session keeps the reason and tries again.
            let _ = opened.session.notice_kill();
            self.note_running();
        }
        self.note_end();
        let answer = self.answer_wait();
        match &mut self.opened {
            Some(opened) if opened.session.is_resuming() => {
                // The session keeps the reason.
                let _ = opened.session.retry_resume();
                if self.is_program_running() {
                    self.settle_missed(|missed| Outcome::WentOn(missed.since.elapsed()));
                }
                self.note_running();
            }
            _ => self.resume_unattended(),
        }
        answer.into_iter().collect()
    }

    fn take_turn(&mut self) -> Result<(), Refused> {
        let Some(opened) = &mut self.opened else {
            return Ok(());
        };
        opened.session.turn(TURN)?;
        self.note_stop();
        Ok(())
    }

    fn answer_wait(&mut self) -> Option<Value> {
        let due = self.waiting.as_ref()?.deadline <= Instant::now();
        let progress = self.session().and_then(Session::step_progress);
        let is_over = matches!(progress, Some(StepProgress::NoCaller | StepProgress::Lost));
        let is_step = self.waiting.as_ref()?.step.is_some();
        let is_missed = !is_step && self.missed.is_some();
        if !due && !is_missed && self.is_program_running() && !(is_step && is_over) {
            return None;
        }
        let waiting = self.waiting.take()?;
        let mut answer = String::new();
        let missed = self.missed.take_if(|_| !is_step);
        let was_missed = missed.is_some();
        if let Some(missed) = missed {
            self.numbers.count_wait(missed.since.elapsed());
            answer = self.describe_missed(&missed);
            answer.push('\n');
        }
        answer.push_str(&self.describe_state());
        if let Some(stop) = &mut self.stop {
            let stood = stop.since.elapsed();
            if !is_step {
                answer.push_str(&format!(
                    " Od zatrzymania minęło {}.",
                    text::describe_time(stood)
                ));
            }
            if !(is_step || stop.reported) {
                self.numbers.count_wait(stood);
            }
            stop.noticed |= !waiting.is_older_than_pause;
            stop.reported = true;
        }
        let exceptions = match waiting.step {
            Some(before) => self.describe_step_exceptions(before),
            None if self.is_program_running() && !was_missed => None,
            None => self.describe_exceptions(),
        };
        answer.extend(exceptions.map(|exceptions| format!("\n{exceptions}")));
        answer.push_str(self.mention_missed());
        Some(protocol::answer_call(&waiting.id, &Ok(answer)))
    }

    /// Lets the program go when nobody noticed that it stands, for example
    /// because the agent is still clicking and the click cannot finish.
    fn resume_unattended(&mut self) {
        let limit = self.options.unattended;
        let forgotten = |stop: &&mut Watch| !stop.noticed && stop.since.elapsed() >= limit;
        if self.stop.as_mut().filter(forgotten).is_none() {
            return;
        }
        let reason = self.describe_state();
        let Some(stop) = &self.stop else {
            return;
        };
        let Some(session) = self.opened.as_mut().map(|opened| &mut opened.session) else {
            return;
        };
        let record = format!("{reason}\n{}", write_record(session));
        let _ = session.resume_silently();
        let since = stop.since;
        self.numbers.resumed_unattended += 1;
        self.missed = Some(Missed {
            record,
            since,
            stood: since.elapsed(),
            outcome: Outcome::Refused,
        });
        if self.is_program_running() {
            self.settle_missed(|missed| Outcome::WentOn(missed.stood));
        }
        self.note_running();
    }

    /// Told when the agent asks, because meanwhile things may have changed.
    fn describe_missed(&self, missed: &Missed) -> String {
        let session = self.session();
        let is_resuming = session.is_some_and(Session::is_resuming);
        let outcome = match missed.outcome {
            Outcome::WentOn(after) if after > missed.stood => format!(
                "ruszył sam dopiero po {} od zatrzymania, bo Windows odmawiał",
                text::describe_time(after)
            ),
            Outcome::WentOn(_) => "został wznowiony".to_owned(),
            _ if is_resuming => "powinien ruszyć, ale Windows na razie odmawia".to_owned(),
            _ => "miał sam ruszyć, ale Windows odmówił, więc stał dalej".to_owned(),
        };
        let is_over = session.is_none_or(|session| matches!(session.state(), State::Ended(_)));
        let breakpoints = match session.is_some_and(Session::is_silenced) {
            _ if is_over => "",
            true => "Breakpointy są jeszcze wyłączone.\n",
            false => "Breakpointy znów działają.\n",
        };
        format!(
            "Program stał {} bez żadnego pytania i {outcome}. Zapis z tego zatrzymania, \
             zmienne z najwyżej {RECORDED_FRAMES} procedur ze źródłami:\n{}\n{breakpoints}",
            text::describe_time(missed.stood),
            missed.record
        )
    }

    /// Any call shows that somebody is there again.
    fn arm_breakpoints(&mut self) -> Result<(), String> {
        let Some(opened) = &mut self.opened else {
            return Ok(());
        };
        let armed = opened.session.arm_breakpoints();
        armed.map_err(|refused| text::describe_refusal(&refused))
    }

    fn describe_state(&self) -> String {
        let state = self.describe_plain_state();
        let Some(problem) = self.session().and_then(Session::problem) else {
            return state;
        };
        // A stopped program is let go again only when it should run.
        let retry = match self.session().is_some_and(Session::is_moving) {
            true => "Próbuje dalej. ",
            false => "",
        };
        format!(
            "{state} Uwaga: debugger ma kłopot z prowadzeniem programu, więc program może \
             stać. {retry}{}",
            text::describe_system_error(problem)
        )
    }

    fn describe_plain_state(&self) -> String {
        let Some(session) = self.session() else {
            return "Nie ma sesji.".to_owned();
        };
        match session.state() {
            State::Running => match session.step_progress() {
                Some(progress) => text::describe_step_progress(progress),
                None => "Program działa.".to_owned(),
            },
            State::Closing => "Program jest zamykany, ale jeszcze nie zniknął.".to_owned(),
            State::Ended(ending) => {
                let lasted = self.lasted.unwrap_or_default();
                text::describe_ending(*ending, lasted, session.hits())
            }
            State::Stopped(stop) => match stop.reason {
                StopReason::Start => "Program stoi przed pierwszą instrukcją.".to_owned(),
                StopReason::Breakpoint { id, .. } => format!(
                    "Zatrzymanie {} na breakpoincie {id}: {}.",
                    stop.number,
                    text::describe_nearest(session.place().as_ref())
                ),
                StopReason::Exception => {
                    let latest = session.exceptions().next();
                    let kind = latest.map(text::describe_kind).unwrap_or_default();
                    let warning = match latest.is_some_and(|latest| latest.is_unhandled) {
                        true => " Program go nie obsłużył i po continue się zakończy.",
                        false => "",
                    };
                    format!(
                        "Zatrzymanie {} na wyjątku {kind}: {}.{warning}",
                        stop.number,
                        text::describe_nearest(session.place().as_ref())
                    )
                }
                StopReason::Pause => format!("Zatrzymanie {} na pauzie.", stop.number),
                StopReason::Step {
                    note,
                    skipped_beginning,
                    ..
                } => {
                    let place = session.place().filter(|_| skipped_beginning);
                    let skipped =
                        place.map(|nearest| text::describe_skipped_beginning(nearest.place.line));
                    let note = note.as_ref().map(text::describe_step_note);
                    format!(
                        "Zatrzymanie {} po kroku: {}.{}{}",
                        stop.number,
                        text::describe_nearest(session.place().as_ref()),
                        skipped.unwrap_or_default(),
                        note.map(|note| format!(" {note}")).unwrap_or_default()
                    )
                }
            },
        }
    }

    fn describe_exceptions(&self) -> Option<String> {
        let session = self.session()?;
        text::describe_exceptions(session.exceptions(), session.exception_count())
    }

    fn describe_step_exceptions(&self, before: u32) -> Option<String> {
        let session = self.session()?;
        let during = session.exception_count().saturating_sub(before);
        let latest = text::describe_step_exceptions(session.exceptions(), during);
        if self.is_program_running() {
            return latest;
        }
        // A stop shows all that are kept.
        let Some(latest) = latest else {
            return self.describe_exceptions();
        };
        let earlier = session.exceptions().skip(during as usize);
        let earlier = text::describe_earlier_exceptions(earlier);
        Some(latest + &earlier.unwrap_or_default())
    }

    fn describe_status(&mut self) -> String {
        let refused = match self.session().is_some_and(Session::is_leaving) {
            true => None,
            false => self.arm_breakpoints().err(),
        };
        let mut parts = vec![self.describe_state()];
        parts.extend(
            self.missed
                .as_ref()
                .map(|missed| self.describe_missed(missed)),
        );
        if let Some(session) = self.session() {
            let end = match session.origin() {
                _ if matches!(session.state(), State::Ended(_)) => None,
                Origin::Launched => Some("Program uruchomił debugger, end go zamknie."),
                Origin::Attached => Some("Debugger się podłączył, end tylko go odłączy."),
            };
            parts.extend(end.map(str::to_owned));
            let breakpoints = session.breakpoints().iter();
            parts.extend(breakpoints.map(text::describe_breakpoint));
            if session.is_silenced() && self.is_program_running() {
                let reason = refused.unwrap_or_default();
                parts.push(format!("Breakpointy są teraz wyłączone. {reason}"));
            }
            parts.push(format!(
                "Pominięte rekordy TD32: {}",
                session.symbols().skipped_records()
            ));
            parts.extend(self.describe_exceptions());
        }
        let numbers = &self.numbers;
        let lost = self
            .session()
            .map(|session| check_exe::describe_lost_lines(&session.symbols().lost_lines()));
        parts.push(format!(
            "\nDo raportu (bez nazw z programu):\n{}\nZatrzymania: {}\nSamoczynne wznowienia: {}\n\
             Czas od zatrzymania do odpowiedzi wait: ostatni {}, najdłuższy {}\nLimit bez pytania: {}",
            options::describe_version(),
            numbers.stops,
            numbers.resumed_unattended,
            text::describe_time(numbers.last_until_wait),
            text::describe_time(numbers.longest_until_wait),
            text::describe_time(self.options.unattended),
        ));
        parts.extend(lost);
        parts.push(numbers.unknown.describe());
        parts.join("\n")
    }

    /// The client is gone. Leaves the program the way it was found.
    fn close(&mut self) {
        let Some(opened) = &mut self.opened else {
            return;
        };
        // Giving up means that Windows ends the program together with us.
        for _ in 0..CLOSE_ATTEMPTS {
            match opened.session.end(End::AsFound) {
                Ok(_) => return,
                Err(refused) => {
                    let problem = text::describe_refusal(&refused);
                    let _ = writeln!(std::io::stderr(), "{problem}");
                }
            }
        }
    }
}

fn describe_calls(session: &Session<WindowsProgram>) -> String {
    match session.stack(None) {
        Ok(stack) => text::describe_stack(&stack),
        Err(refused) => text::describe_refusal(&refused),
    }
}

/// What would be lost when the program goes on. Unit variables are written once,
/// because neighbouring calls often share a unit.
fn write_record(session: &Session<WindowsProgram>) -> String {
    let mut parts = vec![describe_calls(session)];
    let mut files = Vec::new();
    for frame in 1..=RECORDED_FRAMES {
        let mut variables = match session.variables(frame) {
            Ok(variables) => variables,
            // Fewer procedures than wanted.
            Err(Refused::NoSuchFrame(_) | Refused::NoSource) => break,
            Err(refused) => {
                parts.push(text::describe_refusal(&refused));
                break;
            }
        };
        match files.contains(&variables.place.file) {
            true => {
                variables.globals.clear();
                let (locals, constants) = (&variables.locals, &variables.constants);
                variables.doubts.retain(|(name, _)| {
                    let mut left = locals.iter().chain(constants);
                    left.any(|own| own.name == *name)
                });
            }
            false => files.push(variables.place.file.clone()),
        }
        parts.push(format!(
            "{frame}  {}\n{}",
            text::describe_call(&variables.place, variables.is_certain),
            values::describe_variables(&variables, frame)
        ));
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests;
