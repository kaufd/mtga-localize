use mtga_ru::{Result, install, platform};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "Использование: mtga-ru [install | restore | status] [--package ФАЙЛ]\n\
                     Без команды открывается значок с меню";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Ошибка: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut command = None;
    let mut package = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--package") if package.is_none() => {
                package = Some(PathBuf::from(args.next().ok_or(USAGE)?));
            }
            Some(name @ ("install" | "restore" | "status")) if command.is_none() => {
                command = Some(name.to_string());
            }
            _ => return Err(USAGE.into()),
        }
    }
    let package = package.map_or_else(platform::bundled_package, Ok)?;
    let Some(command) = command else {
        return platform::menu::run(package);
    };
    let env = platform::env()?;
    let text = match command.as_str() {
        "install" => install::install(&env, &package)?,
        "restore" => install::restore(&env)?,
        _ => {
            let arena = match (env.arena_running)() {
                Ok(true) => "MTG Arena открыта".to_string(),
                Ok(false) => "MTG Arena закрыта".to_string(),
                Err(error) => error,
            };
            let status = install::status(&env, &package)?;
            format!("{arena}\n{}", status.lines().join("\n"))
        }
    };
    println!("{text}");
    Ok(())
}
