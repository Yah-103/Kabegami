//! The canvas that the pictures of a GIF are drawn on, one over the other.

use super::blocks::{Disposal, Image};
use crate::converter::source::Pixel;

/// Black. This is what shines through where nothing is drawn.
const EMPTY: Pixel = [0; 4];

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    /// Rows run from top to bottom.
    pub pixels: Vec<Pixel>,
    /// What has to be done before the next picture is drawn.
    undo: Option<Undo>,
}

struct Undo {
    area: Area,
    /// What was there, row after row. `None` if it only has to go away.
    before: Option<Vec<Pixel>>,
}

/// A part of the canvas.
#[derive(Clone, Copy)]
struct Area {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![EMPTY; width * height], undo: None }
    }

    pub fn draw(&mut self, image: &Image) {
        self.tidy_up();
        // The rest of it lies outside.
        let area = Area {
            left: image.left.min(self.width),
            top: image.top.min(self.height),
            width: image.width.min(self.width.saturating_sub(image.left)),
            height: image.height.min(self.height.saturating_sub(image.top)),
        };
        self.undo = match image.disposal {
            Disposal::Stay => None,
            Disposal::Clear => Some(Undo { area, before: None }),
            Disposal::Restore => {
                let before = (0..area.height).flat_map(|row| self.row(area, row).to_vec()).collect();
                Some(Undo { area, before: Some(before) })
            }
        };
        if area.width == 0 {
            return;
        }
        let rows = image.pixels.chunks_exact(image.width);
        for (pixels, row) in rows.zip(order(image.height, image.is_interlaced)).filter(|(_, row)| *row < area.height) {
            for (target, number) in self.row(area, row).iter_mut().zip(pixels) {
                if Some(*number) != image.transparent {
                    *target = image.palette.get(*number as usize).copied().unwrap_or(EMPTY);
                }
            }
        }
    }

    fn tidy_up(&mut self) {
        let Some(Undo { area, before }) = self.undo.take() else { return };
        for row in 0..area.height {
            let target = self.row(area, row);
            match &before {
                Some(before) => target.copy_from_slice(&before[row * area.width..][..area.width]),
                None => target.fill(EMPTY),
            }
        }
    }

    fn row(&mut self, area: Area, row: usize) -> &mut [Pixel] {
        &mut self.pixels[(area.top + row) * self.width + area.left..][..area.width]
    }
}

/// Which row comes when. Interlaced pictures bring every eighth row first, so
/// that people with a slow connection could see something early.
fn order(height: usize, is_interlaced: bool) -> impl Iterator<Item = usize> {
    let passes: &[(usize, usize)] = if is_interlaced { &[(0, 8), (4, 8), (2, 4), (1, 2)] } else { &[(0, 1)] };
    passes.iter().flat_map(move |&(first, step)| (first..height).step_by(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PALETTE: [Pixel; 4] = [[0; 4], [1; 4], [2; 4], [3; 4]];

    fn image([left, top, width, height]: [usize; 4], disposal: Disposal, pixels: &[u8]) -> Image {
        let palette = PALETTE.to_vec();
        Image { left, top, width, height, palette, disposal, pixels: pixels.to_vec(), ..Image::default() }
    }

    /// One number for every pixel.
    fn numbers(canvas: &Canvas) -> Vec<u8> {
        canvas.pixels.iter().map(|pixel| pixel[0]).collect()
    }

    #[test]
    fn pictures_lie_over_each_other() {
        let mut canvas = Canvas::new(3, 2);
        canvas.draw(&image([0, 0, 3, 2], Disposal::Stay, &[1; 6]));
        canvas.draw(&image([1, 0, 1, 2], Disposal::Restore, &[2, 2]));
        assert_eq!(numbers(&canvas), [1, 2, 1, 1, 2, 1]);
        canvas.draw(&image([0, 1, 2, 1], Disposal::Clear, &[3, 3]));
        assert_eq!(numbers(&canvas), [1, 1, 1, 3, 3, 1], "the second one is gone again");
        canvas.draw(&image([2, 0, 1, 1], Disposal::Stay, &[2]));
        assert_eq!(numbers(&canvas), [1, 1, 2, 0, 0, 1], "and the third one has left a hole");
    }

    #[test]
    fn some_pixels_are_not_drawn() {
        let mut canvas = Canvas::new(2, 2);
        canvas.draw(&image([0, 0, 2, 2], Disposal::Stay, &[1; 4]));
        canvas.draw(&Image { transparent: Some(2), ..image([0, 0, 2, 2], Disposal::Stay, &[2, 3, 2, 9]) });
        assert_eq!(numbers(&canvas), [1, 3, 1, 0], "there is no color with the number 9");
        canvas.draw(&image([0, 0, 2, 2], Disposal::Stay, &[2, 2, 2]));
        assert_eq!(numbers(&canvas), [2, 2, 1, 0], "the last row is not complete");
    }

    #[test]
    fn what_lies_outside_is_cut_off() {
        for disposal in [Disposal::Stay, Disposal::Clear, Disposal::Restore] {
            let mut canvas = Canvas::new(2, 2);
            canvas.draw(&image([1, 1, 2, 2], disposal, &[1, 2, 3, 3]));
            assert_eq!(numbers(&canvas), [0, 0, 0, 1]);
            for place in [[2, 0, 2, 2], [0, 2, 2, 2], [65_535, 65_535, 2, 2], [0, 0, 0, 2], [0, 0, 2, 0]] {
                canvas.draw(&image(place, disposal, &[3; 4]));
            }
            assert_eq!(numbers(&canvas), [0, 0, 0, (disposal == Disposal::Stay) as u8]);
        }
    }

    #[test]
    fn every_row_comes_once() {
        assert_eq!(order(10, true).collect::<Vec<_>>(), [0, 8, 4, 2, 6, 1, 3, 5, 7, 9]);
        for height in 0..40 {
            let mut rows: Vec<_> = order(height, true).collect();
            rows.sort();
            assert!(rows.into_iter().eq(order(height, false)));
        }
    }
}
