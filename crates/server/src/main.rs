//! Debugger of Delphi Win32 programs for an agent that speaks MCP.

mod check_exe;
mod clicked;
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
    if std::env::args_os().len() < 2 && clicked::is_opened_by_click() {
        clicked::explain_and_wait();
        // A failure would keep the window open in Windows Terminal.
        return ExitCode::SUCCESS;
    }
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
