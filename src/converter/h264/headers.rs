//! Just enough of the H.264 standard to understand what an encoder wrote.
//!
//! We only ever read streams that our own converter ordered: progressive 8-bit
//! 4:2:0 pictures without B-frames. Everything else is refused with a reason
//! instead of being half supported. Names follow the standard (ITU-T H.264,
//! chapter 7.3) so the two can be read side by side.

use crate::converter::bits::{Bits, Refusal};

pub const SLICE: u8 = 1;
pub const KEYFRAME_SLICE: u8 = 5;
pub const SEQUENCE_PARAMETERS: u8 = 7;
pub const PICTURE_PARAMETERS: u8 = 8;
/// The highest QP there is.
const COARSEST: u32 = 51;

/// The kind of a unit is in the low bits of its first byte.
pub fn unit_type(unit: &[u8]) -> u8 {
    unit[0] & 0x1F
}

/// `seq_parameter_set`: facts about the whole stream.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sequence {
    pub level: u32,
    pub frame_num_bits: u32,
    /// 0 or 2, see [`DisplayOrder`](super::DisplayOrder).
    pub order_type: u32,
    pub order_bits: u32,
    pub reference_frames: u32,
    /// Size in 16x16 blocks.
    pub blocks_wide: u32,
    pub blocks_high: u32,
    pub direct_8x8_inference: bool,
}

impl Sequence {
    pub fn parse(unit: &[u8]) -> Result<Self, Refusal> {
        let mut bits = Bits::of(&unit[1..]);
        let profile = bits.number(8);
        bits.number(8); // constraint flags
        let level = bits.number(8);
        bits.unsigned(); // id, encoders only write one
        if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128) {
            if bits.unsigned() != 1 {
                return Err("chroma is not 4:2:0");
            }
            if bits.unsigned() != 0 || bits.unsigned() != 0 {
                return Err("more than 8 bits per color");
            }
            bits.flag(); // lossless bypass
            if bits.flag() {
                return Err("custom scaling matrix");
            }
        }
        let frame_num_bits = bits.unsigned_up_to(12)? + 4;
        let order_type = bits.unsigned();
        let order_bits = match order_type {
            0 => bits.unsigned_up_to(12)? + 4,
            2 => 0,
            _ => return Err("picture order type 1"),
        };
        let reference_frames = bits.unsigned_up_to(15)?;
        if bits.flag() {
            return Err("gaps in the frame numbers");
        }
        let blocks_wide = bits.unsigned_up_to(511)? + 1;
        let blocks_high = bits.unsigned_up_to(511)? + 1;
        if !bits.flag() {
            return Err("interlaced video");
        }
        let direct_8x8_inference = bits.flag();
        if bits.is_overrun() {
            return Err("broken sequence parameters");
        }
        Ok(Self {
            level,
            frame_num_bits,
            order_type,
            order_bits,
            reference_frames,
            blocks_wide,
            blocks_high,
            direct_8x8_inference,
        })
    }
}

/// `pic_parameter_set`: settings shared by many pictures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub id: u32,
    pub cabac: bool,
    pub order_present: bool,
    pub references_l0: u32,
    pub references_l1: u32,
    pub weighted_prediction: bool,
    pub weighted_bipred: u32,
    pub initial_qp: i32,
    pub initial_qs: i32,
    pub chroma_qp_offset: i32,
    pub second_chroma_qp_offset: i32,
    pub deblocking_control: bool,
    pub constrained_intra: bool,
    pub redundant_pictures: bool,
    pub transform_8x8: bool,
}

impl Picture {
    pub fn parse(unit: &[u8]) -> Result<Self, Refusal> {
        let mut bits = Bits::of(&unit[1..]);
        let id = bits.unsigned_up_to(255)?;
        bits.unsigned(); // the sequence it belongs to, there is only one
        let cabac = bits.flag();
        let order_present = bits.flag();
        if bits.unsigned() != 0 {
            return Err("slice groups");
        }
        let mut picture = Self {
            id,
            cabac,
            order_present,
            references_l0: bits.unsigned_up_to(31)? + 1,
            references_l1: bits.unsigned_up_to(31)? + 1,
            weighted_prediction: bits.flag(),
            weighted_bipred: bits.number(2),
            initial_qp: bits.signed_within(-26..=25)?,
            initial_qs: bits.signed_within(-26..=25)?,
            chroma_qp_offset: bits.signed_within(-12..=12)?,
            second_chroma_qp_offset: 0,
            deblocking_control: bits.flag(),
            constrained_intra: bits.flag(),
            redundant_pictures: bits.flag(),
            transform_8x8: false,
        };
        picture.second_chroma_qp_offset = picture.chroma_qp_offset;
        if bits.has_more() {
            picture.transform_8x8 = bits.flag();
            if bits.flag() {
                return Err("custom scaling matrix");
            }
            picture.second_chroma_qp_offset = bits.signed_within(-12..=12)?;
        }
        if bits.is_overrun() {
            return Err("broken picture parameters");
        }
        Ok(picture)
    }
}

/// The part of a slice header that says how the picture relates to others.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceHead {
    pub starts_picture: bool,
    pub is_keyframe: bool,
    /// Built from other pictures (P) or on its own (I).
    pub is_predicted: bool,
    /// Later pictures may be built from this one.
    pub is_reference: bool,
    pub picture_id: u32,
    pub frame_num: u32,
    pub order_low_bits: u32,
    /// See [`Description::qp`](crate::converter::digest::Description::qp).
    pub qp: Option<u32>,
}

impl SliceHead {
    pub fn parse(unit: &[u8], sequence: &Sequence, pictures: &[Picture]) -> Result<Self, Refusal> {
        const LONGEST_HEADER: usize = 128;
        let mut bits = Bits::of(&unit[1..unit.len().min(LONGEST_HEADER)]);
        let is_keyframe = unit_type(unit) == KEYFRAME_SLICE;
        let is_reference = unit[0] >> 5 & 3 != 0;
        let starts_picture = bits.unsigned() == 0;
        let is_predicted = match bits.unsigned() % 5 {
            0 => true,
            2 => false,
            1 => return Err("B-frames"),
            _ => return Err("switching slices"),
        };
        let picture_id = bits.unsigned();
        let picture = pictures.iter().find(|p| p.id == picture_id).ok_or("a slice without parameters")?;
        let frame_num = bits.number(sequence.frame_num_bits);
        if is_keyframe {
            bits.unsigned(); // keyframe id
        }
        let order_low_bits = bits.number(sequence.order_bits);
        if sequence.order_type == 0 && picture.order_present && bits.signed() != 0 {
            return Err("fields with different order");
        }
        if picture.redundant_pictures {
            bits.unsigned();
        }
        if is_predicted {
            let references = if bits.flag() { bits.unsigned_up_to(31)? + 1 } else { picture.references_l0 };
            skip_list_changes(&mut bits)?;
            if picture.weighted_prediction {
                skip_weights(&mut bits, references);
            }
        }
        if is_reference {
            // Marking must be the plain sliding window, that is what we replay.
            if is_keyframe {
                bits.flag(); // drop earlier pictures, we always do
                if bits.flag() {
                    return Err("long-term references");
                }
            } else if bits.flag() {
                return Err("adaptive reference marking");
            }
        }
        if bits.is_overrun() {
            return Err("broken slice header");
        }
        if picture.cabac && is_predicted {
            bits.unsigned(); // which numbers the packing starts with
        }
        let qp = 26 + picture.initial_qp + bits.signed();
        let qp = u32::try_from(qp).ok().filter(|qp| *qp <= COARSEST && !bits.is_overrun());
        Ok(Self { starts_picture, is_keyframe, is_predicted, is_reference, picture_id, frame_num, order_low_bits, qp })
    }
}

fn skip_list_changes(bits: &mut Bits) -> Result<(), Refusal> {
    if !bits.flag() {
        return Ok(());
    }
    for _ in 0..66 {
        match bits.unsigned() {
            0 | 1 => bits.unsigned(),
            2 => return Err("long-term references"),
            _ => return Ok(()),
        };
    }
    Err("broken slice header")
}

fn skip_weights(bits: &mut Bits, references: u32) {
    bits.unsigned();
    bits.unsigned();
    for _ in 0..references {
        if bits.flag() {
            bits.signed();
            bits.signed();
        }
        if bits.flag() {
            (0..4).for_each(|_| _ = bits.signed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::bits::tests::try_strange_units;

    // Written by Microsoft's H.264 encoder: 1920x1080, one reference frame.
    const SEQUENCE: &[u8] = &[0x67, 0x42, 0xC0, 0x28, 0x95, 0xA0, 0x1E, 0x00, 0x89, 0xF9, 0x70, 0x11];

    #[test]
    fn a_real_sequence_header_is_understood() {
        let sequence = Sequence::parse(SEQUENCE).unwrap();
        assert_eq!((sequence.blocks_wide, sequence.blocks_high), (120, 68));
        assert_eq!((sequence.reference_frames, sequence.order_type, sequence.level), (1, 2, 40));
    }

    /// The beginnings of the first two frames that the encoders of graphics cards
    /// have made of the same video, after they were told to use 17.
    const NVIDIA: [&[u8]; 4] = [
        &[
            0x67, 0x64, 0x00, 0x28, 0xAC, 0x2B, 0x40, 0x3C, 0x01, 0x13, 0xF2, 0xE0, 0x2D, 0x40, 0x40, 0x40, 0x50, 0x00,
            0x00, 0x3E, 0x80, 0x00, 0x0E, 0xA6, 0x00, 0xF1, 0xC2, 0xAA,
        ],
        &[0x68, 0xEE, 0x3C, 0xB0],
        &[0x65, 0xB8, 0x04, 0x09, 0xFF, 0xF8, 0xF2, 0x87, 0x7F, 0xF8, 0x4A, 0x75],
        &[0x61, 0xE0, 0x22, 0x13, 0xFF, 0xFA, 0x5F, 0x13, 0xDF, 0x6F, 0x7E, 0x63],
    ];
    const INTEL: [&[u8]; 4] = [
        &[
            0x27, 0x64, 0x00, 0x28, 0xAC, 0x2B, 0x40, 0x3C, 0x01, 0x13, 0xF2, 0xE0, 0x28, 0x10, 0x00, 0x00, 0x03, 0x00,
            0x10, 0x00, 0x00, 0x03, 0x03, 0xC8, 0xDA, 0x1C, 0x32, 0xA0,
        ],
        &[0x28, 0xEE, 0x3C, 0xB0],
        &[0x25, 0x88, 0x80, 0x40, 0x9F, 0xB1, 0xC0, 0x68, 0x26, 0x1E, 0x03, 0x5A],
        &[0x21, 0x9A, 0x02, 0x21, 0x3F, 0xFA, 0x99, 0x13, 0x50, 0x3A, 0x2E, 0xF1],
    ];

    #[test]
    fn the_headers_say_how_exact_a_picture_is() {
        for [sequence, picture, keyframe, second] in [NVIDIA, INTEL] {
            let (sequence, picture) = (Sequence::parse(sequence).unwrap(), Picture::parse(picture).unwrap());
            assert!(picture.cabac && sequence.reference_frames == 1);
            let head = |unit| SliceHead::parse(unit, &sequence, std::slice::from_ref(&picture)).unwrap();
            let (keyframe, second) = (head(keyframe), head(second));
            assert_eq!((keyframe.is_keyframe, keyframe.is_predicted, keyframe.qp), (true, false, Some(17)));
            assert_eq!((second.is_keyframe, second.is_predicted, second.qp), (false, true, Some(17)));
        }
    }

    #[test]
    fn damaged_headers_are_refused() {
        assert!(Sequence::parse(&[0x67, 0x42]).is_err());
        assert!(Picture::parse(&[0x68]).is_err());
    }

    #[test]
    fn no_header_is_too_strange() {
        let picture: &[u8] = &[0x68, 0xCE, 0x3C, 0x80];
        let keyframe: &[u8] = &[0x65, 0x88, 0x84, 0x00, 0x33, 0xFF, 0xFE, 0xF6, 0xF0, 0xFE, 0x05, 0x36];
        let (sequence, pictures) = (Sequence::parse(SEQUENCE).unwrap(), [Picture::parse(picture).unwrap()]);
        try_strange_units(&[SEQUENCE, picture, keyframe], |unit| {
            let sequence = Sequence::parse(unit).unwrap_or(sequence.clone());
            let _ = Picture::parse(unit).map(|own| SliceHead::parse(keyframe, &sequence, &[own]));
            let _ = SliceHead::parse(unit, &sequence, &pictures);
        });
    }
}
