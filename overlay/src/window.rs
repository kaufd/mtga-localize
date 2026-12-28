use crate::{Point, Rect, Size};

const CURSOR_OFFSET: f64 = 12.0;

/// Places a hint next to the cursor, preferring down and right, while keeping it visible.
pub fn place(cursor: Point, size: Size, visible: Rect) -> Rect {
    let x = if cursor.x + CURSOR_OFFSET + size.width <= visible.right() {
        cursor.x + CURSOR_OFFSET
    } else {
        cursor.x - CURSOR_OFFSET - size.width
    };
    let y = if cursor.y + CURSOR_OFFSET + size.height <= visible.bottom() {
        cursor.y + CURSOR_OFFSET
    } else {
        cursor.y - CURSOR_OFFSET - size.height
    };
    let max_x = (visible.right() - size.width).max(visible.x);
    let max_y = (visible.bottom() - size.height).max(visible.y);
    Rect::new(
        x.clamp(visible.x, max_x),
        y.clamp(visible.y, max_y),
        size.width,
        size.height,
    )
}

#[cfg(target_os = "macos")]
pub fn run_probe() {
    use crate::macos::Platform;
    use gpui::{
        Application, Bounds, Context, SharedString, Window, WindowBounds, WindowOptions, div,
        point, prelude::*, px, rgba, size,
    };

    struct ProbeView {
        label: SharedString,
    }

    impl Render for ProbeView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .bg(rgba(0x1e1e2ed9))
                .flex()
                .items_center()
                .justify_center()
                .text_color(gpui::white())
                .child(self.label.clone())
        }
    }

    let platform = Platform::new();
    let placement = match platform.sample() {
        Ok(sample) => {
            let rect = place(
                sample.cursor,
                Size {
                    width: 320.0,
                    height: 160.0,
                },
                sample.visible,
            );
            println!(
                "cursor=({}, {}) visible=({}, {}, {}, {}) arena_focused={} option={}",
                sample.cursor.x,
                sample.cursor.y,
                sample.visible.x,
                sample.visible.y,
                sample.visible.width,
                sample.visible.height,
                sample.arena_focused,
                sample.option
            );
            Some(rect)
        }
        Err(error) => {
            eprintln!("platform sample failed: {error}");
            None
        }
    };

    println!("probe window is click-through; press Ctrl+C in the terminal to stop");
    Application::new().run(move |cx| {
        let bounds = match placement {
            Some(rect) => Bounds::new(
                point(px(rect.x as f32), px(rect.y as f32)),
                size(px(rect.width as f32), px(rect.height as f32)),
            ),
            None => Bounds::centered(None, size(px(320.0), px(160.0)), cx),
        };
        cx.open_window(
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
                crate::macos::configure(window);
                cx.new(|_| ProbeView {
                    label: "MTGA overlay probe".into(),
                })
            },
        )
        .expect("failed to open probe window");
    });
}

#[cfg(not(target_os = "macos"))]
pub fn run_probe() {
    eprintln!("probe is available only on macOS");
}
