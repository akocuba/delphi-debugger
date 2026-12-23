//! Source files on disk, used only to warn about a program older than them.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Clocks and file systems round times differently.
const TOLERANCE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Sources {
    files: Vec<PathBuf>,
}

impl Sources {
    /// Lists Pascal files below a folder. Unreadable folders are left out.
    pub fn list(folder: &Path) -> Self {
        let mut files = Vec::new();
        let mut folders = vec![folder.to_owned()];
        while let Some(folder) = folders.pop() {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            for entry in entries {
                // A link is neither, so a loop of folders is impossible.
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                    Ok(kind) if kind.is_file() && is_pascal(&entry.path()) => {
                        files.push(entry.path());
                    }
                    _ => {}
                }
            }
        }
        Self { files }
    }

    /// True when a file of this name was changed after the program was built.
    pub fn is_newer(&self, name: &str, built_at: u32) -> bool {
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(built_at)) + TOLERANCE;
        let wanted = Path::new(name).file_name();
        let same_name = self.files.iter().filter(|file| {
            let names = file.file_name().zip(wanted);
            names.is_some_and(|(file, wanted)| file.eq_ignore_ascii_case(wanted))
        });
        same_name
            .filter_map(|file| std::fs::metadata(file).ok()?.modified().ok())
            .any(|changed| changed > built)
    }
}

fn is_pascal(path: &Path) -> bool {
    let extension = path.extension().map(|text| text.to_ascii_lowercase());
    extension.is_some_and(|text| text == "pas" || text == "dpr" || text == "inc")
}
