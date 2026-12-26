//! Which part of the pages is selected.

use crate::pdf::{Rectangle, Style};

/// A page index, and a position on that page in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub page: usize,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    /// Where the user started, which may be after the end.
    pub start: Point,
    pub end: Point,
    pub style: Style,
}

impl Selection {
    /// The selected part of a page of the given size. It runs from the first
    /// corner to the second, like the text does.
    pub fn on_page(&self, page: usize, width: f64, height: f64) -> Option<Rectangle> {
        let (first, last) = if self.start.page <= self.end.page {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        };
        if !(first.page..=last.page).contains(&page) {
            return None;
        }
        let (x1, y1) = if page == first.page {
            (first.x, first.y)
        } else {
            (0.0, 0.0)
        };
        let (x2, y2) = if page == last.page {
            (last.x, last.y)
        } else {
            (width, height)
        };
        Some(Rectangle { x1, y1, x2, y2 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_the_pages_in_between() {
        let point = |page, x, y| Point { page, x, y };
        let (start, end) = (point(1, 10.0, 20.0), point(3, 30.0, 40.0));
        for (start, end) in [(start, end), (end, start)] {
            let style = Style::Glyph;
            let selection = Selection { start, end, style };
            let on = |page| {
                let area = selection.on_page(page, 100.0, 200.0)?;
                Some([area.x1, area.y1, area.x2, area.y2])
            };
            assert_eq!(on(0), None);
            assert_eq!(on(1), Some([10.0, 20.0, 100.0, 200.0]));
            assert_eq!(on(2), Some([0.0, 0.0, 100.0, 200.0]));
            assert_eq!(on(3), Some([0.0, 0.0, 30.0, 40.0]));
            assert_eq!(on(4), None);
        }
    }
}
