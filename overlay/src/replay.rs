// Shared terminal scenario for the demo example and `overlay --replay`.
use catalog::Catalog;
use engine::{Decoder, Event, Lang};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use crate::app::App;

type Error = Box<dyn std::error::Error>;

pub fn run(db: &Path, log: &[u8]) -> Result<(), Error> {
    let events = Decoder::default().push(log);
    if events.is_empty() {
        return Err("scenario has no events".into());
    }
    let mut app = App::new(Catalog::open(db)?, Lang::Ru);
    app.sample(true, true);
    let event_count = events.len();
    let mut translations = 0;
    let mut hidden = 0;
    for event in events {
        let hover = matches!(event, Event::Hover(Some(_)));
        let empty = event == Event::Hover(None);
        app.event(event);
        if empty {
            // An empty hover hides the card only after the pause.
            thread::sleep(engine::hold::PAUSE);
            app.tick(Instant::now());
        }
        if hover {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                app.drain();
                if let Some(text) = &app.text {
                    if text.lang != Lang::Ru {
                        return Err(
                            "translation missing for hover (non-Russian text selected)".into()
                        );
                    }
                    if text.name.trim().is_empty() {
                        return Err("hover produced empty text".into());
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    return Err("translation missing for hover".into());
                }
                thread::sleep(Duration::from_millis(1));
            }
            translations += 1;
        } else {
            app.drain();
            if app.text.is_some() {
                return Err("text was not hidden".into());
            }
            hidden += 1;
        }
    }
    if translations == 0 {
        return Err("scenario has no translated hover".into());
    }
    app.sample(false, true);
    if app.text.is_some() {
        return Err("text was not hidden on focus loss".into());
    }
    hidden += 1;
    app.sample(true, true);
    app.drain();
    if app.text.is_some() {
        return Err("stale text shown after focus return".into());
    }
    hidden += 1;
    println!("events: {event_count}");
    println!("translations: {translations}");
    println!("hidden: {hidden}");
    println!("OK");
    Ok(())
}
