//! Choosing one of the allowed programs and opening a session on it.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use process::{AttachError, Found, WindowsProgram};
use session::{Origin, Session};
use symbols::Symbols;

use crate::text;

const SHARE_READ: u32 = 1;

pub struct Opened {
    pub session: Session<WindowsProgram>,
    /// Keeps the file from being rebuilt while it is debugged.
    _exe: File,
}

pub fn start(exe: &Path) -> Result<Opened, String> {
    let (file, symbols) = read_program(exe)?;
    // Delphi programs look for their files next to the executable.
    let folder = exe.parent().unwrap_or(Path::new("."));
    let program =
        WindowsProgram::start(exe, folder).map_err(|error| text::describe_system_error(&error))?;
    Ok(Opened {
        session: Session::new(program, symbols, Origin::Launched),
        _exe: file,
    })
}

pub fn attach(exe: &Path, id: Option<u32>) -> Result<Opened, String> {
    let (file, symbols) = read_program(exe)?;
    let id = choose_process(exe, id)?;
    let program = WindowsProgram::attach(id, symbols.identity()).map_err(text::describe_attach)?;
    Ok(Opened {
        session: Session::new(program, symbols, Origin::Attached),
        _exe: file,
    })
}

/// Finds an allowed program by file name. The name may be left out when there
/// is only one.
pub fn choose_program<'a>(programs: &'a [PathBuf], name: Option<&str>) -> Result<&'a Path, String> {
    let names = || {
        let names = programs.iter().map(|program| file_name(program));
        names.collect::<Vec<_>>().join(", ")
    };
    match (name, programs) {
        (None, [only]) => Ok(only),
        (None, _) => Err(format!("Podaj program: {}.", names())),
        (Some(name), _) => programs
            .iter()
            .find(|program| file_name(program).eq_ignore_ascii_case(name))
            .map(PathBuf::as_path)
            .ok_or_else(|| {
                format!(
                    "Programu {name} nie ma w konfiguracji. Dostępne: {}.",
                    names()
                )
            }),
    }
}

fn read_program(exe: &Path) -> Result<(File, Symbols), String> {
    let fail = |error| format!("Nie można odczytać {}: {error}", exe.display());
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .open(exe)
        .map_err(fail)?;
    let mut image = Vec::new();
    file.read_to_end(&mut image).map_err(fail)?;
    let symbols = Symbols::read(image).map_err(text::describe_symbols)?;
    Ok((file, symbols))
}

fn choose_process(exe: &Path, id: Option<u32>) -> Result<u32, String> {
    let name = file_name(exe);
    let found = process::find(&name).map_err(|error| text::describe_system_error(&error))?;
    if let Some(id) = id {
        // The build is compared before attaching, so the folder may differ.
        let known = found.iter().any(|process| process.id == id);
        return known
            .then_some(id)
            .ok_or_else(|| format!("Proces {id} nie jest programem {name}."));
    }
    let same_file: Vec<&Found> = found
        .iter()
        .filter(|process| {
            process
                .path
                .as_deref()
                .is_some_and(|path| is_same(path, exe))
        })
        .collect();
    match (same_file.as_slice(), found.as_slice()) {
        ([only], _) => Ok(only.id),
        ([], []) => Err(format!(
            "Program {name} nie działa. Uruchom go albo użyj start."
        )),
        ([], hidden) if hidden.iter().all(|process| process.path.is_none()) => {
            Err(text::describe_attach(AttachError::AccessDenied))
        }
        ([], others) => Err(format!(
            "Działa {name}, ale nie z pliku podanego w konfiguracji. Aby się podłączyć, podaj process_id:\n{}",
            text::list_processes(others.iter())
        )),
        (several, _) => Err(format!(
            "{name} działa kilka razy. Podaj process_id:\n{}",
            text::list_processes(several.iter().copied())
        )),
    }
}

fn is_same(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}
