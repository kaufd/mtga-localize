use crate::{Point, Rect, Sample, area};
use engine::Fan;

// Top-left and bottom-left corners of each card in a 1600×900 play area, left to right, with the
// card width along its top edge. Each card lies over its left neighbour.
type Corners = [(f64, f64); 2];
const KEEP: (f64, [Corners; 7]) = (
    258.,
    [
        [(52., 307.), (126., 695.)],
        [(246., 261.), (300., 655.)],
        [(449., 226.), (478., 628.)],
        [(655., 205.), (656., 612.)],
        [(862., 203.), (836., 608.)],
        [(1068., 215.), (1017., 618.)],
        [(1279., 242.), (1197., 629.)],
    ],
);
const RETURN: (f64, [Corners; 7]) = (
    232.,
    [
        [(666., 345.), (746., 652.)],
        [(776., 310.), (832., 632.)],
        [(887., 290.), (915., 619.)],
        [(998., 268.), (1000., 601.)],
        [(1117., 267.), (1090., 599.)],
        [(1236., 270.), (1182., 605.)],
        [(1358., 273.), (1281., 604.)],
    ],
);
// The corners were marked on screenshots within 6 units, so the edges of a card over its
// neighbour stay blank.
const MARGIN: f64 = 8.;

// View Battlefield and View Browser in the 1600×900 play area, on both screens: the strip inside
// both buttons on 6 frames at two scales.
const TOGGLE: (f64, f64, f64, f64) = (1320., 1505., 59., 90.);

// Whether the cursor is on the button that folds and unfolds the fan.
pub fn on_toggle(window: Rect, cursor: Point) -> bool {
    let (left, right, top, bottom) = TOGGLE;
    let at = area(window, cursor);
    (left..=right).contains(&(at.x * 1600.)) && (top..=bottom).contains(&(at.y * 900.))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    // A confirmed press on View Battlefield or View Browser.
    Toggle,
    // A plain click. While a mulligan screen is open or folded, the first check the press failed,
    // for the diagnostics output.
    Click(Option<&'static str>),
}

// Polls to wait for the click counter of a press seen without it.
const COUNT_WAIT: u32 = 40;

// State of the left button across polls: the full-screen window of a confirmed press held down,
// presses seen whose counter has not arrived yet, and how many polls that wait has lasted.
#[derive(Default)]
pub struct PressState {
    held: Option<Rect>,
    uncounted: u32,
    age: u32,
    late: bool,
    missing: bool,
}

impl PressState {
    pub fn held(&self) -> Option<Rect> {
        self.held
    }

    // A press's counter arrived after its front in this poll.
    pub fn late(&self) -> bool {
        self.late
    }

    // A wait for a press's counter expired in this poll.
    pub fn missing(&self) -> bool {
        self.missing
    }

    fn expect(&mut self) {
        if self.uncounted == 0 {
            self.age = 0;
        }
        self.uncounted += 1;
    }
}

// One poll of the left button. A press on View Battlefield or View Browser, made while a mulligan
// screen is open, folded or of unknown view, toggles the fan at its release: the cursor is on the
// button at the poll before the press, at the press while the button is still down, and at the
// release, with Arena focused throughout, the same full-screen window and no other press. `state`
// keeps the held window and the presses whose click counter is still expected. The counter only
// cancels an expectation or reports a press the polls missed; `window` reads the full-screen Arena
// window and is called only while a mulligan screen is open, folded or unknown. Returns `None` for
// nothing to do yet.
pub fn press(
    state: &mut PressState,
    mulligan: bool,
    before: Option<Sample>,
    now: Option<Sample>,
    presses: u32,
    window: impl FnOnce() -> Option<Rect>,
) -> Option<Press> {
    state.late = false;
    state.missing = false;
    if state.uncounted > 0 {
        state.age += 1;
        if state.age >= COUNT_WAIT {
            state.uncounted = 0;
            state.age = 0;
            state.missing = true;
        }
    }
    let mut rest = presses;
    if rest > 0 && state.uncounted > 0 {
        let absorbed = rest.min(state.uncounted);
        state.uncounted -= absorbed;
        rest -= absorbed;
        state.late = true;
        if state.uncounted == 0 {
            state.age = 0;
        }
    }
    let steady = before
        .zip(now)
        .is_some_and(|(b, n)| b.arena_focused && n.arena_focused);
    let on = |s: Sample, window: Rect| on_toggle(window, s.cursor);
    if let Some(w) = state.held.take() {
        let doubt = match now {
            None => Some("sample"),
            Some(_) if !mulligan => Some("closed"),
            Some(n) => first_doubt(&[
                (before.is_some(), "sample"),
                (steady, "focus"),
                (rest == 0, "presses"),
                (on(n, w), "off"),
                (window() == Some(w), "window"),
            ]),
        };
        return match doubt {
            Some(doubt) => Some(Press::Click(Some(doubt))),
            None if now.is_some_and(|n| n.pressed) => {
                state.held = Some(w);
                None
            }
            None => Some(Press::Toggle),
        };
    }
    let n = now.filter(|n| n.arena_focused)?;
    if !mulligan {
        return (rest > 0).then_some(Press::Click(None));
    }
    let front = n.pressed && before.is_none_or(|b| !b.pressed);
    if front {
        if rest == 0 {
            state.expect();
        }
        let doubt = first_doubt(&[
            (before.is_some(), "sample"),
            (steady, "focus"),
            (rest <= 1, "presses"),
        ]);
        if doubt.is_some() {
            return Some(Press::Click(doubt));
        }
        let w = window();
        let doubt = first_doubt(&[
            (w.is_some(), "window"),
            (w.zip(before).is_some_and(|(w, b)| on(b, w)), "before off"),
            (w.is_some_and(|w| on(n, w)), "off"),
        ]);
        return match doubt {
            Some(doubt) => Some(Press::Click(Some(doubt))),
            None => {
                state.held = w;
                None
            }
        };
    }
    if rest > 0 {
        let both_pressed = before.is_some_and(|b| b.pressed && n.pressed);
        let reason = if both_pressed {
            "before pressed"
        } else {
            "short"
        };
        return Some(Press::Click(Some(reason)));
    }
    None
}

fn first_doubt(checks: &[(bool, &'static str)]) -> Option<&'static str> {
    checks.iter().find(|(ok, _)| !ok).map(|&(_, doubt)| doubt)
}

// Point in the frame of a card: along its top edge, down its left edge, and the card height.
fn local([(left, top), (bottom_left, bottom)]: Corners, x: f64, y: f64) -> (f64, f64, f64) {
    let (dx, dy) = (bottom_left - left, bottom - top);
    let height = dx.hypot(dy);
    let (ux, uy) = (dx / height, dy / height);
    let (px, py) = (x - left, y - top);
    (px * uy - py * ux, px * ux + py * uy, height)
}

// Place of the hand card under the cursor in Arena's fan, counted from the left.
pub fn card(window: Rect, fan: Fan, cursor: Point) -> Option<usize> {
    let (width, cards) = match fan {
        Fan::Keep => KEEP,
        Fan::Return => RETURN,
    };
    let at = area(window, cursor);
    let (x, y) = (at.x * 1600., at.y * 900.);
    let near_edge = cards[1..].iter().any(|&card| {
        let (along, down, height) = local(card, x, y);
        let left = along.abs() < MARGIN && (0. ..=height).contains(&down);
        // The left neighbour shows 2-7 units above and below the card on top of it.
        let ends = (0. ..=width).contains(&along)
            && (down.abs() < MARGIN || (down - height).abs() < MARGIN);
        left || ends
    });
    if near_edge {
        return None;
    }
    (0..cards.len()).rev().find(|&index| {
        let (along, down, height) = local(cards[index], x, y);
        (0. ..=width).contains(&along) && (0. ..=height).contains(&down)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1600.,
        height: 900.,
    };

    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn middle(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
        ((a.0 + b.0) / 2., (a.1 + b.1) / 2.)
    }

    // Middle of the strip between a card's left edge and the next card's left edge.
    fn visible_centre((width, cards): (f64, [Corners; 7]), index: usize) -> Point {
        let left = middle(cards[index][0], cards[index][1]);
        let right = match cards.get(index + 1) {
            Some(next) => middle(next[0], next[1]),
            None => (left.0 + width, left.1),
        };
        let (x, y) = middle(left, right);
        point(x, y)
    }

    #[test]
    fn centre_of_each_visible_card() {
        for (fan, layout) in [(Fan::Keep, KEEP), (Fan::Return, RETURN)] {
            for index in 0..7 {
                let cursor = visible_centre(layout, index);
                assert_eq!(card(WINDOW, fan, cursor), Some(index), "{fan:?} {index}");
            }
        }
    }

    #[test]
    fn overlap_belongs_to_the_card_on_top() {
        // Inside both the third and the fourth card on the keep screen, right of the fourth's edge.
        let (x, y) = middle(KEEP.1[3][0], KEEP.1[3][1]);
        let cursor = point(x + 20., y);
        assert_eq!(card(WINDOW, Fan::Keep, cursor), Some(3));
    }

    #[test]
    fn edges_between_cards_and_outside_the_fan_are_blank() {
        let (x, y) = middle(KEEP.1[3][0], KEEP.1[3][1]);
        assert_eq!(card(WINDOW, Fan::Keep, point(x, y)), None);
        assert_eq!(card(WINDOW, Fan::Keep, point(x - 5., y)), None);
        assert_eq!(card(WINDOW, Fan::Keep, point(x + 5., y)), None);
        // Above and below the fourth card, and the library on the left.
        assert_eq!(card(WINDOW, Fan::Keep, point(x + 100., 190.)), None);
        assert_eq!(card(WINDOW, Fan::Keep, point(x + 100., 630.)), None);
        assert_eq!(card(WINDOW, Fan::Keep, point(20., 450.)), None);
        assert_eq!(card(WINDOW, Fan::Return, point(300., 450.)), None);
    }

    #[test]
    fn bottom_edge_over_the_left_neighbour_is_blank() {
        // 100 units along the bottom edge of the second keep card, then up its left edge.
        let [(left, top), (bottom_left, bottom)] = KEEP.1[1];
        let height = (bottom_left - left).hypot(bottom - top);
        let (ux, uy) = ((bottom_left - left) / height, (bottom - top) / height);
        let at = |up: f64| {
            point(
                bottom_left + 100. * uy - up * ux,
                bottom - 100. * ux - up * uy,
            )
        };
        assert_eq!(card(WINDOW, Fan::Keep, at(3.)), None);
        assert_eq!(card(WINDOW, Fan::Keep, at(-3.)), None);
        assert_eq!(card(WINDOW, Fan::Keep, at(20.)), Some(1));
    }

    // A poll of a focused Arena with the cursor on the button, the button up and no presses yet.
    fn poll() -> Sample {
        Sample {
            arena_focused: true,
            option: false,
            cursor: point(1412., 74.),
            visible: WINDOW,
            clicks: 0,
            scrolls: 0,
            pressed: false,
        }
    }

    fn down(clicks: u32) -> Sample {
        Sample {
            clicks,
            pressed: true,
            ..poll()
        }
    }

    fn up(clicks: u32) -> Sample {
        Sample {
            clicks,
            pressed: false,
            ..poll()
        }
    }

    // Feeds consecutive polls; the window of each poll comes from `windows`, or `WINDOW`.
    fn drive(state: &mut PressState, polls: &[Sample], windows: &[Rect]) -> Vec<Option<Press>> {
        (1..polls.len())
            .map(|i| {
                let presses = polls[i].clicks - polls[i - 1].clicks;
                let window = windows.get(i).copied().unwrap_or(WINDOW);
                press(
                    state,
                    true,
                    Some(polls[i - 1]),
                    Some(polls[i]),
                    presses,
                    || Some(window),
                )
            })
            .collect()
    }

    fn run(polls: &[Sample], windows: &[Rect]) -> Vec<Option<Press>> {
        drive(&mut PressState::default(), polls, windows)
    }

    fn click(doubt: &'static str) -> Option<Press> {
        Some(Press::Click(Some(doubt)))
    }

    #[test]
    fn press_and_release_on_the_button_toggles() {
        let up = Sample {
            clicks: 1,
            ..poll()
        };
        assert_eq!(
            run(&[poll(), down(1), down(1), up], &[]),
            [None, None, Some(Press::Toggle)]
        );
    }

    #[test]
    fn doubtful_presses_are_plain_clicks() {
        let up = Sample {
            clicks: 1,
            ..poll()
        };
        let off = |s: Sample| Sample {
            cursor: point(1412., 120.),
            ..s
        };
        let unfocused = |s: Sample| Sample {
            arena_focused: false,
            ..s
        };
        // Shorter than a poll: no measurement while the button is down.
        assert_eq!(run(&[poll(), up], &[]), [click("short")]);
        // Moved off the button before the release.
        assert_eq!(
            run(&[poll(), down(1), off(down(1))], &[]),
            [None, click("off")]
        );
        // Started off the button.
        assert_eq!(run(&[off(poll()), down(1)], &[]), [click("before off")]);
        // Focus lost while held.
        assert_eq!(
            run(&[poll(), down(1), unfocused(down(1))], &[]),
            [None, click("focus")]
        );
        // The click that brings Arena to the front.
        assert_eq!(run(&[unfocused(poll()), down(1)], &[]), [click("focus")]);
        // The window changed while held.
        let moved = Rect::new(0., 33., 1600., 900.);
        assert_eq!(
            run(&[poll(), down(1), down(1)], &[WINDOW, WINDOW, moved]),
            [None, click("window")]
        );
        // A second press while held, and two presses within one poll.
        assert_eq!(
            run(&[poll(), down(1), down(2)], &[]),
            [None, click("presses")]
        );
        assert_eq!(run(&[poll(), down(2)], &[]), [click("presses")]);
    }

    #[test]
    fn failed_poll_before_a_press_is_not_a_focus_doubt() {
        let mut state = PressState::default();
        let click = press(&mut state, true, None, Some(down(1)), 1, || Some(WINDOW));
        assert_eq!(
            (click, state.held),
            (Some(Press::Click(Some("sample"))), None)
        );
    }

    #[test]
    fn unfocused_arena_gives_nothing_and_keeps_no_count() {
        let unfocused = |s: Sample| Sample {
            arena_focused: false,
            ..s
        };
        let cases: &[&[Sample]] = &[
            &[unfocused(poll()), unfocused(down(1))],
            &[unfocused(poll()), unfocused(down(0)), unfocused(up(1))],
            &[unfocused(poll()), unfocused(up(1))],
        ];
        for polls in cases {
            let mut state = PressState::default();
            for i in 1..polls.len() {
                let presses = polls[i].clicks - polls[i - 1].clicks;
                let step = press(
                    &mut state,
                    true,
                    Some(polls[i - 1]),
                    Some(polls[i]),
                    presses,
                    || panic!("window read while Arena is unfocused"),
                );
                assert_eq!(step, None);
                assert_eq!(state.uncounted, 0);
            }
        }
    }

    #[test]
    fn outside_the_mulligan_a_press_is_a_click_without_reading_the_window() {
        let mut state = PressState::default();
        let click = press(&mut state, false, Some(poll()), Some(down(1)), 1, || {
            panic!("window read outside the mulligan")
        });
        assert_eq!((click, state.held), (Some(Press::Click(None)), None));
    }

    #[test]
    fn counter_absent_at_front_toggles_once_when_it_arrives_later() {
        // During the hold.
        let mut state = PressState::default();
        assert_eq!(
            drive(&mut state, &[poll(), down(0), down(1), up(1)], &[]),
            [None, None, Some(Press::Toggle)]
        );
        // After the release.
        let mut state = PressState::default();
        assert_eq!(
            drive(&mut state, &[poll(), down(0), up(0), up(1)], &[]),
            [None, Some(Press::Toggle), None]
        );
        // With the front.
        let mut state = PressState::default();
        assert_eq!(
            drive(&mut state, &[poll(), down(1), down(1), up(1)], &[]),
            [None, None, Some(Press::Toggle)]
        );
    }

    #[test]
    fn late_count_of_a_click_already_reported_is_ignored() {
        let off = |s: Sample| Sample {
            cursor: point(1412., 120.),
            ..s
        };
        // Doubtful front without counter, then its count arrives.
        let mut state = PressState::default();
        assert_eq!(
            drive(
                &mut state,
                &[off(poll()), down(0), off(up(0)), off(up(1))],
                &[]
            ),
            [click("before off"), None, None]
        );
        // Doubt during the hold, then its count arrives.
        let mut state = PressState::default();
        assert_eq!(
            drive(
                &mut state,
                &[poll(), down(0), off(down(0)), off(up(1))],
                &[]
            ),
            [None, click("off"), None]
        );
    }

    #[test]
    fn extra_count_after_toggle_is_a_click() {
        assert_eq!(
            run(&[poll(), down(1), up(1), up(2)], &[]),
            [None, Some(Press::Toggle), click("short")]
        );
    }

    #[test]
    fn unseen_press_while_pressed_in_both_polls_is_before_pressed() {
        let off = |s: Sample| Sample {
            cursor: point(1412., 120.),
            ..s
        };
        assert_eq!(
            run(&[off(poll()), down(1), down(2)], &[]),
            [click("before off"), click("before pressed")]
        );
    }

    #[test]
    fn expired_wait_does_not_absorb_a_new_press() {
        let off = |s: Sample| Sample {
            cursor: point(1412., 120.),
            ..s
        };
        let idle = off(up(0));
        let mut state = PressState::default();
        let first = press(
            &mut state,
            true,
            Some(off(poll())),
            Some(down(0)),
            0,
            || Some(WINDOW),
        );
        assert_eq!(first, click("before off"));
        for _ in 0..39 {
            assert_eq!(
                press(&mut state, true, Some(idle), Some(idle), 0, || Some(WINDOW)),
                None
            );
            assert!(!state.missing());
        }
        assert_eq!(
            press(&mut state, true, Some(idle), Some(idle), 0, || Some(WINDOW)),
            None
        );
        assert!(state.missing());
        let next = press(&mut state, true, Some(idle), Some(off(up(1))), 1, || {
            Some(WINDOW)
        });
        assert_eq!(next, click("short"));
        assert!(!state.late());
    }

    #[test]
    fn two_plain_presses_toggle_twice() {
        assert_eq!(
            run(&[poll(), down(1), up(1), down(2), up(2)], &[]),
            [None, Some(Press::Toggle), None, Some(Press::Toggle)]
        );
    }

    #[test]
    fn toggle_button_strip() {
        assert!(on_toggle(WINDOW, point(1412., 74.)));
        assert!(on_toggle(WINDOW, point(1320., 59.)));
        assert!(!on_toggle(WINDOW, point(1412., 95.)));
        assert!(!on_toggle(WINDOW, point(1310., 74.)));
        // The notched full screen: the area starts 56 points below the window top.
        let window = Rect::new(0., 33., 1728., 1084.);
        let scale = 1728. / 1600.;
        assert!(on_toggle(
            window,
            point(1412. * scale, 33. + 56. + 74. * scale)
        ));
        assert!(!on_toggle(window, point(1412. * scale, 33. + 74. * scale)));
    }

    #[test]
    fn play_area_is_centred_in_a_taller_window() {
        // A 1728×1084 window under the notch: the 1728×972 area starts 56 points lower.
        let window = Rect::new(0., 33., 1728., 1084.);
        let scale = 1728. / 1600.;
        // Near the top of the fourth card: without the offset it falls above the fan.
        let cursor = point(755. * scale, 33. + 56. + 215. * scale);
        assert_eq!(card(window, Fan::Keep, cursor), Some(3));
        assert_eq!(
            card(window, Fan::Keep, point(755. * scale, 215. * scale)),
            None
        );
    }
}
