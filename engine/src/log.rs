use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Full(Value, Option<u64>),
    Diff(Value),
    Hover(Option<u64>),
    End,
    Reset,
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

fn decode(mut v: Value, out: &mut Vec<Event>) {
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
        for m in messages {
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
    }
}
