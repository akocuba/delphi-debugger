//! A 32-bit program for automatic tests.
//!
//! Without arguments it calls the procedure three times and exits with 7.
//! `go` does the same once for every line on its input. `threads` calls the
//! procedure 2000 times in each of four threads after the first line. `helper`
//! starts a second copy of itself, the way browser engines do, and then works
//! like `go`. `misuse` closes a wrong handle before every call, which only a
//! debugger turns into an exception. `crash` raises an exception that nobody
//! handles. `noise` also works like `go`, but sends
//! debug messages and starts threads all the time.
#![windows_subsystem = "windows"]

use std::io::{BufRead, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use sample_program::compute;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::Debug::{
    OutputDebugStringA, RaiseException, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};

const SUCCESS: u8 = 7;
const WRONG_RESULT: u8 = 1;

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let correct = match mode.as_str() {
        "go" => {
            announce();
            std::io::stdin().lock().lines().all(|_| compute(21) == 42)
        }
        "misuse" => {
            announce();
            let mut lines = std::io::stdin().lock().lines();
            lines.all(|_| !close_wrong_handle() && compute(21) == 42)
        }
        "crash" => {
            announce();
            let _ = std::io::stdin().lock().lines().next();
            raise_exception();
            true
        }
        "noise" => {
            std::thread::spawn(make_noise);
            announce();
            std::io::stdin().lock().lines().all(|_| compute(21) == 42)
        }
        "helper" => run_with_helper(),
        "threads" => {
            announce();
            let _ = std::io::stdin().lock().lines().next();
            compute_in_threads()
        }
        _ => (0..3).all(|_| compute(21) == 42),
    };
    ExitCode::from(if correct { SUCCESS } else { WRONG_RESULT })
}

/// Tells the test that the program is up.
fn announce() {
    println!("ready");
    let _ = std::io::stdout().flush();
}

fn close_wrong_handle() -> bool {
    let wrong = std::ptr::without_provenance_mut(0x1234_5678);
    // SAFETY: the value belongs to no object, so nothing in use gets closed.
    unsafe { CloseHandle(wrong) != 0 }
}

fn raise_exception() {
    // SAFETY: no pointers are passed. Without this Windows may show a window.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    // SAFETY: an exception without arguments. It ends this program.
    unsafe { RaiseException(0xe000_0001, 0, 0, std::ptr::null()) };
}

fn make_noise() {
    loop {
        // SAFETY: the text ends with zero.
        unsafe { OutputDebugStringA(c"noise".as_ptr().cast()) };
        let _ = std::thread::spawn(|| ()).join();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn compute_in_threads() -> bool {
    let threads: Vec<_> = (0..4)
        .map(|_| std::thread::spawn(|| (0..2000).all(|count| compute(count) == count * 2)))
        .collect();
    threads
        .into_iter()
        .all(|thread| thread.join().unwrap_or(false))
}

fn run_with_helper() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let helper = Command::new(exe)
        .arg("go")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn();
    let Ok(mut helper) = helper else {
        return false;
    };
    announce();
    let correct = std::io::stdin().lock().lines().all(|_| compute(21) == 42);
    // Waiting closes the input of the helper, which ends it.
    correct && helper.wait().is_ok()
}
