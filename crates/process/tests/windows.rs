//! Debugs a real Win32 program. Needs the built sample, but no Delphi.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use fixtures::{SAMPLE_FILE, SampleLines, sample_exe};
use process::{AttachError, WindowsProgram, find, find_name};
use session::{
    Address, Code, Debuggee, End, Ending, ExeIdentity, How, Memory, Origin, Session, StackEnd,
    State, StepNote, StepProgress, StopReason, Symbols, Value,
};

const LIMIT: Duration = Duration::from_secs(60);

fn read_symbols() -> Symbols {
    Symbols::read(std::fs::read(sample_exe()).unwrap()).unwrap()
}

fn start() -> Session<WindowsProgram> {
    let exe = sample_exe();
    let program = WindowsProgram::start(exe, exe.parent().unwrap()).unwrap();
    Session::new(program, read_symbols(), Origin::Launched)
}

/// The sample started without a debugger. Ended together with the test.
struct Running {
    child: Child,
    input: Option<ChildStdin>,
}

impl Running {
    fn new(mode: &str) -> Self {
        let mut child = Command::new(sample_exe())
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        let output = child.stdout.take().unwrap();
        BufReader::new(output).read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");
        let input = child.stdin.take();
        Self { child, input }
    }

    fn attach(&self) -> Session<WindowsProgram> {
        let symbols = read_symbols();
        let program = WindowsProgram::attach(self.child.id(), symbols.identity()).unwrap();
        Session::new(program, symbols, Origin::Attached)
    }

    fn go(&mut self) {
        let input = self.input.as_mut().unwrap();
        input.write_all(b"go\n").unwrap();
    }

    /// Closes the input and waits for the exit code.
    fn finish(mut self) -> i32 {
        drop(self.input.take());
        self.child.wait().unwrap().code().unwrap()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn wait_for_change(session: &mut Session<WindowsProgram>) -> State {
    let started = Instant::now();
    while *session.state() == State::Running {
        assert!(started.elapsed() < LIMIT, "nothing happened");
        session.turn(Duration::from_millis(100)).unwrap();
    }
    session.state().clone()
}

fn is_at_breakpoint(state: &State) -> bool {
    matches!(state, State::Stopped(stop) if matches!(stop.reason, StopReason::Breakpoint { .. }))
}

fn value(session: &Session<WindowsProgram>, name: &str) -> Value {
    let variables = session.variables(1).unwrap();
    let mut all = variables.locals.into_iter().chain(variables.globals);
    all.find(|variable| variable.name == name).unwrap().value
}

#[test]
fn starts_stops_and_reads_variables() {
    let mut session = start();
    let line = u32::from(SampleLines::DOUBLE_PRODUCT);
    session.set_breakpoint(SAMPLE_FILE, line).unwrap();
    for product in [1.5, 3.0, 6.0] {
        session.resume(false).unwrap();
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        assert_eq!(session.place().unwrap().place.line, line);
        assert_eq!(value(&session, "Count"), Value::Integer(21));
        assert_eq!(value(&session, "Doubled"), Value::Integer(42));
        assert_eq!(value(&session, "Product"), Value::Double(product));
        let object = value(&session, "Self");
        assert!(matches!(object, Value::Object { class, .. } if class == "TDerivedSample"));
    }
    session.resume(false).unwrap();
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(wait_for_change(&mut session), ended);
}

#[test]
fn passes_neighbouring_breakpoints_one_by_one() {
    let mut session = start();
    let lines = [
        SampleLines::DOUBLE_COUNT,
        SampleLines::DOUBLE_PRODUCT,
        SampleLines::END,
    ];
    for line in lines {
        session
            .set_breakpoint(SAMPLE_FILE, u32::from(line))
            .unwrap();
    }
    for line in lines.repeat(3) {
        session.resume(false).unwrap();
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        assert_eq!(session.place().unwrap().place.line, u32::from(line));
        assert_eq!(value(&session, "Count"), Value::Integer(21));
    }
    session.resume(false).unwrap();
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(wait_for_change(&mut session), ended);
}

#[test]
fn closes_a_launched_program_standing_at_a_breakpoint() {
    let mut session = start();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    session.set_breakpoint(SAMPLE_FILE, line).unwrap();
    session.resume(false).unwrap();
    wait_for_change(&mut session);
    session.end(End::AsFound).unwrap();
    let ended = State::Ended(Ending::Exited { code: 1 });
    assert_eq!(*session.state(), ended);
}

#[test]
fn attaches_and_leaves_the_program_running() {
    let mut running = Running::new("go");
    for _ in 0..2 {
        let mut session = running.attach();
        let line = u32::from(SampleLines::DOUBLE_PRODUCT);
        session.set_breakpoint(SAMPLE_FILE, line).unwrap();
        running.go();
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        assert_eq!(value(&session, "Doubled"), Value::Integer(42));
        session.end(End::AsFound).unwrap();
        assert_eq!(*session.state(), State::Ended(Ending::Detached));
        running.go();
    }
    assert_eq!(running.finish(), 7);
}

#[test]
fn leaves_the_code_exactly_as_it_was() {
    let mut running = Running::new("go");
    let symbols = read_symbols();
    let mut program = WindowsProgram::attach(running.child.id(), symbols.identity()).unwrap();
    let place = symbols.find_line(SAMPLE_FILE, 11).unwrap()[0].at;
    let at = Address(program.base().0 + place.0);
    let read = |program: &WindowsProgram| {
        let mut code = [0; 16];
        program.read(at, &mut code).unwrap();
        code
    };
    let before = read(&program);
    program.insert_trap(at).unwrap();
    assert_eq!(read(&program), before, "the trap must not be visible");
    program.insert_trap(at).unwrap();
    assert_eq!(read(&program), before, "inserted twice is inserted once");
    program.detach().unwrap();

    let again = WindowsProgram::attach(running.child.id(), symbols.identity());
    let mut again = again.unwrap();
    assert_eq!(read(&again), before);
    again.detach().unwrap();
    running.go();
    assert_eq!(running.finish(), 7);
}

#[test]
fn counts_every_hit_of_four_threads() {
    let mut running = Running::new("threads");
    let mut session = running.attach();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    session.set_breakpoint(SAMPLE_FILE, line).unwrap();
    running.go();
    while is_at_breakpoint(&wait_for_change(&mut session)) {
        session.resume(false).unwrap();
    }
    assert_eq!(session.breakpoints()[0].hits, 8000);
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(*session.state(), ended);
}

#[test]
fn detaches_in_the_middle_of_busy_threads() {
    for hits in [1, 2, 50, 501] {
        let mut running = Running::new("threads");
        let mut session = running.attach();
        let line = u32::from(SampleLines::DOUBLE_COUNT);
        session.set_breakpoint(SAMPLE_FILE, line).unwrap();
        running.go();
        for _ in 0..hits {
            assert!(is_at_breakpoint(&wait_for_change(&mut session)));
            session.resume(false).unwrap();
        }
        session.end(End::Detach).unwrap();
        assert_eq!(running.finish(), 7, "after {hits} hits");
    }
}

#[test]
fn detaches_from_a_program_that_never_stops_reporting() {
    let mut running = Running::new("noise");
    let mut session = running.attach();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    session.set_breakpoint(SAMPLE_FILE, line).unwrap();
    running.go();
    assert!(is_at_breakpoint(&wait_for_change(&mut session)));
    let started = Instant::now();
    session.end(End::Detach).unwrap();
    assert!(started.elapsed() < Duration::from_secs(10));
    running.go();
    assert_eq!(running.finish(), 7);
}

/// The end is reported only after the answer to the hit, in the last moment.
#[test]
fn a_program_killed_at_a_breakpoint_is_not_reported_as_running() {
    for _ in 0..20 {
        let mut running = Running::new("go");
        let mut session = running.attach();
        let line = u32::from(SampleLines::DOUBLE_COUNT);
        session.set_breakpoint(SAMPLE_FILE, line).unwrap();
        running.go();
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        running.child.kill().unwrap();
        session.end(End::AsFound).unwrap();
        let ended = State::Ended(Ending::Exited { code: 1 });
        assert_eq!(*session.state(), ended);
    }
}

#[test]
fn a_program_killed_while_it_is_stopped_ends_the_session() {
    for is_paused in [true, false] {
        let mut running = Running::new("go");
        let mut session = running.attach();
        if is_paused {
            session.pause().unwrap();
        } else {
            let line = u32::from(SampleLines::DOUBLE_COUNT);
            session.set_breakpoint(SAMPLE_FILE, line).unwrap();
            running.go();
            assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        }
        session.notice_kill().unwrap();
        assert!(matches!(session.state(), State::Stopped(_)));
        running.child.kill().unwrap();
        session.notice_kill().unwrap();
        let ended = State::Ended(Ending::Exited { code: 1 });
        assert_eq!(wait_for_change(&mut session), ended);
    }
}

/// The debugger must not swallow an exception that belongs to the program.
#[test]
fn an_exception_of_the_program_stays_its_own() {
    let mut running = Running::new("crash");
    let mut session = running.attach();
    running.go();
    assert!(is_at_exception(&wait_for_change(&mut session)));
    let known: Vec<_> = session.exceptions().collect();
    assert_eq!(known.len(), 1);
    assert!(known[0].is_unhandled);
    session.resume(false).unwrap();
    let ended = State::Ended(Ending::Exited { code: 0x0eed_fade });
    assert_eq!(wait_for_change(&mut session), ended);
}

fn is_at_exception(state: &State) -> bool {
    matches!(state, State::Stopped(stop) if stop.reason == StopReason::Exception)
}

#[test]
fn stops_where_the_program_raises_and_lets_it_handle_that() {
    let mut running = Running::new("raise");
    let mut session = running.attach();
    session.pause().unwrap();
    session.resume(true).unwrap();
    for _ in 0..3 {
        running.go();
        assert!(is_at_exception(&wait_for_change(&mut session)));
        let known = session.exceptions().next().unwrap();
        assert_eq!(known.class.as_deref(), Some("ESampleError"));
        assert_eq!(known.message.as_deref(), Some("Wrong sum"));
        let line = u32::from(SampleLines::RAISE);
        assert_eq!(session.place().unwrap().place.line, line);
        assert_eq!(value(&session, "Reason"), Value::Integer(5));
        session.resume(true).unwrap();
    }
    session.pause().unwrap();
    session.resume(false).unwrap();
    running.go();
    drop(running.input.take());
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(wait_for_change(&mut session), ended);
    assert_eq!(session.exception_count(), 4);
}

/// One thread raises without a break, another one passes breakpoints.
#[test]
fn a_storm_of_exceptions_stops_nothing_else() {
    let mut running = Running::new("storm");
    let mut session = running.attach();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    session.set_breakpoint(SAMPLE_FILE, line).unwrap();
    let mut own = 0;
    for _ in 0..50 {
        running.go();
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        session.resume(false).unwrap();
        let paused = session.pause().unwrap();
        assert!(matches!(paused, State::Stopped(_)), "{paused:?}");
        let threads = session.other_threads().unwrap();
        own += threads.iter().filter(|(_, own)| own.is_some()).count();
        session.resume(false).unwrap();
    }
    assert!(own > 0, "no thread was seen in its own code");
    let started = Instant::now();
    while session.exception_count() < 1000 {
        assert!(started.elapsed() < LIMIT, "too slow");
        session.turn(Duration::from_millis(100)).unwrap();
    }
    assert_eq!(*session.end(End::AsFound).unwrap(), DETACHED);
    running.go();
    assert_eq!(running.finish(), 7);
}

const DETACHED: State = State::Ended(Ending::Detached);

#[test]
fn pauses_busy_threads_and_lets_them_go() {
    let mut running = Running::new("threads");
    let mut session = running.attach();
    session.pause().unwrap();
    assert!(session.stack(None).is_ok());
    let idle = session.other_threads().unwrap().len();
    session.resume(false).unwrap();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    let breakpoint = session.set_breakpoint(SAMPLE_FILE, line).unwrap().id;
    running.go();
    assert!(is_at_breakpoint(&wait_for_change(&mut session)));
    session.remove_breakpoint(breakpoint).unwrap();
    for _ in 0..50 {
        session.resume(false).unwrap();
        if let State::Ended(_) = session.pause().unwrap() {
            break;
        }
        let threads = session.other_threads().unwrap();
        assert!(threads.len() <= idle + 8, "{threads:?}");
    }
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

#[test]
fn a_client_that_leaves_in_a_pause_leaves_the_program_running() {
    let mut running = Running::new("go");
    let mut session = running.attach();
    session.pause().unwrap();
    assert_eq!(*session.end(End::AsFound).unwrap(), DETACHED);
    running.go();
    assert_eq!(running.finish(), 7);
}

#[test]
fn closes_a_launched_program_in_a_pause() {
    let mut session = start();
    session.resume(false).unwrap();
    session.pause().unwrap();
    let ended = session.end(End::AsFound).unwrap();
    assert!(matches!(ended, State::Ended(Ending::Exited { .. })));
}

#[test]
fn a_wrong_handle_does_no_more_harm_than_without_a_debugger() {
    let mut running = Running::new("misuse");
    let mut session = running.attach();
    running.go();
    running.go();
    drop(running.input.take());
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(wait_for_change(&mut session), ended);
}

#[test]
fn removes_and_restores_breakpoints_under_running_threads() {
    let mut running = Running::new("threads");
    let mut session = running.attach();
    let line = u32::from(SampleLines::DOUBLE_COUNT);
    session.set_breakpoint(SAMPLE_FILE, line).unwrap();
    running.go();
    for _ in 0..20 {
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        session.silence_breakpoints().unwrap();
        session.arm_breakpoints().unwrap();
        session.resume(false).unwrap();
    }
    session.silence_breakpoints().unwrap();
    if is_at_breakpoint(session.state()) {
        session.resume(false).unwrap();
    }
    let ended = State::Ended(Ending::Exited { code: 7 });
    assert_eq!(wait_for_change(&mut session), ended);
}

#[test]
fn a_dead_debugger_ends_the_program() {
    let mut running = Running::new("go");
    let id = running.child.id();
    // The debugging relation belongs to the thread, which ends here.
    std::thread::spawn(move || {
        drop(WindowsProgram::attach(id, read_symbols().identity()).unwrap());
    })
    .join()
    .unwrap();
    let started = Instant::now();
    while running.child.try_wait().unwrap().is_none() {
        assert!(started.elapsed() < Duration::from_secs(10), "still alive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn refuses_to_attach_for_a_stated_reason() {
    let running = Running::new("go");
    let id = running.child.id();
    let identity = read_symbols().identity();
    let other = ExeIdentity {
        linked_at: identity.linked_at ^ 1,
        ..identity
    };
    let refused = |id, identity| WindowsProgram::attach(id, identity).err();
    assert_eq!(
        refused(id, other),
        Some(AttachError::DifferentBuild { running: identity })
    );
    let own = std::process::id();
    assert_eq!(refused(own, identity), Some(AttachError::NotWin32));
    let mut first = WindowsProgram::attach(id, identity).unwrap();
    assert_eq!(refused(id, identity), Some(AttachError::AlreadyDebugged));
    first.detach().unwrap();
    drop(first);
    assert_eq!(running.finish(), 7);
    assert_eq!(refused(id, identity), Some(AttachError::NotRunning));
}

#[test]
fn finds_a_running_program_by_its_file_name() {
    let running = Running::new("go");
    let found = find("SAMPLE.EXE").unwrap();
    let found = found.iter().find(|found| found.id == running.child.id());
    let path = found.unwrap().path.clone().unwrap();
    assert!(path.ends_with(Path::new("sample.exe")));
    let started = found.unwrap().started_at.unwrap();
    assert!(started.elapsed().unwrap() < Duration::from_secs(60));
    let name = find_name(running.child.id()).unwrap().unwrap();
    assert!(name.eq_ignore_ascii_case("sample.exe"));
}

/// Stands at a breakpoint in this line, which is then removed.
fn stand_at(running: &mut Running, line: u16) -> Session<WindowsProgram> {
    let mut session = running.attach();
    let id = session
        .set_breakpoint(SAMPLE_FILE, u32::from(line))
        .unwrap()
        .id;
    running.go();
    assert!(is_at_breakpoint(&wait_for_change(&mut session)));
    session.remove_breakpoint(id).unwrap();
    session
}

fn step(session: &mut Session<WindowsProgram>, how: How) -> Option<StepNote> {
    session.step(how).unwrap();
    match wait_for_change(session) {
        State::Stopped(stop) => match stop.reason {
            StopReason::Step { note, .. } => note,
            reason => panic!("{reason:?}"),
        },
        state => panic!("{state:?}"),
    }
}

fn line(session: &Session<WindowsProgram>) -> u16 {
    u16::try_from(session.place().unwrap().place.line).unwrap()
}

/// All procedures of the sample that a step can change.
fn read_code(running: &Running) -> Vec<u8> {
    let symbols = read_symbols();
    let place = symbols.find_line(SAMPLE_FILE, 11).unwrap()[0].at;
    let mut program = WindowsProgram::attach(running.child.id(), symbols.identity()).unwrap();
    let mut code = vec![0; 0x200];
    let at = Address(program.base().0 + place.0);
    program.read(at, &mut code).unwrap();
    program.detach().unwrap();
    code
}

#[test]
fn steps_from_a_line_to_the_end_of_own_code() {
    let mut running = Running::new("go");
    let mut session = stand_at(&mut running, SampleLines::DOUBLE_COUNT);
    for expected in [
        SampleLines::DOUBLE_PRODUCT,
        SampleLines::END,
        // Back through a library without a frame.
        SampleLines::APPLY,
        SampleLines::TOTAL_END,
    ] {
        assert_eq!(step(&mut session, How::Over), None);
        assert_eq!(line(&session), expected);
    }
    assert_eq!(value(&session, "Amount"), Value::Integer(21));
    // Whoever called `Total` has no source.
    session.step(How::Over).unwrap();
    while session.step_progress() != Some(StepProgress::NoCaller) {
        session.turn(Duration::from_millis(100)).unwrap();
        assert_eq!(*session.state(), State::Running);
    }
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

#[test]
fn steps_into_a_procedure_and_out_again() {
    let mut running = Running::new("descend");
    let mut session = stand_at(&mut running, SampleLines::DEEPER);
    assert_eq!(value(&session, "Depth"), Value::Integer(3));
    for depth in [2, 1, 0] {
        assert_eq!(step(&mut session, How::Into), None);
        assert_eq!(line(&session), SampleLines::DEEPER);
        assert_eq!(value(&session, "Depth"), Value::Integer(depth));
    }
    for depth in [1, 2] {
        assert_eq!(step(&mut session, How::Out), None);
        assert_eq!(line(&session), SampleLines::DEEPER);
        assert_eq!(value(&session, "Depth"), Value::Integer(depth));
    }
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

/// Every `end` leads one call further out, not past all of them.
#[test]
fn steps_from_the_end_of_a_recursive_call_to_the_line_of_the_call() {
    let mut running = Running::new("descend");
    let mut session = stand_at(&mut running, SampleLines::DESCEND_END);
    for depth in [1, 2, 3] {
        assert_eq!(step(&mut session, How::Over), None);
        assert_eq!(line(&session), SampleLines::DEEPER);
        assert_eq!(value(&session, "Depth"), Value::Integer(depth));
        for expected in [SampleLines::COUNT_LEVEL, SampleLines::DESCEND_END] {
            assert_eq!(step(&mut session, How::Over), None);
            assert_eq!(line(&session), expected);
            assert_eq!(value(&session, "Depth"), Value::Integer(depth));
        }
    }
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

/// Deeper calls pass the same lines first.
#[test]
fn a_step_over_a_recursive_call_stays_in_its_own_call() {
    let mut running = Running::new("descend");
    let mut session = stand_at(&mut running, SampleLines::DEEPER);
    assert_eq!(step(&mut session, How::Over), None);
    assert_eq!(line(&session), SampleLines::COUNT_LEVEL);
    assert_eq!(value(&session, "Depth"), Value::Integer(3));
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

#[test]
fn into_a_library_ends_in_the_next_line_and_says_so() {
    let mut running = Running::new("go");
    let mut session = stand_at(&mut running, SampleLines::APPLY);
    let note = step(&mut session, How::Into);
    assert_eq!(note, Some(StepNote::NotEntered));
    assert_eq!(line(&session), SampleLines::TOTAL_END);
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

/// Four threads run the same procedures all the time.
#[test]
fn a_step_stays_in_its_thread() {
    let mut running = Running::new("threads");
    let mut session = stand_at(&mut running, SampleLines::DOUBLE_COUNT);
    for _ in 0..50 {
        let count = value(&session, "Count");
        let Value::Integer(number) = count else {
            panic!("{count:?}");
        };
        step(&mut session, How::Over);
        assert_eq!(line(&session), SampleLines::DOUBLE_PRODUCT);
        assert_eq!(value(&session, "Count"), count);
        assert_eq!(value(&session, "Doubled"), Value::Integer(2 * number));
        step(&mut session, How::Out);
        assert_eq!(line(&session), SampleLines::APPLY);
        assert_eq!(value(&session, "Amount"), count);
        let line = u32::from(SampleLines::DOUBLE_COUNT);
        let id = session.set_breakpoint(SAMPLE_FILE, line).unwrap().id;
        session.resume(false).unwrap();
        assert!(is_at_breakpoint(&wait_for_change(&mut session)));
        session.remove_breakpoint(id).unwrap();
    }
    session.end(End::Detach).unwrap();
    assert_eq!(running.finish(), 7);
}

#[test]
fn exceptions_of_another_thread_do_not_disturb_a_step() {
    let mut running = Running::new("storm-rest");
    let mut session = stand_at(&mut running, SampleLines::WAIT);
    let before = session.exception_count();
    session.step(How::Over).unwrap();
    let started = Instant::now();
    while session.exception_count() < before + 100 {
        assert!(started.elapsed() < LIMIT, "too slow");
        session.turn(Duration::from_millis(100)).unwrap();
        assert_eq!(*session.state(), State::Running);
    }
    running.go();
    assert!(matches!(wait_for_change(&mut session), State::Stopped(_)));
    assert_eq!(line(&session), SampleLines::REST_END);
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

#[test]
fn an_exception_in_the_line_ends_the_step_there() {
    let mut running = Running::new("raise");
    let mut session = stand_at(&mut running, SampleLines::RAISE);
    session.step(How::Over).unwrap();
    assert!(is_at_exception(&wait_for_change(&mut session)));
    assert_eq!(line(&session), SampleLines::RAISE);
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

/// The line waits in Windows, like one that shows a modal window.
#[test]
fn leaves_the_program_as_it_was_in_the_middle_of_a_long_step() {
    let mut running = Running::new("rest");
    let before = read_code(&running);
    for pauses in [false, true] {
        for how in [How::Over, How::Into] {
            let mut session = stand_at(&mut running, SampleLines::WAIT);
            session.step(how).unwrap();
            for _ in 0..3 {
                session.turn(Duration::from_millis(20)).unwrap();
            }
            assert_eq!(*session.state(), State::Running);
            if pauses {
                assert!(matches!(session.pause().unwrap(), State::Stopped(_)));
                assert!(session.step_progress().is_none());
            }
            assert_eq!(*session.end(End::AsFound).unwrap(), DETACHED);
            assert_eq!(read_code(&running), before, "{how:?}, pause: {pauses}");
            running.go();
        }
    }
    assert_eq!(running.finish(), 7);
}

#[test]
fn a_long_step_ends_when_the_call_comes_back() {
    let mut running = Running::new("rest");
    let mut session = stand_at(&mut running, SampleLines::WAIT);
    session.step(How::Over).unwrap();
    session.turn(Duration::from_millis(50)).unwrap();
    session.turn(Duration::from_millis(50)).unwrap();
    let going = StepProgress::Going {
        is_uncertain: false,
    };
    assert_eq!(session.step_progress(), Some(going));
    running.go();
    assert!(matches!(wait_for_change(&mut session), State::Stopped(_)));
    assert_eq!(line(&session), SampleLines::REST_END);
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

/// Deeper calls pass the next line first.
#[test]
fn a_line_with_many_rounds_ends_soon_in_its_own_call() {
    let mut running = Running::new("spin");
    let mut session = stand_at(&mut running, SampleLines::LOOP);
    assert_eq!(value(&session, "Depth"), Value::Integer(2));
    let started = Instant::now();
    let note = step(&mut session, How::Over);
    println!("a line with 100000 rounds took {:?}", started.elapsed());
    assert_eq!(note, Some(StepNote::RanFreely));
    assert_eq!(line(&session), SampleLines::LOOP_LEVEL);
    assert_eq!(value(&session, "Depth"), Value::Integer(2));
    assert_eq!(step(&mut session, How::Over), None);
    assert_eq!(line(&session), SampleLines::SPIN_END);
    session.end(End::AsFound).unwrap();
    assert_eq!(running.finish(), 7);
}

/// Begins a step in a line that waits for another thread, and gives the program
/// time to run freely.
fn begin_long_line(session: &mut Session<WindowsProgram>, how: How) {
    session.step(how).unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(150) {
        session.turn(Duration::from_millis(20)).unwrap();
    }
    assert_eq!(*session.state(), State::Running);
}

#[test]
fn a_line_that_waits_for_another_thread_ends_in_the_next_one() {
    let mut running = Running::new("spin-wait");
    for how in [How::Over, How::Into] {
        let mut session = stand_at(&mut running, SampleLines::LOOP);
        begin_long_line(&mut session, how);
        running.go();
        let state = wait_for_change(&mut session);
        let note = Some(StepNote::RanFreely);
        assert!(matches!(state, State::Stopped(stop)
            if matches!(stop.reason, StopReason::Step { note: found, .. } if found == note)));
        assert_eq!(line(&session), SampleLines::LOOP_LEVEL);
        session.end(End::AsFound).unwrap();
    }
    assert_eq!(running.finish(), 7);
}

#[test]
fn leaves_the_program_as_it_was_in_the_middle_of_a_long_line() {
    let mut running = Running::new("spin-wait");
    let before = read_code(&running);
    for pauses in [false, true] {
        let mut session = stand_at(&mut running, SampleLines::LOOP);
        begin_long_line(&mut session, How::Over);
        if pauses {
            assert!(matches!(session.pause().unwrap(), State::Stopped(_)));
        }
        assert_eq!(*session.end(End::AsFound).unwrap(), DETACHED);
        assert_eq!(read_code(&running), before, "pause: {pauses}");
        running.go();
    }
    assert_eq!(running.finish(), 7);
}

/// Both the step and the threads around it may be anywhere.
#[test]
fn detaches_in_the_middle_of_a_step_with_busy_threads() {
    for turns in 0..12 {
        let mut running = Running::new("threads");
        let mut session = stand_at(&mut running, SampleLines::DOUBLE_COUNT);
        let how = if turns % 2 == 0 { How::Out } else { How::Over };
        session.step(how).unwrap();
        for _ in 0..turns / 4 {
            session.turn(Duration::ZERO).unwrap();
        }
        session.end(End::Detach).unwrap();
        assert_eq!(running.finish(), 7, "after {turns} turns");
    }
}

/// Between two own procedures stands a library without a frame. Whatever it
/// keeps in the register for frames, its caller is found.
#[test]
fn finds_the_caller_behind_any_number_in_the_register() {
    let mut expected = None;
    for mode in ["go", "go-zero", "go-small", "go-zeros"] {
        let mut running = Running::new(mode);
        let mut session = stand_at(&mut running, SampleLines::DOUBLE_COUNT);
        let stack = session.stack(None).unwrap();
        assert_eq!(stack.end, StackEnd::Complete, "{mode}");
        let calls: Vec<_> = stack.calls.into_iter().map(|call| call.code).collect();
        assert_eq!(calls, *expected.get_or_insert(calls.clone()), "{mode}");
        let caller = session.variables(2).unwrap();
        assert_eq!(caller.place.line, u32::from(SampleLines::APPLY));
        assert_eq!(caller.locals[0].value, Value::Integer(21), "{mode}");
        step(&mut session, How::Out);
        assert_eq!(line(&session), SampleLines::APPLY, "{mode}");
        assert_eq!(value(&session, "Amount"), Value::Integer(21), "{mode}");
        // The same from the end of the procedure.
        session.end(End::AsFound).unwrap();
        let mut session = stand_at(&mut running, SampleLines::END);
        step(&mut session, How::Over);
        assert_eq!(line(&session), SampleLines::APPLY, "{mode}");
        session.end(End::AsFound).unwrap();
        assert_eq!(running.finish(), 7);
    }
}

/// `Smash` has written over the register that it keeps for `Keep`. The frame of
/// an older call of `Keep`, made by `Older`, is still on the stack.
#[test]
fn an_overwritten_register_and_an_old_frame_make_no_certain_caller() {
    let mut running = Running::new("overwrite");
    for how in [How::Out, How::Over] {
        let mut session = stand_at(&mut running, SampleLines::SMASHED);
        let calls = session.stack(None).unwrap().calls;
        let own: Vec<_> = calls
            .iter()
            .filter_map(|call| match &call.code {
                Code::Own(place) => Some((place.line, call.is_certain, call.follows_gap)),
                _ => None,
            })
            .take(3)
            .collect();
        let expected = [
            (u32::from(SampleLines::SMASHED), true, false),
            (u32::from(SampleLines::KEEP_CALL), false, false),
            // Has ended long ago.
            (u32::from(SampleLines::OLDER_CALL), false, true),
        ];
        assert_eq!(own, expected);
        let keep = session.variables(2).unwrap();
        assert_eq!(
            (&keep.locals[0].value, keep.is_certain),
            (&Value::Integer(77), false)
        );
        if how == How::Over {
            assert_eq!(step(&mut session, how), None);
            assert_eq!(line(&session), SampleLines::SMASH_END);
        }
        session.step(how).unwrap();
        let progress = StepProgress::Going {
            is_uncertain: false,
        };
        assert_eq!(session.step_progress(), Some(progress));
        wait_for_change(&mut session);
        assert_eq!(line(&session), SampleLines::KEEP_CALL);
        assert_eq!(value(&session, "Item"), Value::Integer(33));
        session.end(End::AsFound).unwrap();
    }
    assert_eq!(running.finish(), 7);
}
