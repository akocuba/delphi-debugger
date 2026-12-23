//! Debugger of Delphi Win32 programs for an agent that speaks MCP.

mod check_exe;
mod options;
mod protocol;
mod server;
mod sources;
mod target;
mod text;
mod tools;

use std::process::ExitCode;

use options::Mode;

fn main() -> ExitCode {
    let mode = match options::parse(std::env::args_os().skip(1)) {
        Ok(mode) => mode,
        Err(problem) => {
            eprintln!("{problem}\n\n{}", options::USAGE);
            return ExitCode::from(2);
        }
    };
    let result = match mode {
        Mode::Serve(options) => server::serve(options).map_err(|error| error.to_string()),
        Mode::CheckExe(path) => check_exe::run(&path).map(|report| println!("{report}")),
        Mode::Version => {
            println!("{}", options::describe_version());
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}
