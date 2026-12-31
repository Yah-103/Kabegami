//! Makes pictures bigger or smaller.
//!
//! Every new pixel is a mixture of old ones. Which ones, and how much of each,
//! is the same for a whole column and for a whole row, so it is only worked out
//! once.

use super::{Pixel, threads_for};
use crate::platform::geometry::Size;
use std::collections::VecDeque;
use std::ops::Range;

/// A pixel to calculate with. Four numbers at once are as fast as three.
type Color = [f32; 4];

/// What to do where pixels have to become bigger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// Nobody should see them: photos, cartoons.
    Smooth,
    /// They are what somebody has drawn: pixel art.
    Pixels,
}

pub struct Resizer {
    from: Size,
    to: Size,
    columns: Vec<Mixture>,
    rows: Vec<Mixture>,
}

/// Neighbors, and how much of each belongs into the new pixel.
struct Mixture {
    first: usize,
    parts: Vec<f32>,
}

impl Mixture {
    fn range(&self) -> Range<usize> {
        self.first..self.first + self.parts.len()
    }
}

impl Resizer {
    pub fn new(from: Size, to: Size, look: Look) -> Self {
        let columns = mixtures(from.width as usize, to.width as usize, look);
        let rows = mixtures(from.height as usize, to.height as usize, look);
        Self { from, to, columns, rows }
    }

    /// Both consist of rows without gaps.
    pub fn resize(&self, source: &[Pixel], target: &mut [Pixel]) {
        if self.from == self.to {
            return target.copy_from_slice(source);
        }
        let threads = threads_for(source.len().max(target.len()));
        let rows_per_band = self.rows.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let targets = target.chunks_mut(rows_per_band * self.to.width as usize);
            for (rows, target) in self.rows.chunks(rows_per_band).zip(targets) {
                scope.spawn(move || self.resize_band(rows, source, target));
            }
        });
    }

    fn resize_band(&self, rows: &[Mixture], source: &[Pixel], target: &mut [Pixel]) {
        // The old rows that the next new one needs, already as wide as it.
        let mut wide: VecDeque<Vec<Color>> = VecDeque::new();
        let mut first = 0;
        let mut sums = vec![Color::default(); self.columns.len()];
        for (row, target) in rows.iter().zip(target.chunks_exact_mut(self.columns.len())) {
            let needed = row.range();
            let mut spare = Vec::new();
            while !wide.is_empty() && first < needed.start {
                spare.extend(wide.pop_front());
                first += 1;
            }
            if wide.is_empty() {
                first = needed.start;
            }
            for number in first + wide.len()..needed.end {
                let mut line = spare.pop().unwrap_or_default();
                self.widen(&source[number * self.from.width as usize..][..self.from.width as usize], &mut line);
                wide.push_back(line);
            }
            sums.fill(Color::default());
            for (line, part) in wide.iter().zip(&row.parts) {
                sums.iter_mut().zip(line).for_each(|(sum, color)| add(sum, color, *part));
            }
            target.iter_mut().zip(&sums).for_each(|(pixel, color)| *pixel = to_pixel(*color));
        }
    }

    fn widen(&self, line: &[Pixel], wide: &mut Vec<Color>) {
        wide.clear();
        wide.extend(self.columns.iter().map(|column| {
            let mut sum = Color::default();
            line[column.range()]
                .iter()
                .zip(&column.parts)
                .for_each(|(pixel, part)| add(&mut sum, &pixel.map(f32::from), *part));
            sum
        }));
    }
}

fn to_pixel(color: Color) -> Pixel {
    // This also stops at 0 and at 255.
    color.map(|channel| (channel + 0.5) as u8)
}

fn add(sum: &mut Color, color: &Color, part: f32) {
    sum.iter_mut().zip(color).for_each(|(sum, channel)| *sum += channel * part);
}

/// What `new` pixels in a row are made of if there were `old` ones before.
fn mixtures(old: usize, new: usize, look: Look) -> Vec<Mixture> {
    let scale = old as f64 / new as f64;
    let is_growing = new > old;
    let mixture = |index| match look {
        Look::Smooth if is_growing => curve((index as f64 + 0.5) * scale - 0.5, old),
        _ => cover(index as f64 * scale, (index + 1) as f64 * scale, old),
    };
    (0..new).map(mixture).collect()
}

/// Everything between `start` and `end`, as much as there is of each. Big pixels
/// stay sharp like this, however crooked the scale is.
fn cover(start: f64, end: f64, count: usize) -> Mixture {
    let first = (start as usize).min(count - 1);
    let last = (end.ceil() as usize).clamp(first + 1, count);
    let share = |index: usize| (end.min((index + 1) as f64) - start.max(index as f64)).max(0.0);
    normal(first, (first..last).map(share).collect())
}

/// A smooth curve through the four pixels around `center`. It is called
/// Catmull-Rom, and it keeps edges sharper than a straight line would.
fn curve(center: f64, count: usize) -> Mixture {
    let height = |distance: f64| {
        let x = distance.abs();
        match x {
            ..1.0 => 1.5 * x * x * x - 2.5 * x * x + 1.0,
            ..2.0 => -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0,
            _ => 0.0,
        }
    };
    let place = |index: i64| index.clamp(0, count as i64 - 1) as usize;
    let around = center.floor() as i64 - 1..=center.floor() as i64 + 2;
    let first = place(*around.start());
    let mut parts = vec![0.0; place(*around.end()) - first + 1];
    // Beyond the border, the last pixel goes on and on.
    around.for_each(|index| parts[place(index) - first] += height(center - index as f64));
    normal(first, parts)
}

/// Together they have to be one whole pixel.
fn normal(first: usize, parts: Vec<f64>) -> Mixture {
    let sum: f64 = parts.iter().sum();
    Mixture { first, parts: parts.iter().map(|part| (part / sum) as f32).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOKS: [Look; 2] = [Look::Smooth, Look::Pixels];

    fn size(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    fn resized(from: Size, to: Size, look: Look, source: &[Pixel]) -> Vec<Pixel> {
        let mut target = vec![[9; 4]; (to.width * to.height) as usize];
        Resizer::new(from, to, look).resize(source, &mut target);
        target
    }

    fn gray(value: u8) -> Pixel {
        [value; 4]
    }

    #[test]
    fn every_new_pixel_is_exactly_one() {
        for look in LOOKS {
            for (old, new) in [(1, 1), (1, 1000), (2, 3), (500, 2778), (3840, 2560), (65_535, 2), (7, 7), (1000, 1)] {
                for mixture in mixtures(old, new, look) {
                    assert!((mixture.parts.iter().sum::<f32>() - 1.0).abs() < 1e-3, "{old} to {new} {look:?}");
                    assert!(!mixture.parts.is_empty() && mixture.range().end <= old, "{old} to {new} {look:?}");
                }
            }
        }
    }

    #[test]
    fn one_color_stays_one_color() {
        let color = [10, 200, 255, 0];
        for look in LOOKS {
            for (from, to) in [(size(3, 5), size(40, 66)), (size(60, 40), size(6, 4)), (size(9, 9), size(9, 9))] {
                let source = vec![color; (from.width * from.height) as usize];
                assert!(resized(from, to, look, &source).iter().all(|pixel| *pixel == color));
            }
        }
    }

    #[test]
    fn drawn_pixels_stay_sharp() {
        let source = [10, 20, 30, 40].map(gray);
        let twice = resized(size(2, 2), size(4, 4), Look::Pixels, &source);
        assert_eq!(twice, [10, 10, 20, 20, 10, 10, 20, 20, 30, 30, 40, 40, 30, 30, 40, 40].map(gray));
        let crooked = resized(size(2, 1), size(5, 1), Look::Pixels, &[gray(0), gray(200)]);
        assert_eq!(crooked, [0, 0, 100, 200, 200].map(gray), "only the pixel on the border is mixed");
    }

    #[test]
    fn photos_become_smooth() {
        let steps = resized(size(2, 1), size(8, 1), Look::Smooth, &[gray(0), gray(200)]);
        assert!(steps.is_sorted() && steps[0][0] < 10 && steps[7][0] > 190);
        assert!(steps.windows(2).all(|pair| pair[1][0] - pair[0][0] < 70), "{steps:?}");
        // The curve swings a little above white and below black.
        let edge = resized(size(4, 1), size(32, 1), Look::Smooth, &[0, 0, 255, 255].map(gray));
        assert!(edge[..12].iter().all(|pixel| pixel[0] < 20) && edge[20..].iter().all(|pixel| pixel[0] > 235));
    }

    #[test]
    fn small_pictures_contain_everything() {
        let source: Vec<Pixel> = (0..16).map(|n| gray(n * 10)).collect();
        for look in LOOKS {
            assert_eq!(resized(size(4, 4), size(2, 2), look, &source), [25, 45, 105, 125].map(gray));
        }
    }

    #[test]
    fn many_threads_make_the_same_picture_as_one() {
        let (from, to) = (size(300, 200), size(1500, 1000));
        let source: Vec<Pixel> = (0..60_000).map(|n: u32| n.wrapping_mul(2_654_435_761).to_le_bytes()).collect();
        for look in LOOKS {
            let resizer = Resizer::new(from, to, look);
            let (mut one, mut many) = (vec![gray(1); 1_500_000], vec![gray(2); 1_500_000]);
            resizer.resize_band(&resizer.rows, &source, &mut one);
            resizer.resize(&source, &mut many);
            assert!(one == many, "{look:?}");
        }
    }
}
