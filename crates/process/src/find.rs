//! Running programs that could be attached to.

use std::path::PathBuf;

use session::DebuggeeError;

use crate::win32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: u32,
    /// `None` when Windows denies access, usually because the program runs with
    /// higher rights than the debugger.
    pub path: Option<PathBuf>,
}

/// Finds running programs by the name of their file.
pub fn find(file_name: &str) -> Result<Vec<Found>, DebuggeeError> {
    let matching = win32::list_processes()?
        .into_iter()
        .filter(|process| process.file_name.eq_ignore_ascii_case(file_name));
    let found = matching.map(|process| Found {
        id: process.id,
        path: win32::open_process(process.id, false)
            .and_then(|handle| win32::read_image_path(&handle))
            .ok(),
    });
    Ok(found.collect())
}
