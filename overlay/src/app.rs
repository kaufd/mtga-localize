use crate::metrics::{Kind, Recorder};
use catalog::{Catalog, HandKey, RecognitionName};
use engine::{
    Event, Fan, Lang, Text,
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
    // Arena's mulligan order keys, for the cards where it is known.
    hand_keys: HashMap<u64, HandKey>,
    // Names and type lines read on screen outside a match, handed to the worker once.
    screen_names: Option<Vec<RecognitionName>>,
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
        let hand_keys = catalog.hand_keys().unwrap_or_else(|err| {
            eprintln!("{err}");
            HashMap::new()
        });
        let screen_names = Some(catalog.recognition_names().unwrap_or_else(|err| {
            eprintln!("{err}");
            Vec::new()
        }));
        let (lookups, requests) = mpsc::channel::<Ticket>();
        let (responses, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for ticket in requests {
                let mut text = match catalog.lookup(&ticket.card, ticket.lang) {
                    Ok(text) => text,
                    Err(err) => {
                        eprintln!("{err}");
                        None
                    }
                };
                // A card recognized on screen has no known edition, so show no flavor quote.
                if ticket.card.instance_id == 0
                    && let Some(text) = &mut text
                {
                    text.flavor = None;
                    for face in &mut text.faces {
                        face.flavor = None;
                    }
                }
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
            hand_keys,
            screen_names,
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
    pub fn click(&mut self, toggle: bool) {
        let commands = self.hold.update(Input::Click(toggle));
        self.execute(commands, Some((true, Instant::now())));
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
    pub fn screen_free(&self) -> bool {
        self.hold.screen_free()
    }
    pub fn take_screen_names(&mut self) -> Vec<RecognitionName> {
        self.screen_names.take().unwrap_or_default()
    }
    // Instances of the hand cards as Arena fans them out. A card without a key, or a pair of cards
    // the result contradicts, would make the place under the cursor a guess, so such a hand has no fan.
    pub fn fan(&self) -> Option<(Fan, Vec<u64>)> {
        let (fan, cards) = self.hold.fan()?;
        let mut hand = cards
            .into_iter()
            .map(|card| Some((card.instance_id, *self.hand_keys.get(&card.grp_id)?)))
            .collect::<Option<Vec<_>>>()?;
        // A blank frame skips the frame step, so the order is not transitive: sort by insertion
        // from the log order, as Arena does, since std sorts may panic on such an order.
        for i in 1..hand.len() {
            let mut j = i;
            while j > 0 && before(hand[j].1, hand[j - 1].1) {
                hand.swap(j, j - 1);
                j -= 1;
            }
        }
        let consistent =
            (0..hand.len()).all(|i| (i + 1..hand.len()).all(|j| !before(hand[j].1, hand[i].1)));
        consistent.then(|| (fan, hand.into_iter().map(|(id, _)| id).collect()))
    }
    // A mulligan screen is open, folded or of unknown view, whether or not its hand can be laid out.
    pub fn mulligan(&self) -> bool {
        self.hold.mulligan()
    }
    pub fn folded(&self) -> bool {
        self.hold.folded()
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
        // Taken after every input, so it does not wait for the next one; printed with the metrics.
        if let Some(note) = self.hold.note()
            && self.metrics.is_some()
        {
            eprintln!("diag {note}");
        }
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

// Arena compares frames when both are known and differ, otherwise the rest of the key.
fn before(a: HandKey, b: HandKey) -> bool {
    match (a.frame, b.frame) {
        (Some(a_frame), Some(b_frame)) if a_frame != b_frame => a_frame < b_frame,
        _ => a.rank < b.rank,
    }
}
