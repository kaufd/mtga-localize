use engine::{Decoder, Event, Game};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
};
fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let first = args.next().expect("replay [--summary] FILE");
    let summary = first == "--summary";
    let mut file = File::open(if summary {
        args.next().expect("missing FILE")
    } else {
        first
    })?;
    let mut decoder = Decoder::default();
    let mut game = Game::default();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for event in decoder.push(&buf[..n]) {
            let label = match event {
                Event::Full(..) => "full",
                Event::Diff(_) => "diff",
                Event::Reset => "reset",
                Event::End => "end",
                Event::Pack(ref pack) if pack.is_empty() => "pack_clear",
                Event::Pack(_) => "pack",
                Event::Login(_) => "login",
                Event::Account(..) => "account",
                Event::Mulligan(_) => "mulligan",
                Event::Casting(_) => "casting",
                Event::Choices(_) => "choices",
                Event::Hover(None) => "clear",
                Event::Hover(Some(id)) => {
                    *counts.entry("hover".into()).or_default() += 1;
                    if game.is_active() {
                        game.object_type(id).unwrap_or("missing")
                    } else {
                        "outside_game"
                    }
                }
            };
            *counts.entry(label.into()).or_default() += 1;
            let hover = matches!(event, Event::Hover(_));
            let snapshot = game.apply(event);
            if hover && snapshot.card.is_some() {
                *counts.entry("displayable".into()).or_default() += 1;
            }
            if !summary && hover {
                println!("{:?}", snapshot.card)
            }
        }
    }
    for (label, count) in counts {
        println!("{label} {count}")
    }
    Ok(())
}
