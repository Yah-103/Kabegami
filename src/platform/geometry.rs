//! Rectangles, and the one question we keep asking about them: how much of
//! this screen can the user still see?

use windows::Win32::Foundation::RECT;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }

    pub const fn at(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self::new(x, y, x + width, y + height)
    }

    // Saturating, because any program may put its windows at crazy places.
    pub const fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }

    pub const fn size(&self) -> Size {
        Size { width: self.width() as u32, height: self.height() as u32 }
    }

    pub const fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub const fn area(&self) -> i64 {
        if self.is_empty() { 0 } else { self.width() as i64 * self.height() as i64 }
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn covers(&self, other: &Rect) -> bool {
        self.left <= other.left && self.top <= other.top && self.right >= other.right && self.bottom >= other.bottom
    }

    pub const fn moved(&self, x: i32, y: i32) -> Rect {
        Rect::new(self.left + x, self.top + y, self.right + x, self.bottom + y)
    }

    pub fn inflated(&self, by: i32) -> Rect {
        Rect::new(self.left - by, self.top - by, self.right + by, self.bottom + by)
    }

    fn intersection(&self, other: &Rect) -> Rect {
        Rect::new(
            self.left.max(other.left),
            self.top.max(other.top),
            self.right.min(other.right),
            self.bottom.min(other.bottom),
        )
    }

    /// Cuts `hole` out of this rectangle and stores what is left (at most four
    /// strips) in `pieces`.
    fn cut_out(&self, hole: &Rect, pieces: &mut Vec<Rect>) {
        let hole = self.intersection(hole);
        if hole.is_empty() {
            pieces.push(*self);
            return;
        }
        let strips = [
            Rect::new(self.left, self.top, self.right, hole.top),
            Rect::new(self.left, hole.bottom, self.right, self.bottom),
            Rect::new(self.left, hole.top, hole.left, hole.bottom),
            Rect::new(hole.right, hole.top, self.right, hole.bottom),
        ];
        pieces.extend(strips.into_iter().filter(|strip| !strip.is_empty()));
    }
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Self::new(r.left, r.top, r.right, r.bottom)
    }
}

impl From<Rect> for RECT {
    fn from(r: Rect) -> Self {
        RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

/// How much of `screen` is not hidden by any of `windows`: 1.0 is all of it,
/// 0.0 is nothing. Overlapping windows are not counted twice.
pub fn visible_fraction(screen: &Rect, windows: &[Rect]) -> f32 {
    if screen.is_empty() {
        return 0.0;
    }
    let mut visible = vec![*screen];
    for window in windows {
        let mut left_over = Vec::with_capacity(visible.len() + 4);
        for piece in &visible {
            piece.cut_out(window, &mut left_over);
        }
        visible = left_over;
        if visible.is_empty() {
            return 0.0;
        }
    }
    let area: i64 = visible.iter().map(Rect::area).sum();
    area as f32 / screen.area() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::at(0, 0, 1000, 1000);

    #[test]
    fn an_empty_desktop_is_fully_visible() {
        assert_eq!(visible_fraction(&SCREEN, &[]), 1.0);
    }

    #[test]
    fn a_maximized_window_hides_everything() {
        assert_eq!(visible_fraction(&SCREEN, &[Rect::at(-8, -8, 1016, 1016)]), 0.0);
    }

    #[test]
    fn two_snapped_windows_hide_everything_together() {
        let windows = [Rect::at(0, 0, 500, 1000), Rect::at(500, 0, 500, 1000)];
        assert_eq!(visible_fraction(&SCREEN, &windows), 0.0);
    }

    #[test]
    fn overlapping_windows_are_not_counted_twice() {
        let windows = [Rect::at(0, 0, 500, 500), Rect::at(0, 0, 500, 500), Rect::at(250, 250, 250, 250)];
        assert_eq!(visible_fraction(&SCREEN, &windows), 0.75);
    }

    #[test]
    fn windows_on_another_screen_do_not_matter() {
        assert_eq!(visible_fraction(&SCREEN, &[Rect::at(-1920, 0, 1920, 1080)]), 1.0);
    }

    #[test]
    fn a_window_of_impossible_size_does_no_harm() {
        let endless = Rect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert!(!endless.is_empty() && endless.area() > 0);
        assert_eq!(visible_fraction(&SCREEN, &[endless]), 0.0);
    }

    #[test]
    fn a_window_in_the_middle_leaves_a_frame() {
        let fraction = visible_fraction(&SCREEN, &[Rect::at(100, 100, 800, 800)]);
        assert!((fraction - 0.36).abs() < 1e-6);
    }
}
