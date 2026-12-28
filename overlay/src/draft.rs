use crate::{Point, Rect};

// Cards per row, then x, x step, card width, y, y step, card height as fractions of the play area,
// measured on Arena's draft screen for the deck at the bottom (`ColumnView` 1) and on the right (0).
const BOTTOM: (u64, [f64; 6]) = (8, [0.1705, 0.0834, 0.0710, 0.1618, 0.1849, 0.1769]);
const RIGHT: (u64, [f64; 6]) = (5, [0.1430, 0.1020, 0.0950, 0.1671, 0.2480, 0.2356]);

// Index of the pack card under the cursor. Arena draws a 16:9 play area centred in its window;
// the window and the cursor share the coordinates of the main display's top-left corner.
pub fn cell(window: Rect, column_view: i64, cards: usize, cursor: Point) -> Option<u64> {
    let (per_row, [x, dx, width, y, dy, height]) = match column_view {
        1 => BOTTOM,
        0 => RIGHT,
        _ => return None,
    };
    let area_width = window.width.min(window.height * 16. / 9.);
    let area_height = area_width * 9. / 16.;
    let fx = (cursor.x - window.x - (window.width - area_width) / 2.) / area_width - x;
    let fy = (cursor.y - window.y - (window.height - area_height) / 2.) / area_height - y;
    if fx < 0. || fy < 0. {
        return None;
    }
    let (column, row) = ((fx / dx).floor(), (fy / dy).floor());
    if fx - column * dx >= width || fy - row * dy >= height || column as u64 >= per_row {
        return None;
    }
    let index = row as u64 * per_row + column as u64;
    (index < cards as u64).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 16:9 play area of 1600×900 at the window origin.
    const WINDOW: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1600.,
        height: 900.,
    };

    fn at(x: f64, y: f64) -> Point {
        Point {
            x: x * 1600.,
            y: y * 900.,
        }
    }

    #[test]
    fn deck_at_the_bottom_has_eight_per_row() {
        assert_eq!(cell(WINDOW, 1, 14, at(0.20, 0.25)), Some(0));
        assert_eq!(cell(WINDOW, 1, 14, at(0.20 + 7. * 0.0834, 0.25)), Some(7));
        assert_eq!(
            cell(WINDOW, 1, 14, at(0.20 + 0.0834, 0.25 + 0.1849)),
            Some(9)
        );
        // Past the eighth column and above the first row.
        assert_eq!(cell(WINDOW, 1, 14, at(0.20 + 8. * 0.0834, 0.25)), None);
        assert_eq!(cell(WINDOW, 1, 14, at(0.20, 0.15)), None);
    }

    #[test]
    fn deck_on_the_right_has_five_per_row() {
        assert_eq!(cell(WINDOW, 0, 14, at(0.15, 0.20)), Some(0));
        assert_eq!(cell(WINDOW, 0, 14, at(0.15 + 4. * 0.1020, 0.20)), Some(4));
        assert_eq!(
            cell(WINDOW, 0, 14, at(0.15 + 3. * 0.1020, 0.20 + 2. * 0.2480)),
            Some(13)
        );
        assert_eq!(cell(WINDOW, 0, 14, at(0.15 + 5. * 0.1020, 0.20)), None);
    }

    #[test]
    fn gaps_and_pack_edges_have_no_card() {
        // Between the first two columns and between the first two rows.
        assert_eq!(cell(WINDOW, 1, 14, at(0.1705 + 0.0750, 0.25)), None);
        assert_eq!(cell(WINDOW, 1, 14, at(0.20, 0.1618 + 0.1800)), None);
        // Just inside and just outside the first card.
        assert_eq!(cell(WINDOW, 1, 14, at(0.1706, 0.1619)), Some(0));
        assert_eq!(cell(WINDOW, 1, 14, at(0.1704, 0.20)), None);
        assert_eq!(cell(WINDOW, 1, 14, at(0.1705 + 0.0711, 0.20)), None);
    }

    #[test]
    fn last_row_is_incomplete() {
        // Fourteen cards on the right: the third row holds four, its fifth place is empty.
        assert_eq!(cell(WINDOW, 0, 14, at(0.15 + 3. * 0.1020, 0.70)), Some(13));
        assert_eq!(cell(WINDOW, 0, 14, at(0.15 + 4. * 0.1020, 0.70)), None);
        assert_eq!(cell(WINDOW, 0, 14, at(0.15, 0.20 + 3. * 0.2480)), None);
    }

    #[test]
    fn unknown_layout_has_no_card() {
        assert_eq!(cell(WINDOW, 2, 14, at(0.20, 0.25)), None);
    }

    #[test]
    fn play_area_is_centred_in_a_taller_window() {
        // A 1728×1084 window under the notch: the 1728×972 area starts 56 points lower.
        let window = Rect::new(0., 33., 1728., 1084.);
        let first = Point {
            x: 0.20 * 1728.,
            y: 33. + 56. + 0.17 * 972.,
        };
        assert_eq!(cell(window, 1, 14, first), Some(0));
        let above = Point {
            y: 33. + 0.17 * 972.,
            ..first
        };
        assert_eq!(cell(window, 1, 14, above), None);
    }

    #[test]
    fn second_display_above_has_negative_coordinates() {
        let window = Rect::new(-200., -1000., 1600., 900.);
        let cursor = Point {
            x: -200. + 0.20 * 1600.,
            y: -1000. + 0.25 * 900.,
        };
        assert_eq!(cell(window, 1, 14, cursor), Some(0));
    }
}
