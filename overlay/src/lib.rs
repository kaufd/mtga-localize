pub mod draft;
pub mod mulligan;
pub mod screen;
pub mod window;
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

pub use window::place;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    pub fn contains_rect(self, other: Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
}

// Cursor as fractions of the play area. Arena draws a 16:9 play area centred in its window;
// the window and the cursor share one coordinate system: on macOS, points from the main display's
// top-left corner; on Windows, see `windows::logical`.
pub fn area(window: Rect, cursor: Point) -> Point {
    let width = window.width.min(window.height * 16. / 9.);
    let height = width * 9. / 16.;
    Point {
        x: (cursor.x - window.x - (window.width - width) / 2.) / width,
        y: (cursor.y - window.y - (window.height - height) / 2.) / height,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub left: bool,
    pub right: bool,
}

impl Modifiers {
    pub fn held(self) -> bool {
        self.left || self.right
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub arena_focused: bool,
    pub option: bool,
    pub cursor: Point,
    pub visible: Rect,
    // Left button presses, since login on macOS and since start on Windows; a counter keeps a press
    // shorter than the poll.
    pub clicks: u32,
    // Scroll wheel events on macOS; Windows has no scroll counter and reports zero.
    pub scrolls: u32,
    // The left button is held down now.
    pub pressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformError {
    Unavailable,
}

impl std::fmt::Display for PlatformError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("platform state unavailable"),
        }
    }
}

impl std::error::Error for PlatformError {}
pub mod app;
pub mod metrics;
pub mod replay;
pub mod settings;
