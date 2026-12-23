//! Turns a built sample into a program the debugger can work with:
//! `add_debug_info BUILT.exe RESULT.exe`
#![allow(clippy::unwrap_used)]

fn main() {
    let mut paths = std::env::args().skip(1);
    let built = std::fs::read(paths.next().unwrap()).unwrap();
    let ready = fixtures::add_debug_info(&built).unwrap();
    std::fs::write(paths.next().unwrap(), ready).unwrap();
}
