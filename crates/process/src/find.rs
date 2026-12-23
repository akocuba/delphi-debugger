//! Running programs that could be attached to.

use std::path::PathBuf;
use std::time::Duration;

use session::DebuggeeError;

use crate::win32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: u32,
    /// The found program that started this one. Some programs run helpers from
    /// their own file.
    pub started_by: Option<u32>,
    /// `None` when Windows denies access, usually because the program runs with
    /// higher rights than the debugger.
    pub path: Option<PathBuf>,
    /// How long it has been running, `None` when Windows denies access.
    pub age: Option<Duration>,
}

/// Finds running programs by the name of their file, with or without a window,
/// of every account and Windows session.
pub fn find(file_name: &str) -> Result<Vec<Found>, DebuggeeError> {
    let matching = win32::list_processes()?
        .into_iter()
        .filter(|process| process.file_name.eq_ignore_ascii_case(file_name))
        .collect::<Vec<_>>();
    let started_by = |parent| {
        let known = matching.iter().any(|process| process.id == parent);
        known.then_some(parent)
    };
    let found = matching.iter().map(|process| {
        let handle = win32::open_process(process.id, false).ok();
        let handle = handle.as_ref();
        Found {
            id: process.id,
            started_by: started_by(process.parent),
            path: handle.and_then(|handle| win32::read_image_path(handle).ok()),
            age: handle.and_then(|handle| win32::read_age(handle).ok()),
        }
    });
    Ok(found.collect())
}

/// The file name of a running program, `None` when there is no such process.
pub fn find_name(id: u32) -> Result<Option<String>, DebuggeeError> {
    let mut processes = win32::list_processes()?.into_iter();
    let found = processes.find(|process| process.id == id);
    Ok(found.map(|process| process.file_name))
}
