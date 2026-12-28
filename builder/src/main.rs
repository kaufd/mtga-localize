mod coverage;
mod import;
mod normalize;
mod translate;

use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: builder import <Raw_CardDatabase_*.mtga> <new.db> [scryfall.json]
       builder audit <db>
       builder prepare <db> <new batch.json> [--unique]
       builder apply <db> <answers.json> [--source manual|community|official|ai] [--reapply]
       builder apply <db> <answers.json> --batch <batch.json>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [cmd, db] if cmd == "audit" => coverage::audit(Path::new(db)).map(|audit| {
            print!("{audit}");
            audit.passed()
        }),
        [cmd, source, db, rest @ ..] if cmd == "import" && rest.len() <= 1 => import::import(
            Path::new(source),
            Path::new(db),
            rest.first().map(Path::new),
        )
        .map(|report| {
            print!("{report}");
            true
        }),
        [cmd, db, out, rest @ ..]
            if cmd == "prepare" && (rest.is_empty() || rest == ["--unique"]) =>
        {
            translate::prepare(Path::new(db), Path::new(out), !rest.is_empty()).map(|count| {
                println!("prepared {count} items");
                true
            })
        }
        [cmd, db, answers, flags @ ..] if cmd == "apply" => {
            let Some((source, reapply, batch)) = apply_flags(flags) else {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            };
            translate::apply(Path::new(db), Path::new(answers), source, reapply, batch).map(
                |result| match result {
                    Ok((applied, skipped)) => {
                        for warning in &skipped {
                            println!("skipped {warning}");
                        }
                        println!("applied {applied}, skipped {}", skipped.len());
                        true
                    }
                    Err(issues) => {
                        for issue in issues {
                            println!("rejected {issue}");
                        }
                        println!("nothing applied");
                        false
                    }
                },
            )
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{} failed: {error}", args[0]);
            ExitCode::FAILURE
        }
    }
}

/// `--source` defaults to ai; `--reapply` skips stale answers when moving files to a rebuilt base;
/// `--batch` names the `prepare --unique` batch whose duplicates receive the ai answers.
fn apply_flags(flags: &[String]) -> Option<(&str, bool, Option<&Path>)> {
    let mut source = "ai";
    let mut reapply = false;
    let mut batch = None;
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--reapply" => reapply = true,
            "--source" => source = flags.next()?.as_str(),
            "--batch" => batch = Some(Path::new(flags.next()?)),
            _ => return None,
        }
    }
    Some((source, reapply, batch))
}
