use crate::{CardRef, Event, Fan, Snapshot};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub struct Game {
    session: u64,
    active: bool,
    seat: Option<u64>,
    hover: Option<u64>,
    // Bot draft pack in Arena's display order; the hover is then an index into it.
    pack: Vec<u64>,
    // Open mulligan screen; the overlay then reports the hand card under the cursor as a hover.
    fan: Option<Fan>,
    // Mulligan screen folded by View Battlefield or by a log hover, with the hand it showed; View
    // Browser unfolds it. A plain click keeps the screen here without a known view.
    folded: Option<(Fan, Vec<CardRef>)>,
    // Screen remembered by a plain click, with the hand it showed, while its view is unknown.
    // While set, a log hover fills `folded`, any click leaves it, and a state diff drops both.
    unknown: Option<(Fan, Vec<CardRef>)>,
    // Card on the stack whose cost or mode choice is open. That screen writes no hovered id, so
    // this card is shown when nothing else is, until the next game state.
    casting: Option<u64>,
    // Cards with several actions, and the one clicked: Arena then asks which action to take without
    // a log record or hovered ids. Kept like `casting`, but any hover with an id or a click drops it.
    choices: Vec<u64>,
    choice: Option<u64>,
    // For the diagnostics output only: the last hovered card, a click that kept no card and has
    // no hover after it yet, and the last step of the choice (`note`).
    last: Option<u64>,
    clicked: bool,
    note: Option<&'static str>,
    objects: HashMap<u64, Value>,
    zones: HashMap<u64, Value>,
}

impl Game {
    pub fn apply(&mut self, event: Event) -> Snapshot {
        self.apply_event(event, true)
    }

    // Hover computed from geometry, not read from the log: it never folds an open or unknown screen.
    pub fn cell(&mut self, cell: Option<u64>) -> Snapshot {
        self.apply_event(Event::Hover(cell), false)
    }

    fn apply_event(&mut self, event: Event, log: bool) -> Snapshot {
        match event {
            Event::Full(state, seat) => {
                let note = self.choice.map(|_| "choice dropped: state");
                *self = Self {
                    session: self.session + 1,
                    active: true,
                    seat,
                    note,
                    ..Self::default()
                };
                self.update(state);
            }
            Event::Diff(state) if self.active => {
                if self.choice.take().is_some() {
                    self.note = Some("choice dropped: state");
                }
                self.casting = None;
                self.choices.clear();
                // A card hovered or clicked before this state says nothing of its new actions.
                self.last = None;
                self.clicked = false;
                // A doubtful click may have answered Keep or Mulligan.
                if self.unknown.take().is_some() {
                    self.folded = None;
                }
                self.update(state)
            }
            Event::Hover(id) if self.active => {
                if let Some(id) = id {
                    self.note = match self.choice.take() {
                        Some(choice) if choice == id => Some("choice dropped: same card"),
                        Some(_) => Some("choice dropped: other card"),
                        // The hover may have reached the overlay after the click on this card.
                        None if self.clicked && self.choices.contains(&id) => {
                            Some("choice missed: hover after click")
                        }
                        None => None,
                    };
                    self.last = Some(id);
                }
                self.clicked = false;
                self.hover = id.filter(|key| self.objects.contains_key(key));
                if log
                    && let Some(id) = id
                    && self.own_hand_card(id)
                {
                    if let Some(fan) = self.fan.take() {
                        self.folded = Some((fan, self.hand().unwrap_or_default()));
                        self.unknown = None;
                    } else if self.folded.is_none() {
                        self.folded = self.unknown.clone();
                    }
                }
            }
            Event::Mulligan(fan) if self.active => {
                self.fan = Some(fan);
                self.folded = None;
                self.unknown = None;
            }
            Event::Casting(id) if self.active => {
                self.casting = Some(id).filter(|id| {
                    self.objects
                        .get(id)
                        .and_then(|obj| self.zone_of(obj))
                        .is_some_and(|zone| zone["type"] == "ZoneType_Stack")
                })
            }
            Event::Choices(ids) if self.active => self.choices = ids,
            Event::Hover(id) if !self.pack.is_empty() => {
                self.hover = id.filter(|&index| index < self.pack.len() as u64)
            }
            // A new pack ends the match and replaces the previous pack, keeping no hover.
            Event::Pack(pack) if !pack.is_empty() || !self.pack.is_empty() => {
                *self = Self {
                    session: self.session + 1,
                    pack,
                    ..Self::default()
                }
            }
            Event::End | Event::Reset => {
                *self = Self {
                    session: self.session + 1,
                    ..Self::default()
                }
            }
            _ => (),
        }
        Snapshot {
            session: self.session,
            active: self.active || !self.pack.is_empty(),
            card: self.hover.and_then(|id| self.card(id)),
        }
    }

    pub fn casting(&self) -> Option<CardRef> {
        self.casting.or(self.choice).and_then(|id| self.card(id))
    }

    // Focus lost: the hover, and what the diagnostics knew of it, are stale.
    pub fn blur(&mut self) {
        self.hover = None;
        self.last = None;
        self.clicked = false;
    }

    // Last step of the choice since the previous call, for the diagnostics output.
    pub fn note(&mut self) -> Option<&'static str> {
        self.note.take()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn pack(&self) -> &[u64] {
        &self.pack
    }

    // The seven cards of the own hand in zone order while a mulligan screen is open.
    pub fn fan(&self) -> Option<(Fan, Vec<CardRef>)> {
        Some((self.fan?, self.hand()?))
    }

    // A mulligan screen is open, folded or of unknown view: a press may land on View Battlefield
    // or View Browser.
    pub fn mulligan(&self) -> bool {
        self.fan.is_some() || self.folded.is_some() || self.unknown.is_some()
    }

    // A mulligan screen is known to be folded.
    pub fn folded(&self) -> bool {
        self.folded.is_some()
    }

    fn own_hand_card(&self, id: u64) -> bool {
        self.zones.values().any(|zone| {
            self.own_hand(zone)
                && zone["objectInstanceIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|v| v.as_u64() == Some(id)))
        })
    }

    fn hand(&self) -> Option<Vec<CardRef>> {
        let hand = self.zones.values().find(|zone| self.own_hand(zone))?;
        let cards: Vec<CardRef> = hand["objectInstanceIds"]
            .as_array()?
            .iter()
            .map(|id| self.card(id.as_u64()?))
            .collect::<Option<_>>()?;
        (cards.len() == 7).then_some(cards)
    }

    // Left click: opens the action choice of the card under the cursor and updates the mulligan
    // screen. `toggle` is a confirmed press on View Battlefield or View Browser: it folds an open
    // screen and unfolds one folded over the same hand. Any other click keeps the screen, or an
    // open or folded one, in the unknown view, which no click unfolds and a log hover fills as
    // folded. Returns whether a mulligan screen changed: the hover then goes.
    pub fn click(&mut self, toggle: bool) -> bool {
        let bound = self.hover.filter(|id| self.choices.contains(id));
        // Taken, so only the first click after that hover reports it.
        let last = self.last.take();
        self.note = if bound.is_some() {
            Some("choice bound")
        } else if self.choice.is_some() {
            Some("choice dropped: click")
        } else if last.is_some_and(|id| self.choices.contains(&id)) {
            // The card with several actions was hovered last, but an empty hover came first.
            Some("choice missed: empty hover first")
        } else {
            None
        };
        self.clicked = bound.is_none();
        self.choice = bound;
        let open = self.fan.take();
        let folded = self.folded.take();
        let unknown = self.unknown.take();
        if let Some(fan) = open {
            let hand = self.hand().unwrap_or_default();
            if toggle {
                self.folded = Some((fan, hand));
            } else {
                self.unknown = Some((fan, hand));
            }
            self.hover = None;
            return true;
        }
        if let Some((fan, hand)) = folded {
            if toggle && self.hand().as_ref() == Some(&hand) {
                self.fan = Some(fan);
            } else if !toggle {
                self.unknown = Some((fan, hand));
            }
            // A confirmed toggle over another hand forgets the screen as before.
            self.hover = None;
            return true;
        }
        if unknown.is_some() {
            self.unknown = unknown;
            self.hover = None;
            return true;
        }
        false
    }

    // Closes the mulligan screen together with the hover it reported, and forgets a folded one.
    fn close_fan(&mut self) -> bool {
        self.folded = None;
        self.unknown = None;
        let open = self.fan.take().is_some();
        if open {
            self.hover = None;
        }
        open
    }

    fn own_hand(&self, zone: &Value) -> bool {
        zone["type"] == "ZoneType_Hand"
            && self.seat.is_some()
            && zone["ownerSeatId"].as_u64() == self.seat
    }

    fn zone_of(&self, obj: &Value) -> Option<&Value> {
        self.zones.get(&obj["zoneId"].as_u64()?)
    }

    pub fn object_type(&self, id: u64) -> Option<&str> {
        self.objects.get(&id)?["type"].as_str()
    }

    fn update(&mut self, mut state: Value) {
        for (name, key, index) in [
            ("gameObjects", "instanceId", &mut self.objects),
            ("zones", "zoneId", &mut self.zones),
        ] {
            if let Value::Array(rows) = state[name].take() {
                for row in rows {
                    if let Some(id) = row[key].as_u64()
                        && let Value::Object(fields) = row
                    {
                        let entry = index
                            .entry(id)
                            .or_insert_with(|| Value::Object(Default::default()));
                        entry.as_object_mut().unwrap().extend(fields);
                    }
                }
            }
        }
        if state["gameInfo"]["stage"] == "GameStage_Play" {
            self.close_fan();
        }
        if let Some(ids) = state["diffDeletedInstanceIds"].as_array() {
            for id in ids.iter().filter_map(Value::as_u64) {
                self.objects.remove(&id);
                if self.hover == Some(id) {
                    self.hover = None;
                }
            }
        }
    }

    pub fn card(&self, id: u64) -> Option<CardRef> {
        if !self.pack.is_empty() {
            let grp_id = *self.pack.get(usize::try_from(id).ok()?)?;
            return Some(CardRef {
                instance_id: id,
                grp_id,
            });
        }
        let obj = self.objects.get(&id)?;
        let public = obj["visibility"] == "Visibility_Public";
        let grp_id = match obj["type"].as_str()? {
            "GameObjectType_Card" | "GameObjectType_Token" => {
                let zone = self.zone_of(obj)?;
                let token = obj["type"] == "GameObjectType_Token";
                match zone["type"].as_str()? {
                    "ZoneType_Hand" if public || (!token && self.own_hand(zone)) => (),
                    "ZoneType_Battlefield"
                    | "ZoneType_Graveyard"
                    | "ZoneType_Stack"
                    | "ZoneType_Exile"
                    | "ZoneType_Command"
                        if public => {}
                    _ => return None,
                }
                obj["grpId"].as_u64().filter(|&v| v != 0)?
            }
            "GameObjectType_RevealedCard" if public => obj["grpId"].as_u64().filter(|&v| v != 0)?,
            "GameObjectType_Ability" if public => {
                let zone = self.zone_of(obj)?;
                if !matches!(
                    zone["type"].as_str()?,
                    "ZoneType_Stack" | "ZoneType_Pending"
                ) {
                    return None;
                }
                // Ability grpIds use a separate numbering that can collide with card grpIds.
                obj["objectSourceGrpId"].as_u64().filter(|&v| v != 0)?
            }
            _ => return None,
        };
        Some(CardRef {
            instance_id: id,
            grp_id,
        })
    }
}
