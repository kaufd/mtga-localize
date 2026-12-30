// The menu without a console window, for a double click on Windows. `mtga-ru` stays a console
// program there: only such a program gives the terminal its output and exit code in time.
#![cfg_attr(windows, windows_subsystem = "windows")]

use mtga_ru::platform;
use std::process::ExitCode;

fn main() -> ExitCode {
    match platform::bundled_package().and_then(platform::menu::run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Ошибка: {error}");
            ExitCode::FAILURE
        }
    }
}
