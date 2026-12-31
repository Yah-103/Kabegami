//! Turns red, green and blue into what an encoder takes: the brightness of every
//! pixel, and the color of every four of them.

use super::{Pixel, threads_for};
use crate::platform::geometry::Size;

/// The recipe of BT.709 for pictures with limited range, times 65536: how much of
/// blue, green and red.
const LUMA: [i32; 3] = [4064, 40254, 11966];
const CB: [i32; 3] = [28784, -22188, -6596];
const CR: [i32; 3] = [-2639, -26145, 28784];

/// The rows of `pixels` run from top to bottom, and `target` becomes an NV12
/// picture without gaps. Width and height must be even.
pub fn paint(pixels: &[Pixel], size: Size, target: &mut [u8]) {
    let (width, height) = (size.width as usize, size.height as usize);
    let (luma, chroma) = target.split_at_mut(width * height);
    // Two rows share their colors, so they stay together.
    let band = (height / 2).div_ceil(threads_for(width * height)) * width;
    std::thread::scope(|scope| {
        let targets = luma.chunks_mut(2 * band).zip(chroma.chunks_mut(band));
        for (pixels, (luma, chroma)) in pixels.chunks(2 * band).zip(targets) {
            scope.spawn(move || {
                paint_luma(pixels, luma);
                paint_chroma(pixels, width, chroma);
            });
        }
    });
}

fn paint_luma(pixels: &[Pixel], target: &mut [u8]) {
    for (target, pixel) in target.iter_mut().zip(pixels) {
        *target = ((mix(channels(*pixel), LUMA) + (16 << 16) + (1 << 15)) >> 16) as u8;
    }
}

fn paint_chroma(pixels: &[Pixel], width: usize, target: &mut [u8]) {
    for (rows, target) in pixels.chunks_exact(2 * width).zip(target.chunks_exact_mut(width)) {
        let (upper, lower) = rows.split_at(width);
        // Colors sit where the left one of two pixels is, so both of its
        // neighbors count half.
        let sum = |column: usize, times: i32| {
            let (above, below) = (channels(upper[column]), channels(lower[column]));
            [0, 1, 2].map(|channel| (above[channel] + below[channel]) * times)
        };
        let mut before = sum(0, 1);
        for (column, target) in target.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let (here, after) = (sum(2 * column, 2), sum(2 * column + 1, 1));
            let color = [0, 1, 2].map(|channel| before[channel] + here[channel] + after[channel]);
            *target = [CB, CR].map(|recipe| ((mix(color, recipe) + (128 << 19) + (1 << 18)) >> 19) as u8);
            before = after;
        }
    }
}

fn channels([blue, green, red, _]: Pixel) -> [i32; 3] {
    [blue, green, red].map(i32::from)
}

fn mix(color: [i32; 3], recipe: [i32; 3]) -> i32 {
    color[0] * recipe[0] + color[1] * recipe[1] + color[2] * recipe[2]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(pixels: &[Pixel], width: u32, height: u32) -> Vec<u8> {
        let mut target = vec![0; pixels.len() * 3 / 2];
        paint(pixels, Size { width, height }, &mut target);
        target
    }

    #[test]
    fn known_colors() {
        // What the standard says about them, for limited range.
        for (pixel, luma, chroma) in [
            ([0, 0, 0, 0], 16, [128, 128]),
            ([255, 255, 255, 9], 235, [128, 128]),
            ([0, 0, 255, 0], 63, [102, 240]),
            ([0, 255, 0, 0], 173, [42, 26]),
            ([255, 0, 0, 0], 32, [240, 118]),
        ] {
            assert_eq!(painted(&[pixel; 4], 2, 2), [vec![luma; 4], chroma.to_vec()].concat());
        }
    }

    #[test]
    fn a_color_sits_on_the_left_one_of_two_pixels() {
        let (black, red) = ([0, 0, 0, 0], [0, 0, 255, 0]);
        let row = [black, black, black, red, red, red];
        let red_of = |target: &[u8]| [target[13], target[15], target[17]];
        assert_eq!(red_of(&painted(&[row, row].concat(), 6, 2)), [128, 156, 240]);
        assert_eq!(red_of(&painted(&[row, [black; 6]].concat(), 6, 2)), [128, 142, 184], "both rows count");
    }

    #[test]
    fn many_threads_paint_the_same_picture_as_one() {
        let (width, height) = (1280, 726);
        let pixels: Vec<Pixel> =
            (0..width * height).map(|n: u32| n.wrapping_mul(2_654_435_761).to_le_bytes()).collect();
        let whole = painted(&pixels, width, height);
        let (luma, chroma) = whole.split_at(pixels.len());
        let band = 2 * width as usize;
        for (number, pixels) in pixels.chunks(band).enumerate() {
            let alone = painted(pixels, width, 2);
            assert!(alone[..band] == luma[number * band..][..band], "rows {number}");
            assert!(alone[band..] == chroma[number * band / 2..][..band / 2], "rows {number}");
        }
    }
}
