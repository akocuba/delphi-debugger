//! Readable form of the names the Delphi compiler stores.

/// `@Main@TForm1@Click$qqrp14System@TObject` becomes `Main.TForm1.Click`.
///
/// The part after `$` describes parameters. The compiler lower-cases unit names.
pub(crate) fn make_readable(stored: &str) -> String {
    let Some(name) = stored.strip_prefix('@') else {
        return stored.to_owned();
    };
    let name = name.split_once("$q").map_or(name, |(before, _)| before);
    name.replace('@', ".")
}

/// A name no Pascal source can contain.
pub(crate) fn is_temporary(name: &str) -> bool {
    name.starts_with('$')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_the_parameter_part() {
        assert_eq!(
            make_readable("@Main@TForm1@Click$qqrp14System@TObject"),
            "Main.TForm1.Click"
        );
        assert_eq!(make_readable("@Main@Total"), "Main.Total");
        assert_eq!(make_readable("Count"), "Count");
    }

    #[test]
    fn recognizes_compiler_variables() {
        assert!(is_temporary("$1"));
        assert!(!is_temporary("Self"));
    }
}
