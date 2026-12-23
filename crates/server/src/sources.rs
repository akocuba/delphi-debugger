//! Source files on disk, used only to warn about a program older than them.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Clocks and file systems round times differently.
const TOLERANCE: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub enum Freshness {
    NotNewer,
    /// Changed this long after the build.
    Newer(Duration),
    /// There is no such file or more than one.
    Unknown,
}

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

    /// Compares the source file of this name with the time the program was built.
    pub fn compare(&self, name: &str, built_at: u32) -> Freshness {
        let wanted = Path::new(name).file_name();
        let mut same_name = self.files.iter().filter(|file| {
            let names = file.file_name().zip(wanted);
            names.is_some_and(|(file, wanted)| file.eq_ignore_ascii_case(wanted))
        });
        // Of two files with one name nobody knows which was compiled.
        let (Some(file), None) = (same_name.next(), same_name.next()) else {
            return Freshness::Unknown;
        };
        let changed = std::fs::metadata(file).and_then(|data| data.modified());
        let Ok(changed) = changed else {
            return Freshness::Unknown;
        };
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(built_at));
        match changed.duration_since(built) {
            Ok(later) if later > TOLERANCE => Freshness::Newer(later),
            _ => Freshness::NotNewer,
        }
    }
}

fn is_pascal(path: &Path) -> bool {
    let extension = path.extension().map(|text| text.to_ascii_lowercase());
    extension.is_some_and(|text| text == "pas" || text == "dpr" || text == "inc")
}
