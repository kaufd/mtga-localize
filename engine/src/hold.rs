use crate::{CardRef, Event, Fan, Game, Lang, Snapshot, Text};
use std::time::{Duration, Instant};

// Arena writes an empty hover between neighbouring cards and the next ID about 85-140 ms
// later, so an empty hover hides the held card only after this pause.
pub const PAUSE: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub session: u64,
    pub generation: u64,
    pub card: CardRef,
    pub lang: Lang,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Command {
    Hide,
    Lookup(Ticket),
    Show(Text),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Input {
    Focus(bool),
    Option(bool),
    Lang(Lang),
    // Left mouse button pressed in Arena: closes the mulligan screen until its next request and
    // keeps a card whose action choice it opens. `true` for a confirmed press on View Battlefield
    // or View Browser, which folds the screen and unfolds it again (`Game::click`).
    Click(bool),
    // Card recognized on screen outside a match; shown only while the game snapshot is inactive.
    Seen(Option<CardRef>),
    // Current time, to end the pause after an empty hover.
    Tick(Instant),
    Reply { ticket: Ticket, text: Option<Text> },
}

pub struct Hold {
    game: Game,
    snapshot: Snapshot,
    focus: bool,
    option: bool,
    lang: Lang,
    generation: u64,
    shown: bool,
    // Card recognized on screen outside a match; `instance_id` is zero.
    seen: Option<CardRef>,
    // Arrival of an empty hover and the card it keeps until `PAUSE` ends.
    blank: Option<(Instant, CardRef)>,
}

impl Hold {
    pub fn new(lang: Lang) -> Self {
        Self {
            game: Game::default(),
            snapshot: Snapshot::default(),
            focus: false,
            option: false,
            lang,
            generation: 0,
            shown: false,
            seen: None,
            blank: None,
        }
    }

    pub fn event(&mut self, event: Event) -> Vec<Command> {
        self.event_at(event, Instant::now())
    }

    pub fn event_at(&mut self, event: Event, at: Instant) -> Vec<Command> {
        self.feed(event, at, true)
    }

    fn feed(&mut self, event: Event, at: Instant, log: bool) -> Vec<Command> {
        if !self.focus {
            // Hover events arriving while Arena is in the background are dropped.
            if !matches!(event, Event::Hover(_)) {
                self.game.apply(event);
            }
            return vec![];
        }
        let empty = event == Event::Hover(None);
        let before = self.ticket();
        let snapshot = match event {
            Event::Hover(id) if !log => self.game.cell(id),
            event => self.game.apply(event),
        };
        if snapshot.active {
            self.seen = None;
        }
        let since = self.blank.take().map(|(since, _)| since);
        // The kept card is dropped at once by a new card, a new match or its own removal.
        let held = before.as_ref().map(|ticket| ticket.card.clone());
        self.blank = since.or(empty.then_some(at)).zip(held).filter(|(_, card)| {
            snapshot.card.is_none()
                && snapshot.session == self.snapshot.session
                && self.game.card(card.instance_id).as_ref() == Some(card)
        });
        self.snapshot = snapshot;
        self.change(before)
    }

    // The draft and the mulligan have no hover in the log: the overlay reports the pack index or
    // the hand card's instance under the cursor, and only a change goes through the hover path,
    // with its pause and focus rules.
    pub fn cell(&mut self, cell: Option<u64>, at: Instant) -> Vec<Command> {
        let current = self.snapshot.card.as_ref().map(|card| card.instance_id);
        if (self.game.pack().is_empty() && self.game.fan().is_none()) || current == cell {
            return vec![];
        }
        self.feed(Event::Hover(cell), at, false)
    }

    pub fn pack(&self) -> &[u64] {
        self.game.pack()
    }

    pub fn fan(&self) -> Option<(Fan, Vec<CardRef>)> {
        self.game.fan()
    }

    pub fn mulligan(&self) -> bool {
        self.game.mulligan()
    }

    pub fn folded(&self) -> bool {
        self.game.folded()
    }

    fn screen_only(&self) -> bool {
        !self.game.is_active() && self.game.pack().is_empty()
    }

    // No match and no draft pack: a screen outside the game may be read.
    pub fn screen_free(&self) -> bool {
        self.screen_only()
    }

    pub fn note(&mut self) -> Option<&'static str> {
        self.game.note()
    }

    pub fn update(&mut self, input: Input) -> Vec<Command> {
        let before = self.ticket();
        match input {
            Input::Focus(focus) => {
                if self.focus && !focus {
                    // A fresh hover is required after focus returns, even for the same card.
                    self.game.blur();
                    self.snapshot = Snapshot::default();
                    self.seen = None;
                }
                self.focus = focus;
            }
            Input::Option(option) => self.option = option,
            Input::Lang(lang) => self.lang = lang,
            Input::Seen(card) => self.seen = card.filter(|_| self.screen_only()),
            Input::Click(toggle) => {
                if self.game.click(toggle) {
                    self.snapshot.card = None;
                    self.blank = None;
                }
            }
            Input::Tick(at) => {
                if !self
                    .blank
                    .as_ref()
                    .is_some_and(|(since, _)| at.saturating_duration_since(*since) >= PAUSE)
                {
                    return vec![];
                }
                self.blank = None;
            }
            Input::Reply { ticket, text } => {
                if before.as_ref() != Some(&ticket) {
                    return vec![];
                }
                return match text {
                    Some(text) => {
                        self.shown = true;
                        vec![Command::Show(text)]
                    }
                    None if std::mem::take(&mut self.shown) => vec![Command::Hide],
                    None => vec![],
                };
            }
        }
        self.change(before)
    }

    fn change(&mut self, before: Option<Ticket>) -> Vec<Command> {
        let next = self.ticket();
        if next.is_none() {
            self.blank = None;
        }
        if before == next {
            return vec![];
        }
        self.generation += 1;
        let mut commands = Vec::new();
        // Another card in the same match replaces the shown text when its own text arrives.
        let replace = before
            .zip(next.as_ref())
            .is_some_and(|(before, next)| before.session == next.session);
        if self.shown && !replace {
            commands.push(Command::Hide);
            self.shown = false;
        }
        if let Some(mut ticket) = next {
            ticket.generation = self.generation;
            commands.push(Command::Lookup(ticket));
        }
        commands
    }

    fn ticket(&self) -> Option<Ticket> {
        if !self.option {
            return None;
        }
        let card = if self.screen_only() {
            self.seen.clone()?
        } else {
            if !self.snapshot.active {
                return None;
            }
            // The casting card comes last, so a card kept through the pause does not flicker to it.
            (self.snapshot.card.clone())
                .or_else(|| self.blank.as_ref().map(|(_, card)| card.clone()))
                .or_else(|| self.game.casting())?
        };
        Some(Ticket {
            session: self.snapshot.session,
            generation: self.generation,
            card,
            lang: self.lang,
        })
    }
}
