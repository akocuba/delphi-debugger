//! Reads real programs built by Delphi. They cannot be published, so the
//! folder with them is given from outside.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;

use symbols::{FoundClasses, LineError, Member, Shape, Symbols, SymbolsError, inspect};

#[test]
#[ignore = "needs DELPHI_TEST_FILES, a folder with programs built with TD32"]
fn reads_programs_built_by_delphi() {
    let folder = std::env::var("DELPHI_TEST_FILES").unwrap();
    let mut read = 0;
    visit(Path::new(&folder), &mut |file| {
        let image = std::fs::read(file).unwrap();
        let counts = match inspect(image.clone()).debug_info {
            Ok(counts) => counts,
            Err(SymbolsError::Damaged(damage)) => panic!("{}: {damage:?}", file.display()),
            Err(_) => return,
        };
        let symbols = Symbols::read(image).unwrap();
        assert_eq!(symbols.skipped_records(), 0, "{}", file.display());
        // Only optimized code keeps variables in registers.
        let ranges = symbols.register_ranges();
        assert!(ranges == 0 || counts.register_variables > 0);
        println!("{}: register ranges: {ranges}", file.display());
        assert!(counts.lines > 0);
        check_ancestor_of_all(&symbols);
        let missing = symbols.find_line("no such file.pas", 1);
        assert_eq!(missing, Err(LineError::UnknownFile));
        read += 1;
    });
    println!("programs with TD32: {read}");
    assert!(read > 0);
}

/// Every program has these classes, so a wrong idea about the records cannot
/// hide behind records made for tests.
fn check_ancestor_of_all(symbols: &Symbols) {
    let find = |unit, name| match symbols.find_classes(unit, name) {
        FoundClasses::InUnit(found) | FoundClasses::ByName(found) => found[0],
    };
    let object = symbols.class(find("System", "TObject")).unwrap();
    assert_eq!((object.parent, object.size), (None, 4));
    assert_eq!(object.fields, []);
    let ty = find("System", "TObject");
    let member = |name| symbols.find_member(ty, name);
    assert_eq!(member("Disposed"), Some(Member::Property));
    assert_eq!(member("ClassName"), Some(Member::Method));
    assert_eq!(member("Nothing"), None);
    let error = symbols.class(find("System.SysUtils", "Exception")).unwrap();
    assert_eq!(error.parent, Some(find("System", "TObject")));
    let shape = |name: &str| {
        let field = error.fields.iter().find(|field| field.name == name);
        let field = field.unwrap();
        (field.offset, symbols.shape(field.ty))
    };
    assert_eq!(shape("FMessage"), (4, Shape::Text));
    assert_eq!(
        shape("FAcquireInnerException").1,
        Shape::Boolean { bytes: 1 }
    );
    let own = Shape::Class(find("System.SysUtils", "Exception"));
    assert_eq!(shape("FInnerException").1, own);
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
