//! Keeps the debugger alive when its client is killed.
//!
//! Clients built on Node put every process they start into a job that Windows
//! kills together with them. A killed debugger takes the debugged program with
//! it, so the work is done by another process outside of that job:
//!
//! - the launcher is the process the client knows. It only waits,
//! - the helper starts the worker and ends at once. Without it the worker would
//!   be a descendant of the launcher and die when a client kills the whole tree,
//! - the worker talks to the client through the inherited pipes and debugs. It
//!   finishes the session when the client or the launcher is gone.

use std::ffi::OsString;
use std::io::{IsTerminal, stdin, stdout};
use std::os::windows::process::CommandExt;
use std::process::Command;

const HELPER: &str = "internal-helper";
const WORKER: &str = "internal-worker";

/// Also keeps Ctrl+C and the closing of a console away from the worker.
const NO_WINDOW: u32 = 0x0800_0000;
const LEAVE_JOB: u32 = 0x0100_0000;

/// What this process is, by its first arguments.
pub enum Role {
    Launcher,
    /// Starts a worker for the launcher with this number.
    Helper(u32),
    Worker(u32),
}

/// Takes the role out of the arguments.
pub fn take_role(arguments: &mut Vec<OsString>) -> Role {
    let role = match arguments.first().and_then(|name| name.to_str()) {
        Some(HELPER) => Role::Helper,
        Some(WORKER) => Role::Worker,
        _ => return Role::Launcher,
    };
    let launcher = arguments.get(1).and_then(|id| id.to_str()?.parse().ok());
    match launcher {
        Some(launcher) => {
            arguments.drain(..2);
            role(launcher)
        }
        None => Role::Launcher,
    }
}

/// Lets a worker do everything and returns its exit code. `None` when there is
/// no worker and this process has to work itself.
pub fn work_apart(arguments: &[OsString]) -> Option<u32> {
    // A console cannot be used by a process outside of it. A person there does
    // not kill the debugger by accident either.
    if stdin().is_terminal() || stdout().is_terminal() {
        return None;
    }
    let launcher = std::process::id();
    let help = |flags| {
        let mut helper = call_itself(HELPER, launcher, arguments)?;
        helper.creation_flags(NO_WINDOW | flags).status().ok()
    };
    // Windows refuses it in a job that must not be left. Then the worker still
    // survives the end of the launcher alone.
    let helper = help(LEAVE_JOB).or_else(|| help(0))?;
    // A helper that failed ends with a code that is no number of a worker.
    let worker = helper.code()? as u32;
    // When a worker has already ended because the client closed the input, this
    // process finds the same and ends as well.
    if !process::is_own_copy(worker).unwrap_or(true) {
        return None;
    }
    process::wait_for_exit(worker).ok()
}

/// The number of the new worker, 0 when there is none.
pub fn start_worker(launcher: u32, arguments: &[OsString]) -> i32 {
    let worker = call_itself(WORKER, launcher, arguments)
        .and_then(|mut worker| worker.creation_flags(NO_WINDOW).spawn().ok());
    worker.map_or(0, |worker| worker.id() as i32)
}

fn call_itself(role: &str, launcher: u32, arguments: &[OsString]) -> Option<Command> {
    let mut command = Command::new(std::env::current_exe().ok()?);
    command.arg(role).arg(launcher.to_string()).args(arguments);
    Some(command)
}
