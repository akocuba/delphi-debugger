//! Command line.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

pub const USAGE: &str = "Użycie:
  delphi-debugger --program PLIK.exe [--program INNY.exe] [--sources KATALOG]
                  [--unattended-seconds 60]
  delphi-debugger check-exe PLIK.exe
  delphi-debugger --version";

const UNATTENDED: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Serve(Options),
    CheckExe(PathBuf),
    Version,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// The only programs an agent can start or attach to.
    pub programs: Vec<PathBuf>,
    pub sources: Option<PathBuf>,
    /// How long a program may stand at a breakpoint without any request.
    pub unattended: Duration,
}

pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let mut arguments = arguments.into_iter();
    let mut options = Options {
        programs: Vec::new(),
        sources: None,
        unattended: UNATTENDED,
    };
    while let Some(argument) = arguments.next() {
        let name = argument.to_string_lossy().into_owned();
        let mut value = || {
            arguments
                .next()
                .ok_or(format!("Brakuje wartości po {name}."))
        };
        match name.as_str() {
            "--version" => return Ok(Mode::Version),
            "check-exe" => return Ok(Mode::CheckExe(value()?.into())),
            "--program" => options.programs.push(value()?.into()),
            "--sources" => options.sources = Some(value()?.into()),
            "--unattended-seconds" => {
                let seconds = value()?.to_string_lossy().parse().ok();
                let seconds = seconds.filter(|seconds| *seconds > 0);
                let seconds = seconds.ok_or("Limit czasu musi być dodatnią liczbą sekund.")?;
                options.unattended = Duration::from_secs(seconds);
            }
            _ => return Err(format!("Nieznany argument: {name}")),
        }
    }
    if options.programs.is_empty() {
        return Err("Podaj co najmniej jeden --program.".to_owned());
    }
    Ok(Mode::Serve(options))
}

/// What the program was built from.
pub const COMMIT: Option<&str> = option_env!("DELPHI_DEBUGGER_COMMIT");

pub fn describe_version() -> String {
    let commit = COMMIT.unwrap_or("kompilacja lokalna");
    format!("delphi-debugger {} ({commit})", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(text: &str) -> Result<Mode, String> {
        parse(text.split_whitespace().map(OsString::from))
    }

    #[test]
    fn reads_all_options() {
        let expected = Options {
            programs: vec!["A.exe".into(), "B.exe".into()],
            sources: Some("src".into()),
            unattended: Duration::from_secs(5),
        };
        let parsed =
            parse_text("--program A.exe --program B.exe --sources src --unattended-seconds 5");
        assert_eq!(parsed, Ok(Mode::Serve(expected)));
    }

    #[test]
    fn refuses_unclear_options() {
        for text in [
            "",
            "--program",
            "--other",
            "--program A.exe --unattended-seconds 0",
            "--program A.exe --unattended-seconds x",
            "check-exe",
        ] {
            assert!(parse_text(text).is_err(), "{text}");
        }
    }
}
