//! Runs a command the way clients built on Node do: in a job that Windows kills
//! together with the client. The first argument tells about the job: `free` means
//! that every new process is outside, `asked` only one that asks for it, `locked`
//! none. `nested` puts a job without that rule inside of a `locked` one. `alone`
//! allows a single process, which only dies when somebody kills it.

use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, ExitCode};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetCurrentProcess, OpenThread, ResumeThread,
    THREAD_SUSPEND_RESUME,
};

const KILL: JOB_OBJECT_LIMIT = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
const ASKED: JOB_OBJECT_LIMIT = JOB_OBJECT_LIMIT_BREAKAWAY_OK;

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(kind), Some(program)) = (arguments.next(), arguments.next()) else {
        return ExitCode::FAILURE;
    };
    let jobs: &[JOB_OBJECT_LIMIT] = match kind.to_str() {
        Some("free") => &[KILL | ASKED | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK],
        Some("asked") => &[KILL | ASKED],
        Some("locked") => &[KILL],
        Some("nested") => &[KILL, 0],
        Some("alone") => &[JOB_OBJECT_LIMIT_ACTIVE_PROCESS],
        _ => return ExitCode::FAILURE,
    };
    // Stands until it is in the job. Otherwise it could start others too early.
    let child = Command::new(program)
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .spawn();
    let Ok(mut child) = child else {
        return ExitCode::FAILURE;
    };
    let is_ready = jobs.iter().all(|limits| put_in_job(&child, *limits)) && resume(child.id());
    if !is_ready {
        let _ = child.kill();
        return ExitCode::FAILURE;
    }
    // The first line tells the test what to kill and whether there is a job around
    // all this already.
    eprintln!("{} {}", child.id(), is_in_job());
    let _ = child.wait();
    ExitCode::SUCCESS
}

/// The job stays open until the end of this process.
fn put_in_job(child: &Child, flags: JOB_OBJECT_LIMIT) -> bool {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = flags;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    // SAFETY: a job needs neither a name nor special rights.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    // SAFETY: the structure has the declared size.
    let is_set = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    // SAFETY: both handles are valid.
    is_set != 0 && unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) } != 0
}

/// Lets the only thread of a new process go.
fn resume(process: u32) -> bool {
    // SAFETY: no pointers are passed.
    let threads = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` is valid and carries its own size.
    let mut more = unsafe { Thread32First(threads, &mut entry) };
    while more != 0 && entry.th32OwnerProcessID != process {
        // SAFETY: as above.
        more = unsafe { Thread32Next(threads, &mut entry) };
    }
    close(threads);
    if more == 0 {
        return false;
    }
    // SAFETY: no pointers are passed.
    let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
    // SAFETY: a wrong handle only makes the call fail.
    let suspended = unsafe { ResumeThread(thread) };
    close(thread);
    suspended == 1
}

fn close(handle: HANDLE) {
    // SAFETY: the handle belongs to this program and is not used again.
    unsafe { CloseHandle(handle) };
}

fn is_in_job() -> bool {
    let mut result = 0;
    // SAFETY: no second handle means any job, and `result` is a valid place.
    unsafe { IsProcessInJob(GetCurrentProcess(), null_mut(), &mut result) };
    result != 0
}
