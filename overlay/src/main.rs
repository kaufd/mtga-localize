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
use objc2::{rc::Retained, runtime::AnyObject};
use overlay::{
    Rect, Size,
    app::App,
    draft,
    macos::{self, Platform},
    place,
    settings::Settings,
};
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

pub fn tr(lang: Lang, key: &str) -> &'static str {
    let file = match lang {
        Lang::En => include_str!("../resources/en.ftl"),
        Lang::Ru => include_str!("../resources/ru.ftl"),
    };
    file.lines()
        .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
        .map(str::trim)
        .unwrap_or("")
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
        let (rules, glyphs) = mana::convert(&text.rules, mana::has);
        blocks.push(Block {
            glyphs,
            ..block(rules, 16., TEXT)
        });
    }
    let mut sources = label(ui, "rules", &text.source);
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
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?);
    let log = home.join("Library/Logs/Wizards Of The Coast/MTGA/Player.log");
    let config = home.join("Library/Application Support/MTGA Overlay/settings.conf");
    Application::new().run(move |cx| {
        let mut settings = Settings::load(&config, &menu::locale());
        let menu = Menu::new();
        let (db_error, hint) = match Catalog::open(&db) {
            Ok(catalog) => (
                None,
                Some(start(
                    cx,
                    App::new(catalog, settings.card),
                    settings.ui,
                    log,
                )),
            ),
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
            let mut arena = false;
            let mut arena_checked: Option<Instant> = None;
            let mut log_error: Option<ErrorKind> = None;
            let mut last: Option<Rect> = None;
            let _activity = macos::latency_critical();
            let mut fast = false;
            let mut accounts = Accounts::default();
            // Arena window and draft layout, read at most once a second while a pack is open.
            let mut drafting = false;
            let mut grid: Option<(Rect, i64)> = None;
            let mut grid_checked: Option<Instant> = None;
            loop {
                // Fast polling only while Arena is focused, so release and focus loss hide at once.
                Timer::after(Duration::from_millis(if fast { 12 } else { 250 })).await;
                // AppKit objects autoreleased by this pass are freed here, not by whatever pool
                // the dispatch queue happens to drain.
                let quit = objc2::rc::autoreleasepool(|_| {
                    if arena_checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                        arena = menu::arena_running();
                        arena_checked = Some(Instant::now());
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
                        if !drafting {
                            grid = None;
                            grid_checked = None;
                        } else if grid_checked
                            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
                        {
                            grid = macos::arena_pid().and_then(macos::arena_window).and_then(
                                |window| {
                                    accounts
                                        .current
                                        .as_deref()
                                        .and_then(macos::column_view)
                                        .map(|layout| (window, layout))
                                },
                            );
                            grid_checked = Some(Instant::now());
                        }
                        let inputs = handle.update(cx, |view, _, _| {
                            if let Some(Pick::Card(lang)) = pick {
                                view.app.dispatch(Input::Lang(lang));
                            }
                            view.ui = settings.ui;
                            view.app.sample(
                                sample.is_some_and(|s| s.arena_focused),
                                sample.is_some_and(|s| s.option),
                            );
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
                            drafting = pack > 0;
                            if drafting {
                                let cell = sample.zip(grid).and_then(|(s, (window, layout))| {
                                    draft::cell(window, layout, pack, s.cursor)
                                });
                                view.app.cell(cell);
                            }
                            view.app.tick(Instant::now());
                            view.app.drain();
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
                            macos::hide(native);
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
                            macos::hide(native);
                        }
                        // The size changes only with the layout: while hidden, or in a swap. A resize
                        // draws inside GPUI's `displayLayer:`; a plain move goes after the drawing, so
                        // in a swap the panel and the window frame leave in one transaction.
                        let resize = target.is_some_and(|t| {
                            last.is_none_or(|l| (t.width, t.height) != (l.width, l.height))
                        });
                        if redraw && !resize {
                            macos::display(native);
                        }
                        if let Some(bounds) = target
                            && Some(bounds) != last
                        {
                            macos::position(native, bounds);
                            last = Some(bounds);
                        }
                        if reveal {
                            macos::show(native);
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
                            macos::display(native);
                        }
                        if swap {
                            let drawn = handle.update(cx, |view, _, _| {
                                view.visible = view.drawn == view.shown;
                                view.visible
                            });
                            if drawn.unwrap_or(false) {
                                macos::flush();
                                let at = Instant::now();
                                let _ = handle.update(cx, |view, _, _| {
                                    if let Some(metrics) = &mut view.app.metrics {
                                        metrics.revealed(view.shown.0, at);
                                    }
                                });
                            } else {
                                macos::hide(native);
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
                    if menu_state != Some((status, settings)) {
                        let alert = !matches!(status, ["status-ready"] | ["status-waiting"]);
                        menu.update(alert, status, settings);
                        menu_state = Some((status, settings));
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

fn bundled_db() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(std::env::current_exe()?
        .parent()
        .ok_or("executable directory unavailable")?
        .join("../Resources/cards.db"))
}

// Opens the always-ordered-in hint window, hidden by opacity, and starts reading Player.log.
fn start(
    cx: &mut gpui::App,
    app: App,
    ui: Lang,
    log: PathBuf,
) -> (
    gpui::WindowHandle<Hint>,
    mpsc::Receiver<(Instant, Result<Event, ErrorKind>)>,
    Retained<AnyObject>,
) {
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
                titlebar: None,
                focus: false,
                show: true,
                kind: gpui::WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            |window, cx| {
                macos::configure(window);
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
        .update(cx, |_, window, _| macos::native(window))
        .ok()
        .flatten()
        .expect("native overlay window");
    macos::hide(&native);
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
}
