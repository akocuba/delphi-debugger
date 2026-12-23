//! Runs a command the way clients built on Node do: in a job that Windows kills
//! together with the client. The first argument tells how to leave the job: `free`
//! means that every new process is outside, `asked` only one that asks for it,
//! `locked` none.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Command, ExitCode};
use std::ptr::null;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(kind), Some(program)) = (arguments.next(), arguments.next()) else {
        return ExitCode::FAILURE;
    };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let leaving = match kind.to_str() {
        Some("free") => JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
        Some("asked") => JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        _ => 0,
    };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | leaving;
    // SAFETY: a job needs neither a name nor special rights. Its handle stays
    // open until the end of this process.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    // SAFETY: the structure has the declared size.
    let is_set = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    };
    let child = Command::new(program)
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let Ok(mut child) = child else {
        return ExitCode::FAILURE;
    };
    // SAFETY: both handles are valid.
    let is_assigned = unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) };
    if is_set == 0 || is_assigned == 0 {
        let _ = child.kill();
        return ExitCode::FAILURE;
    }
    // The first line tells the test what to kill.
    eprintln!("{}", child.id());
    let _ = child.wait();
    ExitCode::SUCCESS
}
