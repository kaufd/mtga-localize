use crate::metrics::{Kind, Recorder};
use catalog::Catalog;
use engine::{
    Event, Lang, Text,
    hold::{Command, Hold, Input, Ticket},
};
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, Sender},
    time::Instant,
};

pub struct App {
    hold: Hold,
    lookups: Sender<Ticket>,
    replies: Receiver<Input>,
    revision: u64,
    // Arena's draft order of each card, to lay a pack out as Arena shows it.
    order: HashMap<u64, i64>,
    pub text: Option<Text>,
    // Some when MTGA_OVERLAY_METRICS=1.
    pub metrics: Option<Recorder>,
}
impl App {
    pub fn new(catalog: Catalog, lang: Lang) -> Self {
        let order = catalog.order().unwrap_or_else(|err| {
            eprintln!("{err}");
            HashMap::new()
        });
        let (lookups, requests) = mpsc::channel::<Ticket>();
        let (responses, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for ticket in requests {
                let text = match catalog.lookup(&ticket.card, ticket.lang) {
                    Ok(text) => text,
                    Err(err) => {
                        eprintln!("{err}");
                        None
                    }
                };
                if responses.send(Input::Reply { ticket, text }).is_err() {
                    break;
                }
            }
        });
        Self {
            hold: Hold::new(lang),
            lookups,
            replies,
            revision: 0,
            order,
            text: None,
            metrics: Recorder::from_env(),
        }
    }
    pub fn sample(&mut self, focus: bool, option: bool) {
        let at = Instant::now();
        for input in [Input::Focus(focus), Input::Option(option)] {
            let commands = self.hold.update(input);
            self.execute(commands, Some((true, at)));
        }
    }
    // Ends the empty hover pause; call it after the events of the pass.
    pub fn tick(&mut self, at: Instant) {
        let commands = self.hold.update(Input::Tick(at));
        self.execute(commands, Some((true, at)));
    }
    pub fn event(&mut self, event: Event) {
        self.event_at(event, Instant::now());
    }
    // `at` is when the event reached the app, before it waited for the UI loop.
    pub fn event_at(&mut self, mut event: Event, at: Instant) {
        // A card without a known place would shift every card after it, so such a pack is dropped.
        if let Event::Pack(pack) = &mut event {
            if pack.iter().all(|id| self.order.contains_key(id)) {
                pack.sort_by_key(|id| self.order[id]);
            } else {
                pack.clear();
            }
        }
        let commands = self.hold.event_at(event, at);
        self.execute(commands, Some((false, at)));
    }
    // Pack card under the cursor, as an index in Arena's order.
    pub fn cell(&mut self, cell: Option<u64>) {
        let at = Instant::now();
        let commands = self.hold.cell(cell, at);
        self.execute(commands, Some((false, at)));
    }
    pub fn pack_len(&self) -> usize {
        self.hold.pack().len()
    }
    pub fn drain(&mut self) {
        while let Ok(reply) = self.replies.try_recv() {
            self.dispatch(reply)
        }
    }
    // Changes whenever `text` is replaced, so the UI can redraw without comparing texts.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn dispatch(&mut self, input: Input) {
        let commands = self.hold.update(input);
        self.execute(commands, None);
    }
    // `cause` is the arrival time of the input and whether it was a key sample.
    fn execute(&mut self, commands: Vec<Command>, cause: Option<(bool, Instant)>) {
        for command in commands {
            match command {
                Command::Hide => {
                    self.text = None;
                    self.revision += 1;
                    if let (Some(metrics), Some((_, at))) = (&mut self.metrics, cause) {
                        metrics.hidden(at, self.revision);
                    }
                }
                Command::Show(text) => {
                    self.text = Some(text);
                    self.revision += 1;
                    if let Some(metrics) = &mut self.metrics {
                        metrics.shown(self.revision);
                    }
                }
                Command::Lookup(ticket) => {
                    if let Some(metrics) = &mut self.metrics {
                        metrics.lookup(cause.map(|(key, at)| {
                            // A lookup while text is shown replaces it: a switch.
                            let kind = match (key, self.text.is_some()) {
                                (true, _) => Kind::ShowOption,
                                (false, true) => Kind::Switch,
                                (false, false) => Kind::ShowHover,
                            };
                            (kind, at)
                        }));
                    }
                    let _ = self.lookups.send(ticket);
                }
            }
        }
    }
}
