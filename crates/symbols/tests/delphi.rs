//! Reads real programs built by Delphi. They cannot be published, so the
//! folder with them is given from outside.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use symbols::{LineError, Symbols, inspect};

#[test]
#[ignore = "needs DELPHI_TEST_FILES, a folder with programs built with TD32"]
fn reads_programs_built_by_delphi() {
    let folder = std::env::var("DELPHI_TEST_FILES").unwrap();
    let mut read = 0;
    visit(Path::new(&folder), &mut |file| {
        let image = std::fs::read(file).unwrap();
        let Ok(counts) = inspect(image.clone()).debug_info else {
            return;
        };
        let symbols = Symbols::read(image).unwrap();
        assert_eq!(symbols.skipped_records(), 0);
        assert!(counts.lines > 0);
        let missing = symbols.find_line("no such file.pas", 1);
        assert_eq!(missing, Err(LineError::UnknownFile));
        read += 1;
    });
    println!("programs with TD32: {read}");
    assert!(read > 0);
}

fn visit(folder: &Path, check: &mut impl FnMut(&Path)) {
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            visit(&path, check);
        } else if path.extension().is_some_and(|extension| extension == "exe") {
            check(&path);
        }
    }
}
