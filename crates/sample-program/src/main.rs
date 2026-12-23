//! A 32-bit program for automatic tests.
//!
//! Without arguments it calls the procedure three times and exits with 7.
//! `go` does the same once for every line on its input. `go-zero`, `go-small` and
//! `go-zeros` differ in what the library in between does with the register for
//! frames. `threads` calls the procedure 2000 times in each of four threads after
//! the first line. `helper` starts a second copy of itself, the way browser
//! engines do, and then works like `go`. `misuse` closes a wrong handle before every call, which only a
//! debugger turns into an exception. `crash` raises an exception that nobody
//! handles. `raise` works like `go`, but raises and handles an exception before
//! every call. `storm` does that all the time in another
//! thread. `fault` reads a wrong address before every call and survives it. `noise` also
//! works like `go`, but sends debug messages and starts threads all the time.
//! `descend` calls a procedure that calls itself before every call. `rest`
//! needs a second line, for which it waits inside a procedure. `storm-rest`
//! does both. `overwrite` writes over a register kept on the stack and repairs it
//! before every call. `spin` spends many rounds in one line of a procedure that calls
//! itself. `spin-wait` waits there for another thread, which needs a second line.
#![windows_subsystem = "windows"]

use std::io::{BufRead, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use sample_program::{
    DELPHI_EXCEPTION, compute, descend, fail, make_ready, overwrite, rest, spin, use_register,
};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS, OutputDebugStringA, SEM_FAILCRITICALERRORS,
    SEM_NOGPFAULTERRORBOX, SetErrorMode,
};

const ACCESS_VIOLATION: u32 = 0xc000_0005;
const SUCCESS: u8 = 7;
const WRONG_RESULT: u8 = 1;

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let correct = match mode.as_str() {
        "go" | "go-zero" | "go-small" | "go-zeros" => {
            use_register(match mode.as_str() {
                "go-zero" => 1,
                "go-small" => 2,
                "go-zeros" => 3,
                _ => 0,
            });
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
            crash();
            true
        }
        "raise" => {
            handle_exceptions();
            announce();
            std::io::stdin().lock().lines().all(|_| {
                fail(5);
                compute(21) == 42
            })
        }
        "fault" => {
            handle_exceptions();
            announce();
            std::io::stdin().lock().lines().all(|_| {
                read_wrong_address();
                compute(21) == 42
            })
        }
        "storm" => {
            begin_storm();
            announce();
            std::io::stdin().lock().lines().all(|_| compute(21) == 42)
        }
        "noise" => {
            std::thread::spawn(make_noise);
            announce();
            std::io::stdin().lock().lines().all(|_| compute(21) == 42)
        }
        "descend" => {
            announce();
            std::io::stdin().lock().lines().all(|_| {
                descend(3);
                compute(21) == 42
            })
        }
        "overwrite" => {
            announce();
            std::io::stdin().lock().lines().all(|_| {
                overwrite();
                compute(21) == 42
            })
        }
        "rest" | "storm-rest" => {
            if mode == "storm-rest" {
                begin_storm();
            }
            announce();
            // Not locked, because the procedure reads too.
            while matches!(std::io::stdin().read_line(&mut String::new()), Ok(1..)) {
                rest();
            }
            compute(21) == 42
        }
        "spin" => {
            announce();
            std::io::stdin().lock().lines().all(|_| {
                spin(2, 100_000);
                compute(21) == 42
            })
        }
        "spin-wait" => {
            announce();
            // Not locked, because the other thread reads too.
            while matches!(std::io::stdin().read_line(&mut String::new()), Ok(1..)) {
                make_ready(false);
                std::thread::spawn(|| {
                    let _ = std::io::stdin().read_line(&mut String::new());
                    make_ready(true);
                });
                spin(0, 0);
            }
            compute(21) == 42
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

/// Handles what [`fail`] raises, like `try..except` around it.
fn handle_exceptions() {
    // SAFETY: the function stays in the program until its end.
    unsafe { AddVectoredExceptionHandler(1, Some(go_on_after_fail)) };
}

unsafe extern "system" fn go_on_after_fail(exception: *mut EXCEPTION_POINTERS) -> i32 {
    const GO_ON: i32 = -1;
    const NOT_MINE: i32 = 0;
    // SAFETY: Windows passes a valid record.
    let (record, context) = unsafe { (&*(*exception).ExceptionRecord, (*exception).ContextRecord) };
    match record.ExceptionCode.cast_unsigned() {
        DELPHI_EXCEPTION => GO_ON,
        ACCESS_VIOLATION => {
            // SAFETY: the context is valid. The faulty instruction has two bytes.
            unsafe { (*context).Eip += 2 };
            GO_ON
        }
        _ => NOT_MINE,
    }
}

fn begin_storm() {
    handle_exceptions();
    std::thread::spawn(|| {
        loop {
            fail(5);
        }
    });
}

fn read_wrong_address() {
    // SAFETY: the handler goes on behind the only instruction, which has two
    // bytes and changes nothing.
    unsafe { std::arch::asm!("mov eax, [eax]", inout("eax") 0 => _) };
}

fn crash() {
    // SAFETY: no pointers are passed. Without this Windows may show a window.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    fail(5);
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
