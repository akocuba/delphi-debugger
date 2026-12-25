//! Debugger of Delphi Win32 programs for an agent that speaks MCP.

mod apart;
mod check_exe;
mod clicked;
mod gaps;
mod options;
mod protocol;
mod server;
mod sources;
mod target;
mod text;
mod tools;
mod unknown;
mod values;

use std::process::ExitCode;

use apart::Role;
use options::Mode;

fn main() -> ExitCode {
    if std::env::args_os().len() < 2 && clicked::is_opened_by_click() {
        clicked::explain_and_wait();
        // A failure would keep the window open in Windows Terminal.
        return ExitCode::SUCCESS;
    }
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let launcher = match apart::take_role(&mut arguments) {
        Role::Helper(launcher) => {
            std::process::exit(apart::start_worker(launcher, &arguments));
        }
        Role::Worker(launcher) => Some(launcher),
        Role::Launcher => None,
    };
    let mode = match options::parse(arguments.iter().cloned()) {
        Ok(mode) => mode,
        Err(problem) => {
            eprintln!("{problem}\n\n{}", options::USAGE);
            return ExitCode::from(2);
        }
    };
    let result = match mode {
        Mode::Serve(options) => {
            if launcher.is_none()
                && let Some(code) = apart::work_apart(&arguments)
            {
                std::process::exit(code as i32);
            }
            server::serve(options, launcher).map_err(|error| error.to_string())
        }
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
