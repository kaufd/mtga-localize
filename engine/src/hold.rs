use crate::{CardRef, Event, Game, Lang, Snapshot, Text};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub session: u64,
    pub generation: u64,
    pub card: CardRef,
    pub lang: Lang,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Hide,
    Lookup(Ticket),
    Show(Text),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Snapshot(Snapshot),
    Focus(bool),
    Option(bool),
    Lang(Lang),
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
        }
    }

    // Hover events arriving while Arena is in the background are dropped.
    pub fn event(&mut self, event: Event) -> Vec<Command> {
        if !self.focus && matches!(event, Event::Hover(_)) {
            return vec![];
        }
        let snapshot = self.game.apply(event);
        self.update(Input::Snapshot(snapshot))
    }

    pub fn update(&mut self, input: Input) -> Vec<Command> {
        let before = self.ticket();
        match input {
            Input::Snapshot(snapshot) if self.focus => self.snapshot = snapshot,
            Input::Snapshot(_) => return vec![],
            Input::Focus(focus) => {
                if self.focus && !focus {
                    // A fresh hover is required after focus returns, even for the same card.
                    self.game.apply(Event::Hover(None));
                    self.snapshot = Snapshot::default()
                }
                self.focus = focus;
            }
            Input::Option(option) => self.option = option,
            Input::Lang(lang) => self.lang = lang,
            Input::Reply { ticket, text } => {
                if before.as_ref() == Some(&ticket)
                    && let Some(text) = text
                {
                    self.shown = true;
                    return vec![Command::Show(text)];
                }
                return vec![];
            }
        }
        let next = self.ticket();
        if before == next {
            return vec![];
        }
        self.generation += 1;
        let mut commands = Vec::new();
        if self.shown {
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
        if !self.option || !self.snapshot.active {
            return None;
        }
        Some(Ticket {
            session: self.snapshot.session,
            generation: self.generation,
            card: self.snapshot.card.clone()?,
            lang: self.lang,
        })
    }
}
