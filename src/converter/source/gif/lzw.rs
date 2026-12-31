//! The compression of GIF. It is called LZW after its inventors.
//!
//! The data is a row of codes. A code stands for one byte, or for a string of
//! bytes that has been there before. Every code adds one more string to the
//! table: the one of the code before it, and the byte that follows.

/// The table is full at this size, and no code is longer than 12 bits.
const MOST_CODES: usize = 4096;
const LONGEST_CODE: u32 = 12;

/// Unpacks up to `limit` bytes to the end of `output`. `bits` is how many bits
/// the bytes have. Stops where the data ends or makes no sense.
pub fn unpack(bits: u8, data: impl Iterator<Item = u8>, limit: usize, output: &mut Vec<u8>) {
    if !(1..=8).contains(&bits) {
        return;
    }
    let mut codes = Codes { data, bits: 0, count: 0 };
    let clear = 1 << bits;
    let end = clear + 1;
    // The strings of all codes behind `end`. Every one of them stands somewhere
    // in the output: the string of the code before, and the byte after it.
    let mut strings: Vec<(usize, usize)> = Vec::with_capacity(MOST_CODES);
    let mut previous = None;
    let (start, mut length) = (output.len(), bits as u32 + 1);
    while output.len() - start < limit {
        let Some(code) = codes.next(length) else { break };
        if code == clear {
            strings.clear();
            (previous, length) = (None, bits as u32 + 1);
            continue;
        }
        if code == end {
            break;
        }
        // The string of this code may be the one that it adds itself.
        if let Some((place, count)) = previous
            && end + 1 + strings.len() < MOST_CODES
        {
            strings.push((place, count + 1));
        }
        let place = output.len();
        if code < clear {
            output.push(code as u8);
        } else {
            let Some(&(place, count)) = strings.get(code - end - 1) else { break };
            // Byte by byte where it reaches into itself.
            let is_there = (output.len() - place).min(count);
            output.extend_from_within(place..place + is_there);
            (is_there..count).for_each(|index| output.push(output[place + index]));
        }
        previous = Some((place, output.len() - place));
        // The next code can be as big as the string that it will add.
        let next = end + 1 + strings.len();
        if next >= 1 << length && length < LONGEST_CODE {
            length += 1;
        }
    }
    output.truncate(start + limit);
}

/// Reads numbers of any length, the lowest bit first.
struct Codes<I> {
    data: I,
    bits: u32,
    count: u32,
}

impl<I: Iterator<Item = u8>> Codes<I> {
    fn next(&mut self, length: u32) -> Option<usize> {
        while self.count < length {
            self.bits |= (self.data.next()? as u32) << self.count;
            self.count += 8;
        }
        let code = self.bits & ((1 << length) - 1);
        self.bits >>= length;
        self.count -= length;
        Some(code as usize)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The other direction, as every program does it that writes GIFs.
    pub fn pack(bits: u8, bytes: &[u8]) -> Vec<u8> {
        let (clear, end) = (1 << bits, (1 << bits) + 1);
        let (mut output, mut rest, mut count, mut length) = (Vec::new(), 0u32, 0, bits as u32 + 1);
        let mut write = |code: usize, length: u32| {
            rest |= (code as u32) << count;
            count += length;
            while count >= 8 {
                output.push(rest as u8);
                (rest, count) = (rest >> 8, count - 8);
            }
        };
        let mut table = HashMap::new();
        let code_of = |table: &HashMap<Vec<u8>, usize>, string: &[u8]| match string {
            [byte] => *byte as usize,
            _ => table[string],
        };
        write(clear, length);
        let mut string = Vec::new();
        for &byte in bytes {
            let longer = [&string[..], &[byte]].concat();
            if string.is_empty() || table.contains_key(&longer) {
                string = longer;
                continue;
            }
            write(code_of(&table, &string), length);
            let next = end + 1 + table.len();
            if next < MOST_CODES {
                table.insert(longer, next);
                length += (next == 1 << length) as u32;
            } else if bytes.len().is_multiple_of(2) {
                // Some start again when the table is full, and some go on with it.
                write(clear, length);
                table.clear();
                length = bits as u32 + 1;
            }
            string = vec![byte];
        }
        if !string.is_empty() {
            write(code_of(&table, &string), length);
        }
        write(end, length);
        write(0, 7);
        output
    }

    fn unpacked(bits: u8, data: &[u8], limit: usize) -> Vec<u8> {
        let mut output = Vec::new();
        unpack(bits, data.iter().copied(), limit, &mut output);
        output
    }

    /// Bytes without any order, but the same ones every time.
    pub fn noise(count: usize) -> impl Iterator<Item = u8> {
        let mut state = 1u32;
        (0..count).map(move |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
    }

    #[test]
    fn everything_comes_back() {
        for bits in 2..=8 {
            for count in [0, 1, 2, 3, 100, 20_000, 20_001] {
                let mask = ((1u16 << bits) - 1) as u8;
                let noise: Vec<u8> = noise(count).map(|byte| byte & mask).collect();
                let stripes: Vec<u8> = (0..count).map(|n| (n / 9) as u8 & mask).collect();
                for bytes in [noise, stripes, vec![1; count]] {
                    let packed = pack(bits, &bytes);
                    assert!(unpacked(bits, &packed, count) == bytes, "{count} bytes with {bits} bits");
                    assert!(unpacked(bits, &packed, usize::MAX / 2) == bytes, "it ends by itself");
                    assert!(unpacked(bits, &packed, count / 2) == bytes[..count / 2], "or where it has to");
                }
            }
        }
    }

    #[test]
    fn it_appends() {
        let mut output = vec![7, 7, 7];
        unpack(2, pack(2, &[1, 1, 1, 1, 1, 1]).into_iter(), 5, &mut output);
        assert_eq!(output, [7, 7, 7, 1, 1, 1, 1, 1]);
    }

    #[test]
    fn nonsense_ends_early_and_harmlessly() {
        let good = pack(8, &noise(5000).collect::<Vec<_>>());
        for (place, change) in (0..good.len()).step_by(7).zip(noise(good.len())) {
            let mut bad = good.clone();
            bad[place] ^= change | 1;
            assert!(unpacked(8, &bad, 5000).len() <= 5000);
            assert!(unpacked(8, &good[..place], 5000).len() <= 5000, "a file that is cut off");
        }
        let noise: Vec<u8> = noise(30_000).collect();
        for bits in 0..=255 {
            let output = unpacked(bits, &noise, 100_000);
            assert!(output.len() <= 100_000 && (output.is_empty() || (1..=8).contains(&bits)));
        }
    }
}
