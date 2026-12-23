//! Safe functions over the Windows debugging API. The only `unsafe` code here.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, SystemTime};

use session::DebuggeeError;
use windows_sys::Win32::Foundation::{
    CloseHandle, DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED, DBG_REPLY_LATER, FILETIME, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security as security;
use windows_sys::Win32::System::Console as console;
use windows_sys::Win32::System::Diagnostics::Debug as dbg;
use windows_sys::Win32::System::Diagnostics::ToolHelp as list;
use windows_sys::Win32::System::JobObjects as jobs;
use windows_sys::Win32::System::Memory as memory;
use windows_sys::Win32::System::ProcessStatus as modules;
use windows_sys::Win32::System::Threading as threading;

pub use dbg::WOW64_CONTEXT as Context;

/// The wait for a debug event ended without one.
const TIMEOUT: u32 = 121;
pub const ACCESS_DENIED: u32 = 5;
/// Windows counts time from 1601.
const FROM_1601_TO_1970: Duration = Duration::from_secs(11_644_473_600);

/// An open process or thread, closed on drop.
pub struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by this value alone.
        unsafe { CloseHandle(self.0) };
    }
}

/// A thread handle that came with a debug event. It has full access whatever
/// the thread is allowed itself. Windows closes it after the thread exits.
pub struct ThreadHandle(HANDLE);

impl ThreadHandle {
    fn new(handle: HANDLE) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }
}

pub struct DebugEvent {
    pub process: u32,
    pub thread: u32,
    pub kind: EventKind,
}

pub enum EventKind {
    ProcessCreated {
        base: u32,
        thread: Option<ThreadHandle>,
    },
    ThreadCreated {
        thread: Option<ThreadHandle>,
    },
    ThreadExited,
    ProcessExited {
        code: u32,
    },
    Exception {
        code: i32,
        at: u32,
        arguments: Vec<u32>,
        is_first_chance: bool,
    },
    Other,
}

pub struct ListedProcess {
    pub id: u32,
    pub parent: u32,
    pub file_name: String,
}

fn last_error(operation: &'static str) -> DebuggeeError {
    // SAFETY: only reads a value of the current thread.
    let code = unsafe { GetLastError() };
    DebuggeeError { operation, code }
}

fn check(result: i32, operation: &'static str) -> Result<(), DebuggeeError> {
    match result {
        0 => Err(last_error(operation)),
        _ => Ok(()),
    }
}

fn own(handle: HANDLE, operation: &'static str) -> Result<Handle, DebuggeeError> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(last_error(operation));
    }
    Ok(Handle(handle))
}

fn to_wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Starts a program under the debugger. It gets its own console, so that its
/// output never mixes with ours.
pub fn launch(exe: &Path, folder: &Path) -> Result<(Handle, u32), DebuggeeError> {
    let application = to_wide(exe.as_os_str());
    let mut command = to_wide(format!("\"{}\"", exe.display()).as_ref());
    let folder = to_wide(folder.as_os_str());
    let startup = threading::STARTUPINFOW {
        cb: size_of::<threading::STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut created = threading::PROCESS_INFORMATION::default();
    // SAFETY: all strings end with zero and outlive the call, the structures
    // have the declared sizes and no handle is inherited.
    let result = unsafe {
        threading::CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            threading::DEBUG_ONLY_THIS_PROCESS | threading::CREATE_NEW_CONSOLE,
            null(),
            folder.as_ptr(),
            &startup,
            &mut created,
        )
    };
    check(result, "start the program")?;
    drop(Handle(created.hThread));
    Ok((Handle(created.hProcess), created.dwProcessId))
}

/// The special right is used only for a program that is out of reach otherwise.
pub fn open_process(id: u32, for_debugging: bool) -> Result<Handle, DebuggeeError> {
    open_with_own_rights(id, for_debugging).or_else(|error| {
        if error.code != ACCESS_DENIED {
            return Err(error);
        }
        enable_debug_right()?;
        open_with_own_rights(id, for_debugging)
    })
}

fn open_with_own_rights(id: u32, for_debugging: bool) -> Result<Handle, DebuggeeError> {
    let rights = match for_debugging {
        true => threading::PROCESS_ALL_ACCESS,
        false => threading::PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: no pointers are passed.
    let handle = unsafe { threading::OpenProcess(rights, 0, id) };
    own(handle, "open the program")
}

/// Uses the right of an administrator to debug programs of other accounts, such
/// as services. Windows leaves it off even in an elevated program. Has no
/// effect for anybody who was not given this right.
fn enable_debug_right() -> Result<(), DebuggeeError> {
    let operation = "use the right to debug other accounts";
    let mut token = null_mut();
    // SAFETY: no pointers are passed.
    let this_process = unsafe { threading::GetCurrentProcess() };
    // SAFETY: the handle always means this process, `token` is a valid place
    // for the result.
    let opened = unsafe {
        threading::OpenProcessToken(this_process, security::TOKEN_ADJUST_PRIVILEGES, &mut token)
    };
    check(opened, operation)?;
    let token = own(token, operation)?;
    let mut wanted = security::TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        ..Default::default()
    };
    wanted.Privileges[0].Attributes = security::SE_PRIVILEGE_ENABLED;
    let name = to_wide("SeDebugPrivilege".as_ref());
    // SAFETY: the name ends with zero and the identifier is a valid place.
    let found = unsafe {
        security::LookupPrivilegeValueW(null(), name.as_ptr(), &mut wanted.Privileges[0].Luid)
    };
    check(found, operation)?;
    // SAFETY: `wanted` holds as many entries as it says, no old state is asked
    // for.
    let adjusted =
        unsafe { security::AdjustTokenPrivileges(token.0, 0, &wanted, 0, null_mut(), null_mut()) };
    check(adjusted, operation)
}

pub fn attach(id: u32) -> Result<(), DebuggeeError> {
    // SAFETY: no pointers are passed.
    check(unsafe { dbg::DebugActiveProcess(id) }, "attach")
}

pub fn detach(id: u32) -> Result<(), DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::Detach)?;
    // SAFETY: no pointers are passed.
    check(unsafe { dbg::DebugActiveProcessStop(id) }, "detach")
}

/// Makes Windows end debugged programs together with the debugger. Traps left
/// behind would otherwise break the program later, at a random moment. Has an
/// effect only on a thread that already debugs something.
pub fn end_programs_with_debugger() -> Result<(), DebuggeeError> {
    // SAFETY: no pointers are passed.
    let result = unsafe { dbg::DebugSetProcessKillOnExit(1) };
    check(result, "tie the program to the debugger")
}

/// Waits for an event of any program debugged by the current thread.
pub fn wait_event(wait: Duration) -> Result<Option<DebugEvent>, DebuggeeError> {
    let mut event = dbg::DEBUG_EVENT::default();
    // Never the value that means waiting forever.
    let milliseconds = wait.as_millis().min(60_000) as u32;
    // SAFETY: `event` is a valid place for the result.
    if unsafe { dbg::WaitForDebugEvent(&mut event, milliseconds) } == 0 {
        let error = last_error("wait for the program");
        return if error.code == TIMEOUT {
            Ok(None)
        } else {
            Err(error)
        };
    }
    Ok(Some(DebugEvent {
        process: event.dwProcessId,
        thread: event.dwThreadId,
        kind: read_kind(&event),
    }))
}

fn read_kind(event: &dbg::DEBUG_EVENT) -> EventKind {
    match event.dwDebugEventCode {
        dbg::CREATE_PROCESS_DEBUG_EVENT => {
            // SAFETY: the event code says which member is filled.
            let info = unsafe { event.u.CreateProcessInfo };
            close_file(info.hFile);
            EventKind::ProcessCreated {
                base: info.lpBaseOfImage as usize as u32,
                thread: ThreadHandle::new(info.hThread),
            }
        }
        dbg::LOAD_DLL_DEBUG_EVENT => {
            // SAFETY: the event code says which member is filled.
            let info = unsafe { event.u.LoadDll };
            close_file(info.hFile);
            EventKind::Other
        }
        dbg::EXIT_PROCESS_DEBUG_EVENT => {
            // SAFETY: the event code says which member is filled.
            let info = unsafe { event.u.ExitProcess };
            EventKind::ProcessExited {
                code: info.dwExitCode,
            }
        }
        dbg::EXCEPTION_DEBUG_EVENT => {
            // SAFETY: the event code says which member is filled.
            let info = unsafe { event.u.Exception };
            let record = info.ExceptionRecord;
            let arguments = record.ExceptionInformation.iter();
            let arguments = arguments.take(record.NumberParameters as usize);
            EventKind::Exception {
                code: record.ExceptionCode,
                at: record.ExceptionAddress as usize as u32,
                arguments: arguments.map(|argument| *argument as u32).collect(),
                is_first_chance: info.dwFirstChance != 0,
            }
        }
        dbg::CREATE_THREAD_DEBUG_EVENT => {
            // SAFETY: the event code says which member is filled.
            let info = unsafe { event.u.CreateThread };
            EventKind::ThreadCreated {
                thread: ThreadHandle::new(info.hThread),
            }
        }
        dbg::EXIT_THREAD_DEBUG_EVENT => EventKind::ThreadExited,
        _ => EventKind::Other,
    }
}

/// Windows hands over the file of every loaded module and never closes it.
fn close_file(file: HANDLE) {
    drop(own(file, ""));
}

/// Lets the other threads run. The event comes again as soon as its thread runs,
/// so that thread must be suspended. Needs Windows 10.
pub fn postpone_event(process: u32, thread: u32) -> Result<(), DebuggeeError> {
    // SAFETY: no pointers are passed.
    let result = unsafe { dbg::ContinueDebugEvent(process, thread, DBG_REPLY_LATER) };
    check(result, "postpone an event")
}

/// `handled` false lets the program deal with its own exception.
pub fn continue_event(process: u32, thread: u32, handled: bool) -> Result<(), DebuggeeError> {
    let status = match handled {
        true => DBG_CONTINUE,
        false => DBG_EXCEPTION_NOT_HANDLED,
    };
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::ContinueEvent)?;
    // SAFETY: no pointers are passed.
    let result = unsafe { dbg::ContinueDebugEvent(process, thread, status) };
    check(result, "continue the program")
}

pub fn read_memory(process: &Handle, at: u32, into: &mut [u8]) -> Result<(), DebuggeeError> {
    // SAFETY: the buffer is valid for its whole length. The other address
    // belongs to the debugged program and Windows checks it.
    let result = unsafe {
        dbg::ReadProcessMemory(
            process.0,
            at as usize as *const c_void,
            into.as_mut_ptr().cast(),
            into.len(),
            null_mut(),
        )
    };
    check(result, "read memory")
}

/// Returns where the pages around an address end that are used in the same way.
pub fn find_region_end(process: &Handle, at: u32) -> Result<u32, DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::FindEnd)?;
    let mut region = memory::MEMORY_BASIC_INFORMATION::default();
    let size = size_of_val(&region);
    // SAFETY: `region` is valid for `size` bytes. Windows checks the address.
    let filled = unsafe {
        memory::VirtualQueryEx(process.0, at as usize as *const c_void, &mut region, size)
    };
    check(i32::from(filled == size), "ask about memory")?;
    if region.State != memory::MEM_COMMIT {
        return Err(DebuggeeError {
            operation: "find memory in use",
            code: 0,
        });
    }
    let end = (region.BaseAddress as usize as u64).saturating_add(region.RegionSize as u64);
    // The last page of all ends behind the last address.
    Ok(u32::try_from(end).unwrap_or(u32::MAX))
}

/// Replaces one byte of code.
pub fn write_byte(process: &Handle, at: u32, byte: u8) -> Result<(), DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::WriteCode)?;
    let target = at as usize as *const c_void;
    // SAFETY: the source is one valid byte. Windows checks the target.
    let result = unsafe {
        dbg::WriteProcessMemory(process.0, target, (&raw const byte).cast(), 1, null_mut())
    };
    check(result, "write code")?;
    // SAFETY: Windows checks the address, nothing is read through it here.
    let result = unsafe { dbg::FlushInstructionCache(process.0, target, 1) };
    check(result, "write code")?;
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::FlushCode)?;
    Ok(())
}

/// Registers of a 32-bit thread.
pub fn read_context(thread: &ThreadHandle) -> Result<Context, DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::ReadContext)?;
    let mut context = Context {
        ContextFlags: dbg::WOW64_CONTEXT_CONTROL,
        ..Default::default()
    };
    // SAFETY: `context` is valid and says which part to fill.
    let result = unsafe { dbg::Wow64GetThreadContext(thread.0, &mut context) };
    check(result, "read registers")?;
    Ok(context)
}

pub fn write_context(thread: &ThreadHandle, context: &Context) -> Result<(), DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::WriteContext)?;
    // SAFETY: `context` is valid and says which part to use.
    let result = unsafe { dbg::Wow64SetThreadContext(thread.0, context) };
    check(result, "write registers")
}

/// Also refused for a thread that is just ending.
pub fn suspend(thread: &ThreadHandle) -> Result<(), DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::Suspend)?;
    // SAFETY: no pointers are passed.
    match unsafe { threading::SuspendThread(thread.0) } {
        u32::MAX => Err(last_error("suspend a thread")),
        _ => Ok(()),
    }
}

pub fn unsuspend(thread: &ThreadHandle) -> Result<(), DebuggeeError> {
    #[cfg(any(test, feature = "faults"))]
    faults::fail_on_demand(faults::Call::Unsuspend)?;
    // SAFETY: no pointers are passed.
    match unsafe { threading::ResumeThread(thread.0) } {
        u32::MAX => Err(last_error("let a thread go")),
        _ => Ok(()),
    }
}

pub fn terminate(process: &Handle) -> Result<(), DebuggeeError> {
    // SAFETY: no pointers are passed.
    let result = unsafe { threading::TerminateProcess(process.0, 1) };
    check(result, "close the program")
}

pub fn has_exited(process: &Handle) -> bool {
    // SAFETY: no pointers are passed.
    unsafe { threading::WaitForSingleObject(process.0, 0) == WAIT_OBJECT_0 }
}

/// The exit code of a program that has not ended.
const STILL_ACTIVE: u32 = 259;

/// Also true for a killed program that still waits for its debugger.
pub fn has_exit_code(process: &Handle) -> bool {
    read_exit_code(process).is_ok_and(|code| code != STILL_ACTIVE)
}

pub fn read_exit_code(process: &Handle) -> Result<u32, DebuggeeError> {
    let mut code = 0;
    // SAFETY: `code` is a valid place for the answer.
    let result = unsafe { threading::GetExitCodeProcess(process.0, &mut code) };
    check(result, "read the exit code")?;
    Ok(code)
}

/// True for a 32-bit program on 64-bit Windows.
pub fn is_win32(process: &Handle) -> Result<bool, DebuggeeError> {
    let mut result = 0;
    // SAFETY: `result` is a valid place for the answer.
    let called = unsafe { threading::IsWow64Process(process.0, &mut result) };
    check(called, "examine the program")?;
    Ok(result != 0)
}

pub fn is_debugged(process: &Handle) -> Result<bool, DebuggeeError> {
    let mut result = 0;
    // SAFETY: `result` is a valid place for the answer.
    let called = unsafe { dbg::CheckRemoteDebuggerPresent(process.0, &mut result) };
    check(called, "examine the program")?;
    Ok(result != 0)
}

/// The executable is always the first module.
pub fn find_base(process: &Handle) -> Result<u32, DebuggeeError> {
    let mut module = null_mut();
    let mut needed = 0;
    // SAFETY: the buffer has room for one module, as the size says.
    let result = unsafe {
        modules::K32EnumProcessModulesEx(
            process.0,
            &mut module,
            size_of_val(&module) as u32,
            &mut needed,
            modules::LIST_MODULES_32BIT,
        )
    };
    check(result, "find where the program is loaded")?;
    Ok(module as usize as u32)
}

pub fn read_image_path(process: &Handle) -> Result<PathBuf, DebuggeeError> {
    let mut text = vec![0_u16; 32_768];
    let mut length = text.len() as u32;
    // SAFETY: the buffer has the length given in `length`.
    let result = unsafe {
        threading::QueryFullProcessImageNameW(process.0, 0, text.as_mut_ptr(), &mut length)
    };
    check(result, "read the path of the program")?;
    text.truncate(length as usize);
    Ok(std::ffi::OsString::from_wide(&text).into())
}

pub fn list_processes() -> Result<Vec<ListedProcess>, DebuggeeError> {
    // SAFETY: no pointers are passed.
    let snapshot = unsafe { list::CreateToolhelp32Snapshot(list::TH32CS_SNAPPROCESS, 0) };
    let snapshot = own(snapshot, "list programs")?;
    let mut entry = list::PROCESSENTRY32W {
        dwSize: size_of::<list::PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry` is valid and carries its own size.
    let mut more = unsafe { list::Process32FirstW(snapshot.0, &mut entry) };
    while more != 0 {
        let name = entry.szExeFile.iter().take_while(|unit| **unit != 0);
        found.push(ListedProcess {
            id: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            file_name: String::from_utf16_lossy(&name.copied().collect::<Vec<_>>()),
        });
        // SAFETY: `entry` is valid and carries its own size.
        more = unsafe { list::Process32NextW(snapshot.0, &mut entry) };
    }
    Ok(found)
}

/// Waits until another process ends and returns its exit code.
pub fn wait_for_exit(id: u32) -> Result<u32, DebuggeeError> {
    let rights = threading::PROCESS_SYNCHRONIZE | threading::PROCESS_QUERY_LIMITED_INFORMATION;
    // SAFETY: no pointers are passed.
    let process = unsafe { threading::OpenProcess(rights, 0, id) };
    let process = own(process, "watch a process")?;
    // SAFETY: the handle is valid during the call.
    unsafe { threading::WaitForSingleObject(process.0, threading::INFINITE) };
    read_exit_code(&process)
}

/// Whether Windows kills this process together with the last owner of its job.
/// Only the innermost job can be asked.
pub fn is_killed_with_job() -> bool {
    let mut limits = jobs::JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: the structure has the declared size. No handle means the job of
    // this process, and without a job the call fails.
    let result = unsafe {
        jobs::QueryInformationJobObject(
            null_mut(),
            jobs::JobObjectExtendedLimitInformation,
            (&raw mut limits).cast(),
            size_of_val(&limits) as u32,
            null_mut(),
        )
    };
    let flags = limits.BasicLimitInformation.LimitFlags;
    result != 0 && flags & jobs::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0
}

/// Whether no other process uses the console window of this one.
pub fn is_alone_in_console() -> bool {
    let mut processes = [0; 2];
    // SAFETY: the array has room for the two entries. Windows returns the number
    // of all processes also when there are more.
    unsafe { console::GetConsoleProcessList(processes.as_mut_ptr(), 2) == 1 }
}

pub fn read_start_time(process: &Handle) -> Result<SystemTime, DebuggeeError> {
    let mut started = FILETIME::default();
    let mut unused = [FILETIME::default(); 3];
    let [exited, kernel, user] = &mut unused;
    // SAFETY: all four are valid places for the results.
    let result =
        unsafe { threading::GetProcessTimes(process.0, &mut started, exited, kernel, user) };
    check(result, "read when the program started")?;
    let steps = (u64::from(started.dwHighDateTime) << 32) | u64::from(started.dwLowDateTime);
    let since_1970 = Duration::from_micros(steps / 10).saturating_sub(FROM_1601_TO_1970);
    Ok(SystemTime::UNIX_EPOCH + since_1970)
}

/// Refuses chosen calls, so that tests see what a failure leaves behind. Absent
/// from the built program.
#[cfg(any(test, feature = "faults"))]
pub mod faults {
    use std::cell::Cell;

    use session::DebuggeeError;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Call {
        ContinueEvent,
        WriteCode,
        /// Fails after the byte is already written.
        FlushCode,
        ReadContext,
        FindEnd,
        WriteContext,
        Suspend,
        Unsuspend,
        Detach,
    }

    #[derive(Clone, Copy)]
    struct Plan {
        call: Call,
        passed: u32,
        failed: u32,
    }

    thread_local! {
        static PLAN: Cell<Option<Plan>> = const { Cell::new(None) };
    }

    /// After `passed` successful calls refuses the next `failed` ones.
    pub fn plan(call: Call, passed: u32, failed: u32) {
        PLAN.set(Some(Plan {
            call,
            passed,
            failed,
        }));
    }

    /// Whether the planned failures have really happened.
    pub fn is_over() -> bool {
        PLAN.get().is_none_or(|plan| plan.failed == 0)
    }

    pub(super) fn fail_on_demand(call: Call) -> Result<(), DebuggeeError> {
        let Some(mut plan) = PLAN.get().filter(|plan| plan.call == call) else {
            return Ok(());
        };
        let fails = plan.passed == 0 && plan.failed > 0;
        if fails {
            plan.failed -= 1;
        }
        plan.passed = plan.passed.saturating_sub(1);
        PLAN.set(Some(plan));
        match fails {
            true => Err(DebuggeeError {
                operation: "planned failure",
                code: 1,
            }),
            false => Ok(()),
        }
    }
}
