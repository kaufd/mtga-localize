use overlay::{Modifiers, Point, Rect, Size, place};

#[test]
fn modifiers() {
    let mut observed = [false; 4];
    let mut state = Modifiers::default();
    let steps = [(true, false), (true, true), (false, true), (false, false)];
    for (index, (left, right)) in steps.into_iter().enumerate() {
        state.left = left;
        state.right = right;
        observed[index] = state.held();
    }
    let held = observed;
    assert_eq!(held, [true, true, true, false]);
}

#[test]
fn edges() {
    let size = Size {
        width: 320.0,
        height: 180.0,
    };
    for visible in [
        Rect::new(0.0, 0.0, 1440.0, 900.0),
        Rect::new(-1440.0, -120.0, 1440.0, 900.0),
    ] {
        for cursor in [
            Point {
                x: visible.x,
                y: visible.y,
            },
            Point {
                x: visible.right() - 1.0,
                y: visible.y,
            },
            Point {
                x: visible.x,
                y: visible.bottom() - 1.0,
            },
            Point {
                x: visible.right() - 1.0,
                y: visible.bottom() - 1.0,
            },
        ] {
            let bounds = place(cursor, size, visible);
            assert!(visible.contains_rect(bounds));
        }
    }
}

#[test]
fn prefers_lower_right() {
    let visible = Rect::new(0.0, 0.0, 1440.0, 900.0);
    let cursor = Point { x: 100.0, y: 100.0 };
    let bounds = place(
        cursor,
        Size {
            width: 200.0,
            height: 100.0,
        },
        visible,
    );
    assert!(bounds.x > cursor.x);
    assert!(bounds.y > cursor.y);
}
