//! Just enough of the HEVC standard to understand what an encoder wrote.
//!
//! We only ever read streams that our own converter ordered: 8-bit 4:2:0
//! pictures that are shown in the order they are stored. Everything else is
//! refused with a reason instead of being half supported. Names follow the
//! standard (ITU-T H.265, chapter 7.3) so the two can be read side by side.
//!
//! Nearly everything in these headers goes to the graphics card as it is, so
//! the parsers write it straight into the parameters of the picture.

use crate::converter::bits::{Bits, Refusal};
use crate::pack::LARGEST;
use crate::pack::hevc::{PictureParameters, format, settings, tools};

pub const SEQUENCE_PARAMETERS: u8 = 33;
pub const PICTURE_PARAMETERS: u8 = 34;
/// Every unit below this number holds a part of a picture.
const FIRST_WITHOUT_PICTURE: u8 = 32;
/// The kinds of keyframes that make everything start from zero.
const FRESH_STARTS: [u8; 2] = [19, 20];

/// The kind of a unit is in the upper half of its two header bytes.
pub fn unit_type(unit: &[u8]) -> u8 {
    unit[0] >> 1 & 0x3F
}

pub fn is_slice(unit: &[u8]) -> bool {
    unit_type(unit) < FIRST_WITHOUT_PICTURE
}

/// The bits after the header of a unit.
fn body(unit: &[u8]) -> Bits {
    Bits::of(unit.get(2..).unwrap_or_default())
}

/// Reads one flag after the other, and returns the bits of those that are set.
fn chosen(bits: &mut Bits, flags: &[u32]) -> u32 {
    flags.iter().filter(|_| bits.flag()).sum()
}

/// `seq_parameter_set`: facts about the whole stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Sequence {
    pub width: u32,
    pub height: u32,
    pub order_bits: u32,
    /// Slices name one of these instead of repeating it.
    reference_sets: Vec<ReferenceSet>,
    parameters: PictureParameters,
}

impl Sequence {
    pub fn parse(unit: &[u8]) -> Result<Self, Refusal> {
        let mut bits = body(unit);
        bits.number(4); // id of the video parameters, there is only one
        if bits.number(3) != 0 {
            return Err("temporal layers");
        }
        bits.number(4);
        // Main, Main 10 and Main Still Picture. The others have more tools.
        if !(1..=3).contains(&bits.number(5)) {
            return Err("an unusual profile");
        }
        // Which other profiles fit, what the source was like, and the level.
        for length in [32, 32, 16, 8] {
            bits.number(length);
        }
        bits.unsigned(); // id, encoders only write one
        if bits.unsigned() != 1 {
            return Err("chroma is not 4:2:0");
        }
        let (width, height) = (bits.unsigned_up_to(LARGEST.width)?, bits.unsigned_up_to(LARGEST.height)?);
        if bits.flag() {
            let [left, _right, top, _bottom] = [0; 4].map(|_| bits.unsigned());
            if (left, top) != (0, 0) {
                return Err("a picture that starts somewhere inside");
            }
        }
        if bits.unsigned() != 0 || bits.unsigned() != 0 {
            return Err("more than 8 bits per color");
        }
        let order_bits = bits.unsigned_up_to(12)? + 4;
        bits.flag();
        if bits.unsigned() != 1 {
            return Err("more than one picture to remember");
        }
        if bits.unsigned() != 0 {
            return Err("frames in another order");
        }
        bits.unsigned(); // latency

        let mut parameters = PictureParameters {
            format_and_sequence_info_flags: format::ALWAYS | (order_bits as u16 - 4) << format::ORDER_BITS,
            max_dec_pic_buffering_minus1: 1,
            log2_min_coding_block_size_minus3: bits.unsigned_up_to(3)? as u8,
            log2_diff_max_min_coding_block_size: bits.unsigned_up_to(3)? as u8,
            log2_min_transform_block_size_minus2: bits.unsigned_up_to(3)? as u8,
            log2_diff_max_min_transform_block_size: bits.unsigned_up_to(3)? as u8,
            max_transform_hierarchy_depth_inter: bits.unsigned_up_to(4)? as u8,
            max_transform_hierarchy_depth_intra: bits.unsigned_up_to(4)? as u8,
            ..Default::default()
        };
        let block = parameters.log2_min_coding_block_size_minus3 + 3;
        parameters.pic_width_in_min_cbs = (width >> block) as u16;
        parameters.pic_height_in_min_cbs = (height >> block) as u16;
        if bits.flag() {
            return Err("custom scaling matrix");
        }
        let mut flags = chosen(&mut bits, &[tools::ASYMMETRIC_PARTITIONS, tools::SAMPLE_ADAPTIVE_OFFSET]);
        if bits.flag() {
            return Err("blocks without compression");
        }
        let count = bits.unsigned_up_to(64)?;
        parameters.num_short_term_ref_pic_sets = count as u8;
        let reference_sets = (0..count).map(|index| reference_set(&mut bits, index > 0)).collect::<Result<_, _>>()?;
        if bits.flag() {
            return Err("long-term references");
        }
        flags |= chosen(&mut bits, &[tools::TEMPORAL_MOTION, tools::STRONG_INTRA_SMOOTHING]);
        parameters.coding_param_tool_flags = flags;
        if bits.is_overrun() {
            return Err("broken sequence parameters");
        }
        Ok(Self { width, height, order_bits, reference_sets, parameters })
    }
}

/// The older pictures that stay in memory for a picture: how many frames they
/// are away, and whether it is really built from them.
type ReferenceSet = Vec<(i32, bool)>;

/// `st_ref_pic_set`
fn reference_set(bits: &mut Bits, may_be_derived: bool) -> Result<ReferenceSet, Refusal> {
    if may_be_derived && bits.flag() {
        return Err("a set of references that is derived from another one");
    }
    let earlier = bits.unsigned_up_to(16)?;
    if bits.unsigned() != 0 {
        return Err("references to later pictures");
    }
    let mut distance = 0;
    let mut next = || {
        distance += bits.unsigned_up_to(0x7FFF)? as i32 + 1;
        Ok((distance, bits.flag()))
    };
    (0..earlier).map(|_| next()).collect()
}

/// `pic_parameter_set`: settings shared by many pictures.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub id: u32,
    /// These settings and those of the sequence.
    pub parameters: PictureParameters,
}

impl Picture {
    pub fn parse(unit: &[u8], sequence: &Sequence) -> Result<Self, Refusal> {
        let mut bits = body(unit);
        let id = bits.unsigned_up_to(63)?;
        bits.unsigned(); // the sequence it belongs to, there is only one
        if bits.flag() {
            return Err("dependent slices");
        }
        if bits.flag() {
            return Err("frames that are never shown");
        }
        if bits.number(3) != 0 {
            return Err("unknown bits in the slice headers");
        }
        let mut parameters = sequence.parameters;
        parameters.coding_param_tool_flags |= chosen(&mut bits, &[tools::HIDDEN_SIGNS, tools::CABAC_INIT]);
        parameters.num_ref_idx_l0_default_active_minus1 = bits.unsigned_up_to(14)? as u8;
        parameters.num_ref_idx_l1_default_active_minus1 = bits.unsigned_up_to(14)? as u8;
        parameters.init_qp_minus26 = bits.signed_within(-26..=25)? as i8;

        use settings::*;
        let mut flags = chosen(&mut bits, &[CONSTRAINED_INTRA, TRANSFORM_SKIP, QP_DELTA]);
        if flags & QP_DELTA != 0 {
            parameters.diff_cu_qp_delta_depth = bits.unsigned_up_to(3)? as u8;
        }
        parameters.cb_qp_offset = bits.signed_within(-12..=12)? as i8;
        parameters.cr_qp_offset = bits.signed_within(-12..=12)? as i8;
        flags |= chosen(&mut bits, &[SLICE_CHROMA_QP, WEIGHTED_PREDICTION, WEIGHTED_BIPRED, LOSSLESS_BLOCKS]);
        if bits.flag() {
            return Err("tiles");
        }
        flags |= chosen(&mut bits, &[PARALLEL_ROWS, FILTER_ACROSS_SLICES]);
        let controls_deblocking = bits.flag();
        if controls_deblocking {
            flags |= chosen(&mut bits, &[DEBLOCKING_OVERRIDE, NO_DEBLOCKING]);
        }
        if controls_deblocking && flags & NO_DEBLOCKING == 0 {
            parameters.beta_offset_div2 = bits.signed_within(-6..=6)? as i8;
            parameters.tc_offset_div2 = bits.signed_within(-6..=6)? as i8;
        }
        if bits.flag() {
            return Err("custom scaling matrix");
        }
        flags |= chosen(&mut bits, &[LIST_CHANGES]);
        parameters.log2_parallel_merge_level_minus2 = bits.unsigned_up_to(4)? as u8;
        flags |= chosen(&mut bits, &[SLICE_EXTENSION]);
        parameters.coding_setting_picture_property_flags = flags;
        if bits.flag() {
            return Err("an extension of the standard");
        }
        if bits.is_overrun() {
            return Err("broken picture parameters");
        }
        Ok(Self { id, parameters })
    }
}

/// The part of a slice header that says how the picture relates to others.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceHead {
    pub starts_picture: bool,
    pub is_keyframe: bool,
    pub picture_id: u32,
    pub order_low_bits: u32,
    pub references: ReferenceSet,
    /// How many bits of this header the references take, 0 if it only names a
    /// set of the sequence.
    pub reference_bits: usize,
    /// See [`Description::qp`](crate::converter::digest::Description::qp).
    pub qp: Option<u32>,
}

impl SliceHead {
    pub fn parse(unit: &[u8], sequence: &Sequence, pictures: &[Picture]) -> Result<Self, Refusal> {
        const LONGEST_HEADER: usize = 128;
        const FIRST_KEYFRAME: u8 = 16;
        let mut bits = body(&unit[..unit.len().min(LONGEST_HEADER)]);
        let is_keyframe = FRESH_STARTS.contains(&unit_type(unit));
        if unit_type(unit) >= FIRST_KEYFRAME && !is_keyframe {
            return Err("an unusual keyframe");
        }
        let starts_picture = bits.flag();
        if is_keyframe {
            bits.flag(); // whether earlier pictures are still shown
        }
        let picture_id = bits.unsigned();
        let picture = pictures.iter().find(|picture| picture.id == picture_id).ok_or("a slice without parameters")?;
        let (mut order_low_bits, mut references, mut reference_bits) = (0, ReferenceSet::new(), 0);
        // The other slices of a picture say the same once more.
        let kind = if starts_picture { bits.unsigned() } else { 0 };
        if starts_picture && !is_keyframe {
            order_low_bits = bits.number(sequence.order_bits);
            let sets = &sequence.reference_sets;
            if bits.flag() {
                let index = bits.number(sets.len().next_power_of_two().trailing_zeros());
                references = sets.get(index as usize).cloned().ok_or("a set of references that is missing")?;
            } else {
                let start = bits.position();
                references = reference_set(&mut bits, !sets.is_empty())?;
                reference_bits = bits.position() - start;
            }
        }
        if bits.is_overrun() {
            return Err("broken slice header");
        }
        let qp = if starts_picture { qp(&mut bits, kind, is_keyframe, &picture.parameters) } else { None };
        Ok(Self { starts_picture, is_keyframe, picture_id, order_low_bits, references, reference_bits, qp })
    }
}

/// `slice_qp_delta` and what it is added to. `bits` stand behind the references,
/// and `kind` is the type of the slice. `None` if there is something in between
/// that we do not read.
fn qp(bits: &mut Bits, kind: u32, is_keyframe: bool, picture: &PictureParameters) -> Option<u32> {
    const BUILT_FROM_TWO: u32 = 0;
    const BUILT_FROM_NOTHING: u32 = 2;
    const COARSEST: u32 = 51;
    let has = |tool| picture.coding_param_tool_flags & tool != 0;
    let copies_motion = !is_keyframe && has(tools::TEMPORAL_MOTION) && bits.flag();
    if has(tools::SAMPLE_ADAPTIVE_OFFSET) {
        bits.number(2); // for brightness and for color
    }
    if kind != BUILT_FROM_NOTHING {
        let from_two = kind == BUILT_FROM_TWO;
        let mut more = [picture.num_ref_idx_l0_default_active_minus1, picture.num_ref_idx_l1_default_active_minus1];
        if bits.flag() {
            more.iter_mut().take(1 + from_two as usize).for_each(|count| *count = bits.unsigned().min(15) as u8);
        }
        if from_two {
            bits.flag(); // no differences in the second list
        }
        if has(tools::CABAC_INIT) {
            bits.flag();
        }
        if copies_motion {
            let list = (from_two && !bits.flag()) as usize;
            if more[list] > 0 {
                bits.unsigned(); // from which picture
            }
        }
        let weights = if from_two { settings::WEIGHTED_BIPRED } else { settings::WEIGHTED_PREDICTION };
        if picture.coding_setting_picture_property_flags & weights != 0 {
            return None;
        }
        bits.unsigned(); // how many places motion may come from
    }
    let qp = 26 + picture.init_qp_minus26 as i32 + bits.signed();
    u32::try_from(qp).ok().filter(|qp| *qp <= COARSEST && !bits.is_overrun())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::converter::bits::tests::try_strange_units;

    // Written by the encoder of an NVIDIA card for the converter: 2560x1440.
    pub const SEQUENCE: &[u8] = &[
        0x42, 0x01, 0x01, 0x21, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x96,
        0xA0, 0x01, 0x40, 0x20, 0x05, 0xA1, 0x65, 0xAD, 0x29, 0x08, 0x46, 0x4B, 0x0C, 0x05, 0x08, 0x08, 0x08, 0x08,
        0x20, 0x00, 0x00, 0x03, 0x00, 0x20, 0x00, 0x00, 0x07, 0x81,
    ];
    pub const PICTURE: &[u8] = &[0x44, 0x01, 0xC0, 0xF7, 0xC0, 0xCC, 0x90];

    #[test]
    fn real_headers_are_understood() {
        let sequence = Sequence::parse(SEQUENCE).unwrap();
        assert_eq!((sequence.width, sequence.height, sequence.order_bits), (2560, 1440, 8));
        assert_eq!(sequence.reference_sets, [[(1, false)]], "no picture names this set");
        let Picture { id, parameters } = Picture::parse(PICTURE, &sequence).unwrap();
        assert_eq!(id, 0);
        // Blocks of 16 to 32 pixels, transforms of 4 to 32.
        assert_eq!((parameters.pic_width_in_min_cbs, parameters.pic_height_in_min_cbs), (160, 90));
        let blocks = (parameters.log2_min_coding_block_size_minus3, parameters.log2_diff_max_min_coding_block_size);
        let transforms =
            (parameters.log2_min_transform_block_size_minus2, parameters.log2_diff_max_min_transform_block_size);
        assert_eq!((blocks, transforms), ((1, 1), (0, 3)));
        let all_tools = tools::ASYMMETRIC_PARTITIONS | tools::SAMPLE_ADAPTIVE_OFFSET | tools::CABAC_INIT;
        assert_eq!(parameters.coding_param_tool_flags, all_tools);
        let all_settings = settings::TRANSFORM_SKIP | settings::QP_DELTA | settings::FILTER_ACROSS_SLICES;
        assert_eq!(parameters.coding_setting_picture_property_flags, all_settings);
    }

    #[test]
    fn damaged_headers_are_refused() {
        assert!(Sequence::parse(&[0x42]).is_err());
        assert!(Sequence::parse(&SEQUENCE[..24]).is_err());
        assert!(Picture::parse(&[0x44, 0x01], &Sequence::parse(SEQUENCE).unwrap()).is_err());
    }

    #[test]
    fn references_are_read_like_the_standard_says() {
        // One picture (010), nothing later (1), the last one (1), in use (1).
        assert_eq!(reference_set(&mut Bits::of(&[0b0101_1100]), false), Ok(vec![(1, true)]));
        // Two pictures (011), nothing later (1): 1 back (1) and in use (1), and
        // another 3 back (011) that only stays for later (0).
        let two = reference_set(&mut Bits::of(&[0b0111_1101, 0b1000_0000]), false);
        assert_eq!(two, Ok(vec![(1, true), (4, false)]));
        assert!(reference_set(&mut Bits::of(&[0b0100_1011]), false).is_err(), "a picture from the future");
        assert!(reference_set(&mut Bits::of(&[0b1010_1110]), true).is_err(), "derived from another set");
    }

    #[test]
    fn no_header_is_too_strange() {
        let slice: &[u8] = &[0x02, 0x01, 0xD0, 0x02, 0x7C, 0x20, 0xFF];
        let sequence = Sequence::parse(SEQUENCE).unwrap();
        let pictures = [Picture::parse(PICTURE, &sequence).unwrap()];
        try_strange_units(&[SEQUENCE, PICTURE, slice], |unit| {
            let sequence = Sequence::parse(unit).unwrap_or(sequence.clone());
            let _ = Picture::parse(unit, &sequence).map(|own| SliceHead::parse(slice, &sequence, &[own]));
            let _ = SliceHead::parse(unit, &sequence, &pictures);
        });
    }
}
