//! What the headers of H.264 and HEVC have in common: units between start
//! codes, single bits, and numbers of different length.

use std::ops::RangeInclusive;

/// Why a stream cannot be used.
pub type Refusal = &'static str;
const OUT_OF_RANGE: Refusal = "a number is out of range";

/// Splits a stream at its `00 00 01` start codes.
pub fn units(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 3 <= stream.len() {
        if stream[at..at + 3] == [0, 0, 1] {
            starts.push(at + 3);
            at += 3;
        } else {
            at += 1;
        }
    }
    let ends = starts.iter().skip(1).map(|next| next - 3).chain([stream.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| {
            let unit = &stream[start..end];
            // Zeros after a unit are padding, or the first byte of a long start code.
            let length = unit.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1);
            &unit[..length]
        })
        .filter(|unit| !unit.is_empty())
        .collect()
}

/// Reads single bits and the variable length numbers that headers are made of.
pub struct Bits {
    bytes: Vec<u8>,
    position: usize,
}

impl Bits {
    /// `body` is a unit without the bytes that tell its type. It still has its
    /// emulation prevention bytes.
    pub fn of(body: &[u8]) -> Self {
        let mut bytes = Vec::with_capacity(body.len());
        let mut zeros = 0;
        for &byte in body {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bytes.push(byte);
        }
        Self { bytes, position: 0 }
    }

    /// Reading past the end gives zeros; `is_overrun` tells about it later.
    fn bit(&mut self) -> u32 {
        let byte = self.bytes.get(self.position / 8).copied().unwrap_or(0);
        let bit = byte >> (7 - self.position % 8) & 1;
        self.position += 1;
        bit as u32
    }

    pub fn flag(&mut self) -> bool {
        self.bit() == 1
    }

    /// `u(n)` in the standards.
    pub fn number(&mut self, bits: u32) -> u32 {
        (0..bits).fold(0, |value, _| value << 1 | self.bit())
    }

    /// `ue(v)` in the standards.
    pub fn unsigned(&mut self) -> u32 {
        let mut zeros = 0;
        while zeros < 31 && self.bit() == 0 {
            zeros += 1;
        }
        (1 << zeros) - 1 + self.number(zeros)
    }

    /// `se(v)` in the standards.
    pub fn signed(&mut self) -> i32 {
        let code = self.unsigned();
        let half = (code / 2) as i32;
        if code % 2 == 1 { half + 1 } else { -half }
    }

    /// The same two, for values that have a limit in the standard.
    pub fn unsigned_up_to(&mut self, most: u32) -> Result<u32, Refusal> {
        Some(self.unsigned()).filter(|value| *value <= most).ok_or(OUT_OF_RANGE)
    }

    pub fn signed_within(&mut self, range: RangeInclusive<i32>) -> Result<i32, Refusal> {
        Some(self.signed()).filter(|value| range.contains(value)).ok_or(OUT_OF_RANGE)
    }

    /// How many bits have been read so far.
    pub fn position(&self) -> usize {
        self.position
    }

    pub fn is_overrun(&self) -> bool {
        self.position > self.bytes.len() * 8
    }

    /// True while there is data before the closing `1` bit of the unit.
    pub fn has_more(&self) -> bool {
        let Some(last) = self.bytes.iter().rposition(|&byte| byte != 0) else { return false };
        self.position < last * 8 + 7 - self.bytes[last].trailing_zeros() as usize
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_like_the_standard_says() {
        // 1 | 010 | 011 | 00100 | 00101 -> 0 1 2 3 4
        let mut bits = Bits { bytes: vec![0b1010_0110, 0b0100_0010, 0b1000_0000], position: 0 };
        assert_eq!(
            [bits.unsigned(), bits.unsigned(), bits.unsigned(), bits.unsigned(), bits.unsigned()],
            [0, 1, 2, 3, 4]
        );
        // 010 | 011 | 00100 -> 1 -1 2
        let mut bits = Bits { bytes: vec![0b0100_1100, 0b1000_0000], position: 0 };
        assert_eq!([bits.signed(), bits.signed(), bits.signed()], [1, -1, 2]);
    }

    #[test]
    fn emulation_prevention_bytes_disappear() {
        assert_eq!(Bits::of(&[0, 0, 3, 1, 0, 0, 3, 0]).bytes, [0, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn units_are_split_at_both_kinds_of_start_codes() {
        let stream = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 8, 0, 0, 0, 1, 0x65, 7, 7];
        assert_eq!(units(&stream), [&[0x67, 9][..], &[0x68, 8], &[0x65, 7, 7]]);
    }

    #[test]
    fn the_biggest_numbers_do_not_overflow() {
        // 31 zeros, and then only ones: the longest number there is.
        let endless = || Bits { bytes: [&[0, 0, 0, 1][..], &[0xFF; 8]].concat(), position: 0 };
        assert_eq!(endless().unsigned(), u32::MAX - 1);
        assert_eq!(endless().signed(), -i32::MAX);
        assert!(endless().unsigned_up_to(u32::MAX - 2).is_err());
        assert!(endless().signed_within(-12..=12).is_err());
    }

    /// Shows `attempt` every unit with every bit flipped, cut off at every
    /// length, and random ones on top. None of them may bring a parser down,
    /// whatever it makes of them.
    pub fn try_strange_units(units: &[&[u8]], attempt: impl Fn(&[u8])) {
        for unit in units {
            for bit in 0..unit.len() * 8 {
                let mut unit = unit.to_vec();
                unit[bit / 8] ^= 1 << (bit % 8);
                attempt(&unit);
                attempt(&unit[..unit.len() - bit / 8]);
            }
        }
        // A simple random number generator, always with the same numbers.
        let mut state = 1u64;
        let mut random = || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (state >> 33) as u8
        };
        for _ in 0..20_000 {
            let length = random() as usize % 24 + 1;
            attempt(&(0..length).map(|_| random()).collect::<Vec<_>>());
        }
    }
}
