//! A running Win32 program under the Windows debugging API.
//!
//! Windows ties debugging to one thread: every call on a [`WindowsProgram`]
//! must come from the thread that created it, so the type cannot be sent.

mod find;
mod program;
mod win32;

pub use find::{Found, find, find_name, is_own_copy};
pub use program::{AttachError, WindowsProgram};
#[cfg(any(test, feature = "faults"))]
pub use win32::faults;
pub use win32::{is_alone_in_console, is_in_job, wait_for_exit};
