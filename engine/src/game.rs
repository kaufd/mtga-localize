use crate::{CardRef, Event, Snapshot};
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
    objects: HashMap<u64, Value>,
    zones: HashMap<u64, Value>,
}

impl Game {
    pub fn apply(&mut self, event: Event) -> Snapshot {
        match event {
            Event::Full(state, seat) => {
                *self = Self {
                    session: self.session + 1,
                    active: true,
                    seat,
                    ..Self::default()
                };
                self.update(state);
            }
            Event::Diff(state) if self.active => self.update(state),
            Event::Hover(id) if self.active => {
                self.hover = id.filter(|key| self.objects.contains_key(key))
            }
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

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn pack(&self) -> &[u64] {
        &self.pack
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
        if obj["type"] != "GameObjectType_Card" {
            return None;
        }
        let zone = self.zones.get(&obj["zoneId"].as_u64()?)?;
        match zone["type"].as_str()? {
            "ZoneType_Hand" if self.seat.is_some() && self.seat == zone["ownerSeatId"].as_u64() => {
                ()
            }
            "ZoneType_Battlefield" | "ZoneType_Graveyard" | "ZoneType_Stack"
                if obj["visibility"] == "Visibility_Public" =>
            {
                ()
            }
            _ => return None,
        }
        let grp_id = obj["grpId"].as_u64().filter(|&v| v != 0)?;
        Some(CardRef {
            instance_id: id,
            grp_id,
        })
    }
}
