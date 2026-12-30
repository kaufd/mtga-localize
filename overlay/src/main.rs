// No console window next to Arena.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod mana;
mod menu;

use catalog::Catalog;
use engine::{Accounts, Decoder, Event, Lang, Tail, Text, hold::Input};
use gpui::{
    Application, Bounds, Context, FontStyle, StyledText, TextRun, TextStyle, Timer, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, rgba, size,
};
use mana::Glyph;
use menu::{Menu, Pick};
#[cfg(target_os = "macos")]
use overlay::macos as platform;
#[cfg(target_os = "windows")]
use overlay::windows as platform;
use overlay::{
    Rect, Sample, Size,
    app::App,
    draft,
    mulligan::{self, Press},
    place, screen,
    settings::Settings,
};
use platform::{Native, Platform};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

// Window side before the first hint. The window takes the exact panel size only while hidden
// and is hidden by opacity, so showing and hiding need no resize.
const INITIAL: f64 = 1.;
// Tried in order: shrink padding first, then widen.
const LAYOUTS: [(f32, f32); 3] = [(420., 16.), (420., 8.), (640., 8.)];
const LINE_HEIGHT: f32 = 1.4;
const TEXT: u32 = 0xf4efe2;
const MUTED: u32 = 0x8a93a6;
const FACE_SEPARATOR: &str = "— — — — —";

type Started = (
    gpui::WindowHandle<Hint>,
    mpsc::Receiver<(Instant, Result<Event, ErrorKind>)>,
    Native,
);

pub fn tr(lang: Lang, key: &str) -> &'static str {
    let file = match lang {
        Lang::En => include_str!("../resources/en.ftl"),
        Lang::Ru => include_str!("../resources/ru.ftl"),
    };
    let find = |key: &str| {
        file.lines()
            .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
            .map(str::trim)
    };
    // A Windows wording, where the keys, paths or packaging differ from macOS.
    #[cfg(target_os = "windows")]
    if let Some(text) = find(&format!("{key}-windows")) {
        return text;
    }
    find(key).unwrap_or("")
}

fn label(ui: Lang, kind: &str, source: &str) -> String {
    format!("{} · {}", tr(ui, kind), tr(ui, &format!("source-{source}")))
}

// One rendered paragraph. Rendering and measurement read the same blocks.
struct Block {
    text: String,
    size: f32,
    color: u32,
    italic: bool,
    glyphs: Vec<Glyph>,
}

fn block(text: impl Into<String>, size: f32, color: u32) -> Block {
    Block {
        text: text.into(),
        size,
        color,
        italic: false,
        glyphs: Vec::new(),
    }
}

// Text runs shared by measurement and rendering: the base font, plus Mana for glyphs.
fn runs(block: &Block, style: &TextStyle) -> Vec<TextRun> {
    let mut base = style.to_run(0);
    base.color = rgb(block.color).into();
    if block.italic {
        base.font.style = FontStyle::Italic;
    }
    let mut runs = Vec::new();
    let mut at = 0;
    for glyph in &block.glyphs {
        if glyph.range.start > at {
            runs.push(TextRun {
                len: glyph.range.start - at,
                ..base.clone()
            });
        }
        runs.push(TextRun {
            len: glyph.range.len(),
            font: gpui::font(mana::FAMILY),
            color: rgb(glyph.color).into(),
            ..base.clone()
        });
        at = glyph.range.end;
    }
    if block.text.len() > at {
        runs.push(TextRun {
            len: block.text.len() - at,
            ..base
        });
    }
    runs
}

fn rule_blocks(rules: &str, has: impl Fn(char) -> bool) -> Vec<Block> {
    rules
        .lines()
        .map(|line| {
            let (text, glyphs) = mana::convert(line, &has);
            Block {
                glyphs,
                ..block(text, 16., TEXT)
            }
        })
        .collect()
}

fn blocks(text: &Text, ui: Lang, flavor: bool, incomplete: bool) -> Vec<Block> {
    // Cost and power/toughness are not shown; the rules keep every symbol and number.
    let mut blocks = vec![block(text.name.clone(), 18., TEXT)];
    if incomplete {
        blocks.push(block(tr(ui, "incomplete"), 12., 0xff8a80));
    }
    if !text.type_line.is_empty() {
        blocks.push(block(text.type_line.clone(), 16., 0xe4be76));
    }
    if !text.rules.is_empty() {
        blocks.extend(rule_blocks(&text.rules, mana::has));
    }
    let mut sources = label(ui, "rules", &text.source);
    let mut seen_sources = vec![text.source.as_str()];
    if let Some(quote) = &text.flavor {
        sources.push_str("   ");
        if flavor {
            let mut line = quote.text.clone();
            if let Some(author) = &quote.attribution {
                line.push_str(&format!("\n— {author}"));
            }
            blocks.push(Block {
                italic: true,
                ..block(line, 16., 0xbfc6d7)
            });
            sources.push_str(&label(ui, "flavor", &quote.source));
        } else {
            sources.push_str(tr(ui, "flavor-skipped"));
        }
    }
    for face in &text.faces {
        blocks.push(block(FACE_SEPARATOR, 16., MUTED));
        blocks.push(block(face.name.clone(), 18., TEXT));
        if !face.type_line.is_empty() {
            blocks.push(block(face.type_line.clone(), 16., 0xe4be76));
        }
        if !face.rules.is_empty() {
            blocks.extend(rule_blocks(&face.rules, mana::has));
        }
        if !seen_sources.contains(&face.source.as_str()) {
            seen_sources.push(face.source.as_str());
            sources.push_str("   ");
            sources.push_str(&label(ui, "rules", &face.source));
        }
    }
    blocks.push(block(sources, 12., TEXT));
    blocks
}

// Shapes every block with the same font, wrap width and line height as `Hint::render`.
fn measure(window: &Window, blocks: &[Block], width: f32, padding: f32) -> Option<f32> {
    let style = window.text_style();
    let gap = f32::from(window.rem_size()) * 0.5;
    let mut height = 2. * padding + gap * (blocks.len() - 1) as f32;
    for block in blocks {
        let lines = window
            .text_system()
            .shape_text(
                block.text.clone().into(),
                px(block.size),
                &runs(block, &style),
                Some(px(width - 2. * padding)),
                None,
            )
            .inspect_err(|e| eprintln!("text layout: {e}"))
            .ok()?;
        let line_height = px(block.size * LINE_HEIGHT);
        height += lines
            .iter()
            .map(|line| f32::from(line.size(line_height).height))
            .sum::<f32>();
    }
    Some(height)
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    width: f32,
    height: f32,
    padding: f32,
    incomplete: bool,
}

fn layout(window: &Window, text: &Text, ui: Lang, visible: Rect) -> Option<(Layout, Vec<Block>)> {
    let room = visible.height as f32;
    let flavors: &[bool] = if text.flavor.is_some() {
        &[true, false]
    } else {
        &[false]
    };
    for &flavor in flavors {
        let blocks = blocks(text, ui, flavor, false);
        for (width, padding) in LAYOUTS {
            let width = width.min(visible.width as f32);
            let height = measure(window, &blocks, width, padding)?;
            if height <= room {
                let layout = Layout {
                    width,
                    height,
                    padding,
                    incomplete: false,
                };
                return Some((layout, blocks));
            }
        }
    }
    eprintln!("hint does not fit the screen: {}", text.name);
    let (width, padding) = LAYOUTS[2];
    let layout = Layout {
        width: width.min(visible.width as f32),
        height: room,
        padding,
        incomplete: true,
    };
    Some((layout, blocks(text, ui, false, true)))
}

struct Hint {
    app: App,
    ui: Lang,
    layout: Option<Layout>,
    blocks: Vec<Block>,
    // Text revision, screen area and interface language the layout was computed for.
    shown: (u64, Option<Rect>, Lang),
    // `shown` as of the last drawn frame. GPUI presents each frame right after drawing it.
    drawn: (u64, Option<Rect>, Lang),
    // The window is opaque. Set only over a frame drawn for `shown`, never over an old card.
    visible: bool,
}

impl Render for Hint {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.drawn = self.shown;
        let Some(layout) = self.layout else {
            return div();
        };
        let mut panel = div()
            .w(px(layout.width))
            .rounded_lg()
            .p(px(layout.padding))
            .flex()
            .flex_col()
            .gap_2()
            .bg(rgba(0x171b23f5));
        if layout.incomplete {
            panel = panel.h(px(layout.height)).overflow_hidden();
        }
        let style = window.text_style();
        for block in &self.blocks {
            let text = StyledText::new(block.text.clone()).with_runs(runs(block, &style));
            panel = panel.child(
                div()
                    .text_size(px(block.size))
                    .line_height(px(block.size * LINE_HEIGHT))
                    .child(text),
            );
        }
        panel
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args
        .first()
        .is_some_and(|arg| arg.as_os_str() == std::ffi::OsStr::new("--replay"))
    {
        if args.len() > 3 {
            return Err("usage: overlay --replay <log> [cards.db]".into());
        }
        let (Some(log), db) = (args.get(1), args.get(2)) else {
            return Err("usage: overlay --replay <log> [cards.db]".into());
        };
        let log = PathBuf::from(log);
        let db = match db {
            Some(path) => PathBuf::from(path),
            None => bundled_db()?,
        };
        return overlay::replay::run(&db, &std::fs::read(log)?);
    }
    let db = match args.first() {
        Some(path) => PathBuf::from(path),
        None => bundled_db()?,
    };
    let (log, config) = locations()?;
    #[cfg(target_os = "windows")]
    platform::dpi_aware();
    // How long the start bubble under the menu bar icon stays.
    const BUBBLE: Duration = Duration::from_secs(6);
    Application::new().run(move |cx| {
        let mut settings = Settings::load(&config, &menu::locale());
        let menu = Menu::new();
        let (db_error, hint) = match Catalog::open(&db) {
            Ok(catalog) => {
                let app = App::new(catalog, settings.card);
                if app.metrics.is_some() {
                    eprintln!("diag fan ready");
                }
                (None, Some(start(cx, app, settings.ui, log)))
            }
            Err(e) => {
                eprintln!("{}: {e}", db.display());
                let status: &'static [&str] = if db.exists() {
                    &["status-db-damaged"]
                } else {
                    &["status-db-missing"]
                };
                (Some(status), None)
            }
        };
        let platform = Platform::new();
        cx.spawn(async move |cx| {
            let mut menu_state = None;
            let mut announced = false;
            let mut bubble: Option<(menu::Bubble, Instant)> = None;
            let mut arena = false;
            let mut arena_checked: Option<Instant> = None;
            let mut log_error: Option<ErrorKind> = None;
            let mut last: Option<Rect> = None;
            let _activity = platform::latency_critical();
            let mut fast = false;
            let mut accounts = Accounts::default();
            // Arena window, and the draft layout while a pack is open, read at most once a second
            // while a pack or a mulligan fan is open.
            let mut drafting = false;
            let mut fanned = false;
            let mut arena_window: Option<Rect> = None;
            let mut draft_layout: Option<i64> = None;
            let mut window_checked: Option<Instant> = None;
            let mut clicks: Option<u32> = None;
            let mut previous: Option<Sample> = None;
            // Press on View Battlefield or View Browser: window while held and delayed click counts.
            let mut press = mulligan::PressState::default();
            // Static diagnostics for the mulligan fan, written only on transitions.
            let mut fan_state: Option<&'static str> = None;
            let mut fan_text = false;
            let mut window_state: Option<&'static str> = None;
            #[cfg(target_os = "macos")]
            let screen_enabled = platform::screen::available();
            #[cfg(target_os = "macos")]
            let mut screen_worker: Option<platform::screen::ScreenWorker> = None;
            #[cfg(target_os = "macos")]
            let mut screen_permission = false;
            #[cfg(target_os = "macos")]
            let mut permission_checked: Option<Instant> = None;
            #[cfg(target_os = "macos")]
            let mut scan = screen::ScreenState::new();
            // Here and not in `start`: the style change resizes the window, and GPUI delivers the
            // resize only while the app is not borrowed.
            #[cfg(target_os = "windows")]
            if let Some((_, _, native)) = &hint {
                platform::configure(native);
            }
            loop {
                // Fast polling only while Arena is focused, so release and focus loss hide at once.
                Timer::after(Duration::from_millis(if fast { 12 } else { 250 })).await;
                let quit = platform::pass(|| {
                    if arena_checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                        arena = menu::arena_running();
                        arena_checked = Some(Instant::now());
                    }
                    #[cfg(target_os = "macos")]
                    if screen_enabled
                        && permission_checked
                            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
                    {
                        screen_permission = platform::screen::has_permission();
                        permission_checked = Some(Instant::now());
                    }
                    let pick = menu::take();
                    match pick {
                        Some(Pick::Quit) => {
                            if let Some((handle, ..)) = &hint {
                                let _ = handle.update(cx, |view, _, _| {
                                    if let Some(metrics) = &view.app.metrics {
                                        metrics.report();
                                    }
                                });
                            }
                            let _ = cx.update(|cx| cx.quit());
                            return true;
                        }
                        Some(Pick::Card(lang)) => settings.card = lang,
                        Some(Pick::Ui(lang)) => settings.ui = lang,
                        Some(Pick::EnableScreen) => {
                            #[cfg(target_os = "macos")]
                            platform::screen::request_permission();
                        }
                        None => (),
                    }
                    if pick.is_some()
                        && let Err(e) = settings.save(&config)
                    {
                        eprintln!("{}: {e}", config.display());
                    }
                    if let Some((handle, events, native)) = &hint {
                        let sample = platform.sample().ok();
                        fast = sample.is_some_and(|s| s.arena_focused);
                        if !drafting && !fanned {
                            arena_window = None;
                            draft_layout = None;
                            window_checked = None;
                        } else if window_checked
                            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
                        {
                            arena_window = platform::arena_frame();
                            draft_layout = accounts
                                .current
                                .as_deref()
                                .filter(|_| drafting)
                                .and_then(platform::column_view);
                            window_checked = Some(Instant::now());
                        }
                        let presses = sample
                            .zip(clicks)
                            .map_or(0, |(s, count)| s.clicks.wrapping_sub(count));
                        clicks = sample.map(|s| s.clicks).or(clicks);
                        let before = std::mem::replace(&mut previous, sample);
                        let inputs = handle.update(cx, |view, _, _| {
                            if let Some(Pick::Card(lang)) = pick {
                                view.app.dispatch(Input::Lang(lang));
                            }
                            view.ui = settings.ui;
                            view.app.sample(
                                sample.is_some_and(|s| s.arena_focused),
                                sample.is_some_and(|s| s.option),
                            );
                            // Windows are listed only for a press while a mulligan screen is open,
                            // folded or of unknown view; any other press is a plain click at once.
                            let held = press.held();
                            let mulligan = view.app.mulligan();
                            let metrics = view.app.metrics.is_some();
                            let click = mulligan::press(
                                &mut press,
                                mulligan,
                                before,
                                sample,
                                presses,
                                || {
                                    let window = platform::arena_frame();
                                    let fits = window.is_some_and(platform::fills_display);
                                    let state = match window {
                                        None => Some("diag window: missing"),
                                        Some(_) if !fits => Some("diag window: not display"),
                                        Some(w) if held.is_some_and(|h| h != w) => {
                                            Some("diag window: changed while held")
                                        }
                                        Some(_) => None,
                                    };
                                    if metrics && state != window_state {
                                        window_state = state;
                                        if let Some(state) = state {
                                            eprintln!("{state}");
                                        }
                                    }
                                    window.filter(|_| fits)
                                },
                            );
                            if metrics {
                                if press.late() {
                                    eprintln!("diag count: late");
                                }
                                if press.missing() {
                                    eprintln!("diag count: missing");
                                }
                            }
                            // Before the log events, so a request written after the click opens a new fan.
                            if let Some(press) = click {
                                // Only presses during a mulligan screen carry a reason.
                                if view.app.metrics.is_some() {
                                    match press {
                                        Press::Toggle => eprintln!("diag press: toggle"),
                                        Press::Click(Some(doubt)) => {
                                            eprintln!("diag press: {doubt}")
                                        }
                                        Press::Click(None) => (),
                                    }
                                }
                                view.app.click(press == Press::Toggle);
                            }
                            for (at, item) in events.try_iter() {
                                match item {
                                    Ok(event) => {
                                        log_error = None;
                                        accounts.apply(&event);
                                        view.app.event_at(event, at);
                                    }
                                    Err(kind) => {
                                        log_error = Some(kind);
                                        view.app.event_at(Event::Reset, at);
                                    }
                                }
                            }
                            let pack = view.app.pack_len();
                            let fan = view.app.fan();
                            drafting = pack > 0;
                            // A fan that can no longer be laid out closes like a click, so the
                            // card from its last cell does not stay shown. Not after a click of this
                            // pass: it closed the fan already and may have folded it, and a hover
                            // from the log closes the fan into the folded view without a click.
                            if fanned && fan.is_none() && click.is_none() && !view.app.folded() {
                                view.app.click(false);
                            }
                            fanned = fan.is_some();
                            if drafting {
                                let cell = sample.zip(arena_window.zip(draft_layout)).and_then(
                                    |(s, (window, layout))| {
                                        draft::cell(window, layout, pack, s.cursor)
                                    },
                                );
                                view.app.cell(cell);
                            } else if let Some((fan, cards)) = fan {
                                let cell = sample
                                    .zip(arena_window)
                                    .and_then(|(s, window)| mulligan::card(window, fan, s.cursor))
                                    .map(|index| cards[index]);
                                view.app.cell(cell);
                            }
                            #[cfg(target_os = "macos")]
                            if screen_enabled {
                                if screen_permission && screen_worker.is_none() {
                                    screen_worker = Some(platform::screen::ScreenWorker::new(
                                        view.app.take_screen_names(),
                                    ));
                                }
                                let reply =
                                    screen_worker.as_ref().and_then(|worker| worker.try_recv());
                                let free = view.app.screen_free();
                                let actions = scan.update(
                                    Instant::now(),
                                    sample,
                                    free,
                                    screen_permission,
                                    || {
                                        platform::arena_pid()
                                            .and_then(platform::arena_window_info)
                                            .map(|(id, frame)| screen::Window { id, frame })
                                    },
                                    reply,
                                );
                                if view.app.metrics.is_some() {
                                    for diagnostic in actions.diagnostics {
                                        eprintln!("diag {diagnostic}");
                                    }
                                }
                                if let Some(request) = actions.request
                                    && let Some(worker) = &screen_worker
                                {
                                    worker.send(request);
                                }
                                if let Some(seen) = actions.seen {
                                    view.app.dispatch(Input::Seen(seen));
                                }
                            }
                            view.app.tick(Instant::now());
                            view.app.drain();
                            let mulligan = view.app.mulligan();
                            if metrics {
                                let state = if !mulligan {
                                    "diag fan: closed"
                                } else if fanned {
                                    "diag fan: open"
                                } else if view.app.folded() {
                                    "diag fan: folded"
                                } else {
                                    "diag fan: mulligan without fan"
                                };
                                if fan_state != Some(state) {
                                    fan_state = Some(state);
                                    eprintln!("{state}");
                                }
                                let text = fanned && view.app.text.is_some();
                                if text != fan_text {
                                    fan_text = text;
                                    if text {
                                        eprintln!("diag fan text: ready");
                                    } else {
                                        eprintln!("diag fan text: cleared");
                                    }
                                }
                                if !mulligan {
                                    window_state = None;
                                }
                            }
                            let shown = (view.app.revision(), sample.map(|s| s.visible), view.ui);
                            let redraw = shown != view.shown;
                            // New text over a shown panel replaces it in place instead of hiding.
                            let replace = view.app.text.is_some();
                            view.shown = shown;
                            (
                                redraw,
                                redraw && !replace && std::mem::take(&mut view.visible),
                            )
                        });
                        let Ok((redraw, hide)) = inputs else {
                            return true;
                        };
                        // Hide before layout: hiding must not wait for text shaping or a redraw.
                        if hide {
                            platform::hide(native);
                        }
                        let hidden_at = Instant::now();
                        let tick = handle.update(cx, |view, window, cx| {
                            if !view.visible
                                && let Some(metrics) = &mut view.app.metrics
                            {
                                metrics.concealed(view.shown.0, hidden_at);
                            }
                            if redraw {
                                let laid = view.app.text.as_ref().zip(view.shown.1).and_then(
                                    |(text, visible)| layout(window, text, view.ui, visible),
                                );
                                (view.layout, view.blocks) = match laid {
                                    Some((layout, blocks)) => (Some(layout), blocks),
                                    None => (None, Vec::new()),
                                };
                                cx.notify();
                            }
                            let target = match (sample, view.layout) {
                                (Some(s), Some(l)) => {
                                    let panel = Size {
                                        width: l.width as f64,
                                        height: l.height as f64,
                                    };
                                    Some(place(s.cursor, panel, s.visible))
                                }
                                _ => None,
                            };
                            let hide = target.is_none() && std::mem::take(&mut view.visible);
                            // A frame drawn on an earlier pass is already committed to the screen.
                            let reveal =
                                !view.visible && view.drawn == view.shown && target.is_some();
                            (target, hide, reveal, redraw && view.visible)
                        });
                        let Ok((target, hide, reveal, swap)) = tick else {
                            return true;
                        };
                        if hide {
                            platform::hide(native);
                        }
                        // The size changes only with the layout: while hidden, or in a swap. A resize
                        // draws inside GPUI's `displayLayer:`; a plain move goes after the drawing, so
                        // in a swap the panel and the window frame leave in one transaction.
                        let resize = target.is_some_and(|t| {
                            last.is_none_or(|l| (t.width, t.height) != (l.width, l.height))
                        });
                        if redraw && !resize {
                            platform::display(native);
                        }
                        if let Some(bounds) = target
                            && Some(bounds) != last
                        {
                            platform::position(native, bounds);
                            last = Some(bounds);
                        }
                        if reveal {
                            platform::show(native);
                            let at = Instant::now();
                            let _ = handle.update(cx, |view, _, _| {
                                view.visible = true;
                                if let Some(metrics) = &mut view.app.metrics {
                                    metrics.revealed(view.shown.0, at);
                                }
                            });
                        }
                        if redraw && resize {
                            // Usually drawn by the resize already.
                            platform::display(native);
                        }
                        if swap {
                            let drawn = handle.update(cx, |view, _, _| {
                                view.visible = view.drawn == view.shown;
                                view.visible
                            });
                            if drawn.unwrap_or(false) {
                                platform::flush();
                                let at = Instant::now();
                                let _ = handle.update(cx, |view, _, _| {
                                    if let Some(metrics) = &mut view.app.metrics {
                                        metrics.revealed(view.shown.0, at);
                                    }
                                });
                            } else {
                                platform::hide(native);
                            }
                        }
                    }
                    let status: &[&str] = match (db_error, arena, log_error) {
                        (Some(status), ..) => status,
                        (None, false, _) => &["status-waiting"],
                        (None, true, Some(ErrorKind::PermissionDenied)) => {
                            &["status-log-denied", "log-path"]
                        }
                        (None, true, Some(_)) => &["status-log-missing", "log-path"],
                        (None, true, None) => &["status-ready"],
                    };
                    #[cfg(target_os = "macos")]
                    let screen_missing = screen_enabled && !screen_permission;
                    #[cfg(target_os = "windows")]
                    let screen_missing = false;
                    #[cfg(target_os = "macos")]
                    let screen_preparing = screen_enabled
                        && screen_permission
                        && screen_worker.as_ref().is_some_and(|worker| !worker.ready());
                    #[cfg(target_os = "windows")]
                    let screen_preparing = false;
                    if menu_state != Some((status, settings, screen_missing, screen_preparing)) {
                        let alert = !matches!(status, ["status-ready"] | ["status-waiting"]);
                        menu.update(alert, status, settings, screen_missing, screen_preparing);
                        menu_state = Some((status, settings, screen_missing, screen_preparing));
                    }
                    // Not over a running game: its full screen hides the menu bar.
                    if !announced && !arena {
                        let text = format!(
                            "{}\n{}",
                            tr(settings.ui, "started"),
                            tr(settings.ui, status[0])
                        );
                        bubble = Some((menu.announce(&text), Instant::now()));
                    }
                    announced = true;
                    if bubble
                        .as_ref()
                        .is_some_and(|(_, at)| at.elapsed() >= BUBBLE)
                    {
                        bubble = None;
                    }
                    false
                });
                if quit {
                    break;
                }
            }
        })
        .detach();
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn bundled_db() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(std::env::current_exe()?
        .parent()
        .ok_or("executable directory unavailable")?
        .join("../Resources/cards.db"))
}

#[cfg(target_os = "windows")]
fn bundled_db() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(overlay::windows::bundled_db(&std::env::current_exe()?)
        .ok_or("executable directory unavailable")?)
}

// Player.log and the settings file.
#[cfg(target_os = "macos")]
fn locations() -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?);
    Ok((
        home.join("Library/Logs/Wizards Of The Coast/MTGA/Player.log"),
        home.join("Library/Application Support/MTGA Overlay/settings.conf"),
    ))
}

#[cfg(target_os = "windows")]
fn locations() -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
    let profile = std::env::var_os("USERPROFILE").ok_or("USERPROFILE unavailable")?;
    let appdata = std::env::var_os("APPDATA").ok_or("APPDATA unavailable")?;
    Ok(overlay::windows::locations(
        profile.as_ref(),
        appdata.as_ref(),
    ))
}

// Opens the hint window, hidden by opacity on macOS and kept hidden on Windows, and starts reading
// Player.log.
fn start(cx: &mut gpui::App, app: App, ui: Lang, log: PathBuf) -> Started {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        // Accounts of the previous session let a login be matched before this session's first match.
        if let Ok(mut file) = File::open(log.with_file_name("Player-prev.log")) {
            let at = Instant::now();
            let mut decoder = Decoder::default();
            let mut buf = [0; 65536];
            while let Ok(n @ 1..) = file.read(&mut buf) {
                for event in decoder.push(&buf[..n]) {
                    if matches!(event, Event::Account(..)) && tx.send((at, Ok(event))).is_err() {
                        return;
                    }
                }
            }
        }
        let mut tail = Tail::new(log);
        let mut failed = false;
        loop {
            let result = tail.poll();
            // Arrival time of every event read in this poll.
            let at = Instant::now();
            match result {
                Ok(events) => {
                    failed = false;
                    for event in events {
                        if tx.send((at, Ok(event))).is_err() {
                            return;
                        }
                    }
                }
                Err(e) if !failed => {
                    eprintln!("Player.log: {e}");
                    failed = true;
                    if tx.send((at, Err(e.kind()))).is_err() {
                        return;
                    }
                }
                Err(_) => (),
            }
            thread::sleep(Duration::from_millis(if failed { 1000 } else { 10 }));
        }
    });
    mana::register(
        cx.text_system(),
        include_bytes!("../resources/mana/mana.ttf"),
    );
    let bounds = Bounds::centered(None, size(px(INITIAL as f32), px(INITIAL as f32)), cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                #[cfg(target_os = "macos")]
                titlebar: None,
                // A frame GPUI leaves to Windows, removed by `configure`; GPUI's own frameless mode
                // keeps borders inside the window. Shown later by `show`, which never activates:
                // GPUI shows a window by placement and can take the focus from Arena.
                #[cfg(target_os = "windows")]
                titlebar: Some(gpui::TitlebarOptions {
                    title: None,
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                focus: false,
                show: cfg!(target_os = "macos"),
                kind: gpui::WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            |_window, cx| {
                #[cfg(target_os = "macos")]
                platform::configure(_window);
                cx.new(|_| Hint {
                    app,
                    ui,
                    layout: None,
                    blocks: Vec::new(),
                    shown: (0, None, ui),
                    drawn: (0, None, ui),
                    visible: false,
                })
            },
        )
        .expect("overlay window");
    let native = handle
        .update(cx, |_, window, _| platform::native(window))
        .ok()
        .flatten()
        .expect("native overlay window");
    platform::hide(&native);
    (handle, rx, native)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::Flavor;

    #[test]
    fn cost_and_power_are_hidden_rules_kept() {
        let text = Text {
            name: "Карта".into(),
            cost: "{1}{U}".into(),
            type_line: "Существо — Волшебник".into(),
            rules: "{T}: цель получает +1/+1.".into(),
            characteristics: "2/3".into(),
            lang: Lang::Ru,
            source: "ai".into(),
            flavor: Some(Flavor {
                text: "Цитата".into(),
                attribution: None,
                lang: Lang::En,
                source: "en".into(),
            }),
            faces: Vec::new(),
        };
        let texts: Vec<_> = blocks(&text, Lang::Ru, true, false)
            .into_iter()
            .map(|b| b.text)
            .collect();
        assert_eq!(texts[0], "Карта");
        assert!(texts.iter().all(|t| !t.contains("{1}{U}") && t != "2/3"));
        // Without the registered font the rules keep their original tokens.
        assert!(texts.contains(&"{T}: цель получает +1/+1.".to_string()));
    }

    #[test]
    fn saga_chapters_are_separate_rule_blocks() {
        let text = Text {
            name: "Сага".into(),
            cost: String::new(),
            type_line: "Чары — Сага".into(),
            rules: "Первая глава.\nВторая глава.\nТретья глава.".into(),
            characteristics: String::new(),
            lang: Lang::Ru,
            source: "ai".into(),
            flavor: None,
            faces: Vec::new(),
        };
        let blocks = blocks(&text, Lang::Ru, true, false);
        let rules: Vec<_> = blocks
            .iter()
            .filter(|b| b.size == 16. && b.color == TEXT)
            .map(|b| b.text.as_str())
            .collect();
        assert_eq!(rules, ["Первая глава.", "Вторая глава.", "Третья глава."]);
    }

    #[test]
    fn mana_glyphs_belong_to_the_second_rule_line() {
        let blocks = rule_blocks("Первая строка.\nОплатите {2}{W} сейчас.", |_| true);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].glyphs.is_empty());
        let second = &blocks[1];
        assert_eq!(second.glyphs.len(), 2);
        let symbols: Vec<_> = second
            .glyphs
            .iter()
            .map(|g| second.text[g.range.clone()].to_string())
            .collect();
        assert_eq!(symbols, ["\u{e607}", "\u{e600}"]);
        assert_eq!(second.text, "Оплатите \u{e607}\u{e600} сейчас.");
    }

    #[test]
    fn screen_side_is_rendered_below_main_with_one_shared_source() {
        let main = Text {
            name: "Emeria's Call".into(),
            cost: String::new(),
            type_line: "Sorcery".into(),
            rules: "Front rules.".into(),
            characteristics: String::new(),
            lang: Lang::Ru,
            source: "ai".into(),
            flavor: None,
            faces: Vec::new(),
        };
        let face = Text {
            name: "Emeria, Shattered Skyclave".into(),
            cost: String::new(),
            type_line: "Land".into(),
            rules: "Back rules.".into(),
            characteristics: String::new(),
            lang: Lang::Ru,
            source: "ai".into(),
            flavor: None,
            faces: Vec::new(),
        };
        let text = Text {
            faces: vec![face],
            ..main
        };
        let blocks = blocks(&text, Lang::Ru, true, false);
        let texts: Vec<_> = blocks.iter().map(|b| b.text.as_str()).collect();
        let main_at = texts.iter().position(|&t| t == "Emeria's Call").unwrap();
        let sep_at = texts.iter().position(|&t| t == FACE_SEPARATOR).unwrap();
        let face_at = texts
            .iter()
            .position(|&t| t == "Emeria, Shattered Skyclave")
            .unwrap();
        assert!(main_at < sep_at && sep_at < face_at);
        assert!(texts.contains(&"Front rules."));
        assert!(texts.contains(&"Back rules."));
        let all = texts.join("\n");
        assert_eq!(all.matches("Правила · ИИ").count(), 1);
    }

    #[test]
    fn windows_wording_replaces_only_its_platform() {
        let expected = if cfg!(target_os = "windows") {
            "Ready · hold Alt over a card"
        } else {
            "Ready · hold Option over a card"
        };
        assert_eq!(tr(Lang::En, "status-ready"), expected);
        let keys = [
            "started",
            "status-ready",
            "log-path",
            "status-db-missing",
            "status-db-damaged",
        ];
        for lang in [Lang::En, Lang::Ru] {
            for key in keys {
                assert!(!tr(lang, key).is_empty(), "{key}");
                assert!(!tr(lang, &format!("{key}-windows")).is_empty(), "{key}");
            }
        }
    }
}
