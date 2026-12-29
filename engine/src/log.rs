use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Full(Value, Option<u64>),
    Diff(Value),
    Hover(Option<u64>),
    // Bot draft pack as grpIds in log order; empty when no pick is pending or the draft scene is left.
    Pack(Vec<u64>),
    // Mulligan screen requested; follows the game state of the same record.
    Mulligan(Fan),
    // Cost or mode choice for the card being cast (Spree, kicker); follows the game state too.
    Casting(u64),
    // Cards with several actions to choose from; follows the game state too.
    Choices(Vec<u64>),
    // Screen name from the login line, without the `#` tag.
    Login(String),
    // Account id and screen name from a match connection.
    Account(String, String),
    End,
    Reset,
}

// Mulligan screens: choosing to keep the hand and returning cards after a London mulligan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fan {
    Keep,
    Return,
}

// Account of the current session, kept only in memory. A login maps the screen name to an id seen
// at an earlier match connection, since the log names the id only when a match connects.
#[derive(Default)]
pub struct Accounts {
    known: HashMap<String, String>,
    pub current: Option<String>,
}

impl Accounts {
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::Login(name) => self.current = self.known.get(name).cloned(),
            Event::Account(id, name) => {
                self.known.insert(name.clone(), id.clone());
                self.current = Some(id.clone());
            }
            _ => (),
        }
    }
}

#[derive(Default)]
pub struct Decoder {
    record: Vec<u8>,
    line: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut out = vec![];
        for chunk in bytes.split_inclusive(|&b| b == b'\n') {
            self.line.extend_from_slice(chunk);
            if !chunk.ends_with(b"\n") {
                continue;
            }
            if self.record.is_empty()
                && let Some(event) = line_event(&self.line)
            {
                out.push(event);
                self.line.clear();
                continue;
            }
            // Unity emits each envelope starting at column zero, nested lines indented.
            if !self.record.is_empty() && self.line.starts_with(b"{") {
                self.invalidate(&mut out);
            }
            if self.line.starts_with(b"{") || !self.record.is_empty() {
                self.record.extend_from_slice(&self.line);
                if self.line.iter().rev().find(|c| !c.is_ascii_whitespace()) == Some(&b'}') {
                    match serde_json::from_slice::<Value>(&self.record) {
                        Ok(v) => {
                            decode(v, &mut out);
                            self.record.clear();
                        }
                        Err(e) if e.is_eof() => (),
                        Err(_) => self.invalidate(&mut out),
                    }
                }
            }
            self.line.clear();
        }
        out
    }
    fn invalidate(&mut self, out: &mut Vec<Event>) {
        if self
            .record
            .windows(9)
            .any(|s| s == b"gameState" || s == b"greToClie")
        {
            out.push(Event::Reset)
        } else if self.record.windows(7).any(|s| s == b"onHover") {
            out.push(Event::Hover(None))
        }
        self.record.clear();
    }
}

// Single-line records that do not start with JSON.
fn line_event(line: &[u8]) -> Option<Event> {
    let line = std::str::from_utf8(line).ok()?.trim_end();
    if let Some(name) =
        line.strip_prefix("[Accounts - Login] Logged in successfully. Display Name: ")
    {
        let name = name.rsplit_once('#').map_or(name, |(name, _)| name);
        return Some(Event::Login(name.to_owned()));
    }
    let line = line.strip_prefix("[UnityCrossThreadLogger]")?;
    if let Some(scene) = line.strip_prefix("Client.SceneChange ") {
        let scene: Value = serde_json::from_str(scene).ok()?;
        return (scene["toSceneName"] != "Draft").then(|| Event::Pack(vec![]));
    }
    // The pick request is written on the click; the next pack arrives in the answer later.
    line.starts_with("==> BotDraftDraftPick")
        .then(|| Event::Pack(vec![]))
}

fn pack(payload: &Value) -> Vec<u64> {
    if payload["DraftStatus"] != "PickNext" {
        return vec![];
    }
    payload["DraftPack"]
        .as_array()
        .and_then(|ids| ids.iter().map(|id| id.as_str()?.parse().ok()).collect())
        .unwrap_or_default()
}

fn choices(request: &Value) -> Vec<u64> {
    let mut counts = HashMap::new();
    for action in request["actions"].as_array().into_iter().flatten() {
        if let Some(id) = action["instanceId"].as_u64() {
            *counts.entry(id).or_insert(0) += 1;
        }
    }
    counts.retain(|_, count| *count > 1);
    counts.into_keys().collect()
}

fn decode(mut v: Value, out: &mut Vec<Event>) {
    // BotDraftDraftStatus and BotDraftDraftPick answer with the draft state as nested JSON.
    if v["CurrentModule"] == "BotDraft"
        && let Some(payload) = v["Payload"].as_str()
        && let Ok(payload) = serde_json::from_str::<Value>(payload)
    {
        out.push(Event::Pack(pack(&payload)));
    }
    let auth = &v["authenticateResponse"];
    if let (Some(id), Some(name)) = (auth["clientId"].as_str(), auth["screenName"].as_str()) {
        out.push(Event::Account(id.to_owned(), name.to_owned()));
    }
    let p = &v["payload"];
    if p["type"] == "ClientMessageType_UIMessage"
        && let Some(h) = p["uiMessage"].get("onHover")
    {
        out.push(Event::Hover(h["objectId"].as_u64()));
    }
    if let Some(messages) = v
        .pointer_mut("/greToClientEvent/greToClientMessages")
        .and_then(Value::as_array_mut)
    {
        let mut screen = None;
        for m in messages {
            match m["type"].as_str() {
                Some("GREMessageType_MulliganReq") => screen = Some(Event::Mulligan(Fan::Keep)),
                // Scry and other choices use GroupReq with another context.
                Some("GREMessageType_GroupReq")
                    if m["groupReq"]["context"] == "GroupingContext_LondonMulligan" =>
                {
                    screen = Some(Event::Mulligan(Fan::Return))
                }
                Some("GREMessageType_CastingTimeOptionsReq") => {
                    screen = m["castingTimeOptionsReq"]["castingTimeOptionReq"][0]["affectedId"]
                        .as_u64()
                        .map(Event::Casting)
                }
                Some("GREMessageType_ActionsAvailableReq") => {
                    screen = Some(Event::Choices(choices(&m["actionsAvailableReq"])))
                }
                _ => (),
            }
            let seat = m["systemSeatIds"][0].as_u64();
            let Some(state) = m.get_mut("gameStateMessage") else {
                continue;
            };
            let end = state["gameInfo"]["stage"] == "GameStage_GameOver"
                || state["gameInfo"]["matchState"] == "MatchState_MatchComplete";
            out.push(match state["type"].as_str() {
                Some("GameStateType_Full") => Event::Full(state.take(), seat),
                Some("GameStateType_Diff") => Event::Diff(state.take()),
                _ => Event::Reset,
            });
            if end {
                out.push(Event::End)
            }
        }
        out.extend(screen);
    }
}
