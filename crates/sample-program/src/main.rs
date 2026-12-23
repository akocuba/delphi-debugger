//! A 32-bit program for tests. One procedure looks as if Delphi compiled it:
//! arguments in registers, a frame, variables below the frame address and an
//! object with a Delphi class table.
//!
//! Without arguments it calls the procedure three times and exits with 7.
//! `go` does the same once for every line on its input. `threads` calls the
//! procedure 2000 times in each of four threads after the first line. `helper`
//! starts a second copy of itself, the way browser engines do, and then works
//! like `go`.
#![windows_subsystem = "windows"]

use std::arch::{asm, global_asm};
use std::io::{BufRead, Write};
use std::process::{Command, ExitCode, Stdio};

const SUCCESS: u8 = 7;
const WRONG_RESULT: u8 = 1;

// The table before the procedure tells the tests where its lines begin.
global_asm!(
    ".text",
    ".ascii \"DELPHI-DBG-TEST:\"",
    ".long 11f - _sample_compute",
    ".long 12f - _sample_compute",
    ".long 14f - _sample_compute",
    ".long 15f - _sample_compute",
    ".long _sample_product",
    ".globl _sample_compute",
    "_sample_compute:", // line 10: begin
    "push ebp",
    "mov ebp, esp",
    "add esp, -12",
    "mov [ebp-4], eax",
    "mov [ebp-8], edx",
    "11:", // Doubled := Count * 2
    "mov eax, [ebp-8]",
    "add eax, eax",
    "mov [ebp-12], eax",
    "12:", // Product := Product * 2
    "fld qword ptr [_sample_product]",
    "fadd st(0), st(0)",
    "fstp qword ptr [_sample_product]",
    "wait",
    "mov eax, [ebp-12]",
    "14:", // end
    "mov esp, ebp",
    "pop ebp",
    "ret",
    "15:",
    ".data",
    ".long _sample_class", // a Delphi class table points to itself
    ".zero 28",
    ".long _sample_class_name",
    ".zero 52",
    "_sample_class:",
    ".long 0",
    ".globl _sample_object",
    "_sample_object:",
    ".long _sample_class",
    "_sample_class_name:",
    ".byte 14",
    ".ascii \"TDerivedSample\"",
    ".balign 8",
    "_sample_product:",
    ".double 1.5",
    ".text",
);

unsafe extern "C" {
    static sample_object: u32;
    /// Not a C function, see [`compute`].
    fn sample_compute();
}

fn compute(count: i32) -> i32 {
    let doubled;
    // SAFETY: the procedure takes its arguments in these registers, keeps the
    // stack balanced and changes nothing outside the listed registers except
    // its own variable.
    unsafe {
        asm!(
            "call {procedure}",
            procedure = sym sample_compute,
            inlateout("eax") &raw const sample_object => doubled,
            in("edx") count,
            clobber_abi("C"),
        );
    }
    doubled
}

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let correct = match mode.as_str() {
        "go" => {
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
