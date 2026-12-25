//! The Win32 sample program, ready to be debugged.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::DebugInfo;
use crate::sample::add_changed_debug_info;

/// Path of the sample with debug information. The same for a whole test run.
///
/// Fails when the sample has not been built, because a silently skipped test
/// looks like a passed one.
pub fn sample_exe() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| sample_exe_with("sample", |_| {}))
}

/// The sample under another name and with changed debug information.
pub fn sample_exe_with(name: &str, change: impl FnOnce(&mut DebugInfo)) -> PathBuf {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let built = target.join("i686-pc-windows-msvc/debug/sample-program.exe");
    let Ok(program) = std::fs::read(&built) else {
        panic!(
            "build the sample first: cargo build -p sample-program --target i686-pc-windows-msvc"
        );
    };
    let Some(program) = add_changed_debug_info(&program, change) else {
        panic!("the sample has no table of its lines");
    };
    // Programs left by an interrupted run must not block the next one.
    let folder = target.join(format!("samples/{}", std::process::id()));
    let exe = folder.join(name).with_extension("exe");
    if let Err(error) =
        std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&exe, program))
    {
        panic!("cannot write {}: {error}", exe.display());
    }
    exe.canonicalize().map_or(exe, |full| {
        // CreateProcess and other programs expect the ordinary form.
        PathBuf::from(full.to_string_lossy().trim_start_matches(r"\\?\"))
    })
}

/// Runs a command in a job that Windows kills together with this program.
pub fn sample_client() -> PathBuf {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    target.join("i686-pc-windows-msvc/debug/sample-client.exe")
}
