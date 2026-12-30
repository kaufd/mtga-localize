use crate::{Point, Rect, Sample};
use catalog::RecognitionName;
use engine::CardRef;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const STILL: Duration = Duration::from_millis(80);
const STILL_DRIFT: f64 = 3.0;
const RETRY: Duration = Duration::from_millis(300);
const RETRIES: u8 = 6;
const INTERVAL: Duration = Duration::from_millis(150);
const STEADY: Duration = Duration::from_millis(400);
const LEAVE_HOLD: Duration = Duration::from_millis(400);
const STATE_LIMIT: u16 = 200;
const TYPE_WORDS: &[&str] = &[
    "legendary",
    "basic",
    "snow",
    "kindred",
    "creature",
    "instant",
    "sorcery",
    "artifact",
    "enchantment",
    "land",
    "planeswalker",
    "battle",
    "token",
];
const D_MIN: f64 = 0.145;
const D_MAX: f64 = 0.31;
const LEFT_MIN: f64 = -0.01;
const LEFT_MAX: f64 = 0.025;
const TITLE_HEIGHT: f64 = 0.011;
const TYPE_HEIGHT: f64 = 0.0073;
const LABEL_GAP: f64 = 0.06;
const SAME_HEIGHT: f64 = 0.01;
const CARD_CENTER: f64 = 0.10;
const CENTER_TOLERANCE: f64 = 0.015;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub card: CardRef,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub id: i64,
    pub frame: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenError {
    NoWindow,
    CaptureFailed,
    NoPermission,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub window: Window,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenPath {
    Crop,
    Crop2,
    Full,
}

impl ScreenPath {
    pub fn label(self) -> &'static str {
        match self {
            Self::Crop => "crop",
            Self::Crop2 => "crop 2",
            Self::Full => "full",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub result: Result<Option<Found>, ScreenError>,
    pub capture_ms: u32,
    pub read_ms: u32,
    pub path: Option<ScreenPath>,
}

#[derive(Default)]
pub struct Actions {
    pub seen: Option<Option<CardRef>>,
    pub request: Option<Request>,
    pub diagnostics: Vec<String>,
}

fn play_width(window: Rect) -> f64 {
    window.width.min(window.height * 16. / 9.)
}

fn base_norm(s: &str) -> String {
    let apostrophes = [
        '\u{2019}', '\u{2018}', '`', '\u{00B4}', '\u{02BC}', '\u{02B9}', '\u{2032}',
    ];
    let hyphens = [
        '\u{2010}', '\u{2011}', '\u{2012}', '\u{2013}', '\u{2014}', '\u{2212}', '\u{FE63}',
        '\u{FF0D}',
    ];
    let mut out = String::new();
    for ch in s.to_lowercase().chars() {
        if apostrophes.contains(&ch) {
            out.push('\'');
        } else if hyphens.contains(&ch) {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn title_key(s: &str) -> String {
    let mut t = base_norm(s);
    if let Some(index) = t.find(|c: char| c.is_alphanumeric()) {
        t = t[index..].trim_start().to_owned();
    } else {
        return String::new();
    }
    for count in ["1x", "2x", "3x", "4x"] {
        if let Some(rest) = t.strip_prefix(count)
            && (rest.is_empty() || !rest.starts_with(|c: char| c.is_alphanumeric()))
        {
            t = rest.trim_start().to_owned();
            break;
        }
    }
    t.chars()
        .map(|c| {
            if matches!(c, 'i' | 'l' | '1' | '|') {
                'i'
            } else {
                c
            }
        })
        .collect()
}

fn type_norm(s: &str) -> String {
    base_norm(s)
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_owned()
}

fn first_word(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or("")
}

fn type_word_allowed(word: &str) -> bool {
    TYPE_WORDS.contains(&word)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut next = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            next[j + 1] = (row[j + 1] + 1)
                .min(next[j] + 1)
                .min(row[j] + usize::from(ca != *cb));
        }
        row = next;
    }
    row[b.len()]
}

fn type_word_missing_first(word: &str) -> bool {
    TYPE_WORDS.iter().any(|allowed| {
        let mut chars = allowed.chars();
        chars.next();
        chars.as_str() == word
    })
}

fn is_type_line(normalized: &str) -> bool {
    let word = first_word(normalized);
    type_word_allowed(word) || type_word_missing_first(word)
}

fn title_matches_exact(text: &str, name: &str) -> bool {
    let normalize = |value: &str| {
        let normalized = base_norm(value);
        if let Some(index) = normalized.find(|c: char| c.is_alphanumeric()) {
            normalized[index..].trim_start().to_owned()
        } else {
            String::new()
        }
    };
    normalize(text) == normalize(name)
}

fn remainder_has_long_word(s: &str) -> bool {
    let mut run = 0;
    for ch in s.chars() {
        if ch.is_alphabetic() {
            run += 1;
            if run >= 3 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

// Normalized catalog table, built once per worker from catalog recognition names.
pub struct Catalog {
    // None marks a key shared by different catalog names: matching it must stay silent.
    keys: HashMap<String, Option<Vec<RecognitionName>>>,
    // Full source-form names of at least 10 characters, for a mana cost stuck to the title.
    long_names: HashMap<String, Option<Vec<RecognitionName>>>,
}

impl Catalog {
    pub fn new(names: Vec<RecognitionName>) -> Self {
        let mut grouped: HashMap<String, Vec<RecognitionName>> = HashMap::new();
        let mut long_grouped: HashMap<String, Vec<RecognitionName>> = HashMap::new();
        for name in names {
            let key = title_key(&name.name);
            if !key.is_empty() {
                grouped.entry(key).or_default().push(name.clone());
            }
            if name.name.chars().count() >= 10 {
                long_grouped
                    .entry(base_norm(&name.name))
                    .or_default()
                    .push(name);
            }
        }
        let mut keys = HashMap::new();
        for (key, entries) in grouped {
            let distinct: HashSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
            if distinct.len() == 1 {
                keys.insert(key, Some(entries));
            } else {
                keys.insert(key, None);
            }
        }
        let mut long_names = HashMap::new();
        for (key, entries) in long_grouped {
            let distinct: HashSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
            if distinct.len() == 1 {
                long_names.insert(key, Some(entries));
            } else {
                long_names.insert(key, None);
            }
        }
        Self { keys, long_names }
    }

    fn match_attached_cost(&self, text: &str) -> Option<&[RecognitionName]> {
        let normalized = base_norm(text);
        let index = normalized.find(|c: char| c.is_alphanumeric())?;
        let source = normalized[index..].trim_start();
        let mut best: Option<(usize, Option<&[RecognitionName]>)> = None;
        for (name, entries) in &self.long_names {
            let Some(tail) = source.strip_prefix(name.as_str()) else {
                continue;
            };
            if tail.is_empty()
                || tail.chars().count() > 6
                || tail.starts_with(|c: char| c.is_whitespace())
                || remainder_has_long_word(tail)
            {
                continue;
            }
            let length = name.chars().count();
            if best.as_ref().is_none_or(|(old, _)| length > *old) {
                best = Some((length, entries.as_deref()));
            }
        }
        best.and_then(|(_, entries)| entries)
    }

    fn match_key(&self, key: &str) -> Option<Option<&[RecognitionName]>> {
        let chars: Vec<char> = key.chars().collect();
        for end in (1..=chars.len()).rev() {
            let prefix: String = chars[..end].iter().collect();
            let Some(entry) = self.keys.get(&prefix) else {
                continue;
            };
            if end < chars.len() {
                let prev = chars[end - 1];
                let next = chars[end];
                if prev.is_alphanumeric() && next.is_alphabetic() {
                    continue;
                }
                let rest: String = chars[end..].iter().collect();
                if remainder_has_long_word(&rest) {
                    continue;
                }
            }
            return Some(entry.as_deref());
        }
        None
    }

    fn match_line(&self, text: &str) -> Option<&[RecognitionName]> {
        let key = title_key(text);
        if key.is_empty() {
            return None;
        }
        if let Some(entry) = self.match_key(&key) {
            return entry;
        }
        if let Some(entry) = self.match_attached_cost(text) {
            return Some(entry);
        }
        // A stray one- or two-letter token before the title, as OCR sometimes reads from the frame.
        if let Some((first, rest)) = key.split_once(' ')
            && first.chars().count() <= 2
            && !rest.is_empty()
            && let Some(entry) = self.match_key(rest)
        {
            return entry;
        }
        None
    }
}

fn center(rect: Rect) -> Point {
    Point {
        x: rect.x + rect.width / 2.,
        y: rect.y + rect.height / 2.,
    }
}

fn within(rect: Rect, point: Point) -> bool {
    point.x >= rect.x && point.x <= rect.right() && point.y >= rect.y && point.y <= rect.bottom()
}

fn type_matches(catalog_type: &str, ocr_type: &str) -> bool {
    let expected = type_norm(catalog_type);
    if ocr_type == expected {
        return true;
    }
    let Some(rest) = ocr_type.strip_prefix(&expected) else {
        return false;
    };
    !rest.starts_with(|c: char| c.is_alphanumeric()) && !remainder_has_long_word(rest)
}

fn type_matches_missing_first(catalog_type: &str, ocr_type: &str) -> bool {
    let expected = type_norm(catalog_type);
    let mut chars = expected.chars();
    chars.next();
    let rest = chars.as_str();
    !rest.is_empty() && ocr_type == rest
}

fn select_version<'a>(
    entries: &'a [RecognitionName],
    ocr_type: &str,
    exact_title: bool,
) -> Option<&'a RecognitionName> {
    if let Some(entry) = entries
        .iter()
        .find(|e| type_matches(&e.type_line, ocr_type))
    {
        return Some(entry);
    }
    if !exact_title {
        return None;
    }
    let mut missing = entries
        .iter()
        .filter(|e| type_matches_missing_first(&e.type_line, ocr_type));
    let first = missing.next()?;
    if missing.next().is_some() {
        return None;
    }
    Some(first)
}

fn card_ref(entry: &RecognitionName) -> CardRef {
    CardRef {
        instance_id: 0,
        grp_id: entry.grp_id,
    }
}

fn is_link_label(text: &str) -> bool {
    matches!(
        base_norm(text).trim_matches(|c: char| !c.is_alphanumeric()),
        "creates token" | "back side" | "transforms into"
    )
}

// The fast pass looks for large type-like lines with 1-2 letter errors and for linked-card labels
// before the accurate crop read.
pub fn probable_type_line(window: Rect, line: &Line) -> bool {
    let width = play_width(window);
    if line.rect.height < TYPE_HEIGHT * width {
        return false;
    }
    let raw = base_norm(&line.text);
    if raw.contains('.') {
        return false;
    }
    let body = raw.trim_start_matches(|c: char| !c.is_alphanumeric());
    if body.is_empty() {
        return false;
    }
    let tokens: Vec<&str> = body.split(' ').collect();
    let Some(first) = tokens.first() else {
        return false;
    };
    if !first.chars().all(|c| c.is_alphabetic()) {
        return false;
    }
    let close = TYPE_WORDS.iter().any(|word| {
        let allowed = if word.chars().count() >= 8 { 2 } else { 1 };
        edit_distance(first, word) <= allowed
    });
    if !close {
        return false;
    }
    tokens.len() <= 2 || body.contains('-')
}

// Larger type lines first; lines whose heights differ by at most 15 % are taken left to right.
pub fn ordered_type_lines(window: Rect, lines: &[Line]) -> Vec<&Line> {
    let mut candidates: Vec<&Line> = lines
        .iter()
        .filter(|line| probable_type_line(window, line))
        .collect();
    candidates.sort_by(|a, b| {
        b.rect
            .height
            .total_cmp(&a.rect.height)
            .then(a.rect.x.total_cmp(&b.rect.x))
    });
    let mut ordered = Vec::with_capacity(candidates.len());
    let mut start = 0;
    while start < candidates.len() {
        let top = candidates[start].rect.height;
        let mut end = start + 1;
        while end < candidates.len() && candidates[end].rect.height >= top * 0.85 {
            end += 1;
        }
        let mut band = candidates[start..end].to_vec();
        band.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
        ordered.extend(band);
        start = end;
    }
    ordered
}

pub fn fast_label(text: &str) -> Option<&'static str> {
    let normalized = base_norm(text);
    let tokens: Vec<&str> = normalized.split(' ').collect();
    if tokens.len() != 2 {
        return None;
    }
    for (canonical, phrase) in [
        ("creates token", "creates token"),
        ("back side", "back side"),
        ("transforms into", "transforms into"),
    ] {
        let target: Vec<&str> = phrase.split(' ').collect();
        if edit_distance(tokens[0], target[0]) <= 2 && edit_distance(tokens[1], target[1]) <= 2 {
            return Some(canonical);
        }
    }
    None
}

pub fn card_region(window: Rect, type_line: &Line) -> Rect {
    let width = play_width(window);
    let left = (type_line.rect.x - 0.02 * width).max(window.x);
    let right = (type_line.rect.x + 0.23 * width).min(window.right());
    let center_y = center(type_line.rect).y;
    let top = (center_y - (D_MAX + 0.015) * width).max(window.y);
    let bottom = (center_y + 0.02 * width).min(window.bottom());
    Rect::new(left, top, (right - left).max(0.), (bottom - top).max(0.))
}

fn has_link_label(title: &Line, lines: &[Line], play_width: f64) -> bool {
    let title_center = center(title.rect);
    let max_gap = LABEL_GAP * play_width;
    lines.iter().any(|line| {
        if !is_link_label(&line.text) {
            return false;
        }
        let label_center = center(line.rect);
        let gap = title_center.y - label_center.y;
        gap > 0.
            && gap <= max_gap
            && line.rect.x < title.rect.right()
            && title.rect.x < line.rect.right()
    })
}

// Find the enlarged card: a large catalog title with a large matching type line one card-height
// below it. Linked cards under a side/token label never answer; several cards on one height take
// the leftmost.
pub fn find(window: Rect, lines: &[Line], catalog: &Catalog) -> Option<Found> {
    let width = play_width(window);
    let d_min = D_MIN * width;
    let d_max = D_MAX * width;
    let left_min = LEFT_MIN * width;
    let left_max = LEFT_MAX * width;
    let title_min = TITLE_HEIGHT * width;
    let type_min = TYPE_HEIGHT * width;
    let mut found: Vec<(CardRef, Rect)> = Vec::new();
    for title in lines {
        if title.rect.height < title_min || has_link_label(title, lines, width) {
            continue;
        }
        let Some(entries) = catalog.match_line(&title.text) else {
            continue;
        };
        let title_center = center(title.rect);
        let exact_title = entries
            .iter()
            .any(|entry| title_matches_exact(&title.text, &entry.name));
        let mut nearest: Option<(&RecognitionName, f64)> = None;
        for other in lines {
            if std::ptr::eq(title, other) || other.rect.height < type_min {
                continue;
            }
            let ocr_type = type_norm(&other.text);
            if !is_type_line(&ocr_type) {
                continue;
            }
            let left = title.rect.x - other.rect.x;
            let by_left = left >= left_min && left <= left_max;
            let centered = (title_center.x - (other.rect.x + CARD_CENTER * width)).abs()
                <= CENTER_TOLERANCE * width;
            if !by_left && !centered {
                continue;
            }
            let d = center(other.rect).y - title_center.y;
            if d <= 0. {
                continue;
            }
            let Some(entry) = select_version(entries, &ocr_type, exact_title) else {
                continue;
            };
            if nearest.is_none_or(|(_, nearest_d)| d < nearest_d) {
                nearest = Some((entry, d));
            }
        }
        let Some((entry, d)) = nearest else {
            continue;
        };
        if d < d_min || d > d_max {
            continue;
        }
        let card = card_ref(entry);
        if !found.iter().any(|(existing, _)| *existing == card) {
            found.push((card, title.rect));
        }
    }
    match found.len() {
        0 => None,
        1 => Some(Found {
            card: found.remove(0).0,
        }),
        _ => {
            let min_y = found
                .iter()
                .map(|(_, rect)| center(*rect).y)
                .fold(f64::INFINITY, f64::min);
            let max_y = found
                .iter()
                .map(|(_, rect)| center(*rect).y)
                .fold(f64::NEG_INFINITY, f64::max);
            if max_y - min_y > SAME_HEIGHT * width {
                return None;
            }
            let (card, _) = found
                .into_iter()
                .min_by(|(_, a), (_, b)| a.x.total_cmp(&b.x))?;
            Some(Found { card })
        }
    }
}

struct Pending {
    point: Point,
    clicks: u32,
    scrolls: u32,
    still_ms: u64,
    steady: bool,
    stale: bool,
}

struct Candidate {
    point: Point,
    card: CardRef,
}

struct Shown {
    card: CardRef,
    point: Point,
    left_at: Option<Instant>,
}

#[derive(Default)]
struct Retry {
    count: u8,
    at: Option<Instant>,
    cursor: Option<Point>,
    blocked: Option<Point>,
}

impl Retry {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn schedule(&mut self, now: Instant, cursor: Point) {
        if self.count < RETRIES {
            self.count += 1;
            self.at = Some(now + RETRY);
            self.cursor = Some(cursor);
        } else {
            self.count = 0;
            self.at = None;
            self.cursor = None;
            self.blocked = Some(cursor);
        }
    }
}

#[derive(Default)]
pub struct ScreenState {
    previous: Option<Sample>,
    anchor: Option<(Point, Instant)>,
    option_since: Option<Instant>,
    shown: Option<Shown>,
    candidate: Option<Candidate>,
    retry: Retry,
    pending: Option<Pending>,
    last_start: Option<Instant>,
    poll_state: Option<&'static str>,
    state_count: u16,
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).hypot(a.y - b.y) <= STILL_DRIFT
}

impl ScreenState {
    pub fn new() -> Self {
        Self::default()
    }

    fn clear(&mut self, actions: &mut Actions) {
        if self.shown.take().is_some() {
            actions.seen = Some(None);
        }
    }

    fn report(&mut self, actions: &mut Actions, state: &'static str) {
        if self.state_count < STATE_LIMIT {
            self.state_count += 1;
            actions.diagnostics.push(state.to_owned());
        }
    }

    fn report_poll(&mut self, actions: &mut Actions, state: &'static str) {
        if self.poll_state != Some(state) {
            self.poll_state = Some(state);
            self.report(actions, state);
        }
    }

    fn show(&mut self, card: CardRef, point: Point, now: Instant, actions: &mut Actions) {
        if self.shown.as_ref().is_some_and(|s| s.card == card) {
            let shown = self.shown.as_mut().unwrap();
            shown.point = point;
            shown.left_at = None;
        } else {
            self.shown = Some(Shown {
                card: card.clone(),
                point,
                left_at: None,
            });
            actions.seen = Some(Some(card));
            let reference = match (self.anchor.map(|(_, since)| since), self.option_since) {
                (Some(stop), Some(option)) => stop.max(option),
                (Some(stop), None) => stop,
                (None, Some(option)) => option,
                (None, None) => now,
            };
            let ms = now.saturating_duration_since(reference).as_millis();
            actions.diagnostics.push(format!("screen ms: shown {ms}"));
        }
    }

    pub fn update(
        &mut self,
        now: Instant,
        sample: Option<Sample>,
        allowed: bool,
        permission: bool,
        window: impl FnOnce() -> Option<Window>,
        reply: Option<Reply>,
    ) -> Actions {
        let mut actions = Actions::default();
        let previous = self.previous;
        self.previous = sample;
        let changed_buttons = previous
            .zip(sample)
            .is_some_and(|(p, n)| p.clicks != n.clicks || p.scrolls != n.scrolls);
        let focused = sample.filter(|s| s.arena_focused);
        if let Some(s) = focused {
            if self.anchor.is_none_or(|(point, _)| !near(point, s.cursor)) {
                self.anchor = Some((s.cursor, now));
                self.retry.reset();
            }
            if changed_buttons {
                self.anchor = Some((s.cursor, now));
                self.retry.reset();
            }
            if s.option {
                if self.option_since.is_none() {
                    self.option_since = Some(now);
                }
            } else {
                self.option_since = None;
            }
        } else {
            self.anchor = None;
            self.option_since = None;
            self.retry.reset();
        }
        let active = sample.filter(|s| s.arena_focused && s.option && allowed);

        if let Some(pending) = &mut self.pending
            && (active.is_none()
                || changed_buttons
                || sample.is_some_and(|s| !near(s.cursor, pending.point)))
        {
            pending.stale = true;
        }

        if let Some(active_sample) = active {
            let cursor = active_sample.cursor;
            if self
                .candidate
                .as_ref()
                .is_some_and(|candidate| !near(candidate.point, cursor))
            {
                self.candidate = None;
            }
            if changed_buttons {
                self.clear(&mut actions);
                self.candidate = None;
            }
            let mut expired = false;
            if let Some(shown) = &mut self.shown {
                if !near(cursor, shown.point) {
                    let left = *shown.left_at.get_or_insert(now);
                    expired = now.saturating_duration_since(left) >= LEAVE_HOLD;
                } else {
                    shown.left_at = None;
                }
            }
            if expired {
                self.clear(&mut actions);
            }
        } else {
            self.clear(&mut actions);
            self.candidate = None;
            self.retry.reset();
        }

        if let Some(reply) = reply
            && let Some(pending) = self.pending.take()
        {
            actions.diagnostics.push(format!(
                "screen ms: still {} capture {} read {}",
                pending.still_ms, reply.capture_ms, reply.read_ms
            ));
            if let Some(path) = reply.path {
                actions
                    .diagnostics
                    .push(format!("screen path: {}", path.label()));
            }
            let current = active.filter(|s| {
                !pending.stale
                    && permission
                    && s.clicks == pending.clicks
                    && s.scrolls == pending.scrolls
                    && near(s.cursor, pending.point)
            });
            if let Some(current) = current {
                let point = current.cursor;
                self.poll_state = None;
                match reply.result {
                    Ok(Some(found)) => {
                        if pending.steady {
                            self.candidate = None;
                            self.retry.reset();
                            self.report(&mut actions, "screen: found");
                            self.show(found.card, point, now, &mut actions);
                        } else {
                            let confirmed = self.candidate.as_ref().is_some_and(|candidate| {
                                candidate.card == found.card && near(candidate.point, point)
                            });
                            if confirmed {
                                self.candidate = None;
                                self.retry.reset();
                                self.report(&mut actions, "screen: found");
                                self.show(found.card, point, now, &mut actions);
                            } else {
                                self.candidate = Some(Candidate {
                                    point,
                                    card: found.card,
                                });
                                self.retry.reset();
                                self.report(&mut actions, "screen: first read");
                            }
                        }
                    }
                    Ok(None) => {
                        self.clear(&mut actions);
                        self.candidate = None;
                        self.report(&mut actions, "screen: silent");
                        self.retry.schedule(now, pending.point);
                    }
                    Err(ScreenError::NoWindow) => {
                        self.clear(&mut actions);
                        self.candidate = None;
                        self.report(&mut actions, "screen: no window");
                        self.retry.schedule(now, pending.point);
                    }
                    Err(ScreenError::CaptureFailed) => {
                        self.clear(&mut actions);
                        self.candidate = None;
                        self.report(&mut actions, "screen: capture failed");
                        self.retry.schedule(now, pending.point);
                    }
                    Err(ScreenError::NoPermission) => {
                        self.clear(&mut actions);
                        self.candidate = None;
                        self.report(&mut actions, "screen: no permission");
                    }
                }
            }
        }

        let Some(active_sample) = active else {
            return actions;
        };
        if self.pending.is_some() || changed_buttons {
            return actions;
        }
        let cursor = active_sample.cursor;
        if let Some(blocked) = self.retry.blocked {
            if near(blocked, cursor) {
                return actions;
            }
            self.retry.blocked = None;
        }
        let confirmation = self.candidate.is_some();
        if confirmation {
            if !near(self.candidate.as_ref().unwrap().point, cursor) {
                return actions;
            }
        } else {
            let Some((_, since)) = self.anchor else {
                return actions;
            };
            let still = now.saturating_duration_since(since);
            if still < STILL {
                return actions;
            }
            if self
                .shown
                .as_ref()
                .is_some_and(|shown| near(shown.point, cursor))
            {
                return actions;
            }
            if let Some(at) = self.retry.at {
                if now < at {
                    return actions;
                }
                if self.retry.cursor.is_some_and(|c| !near(c, cursor)) {
                    self.retry.reset();
                    return actions;
                }
            }
        }
        if !permission {
            self.report_poll(&mut actions, "screen: no permission");
            return actions;
        }
        if !confirmation
            && self
                .last_start
                .is_some_and(|t| now.saturating_duration_since(t) < INTERVAL)
        {
            return actions;
        }
        let Some(w) = window() else {
            self.report_poll(&mut actions, "screen: no window");
            return actions;
        };
        if !within(w.frame, cursor) {
            return actions;
        }
        let still = self
            .anchor
            .map(|(_, since)| now.saturating_duration_since(since))
            .unwrap_or_default();
        let still_ms = u64::try_from(still.as_millis()).unwrap_or(u64::MAX);
        self.retry.at = None;
        self.last_start = Some(now);
        self.poll_state = None;
        self.pending = Some(Pending {
            point: cursor,
            clicks: active_sample.clicks,
            scrolls: active_sample.scrolls,
            still_ms,
            steady: still >= STEADY,
            stale: false,
        });
        actions.request = Some(Request { window: w });
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 2000.,
        height: 1125.,
    };

    fn name(name: &str, type_line: &str, grp_id: u64) -> RecognitionName {
        RecognitionName {
            name: name.into(),
            type_line: type_line.into(),
            grp_id,
        }
    }

    fn catalog_names() -> Vec<RecognitionName> {
        vec![
            name("Angel's Grace", "Instant", 1),
            name("Fateful Absence", "Instant", 2),
            name("Azorius Signet", "Artifact", 3),
            name("Nissa, Leyline Tamer", "Legendary Planeswalker — Nissa", 4),
            name("Wooded Foothills", "Land", 5),
            name("Clue", "Token Artifact — Clue", 6),
            name("Acrobatic Leap", "Instant", 7),
            name("Archpriest of Iona", "Creature — Human Cleric", 8),
            name("Whirlwind of Thought", "Enchantment", 9),
            name("Bolt", "Instant", 10),
            name("Bo1t", "Instant", 11),
            name("Split Type", "Creature — Human", 12),
            name("Split Type", "Creature — Human Soldier", 13),
            name("Ajani Resolute", "Legendary Planeswalker — Ajani", 14),
            name("Ajani's Pridemate", "Creature — Cat Soldier", 15),
            name("Ajani's Pridemate", "Token Creature — Cat Soldier", 16),
            name("Emeria's Call", "Sorcery", 17),
            name("Emeria, Shattered Skyclave", "Land", 18),
            name("Legion's Landing", "Legendary Enchantment", 19),
            name("Adanto, the First Fort", "Legendary Land", 20),
            name("Case of the Uneaten Feast", "Enchantment — Case", 21),
            name(
                "Summon: Choco/Mog",
                "Enchantment Creature — Saga Bird Moogle",
                22,
            ),
            name("Path to Exile", "Instant", 24),
            name("Arrester's Zeal", "Instant", 25),
            name("Benalish Knight-Counselor", "Creature — Human Knight", 26),
            name("Fateful Absence Deluxe", "Instant", 27),
            name("Michiko's Reign of Truth", "Enchantment — Saga", 28),
            name("The Restoration of Eiganjo", "Enchantment — Saga", 29),
        ]
    }

    fn catalog() -> Catalog {
        Catalog::new(catalog_names())
    }

    fn line(text: &str, left: f64, center_y: f64, width: f64, height: f64) -> Line {
        Line {
            text: text.into(),
            rect: Rect::new(left, center_y - height / 2., width, height),
        }
    }

    fn enlarged(title: &str, type_line: &str, left: f64, title_y: f64) -> Vec<Line> {
        vec![
            line(title, left, title_y, 220., 28.),
            line(type_line, left, title_y + 345., 180., 22.),
        ]
    }

    fn found_grp(find: Option<Found>) -> Option<u64> {
        find.map(|found| found.card.grp_id)
    }

    #[test]
    fn five_enlarged_layouts_are_recognized() {
        let catalog = catalog();
        for (title, type_line, left, y, grp) in [
            ("Angel's Grace", "Instant", 1146., 146., 1),
            ("Fateful Absence", "Instant", 792., 541., 2),
            ("Azorius Signet", "Artifact", 792., 541., 3),
            (
                "Nissa, Leyline Tamer",
                "Legendary Planeswalker — Nissa",
                940.,
                235.,
                4,
            ),
            ("Wooded Foothills", "Land", 1133., 541., 5),
        ] {
            let lines = enlarged(title, type_line, left, y);
            assert_eq!(
                found_grp(find(WINDOW, &lines, &catalog)),
                Some(grp),
                "{title}"
            );
        }
    }

    #[test]
    fn clue_token_next_to_enlarged_card_is_ignored() {
        let catalog = catalog();
        let mut lines = enlarged("Fateful Absence", "Instant", 792., 541.);
        lines.push(line("Clue", 1250., 541., 70., 18.));
        lines.push(line("Token Artifact — Clue", 1250., 886., 180., 18.));
        assert_eq!(found_grp(find(WINDOW, &lines, &catalog)), Some(2));
    }

    #[test]
    fn no_enlarged_card_two_cards_wrong_distance_and_wrong_type_are_silent() {
        let catalog = catalog();
        // Small grid text is far outside the enlarged title-to-type distance.
        let grid = vec![
            line("Acrobatic Leap", 100., 200., 120., 14.),
            line("Instant", 100., 288., 100., 12.),
        ];
        assert_eq!(found_grp(find(WINDOW, &grid, &catalog)), None);
        // Two enlarged cards with different names at different heights.
        let mut two = enlarged("Fateful Absence", "Instant", 300., 300.);
        two.extend(enlarged("Azorius Signet", "Artifact", 1100., 500.));
        assert_eq!(found_grp(find(WINDOW, &two, &catalog)), None);
        // Wrong d, both too short and too long.
        let short = vec![
            line("Wooded Foothills", 500., 300., 220., 28.),
            line("Land", 500., 500., 180., 22.),
        ];
        assert_eq!(found_grp(find(WINDOW, &short, &catalog)), None);
        let long = vec![
            line("Wooded Foothills", 500., 300., 220., 28.),
            line("Land", 500., 1000., 180., 22.),
        ];
        assert_eq!(found_grp(find(WINDOW, &long, &catalog)), None);
        // Wrong type line under a known title.
        let wrong_type = enlarged("Wooded Foothills", "Instant", 500., 300.);
        assert_eq!(found_grp(find(WINDOW, &wrong_type, &catalog)), None);
    }

    #[test]
    fn six_new_enlarged_layouts_are_recognized() {
        let catalog = catalog();
        for (title, type_line, left, y, grp) in [
            (
                "Ajani Resolute",
                "Legendary Planeswalker — Ajani",
                337.,
                534.,
                14,
            ),
            (
                "Ajani Resolute",
                "Legendary Planeswalker — Ajani",
                445.,
                231.,
                14,
            ),
            (") Emeria's Call", "Sorcery", 538., 543., 17),
            (
                "r Legion's Landing",
                "Legendary Enchantment",
                563.,
                545.,
                19,
            ),
            (
                "Case of the Uneaten Feast",
                "Enchantment — Case",
                569.,
                543.,
                21,
            ),
            (
                "Summon: Choco/Mog",
                "Enchantment Creature — Saga Bird Moogle",
                1308.,
                237.,
                22,
            ),
        ] {
            let lines = match title {
                "Ajani Resolute" if y < 300. => vec![
                    line(title, left, y, 192., 26.1),
                    line(type_line, left + 5., 537., 323., 32.0),
                ],
                "Ajani Resolute" => vec![
                    line(title, left, y, 195., 30.0),
                    line(type_line, left + 6., 843., 323., 29.4),
                ],
                ") Emeria's Call" => vec![
                    line(title, left, y, 180., 30.0),
                    line(type_line, left - 21., 887., 81., 20.3),
                ],
                "r Legion's Landing" => vec![
                    line(title, left, y, 266., 40.7),
                    line(type_line, left + 12., 888., 250., 26.7),
                ],
                "Case of the Uneaten Feast" => vec![
                    line(title, left, y, 338., 34.8),
                    line(type_line, left + 4., 1076., 206., 20.3),
                ],
                _ => vec![
                    line(title, left, y, 288., 32.0),
                    line(type_line, left + 12., 718., 343., 17.8),
                ],
            };
            assert_eq!(
                found_grp(find(WINDOW, &lines, &catalog)),
                Some(grp),
                "{title}"
            );
        }
    }

    #[test]
    fn false_pairs_in_large_and_small_grid_are_silent() {
        let catalog = catalog();
        // Large collection grid: title 15.0 px, type 11.9 px at width 2000.
        let large = vec![
            line("Acrobatic Leap", 100., 254., 120., 15.0),
            line("Instant", 100., 599., 100., 11.9),
        ];
        assert_eq!(found_grp(find(WINDOW, &large, &catalog)), None);
        // Small collection grid: title 9.4 px, type 6.2 px at width 2000.
        let small = vec![
            line("Acrobatic Leap", 61., 345., 90., 9.4),
            line("Instant", 61., 690., 100., 6.2),
        ];
        assert_eq!(found_grp(find(WINDOW, &small, &catalog)), None);
    }

    #[test]
    fn linked_cards_under_labels_are_silent_even_when_read_alone() {
        let catalog = catalog();
        for (label, title, type_line, title_y, type_y) in [
            (
                "CREATES TOKEN",
                "Ajani's Pridemate",
                "Token Creature — Cat Soldier",
                550.,
                951.,
            ),
            (
                "BACK SIDE",
                "Emeria, Shattered Skyclave",
                "Land",
                550.,
                880.,
            ),
            (
                "TRANSFORMS INTO",
                "Adanto, the First Fort",
                "Legendary Land",
                552.,
                882.,
            ),
        ] {
            let lines = vec![
                line(label, 1038., title_y - 98., 260., 40.),
                line(title, 1038., title_y, 280., 30.),
                line(type_line, 1038., type_y, 180., 20.),
            ];
            assert_eq!(found_grp(find(WINDOW, &lines, &catalog)), None, "{label}");
        }
        // A label farther than 0.06 of play width above the title does not exclude it.
        let far = vec![
            line("BACK SIDE", 1038., 550. - 130., 260., 40.),
            line("Emeria, Shattered Skyclave", 1038., 550., 280., 30.),
            line("Land", 1038., 880., 180., 20.),
        ];
        assert_eq!(found_grp(find(WINDOW, &far, &catalog)), Some(18));
    }

    #[test]
    fn planeswalker_with_token_nearby_stays_planeswalker() {
        let catalog = catalog();
        let lines = vec![
            line("CREATES TOKEN", 892., 466., 265., 38.7),
            line("Ajani Resolute", 337., 534., 195., 30.0),
            line("Legendary Planeswalker — Ajani", 343., 843., 323., 29.4),
            line("AJANI'S PRIDEMATE", 907., 550., 233., 26.7),
            line("Token Creature — Cat Soldier", 828., 951., 285., 20.3),
        ];
        assert_eq!(found_grp(find(WINDOW, &lines, &catalog)), Some(14));
        let lines = vec![
            line("CREATES TOKEN", 999., 159., 266., 44.4),
            line("Ajani Resolute", 445., 231., 192., 26.1),
            line("Legendary Planeswalker — Ajani", 450., 537., 323., 32.0),
            line("AJANI'S PRIDEMATE", 1015., 245., 233., 26.3),
            line("Token Creature — Cat Soldier", 939., 646., 282., 20.5),
        ];
        assert_eq!(found_grp(find(WINDOW, &lines, &catalog)), Some(14));
    }

    #[test]
    fn type_line_must_match_catalog_in_full_and_reject_extra_words() {
        let catalog = catalog();
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Wooded Foothills", "Land extra", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Fateful Absence", "Instant extra", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged(
                    "Case of the Uneaten Feast",
                    "Enchantment — Case extra",
                    500.,
                    300.
                ),
                &catalog
            )),
            None
        );
        // A short tail without 3+ letter words is allowed.
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Wooded Foothills", "Land 1x", 500., 300.),
                &catalog
            )),
            Some(5)
        );
    }

    #[test]
    fn several_cards_at_same_height_take_leftmost_and_other_spread_is_silent() {
        let catalog = catalog();
        let mut same = enlarged("Fateful Absence", "Instant", 800., 541.);
        same.extend(enlarged("Azorius Signet", "Artifact", 1200., 545.));
        assert_eq!(found_grp(find(WINDOW, &same, &catalog)), Some(2));
        let mut spread = enlarged("Fateful Absence", "Instant", 800., 541.);
        spread.extend(enlarged("Azorius Signet", "Artifact", 1200., 580.));
        assert_eq!(found_grp(find(WINDOW, &spread, &catalog)), None);
    }

    #[test]
    fn fast_type_candidates_and_labels_tolerate_ocr_errors() {
        for (text, height) in [
            ("InJtant", 17.5),
            ("Instanl", 17.5),
            ("Artlfacl", 17.5),
            ("Lesendary Crealure - Elf WSzard", 21.2),
            ("Token Aril(acl - Clue", 17.5),
            ("Enchantment Case", 16.2),
            ("Enchaniment Creature- Sa81 151rd Moo8lt", 17.5),
        ] {
            let candidate = line(text, 100., 500., 200., height);
            assert!(probable_type_line(WINDOW, &candidate), "{text}");
        }
        for (text, height) in [
            ("Create a colorless Clue artifact token with", 16.2),
            ("planeswalker. Its controller", 20.0),
            ("creature tokens with flying. Non-Angel", 20.0),
            ("easi", 18.7),
            ("Noi Lesal", 28.7),
            ("Acrobatic Leap", 15.0),
        ] {
            let candidate = line(text, 100., 500., 200., height);
            assert!(!probable_type_line(WINDOW, &candidate), "{text}");
        }
        // Grid titles are too small even if their first word looked like a type.
        let small = line("Instant", 100., 500., 100., 11.9);
        assert!(!probable_type_line(WINDOW, &small));
        assert_eq!(fast_label("CREATES ToKEN"), Some("creates token"));
        assert_eq!(fast_label("CoEATES ToKEN"), Some("creates token"));
        assert_eq!(fast_label("CoEATES TofjEN"), Some("creates token"));
        assert_eq!(fast_label("AcK SIDE"), Some("back side"));
        assert_eq!(fast_label("ToANSFORMS INTO"), Some("transforms into"));
        assert_eq!(fast_label("Legendary Planeswalker - Ajani"), None);
    }

    #[test]
    fn probable_type_lines_prefer_tall_lines_then_left_within_15_percent() {
        let large_right = line("Lesendary Planeswalker - Ajani", 1200., 500., 320., 21.2);
        let small_left = line("Instanl", 200., 500., 70., 17.5);
        let close_right = line("Enchantment Case", 1600., 800., 200., 16.2);
        let small_again = line("Artlfacl", 100., 700., 80., 17.4);
        let lines = vec![small_left, large_right, close_right, small_again];
        let ordered = ordered_type_lines(WINDOW, &lines);
        let x: Vec<f64> = ordered.iter().map(|l| l.rect.x).collect();
        // 21.2 > 17.5 by more than 15 %, so the tall right line goes first. 17.5, 17.4
        // and 16.2 are within 15 % of each other and are ordered left to right.
        assert_eq!(x, [1200., 100., 200., 1600.]);
    }

    #[test]
    fn reply_reports_read_path() {
        for (path, expected) in [
            (ScreenPath::Crop, "screen path: crop"),
            (ScreenPath::Crop2, "screen path: crop 2"),
            (ScreenPath::Full, "screen path: full"),
        ] {
            let t0 = Instant::now();
            let mut state = ScreenState::new();
            let s = sample(true);
            state.update(t0, Some(s), true, true, || Some(window()), None);
            assert!(request_at(&mut state, at(t0, 80), s).request.is_some());
            let mut reply = reply_found(2);
            reply.path = Some(path);
            let done = state.update(
                at(t0, 90),
                Some(s),
                true,
                true,
                || Some(window()),
                Some(reply),
            );
            assert!(done.diagnostics.contains(&expected.to_string()));
        }
    }

    #[test]
    fn card_region_is_offset_from_the_type_line_and_clamped() {
        let type_line = line("Instant", 300., 888., 80., 20.);
        let region = card_region(WINDOW, &type_line);
        assert_eq!(region, Rect::new(260., 238., 500., 690.));
        let near_bottom = line("Case of the Uneaten Feast", 1800., 1100., 200., 20.);
        let region = card_region(WINDOW, &near_bottom);
        assert_eq!(region.x, 1760.);
        assert_eq!(region.right(), 2000.);
        assert_eq!(region.bottom(), 1125.);
    }

    #[test]
    fn attached_cost_uses_the_longest_full_catalog_name_and_rejects_long_tails() {
        let catalog = catalog();
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Whirlwind of ThoughtLO@*", "Enchantment", 500., 300.),
                &catalog
            )),
            Some(9)
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Whirlwind of Thought123456", "Enchantment", 500., 300.),
                &catalog
            )),
            Some(9)
        );
        // Three letters in a row before the i/l/1/| reduction are not a cost tail.
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Whirlwind of ThoughtLON", "Enchantment", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Whirlwind of Thought1234567", "Enchantment", 500., 300.),
                &catalog
            )),
            None
        );
        // Names shorter than 10 characters are not extended this way.
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Bolt1", "Instant", 500., 300.),
                &catalog
            )),
            None
        );
        // The shorter prefix is never chosen when the longer full name fits.
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Fateful Absence Deluxe1", "Instant", 500., 300.),
                &catalog
            )),
            Some(27)
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Fateful Absence1", "Instant", 500., 300.),
                &catalog
            )),
            Some(2)
        );
    }

    #[test]
    fn centered_title_uses_card_center_with_15_thousandths_tolerance() {
        let catalog = catalog();
        let lines = vec![
            line("PATH TO EXILE", 895., 409.6, 238.4, 35.),
            line("Instant", 793.6, 761.3, 101.7, 23.2),
        ];
        assert_eq!(found_grp(find(WINDOW, &lines, &catalog)), Some(24));
        let shifted = vec![
            line("PATH TO EXILE", 915., 409.6, 238.4, 35.),
            line("Instant", 793.6, 761.3, 101.7, 23.2),
        ];
        assert_eq!(found_grp(find(WINDOW, &shifted, &catalog)), None);
    }

    #[test]
    fn missing_first_type_letter_requires_exact_title_and_rest() {
        let catalog = catalog();
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Arrester's Zeal", "nstant", 500., 300.),
                &catalog
            )),
            Some(25)
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Arrester's Zeal (1)", "nstant", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Arrester's Zeal", "nstant 1x", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Arrester's Zeal", "stant", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Arrester's Zeal", "nstnt", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged(
                    "Benalish Knight-Counselor",
                    "reature — Human Knight",
                    500.,
                    300.
                ),
                &catalog
            )),
            Some(26)
        );
    }

    #[test]
    fn saga_type_at_card_bottom_allows_distance_up_to_31_hundredths() {
        let catalog = catalog();
        let michiko = vec![
            line(") Michiko's Reign of Truth(1*", 534.9, 348.5, 436., 35.2),
            // "and" is a suffix of "land"; it must not steal the nearest type line.
            line("and/or", 534.9, 646.5, 84.3, 26.2),
            line("Enchantment - Saga", 511.3, 949., 233.3, 32.3),
        ];
        assert_eq!(found_grp(find(WINDOW, &michiko, &catalog)), Some(28));
        let restoration = vec![
            line("The Restoration of Eiganjo (2*", 540.7, 364.7, 436., 32.5),
            // A rules line beginning with a type word is not the card's type.
            line("basic Plains card, reveal", 558.1, 568.2, 183.1, 15.0),
            line("Enchantment - Saga", 531.6, 944.5, 227.5, 29.7),
        ];
        assert_eq!(found_grp(find(WINDOW, &restoration, &catalog)), Some(29));
    }

    #[test]
    fn normalization_and_version_checks_remain() {
        let catalog = catalog();
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("(Archpriest of lona", "Creature — Human Cleric", 500., 300.),
                &catalog
            )),
            Some(8)
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Whirlwind of Thought(1O", "Enchantment", 500., 300.),
                &catalog
            )),
            Some(9)
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Bolt", "Instant", 500., 300.),
                &catalog
            )),
            None
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Split Type", "Creature — Human", 500., 300.),
                &catalog
            )),
            Some(12)
        );
        assert_eq!(
            found_grp(find(
                WINDOW,
                &enlarged("Split Type", "Creature — Human Soldie", 500., 300.),
                &catalog
            )),
            None
        );
    }

    fn sample(option: bool) -> Sample {
        Sample {
            arena_focused: true,
            option,
            cursor: Point { x: 500., y: 400. },
            visible: WINDOW,
            clicks: 0,
            scrolls: 0,
            pressed: false,
        }
    }

    fn window() -> Window {
        Window {
            id: 7,
            frame: WINDOW,
        }
    }

    fn card(grp_id: u64) -> CardRef {
        CardRef {
            instance_id: 0,
            grp_id,
        }
    }

    fn reply_found(grp_id: u64) -> Reply {
        Reply {
            result: Ok(Some(Found { card: card(grp_id) })),
            capture_ms: 10,
            read_ms: 20,
            path: Some(ScreenPath::Crop),
        }
    }

    fn reply_silent() -> Reply {
        Reply {
            result: Ok(None),
            capture_ms: 10,
            read_ms: 20,
            path: Some(ScreenPath::Full),
        }
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    fn request_at(state: &mut ScreenState, now: Instant, s: Sample) -> Actions {
        state.update(now, Some(s), true, true, || Some(window()), None)
    }

    fn steady_show(state: &mut ScreenState, t0: Instant, s: Sample, grp: u64) -> Instant {
        let mut off = s;
        off.option = false;
        state.update(t0, Some(off), true, true, || Some(window()), None);
        let mut on = off;
        on.option = true;
        let req = state.update(at(t0, 450), Some(on), true, true, || Some(window()), None);
        assert!(req.request.is_some());
        let shown = state.update(
            at(t0, 460),
            Some(on),
            true,
            true,
            || Some(window()),
            Some(reply_found(grp)),
        );
        assert_eq!(shown.seen, Some(Some(card(grp))));
        at(t0, 460)
    }

    #[test]
    fn cursor_still_before_option_accepts_one_read_immediately() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let mut off = sample(false);
        off.option = false;
        state.update(t0, Some(off), true, true, || Some(window()), None);
        let mut on = off;
        on.option = true;
        let req = state.update(at(t0, 450), Some(on), true, true, || Some(window()), None);
        assert!(req.request.is_some());
        let done = state.update(
            at(t0, 460),
            Some(on),
            true,
            true,
            || Some(window()),
            Some(reply_found(2)),
        );
        assert_eq!(done.seen, Some(Some(card(2))));
        assert!(done.request.is_none());
        assert!(done.diagnostics.contains(&"screen: found".to_string()));
        assert!(
            done.diagnostics
                .iter()
                .any(|d| d == "screen ms: still 450 capture 10 read 20")
        );
        assert!(done.diagnostics.iter().any(|d| d == "screen ms: shown 10"));
    }

    #[test]
    fn recently_stopped_uses_two_reads_without_pause() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let s = sample(true);
        state.update(t0, Some(s), true, true, || Some(window()), None);
        let req = request_at(&mut state, at(t0, 80), s);
        assert!(req.request.is_some());
        let first = state.update(
            at(t0, 90),
            Some(s),
            true,
            true,
            || Some(window()),
            Some(reply_found(2)),
        );
        assert_eq!(first.seen, None);
        assert!(first.request.is_some());
        assert!(first.diagnostics.iter().any(|d| d == "screen: first read"));
        let done = state.update(
            at(t0, 95),
            Some(s),
            true,
            true,
            || Some(window()),
            Some(reply_found(2)),
        );
        assert_eq!(done.seen, Some(Some(card(2))));
        assert!(done.request.is_none());
    }

    #[test]
    fn click_and_scroll_reset_stillness_even_without_option() {
        let t0 = Instant::now();
        for mutate in [
            |s: &mut Sample| s.clicks += 1,
            |s: &mut Sample| s.scrolls += 1,
        ] {
            let mut state = ScreenState::new();
            let mut s = sample(false);
            s.option = false;
            state.update(t0, Some(s), true, true, || Some(window()), None);
            state.update(at(t0, 500), Some(s), true, true, || Some(window()), None);
            let mut changed = s;
            mutate(&mut changed);
            state.update(
                at(t0, 500),
                Some(changed),
                true,
                true,
                || Some(window()),
                None,
            );
            let mut on = changed;
            on.option = true;
            assert!(request_at(&mut state, at(t0, 501), on).request.is_none());
            assert!(request_at(&mut state, at(t0, 579), on).request.is_none());
            assert!(request_at(&mut state, at(t0, 580), on).request.is_some());
        }
    }

    #[test]
    fn six_retries_through_300ms_then_wait_for_movement() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let s = sample(true);
        let _ = steady_show(&mut state, t0, s, 2);
        let mut moved = s;
        moved.cursor.x += 10.;
        state.update(
            at(t0, 500),
            Some(moved),
            true,
            true,
            || Some(window()),
            None,
        );
        let req = request_at(&mut state, at(t0, 600), moved);
        assert!(req.request.is_some());
        let silent = state.update(
            at(t0, 605),
            Some(moved),
            true,
            true,
            || Some(window()),
            Some(reply_silent()),
        );
        assert_eq!(silent.seen, Some(None));
        assert!(silent.diagnostics.iter().any(|d| d == "screen: silent"));
        let mut req_time = 905u64;
        for _ in 0..6 {
            assert!(
                request_at(&mut state, at(t0, req_time), moved)
                    .request
                    .is_some()
            );
            let r = state.update(
                at(t0, req_time + 5),
                Some(moved),
                true,
                true,
                || Some(window()),
                Some(reply_silent()),
            );
            assert!(r.request.is_none());
            req_time += 305;
        }
        assert!(
            request_at(&mut state, at(t0, req_time + 300), moved)
                .request
                .is_none()
        );
        let mut further = moved;
        further.cursor.x += 4.;
        assert!(
            request_at(&mut state, at(t0, req_time + 305), further)
                .request
                .is_none()
        );
        assert!(
            request_at(&mut state, at(t0, req_time + 385), further)
                .request
                .is_some()
        );
    }

    #[test]
    fn moving_to_adjacent_card_does_not_accept_first_old_read() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let s = sample(true);
        let _ = steady_show(&mut state, t0, s, 2);
        let mut moved = s;
        moved.cursor.x += 100.;
        state.update(
            at(t0, 500),
            Some(moved),
            true,
            true,
            || Some(window()),
            None,
        );
        assert!(request_at(&mut state, at(t0, 600), moved).request.is_some());
        // First capture still shows the old enlarged card 2.
        let first = state.update(
            at(t0, 605),
            Some(moved),
            true,
            true,
            || Some(window()),
            Some(reply_found(2)),
        );
        assert_eq!(first.seen, None);
        assert!(first.request.is_some());
        assert!(first.diagnostics.iter().any(|d| d == "screen: first read"));
        // Next capture shows card 3, which itself needs a second equal read.
        let second = state.update(
            at(t0, 610),
            Some(moved),
            true,
            true,
            || Some(window()),
            Some(reply_found(3)),
        );
        assert_eq!(second.seen, None);
        assert!(second.request.is_some());
        let third = state.update(
            at(t0, 615),
            Some(moved),
            true,
            true,
            || Some(window()),
            Some(reply_found(3)),
        );
        assert_eq!(third.seen, Some(Some(card(3))));
        assert!(third.request.is_none());
    }

    #[test]
    fn old_hint_stays_until_answer_but_not_over_400ms_after_leaving() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let s = sample(true);
        let _ = steady_show(&mut state, t0, s, 2);
        let mut moved = s;
        moved.cursor.x += 5.;
        state.update(
            at(t0, 500),
            Some(moved),
            true,
            true,
            || Some(window()),
            None,
        );
        let a = state.update(
            at(t0, 800),
            Some(moved),
            true,
            true,
            || Some(window()),
            None,
        );
        assert_eq!(a.seen, None);
        let a = state.update(
            at(t0, 900),
            Some(moved),
            true,
            true,
            || Some(window()),
            None,
        );
        assert_eq!(a.seen, Some(None));
    }

    #[test]
    fn answer_is_dropped_when_cursor_moves_over_3pt_during_request() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let s = sample(true);
        state.update(t0, Some(s), true, true, || Some(window()), None);
        request_at(&mut state, at(t0, 80), s);
        let mut moved = s;
        moved.cursor.x += 4.;
        state.update(at(t0, 85), Some(moved), true, true, || Some(window()), None);
        let a = state.update(
            at(t0, 90),
            Some(moved),
            true,
            true,
            || Some(window()),
            Some(reply_found(2)),
        );
        assert_eq!(a.seen, None);
    }

    #[test]
    fn click_scroll_option_focus_and_match_clear_and_discard_request() {
        let t0 = Instant::now();
        for mutate in [
            |s: &mut Sample| s.clicks += 1,
            |s: &mut Sample| s.scrolls += 1,
            |s: &mut Sample| s.option = false,
            |s: &mut Sample| s.arena_focused = false,
        ] {
            let mut state = ScreenState::new();
            let s = sample(true);
            let t1 = steady_show(&mut state, t0, s, 2);
            let mut next = s;
            mutate(&mut next);
            let cleared = state.update(at(t1, 10), Some(next), true, true, || Some(window()), None);
            assert_eq!(cleared.seen, Some(None));
        }
        // A reply for a request made stale by a click is ignored.
        let mut state = ScreenState::new();
        let s = sample(true);
        state.update(t0, Some(s), true, true, || Some(window()), None);
        request_at(&mut state, at(t0, 80), s);
        let mut clicked = s;
        clicked.clicks += 1;
        state.update(
            at(t0, 85),
            Some(clicked),
            true,
            true,
            || Some(window()),
            None,
        );
        let reply = state.update(
            at(t0, 90),
            Some(clicked),
            true,
            true,
            || Some(window()),
            Some(reply_found(2)),
        );
        assert_eq!(reply.seen, None);
        // Match starting clears the hint.
        let mut state = ScreenState::new();
        let t1 = steady_show(&mut state, t0, s, 2);
        let a = state.update(at(t1, 10), Some(s), false, true, || Some(window()), None);
        assert_eq!(a.seen, Some(None));
    }

    #[test]
    fn state_diagnostics_are_capped_without_stopping_shown_times() {
        let t0 = Instant::now();
        let mut state = ScreenState::new();
        let s = sample(true);
        let _ = steady_show(&mut state, t0, s, 2);
        let mut count = 0;
        for i in 0..250u64 {
            let mut moved = s;
            moved.cursor.x += 10.;
            let t = at(t0, 1000 + i * 100);
            state.update(t, Some(moved), true, true, || Some(window()), None);
            request_at(&mut state, at(t0, 1080 + i * 100), moved);
            let r = state.update(
                at(t0, 1085 + i * 100),
                Some(moved),
                true,
                true,
                || Some(window()),
                Some(reply_silent()),
            );
            count += r
                .diagnostics
                .iter()
                .filter(|d| d.starts_with("screen: "))
                .count();
        }
        assert!(count <= 200);
    }
}
