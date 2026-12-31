//! What the graphics card is told about every HEVC frame.

use super::{Cut, Header};
use std::mem::offset_of;
use std::ops::Range;

/// Stands in a list where nothing is.
pub const NOTHING: u8 = 0xFF;

/// `DXVA_PicParams_HEVC` from the Windows header `dxva.h`. Field names are kept
/// so they can be looked up.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PictureParameters {
    pub pic_width_in_min_cbs: u16,
    pub pic_height_in_min_cbs: u16,
    pub format_and_sequence_info_flags: u16,
    pub current_picture: u8,
    pub max_dec_pic_buffering_minus1: u8,
    pub log2_min_coding_block_size_minus3: u8,
    pub log2_diff_max_min_coding_block_size: u8,
    pub log2_min_transform_block_size_minus2: u8,
    pub log2_diff_max_min_transform_block_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub num_short_term_ref_pic_sets: u8,
    pub num_long_term_ref_pics: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub init_qp_minus26: i8,
    pub num_delta_pocs_of_ref_rps_idx: u8,
    pub num_bits_for_short_term_rps_in_slice: u16,
    pub reserved_bits_2: u16,
    pub coding_param_tool_flags: u32,
    pub coding_setting_picture_property_flags: u32,
    pub cb_qp_offset: i8,
    pub cr_qp_offset: i8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u16; 19],
    pub row_height_minus1: [u16; 21],
    pub diff_cu_qp_delta_depth: u8,
    pub beta_offset_div2: i8,
    pub tc_offset_div2: i8,
    pub log2_parallel_merge_level_minus2: u8,
    pub current_order: i32,
    pub ref_pic_list: [u8; 15],
    pub reserved_bits_5: u8,
    pub order_list: [i32; 15],
    pub ref_pic_set_before: [u8; 8],
    pub ref_pic_set_after: [u8; 8],
    pub ref_pic_set_long_term: [u8; 8],
    pub reserved_bits_6: u16,
    pub reserved_bits_7: u16,
    pub status_report_feedback_number: u32,
}

pub const PICTURE_BYTES: usize = 232;
const _: () = assert!(size_of::<PictureParameters>() == PICTURE_BYTES);

/// `current_picture` and `ref_pic_list`.
pub const PICTURE_NUMBERS: [Range<usize>; 2] = {
    const OWN: usize = offset_of!(PictureParameters, current_picture);
    const OTHERS: usize = offset_of!(PictureParameters, ref_pic_list);
    [OWN..OWN + 1, OTHERS..OTHERS + 15]
};

/// Bits of `format_and_sequence_info_flags`.
pub mod format {
    /// 4:2:0 with 8 bits per color, the only format we make.
    pub const ALWAYS: u16 = 1;
    /// Where `log2_max_pic_order_cnt_lsb_minus4` starts, it has four bits.
    pub const ORDER_BITS: u32 = 9;
}

/// Bits of `coding_param_tool_flags`. What is missing here we never use.
pub mod tools {
    pub const ASYMMETRIC_PARTITIONS: u32 = 1 << 1;
    pub const SAMPLE_ADAPTIVE_OFFSET: u32 = 1 << 2;
    pub const TEMPORAL_MOTION: u32 = 1 << 18;
    pub const STRONG_INTRA_SMOOTHING: u32 = 1 << 19;
    pub const HIDDEN_SIGNS: u32 = 1 << 25;
    pub const CABAC_INIT: u32 = 1 << 26;
    pub(super) const ALL: u32 = ASYMMETRIC_PARTITIONS
        | SAMPLE_ADAPTIVE_OFFSET
        | TEMPORAL_MOTION
        | STRONG_INTRA_SMOOTHING
        | HIDDEN_SIGNS
        | CABAC_INIT;
}

/// Bits of `coding_setting_picture_property_flags`. No tiles here either.
pub mod settings {
    pub const CONSTRAINED_INTRA: u32 = 1;
    pub const TRANSFORM_SKIP: u32 = 1 << 1;
    pub const QP_DELTA: u32 = 1 << 2;
    pub const SLICE_CHROMA_QP: u32 = 1 << 3;
    pub const WEIGHTED_PREDICTION: u32 = 1 << 4;
    pub const WEIGHTED_BIPRED: u32 = 1 << 5;
    pub const LOSSLESS_BLOCKS: u32 = 1 << 6;
    pub const PARALLEL_ROWS: u32 = 1 << 8;
    pub const FILTER_ACROSS_SLICES: u32 = 1 << 11;
    pub const DEBLOCKING_OVERRIDE: u32 = 1 << 12;
    pub const NO_DEBLOCKING: u32 = 1 << 13;
    pub const LIST_CHANGES: u32 = 1 << 14;
    pub const SLICE_EXTENSION: u32 = 1 << 15;
    pub const KEYFRAME: u32 = 1 << 16;
    pub const FRESH_START: u32 = 1 << 17;
    pub const ONLY_INTRA: u32 = 1 << 18;
    pub(super) const ALL: u32 = CONSTRAINED_INTRA
        | TRANSFORM_SKIP
        | QP_DELTA
        | SLICE_CHROMA_QP
        | WEIGHTED_PREDICTION
        | WEIGHTED_BIPRED
        | LOSSLESS_BLOCKS
        | PARALLEL_ROWS
        | FILTER_ACROSS_SLICES
        | DEBLOCKING_OVERRIDE
        | NO_DEBLOCKING
        | LIST_CHANGES
        | SLICE_EXTENSION
        | KEYFRAME
        | FRESH_START
        | ONLY_INTRA;
}

impl PictureParameters {
    pub fn to_bytes(self) -> [u8; PICTURE_BYTES] {
        // SAFETY: plain integers without gaps, and exactly this many bytes.
        unsafe { std::mem::transmute(self) }
    }

    pub fn from_bytes(bytes: [u8; PICTURE_BYTES]) -> Self {
        // SAFETY: the same, and every combination of bits is a valid integer.
        unsafe { std::mem::transmute(bytes) }
    }

    /// True if our own converter could have written this for a frame that is
    /// decoded into `surface`. See the same function of [`super::h264`].
    pub fn is_plausible(&self, header: &Header, surface: u32) -> bool {
        self.has_possible_blocks(header)
            && self.has_possible_references(header, surface)
            && self.format_and_sequence_info_flags & !(0xF << format::ORDER_BITS) == format::ALWAYS
            && self.format_and_sequence_info_flags >> format::ORDER_BITS <= 12
            && self.coding_param_tool_flags & !tools::ALL == 0
            && self.coding_setting_picture_property_flags & !settings::ALL == 0
            && self.num_short_term_ref_pic_sets <= 64
            && self.num_long_term_ref_pics == 0
            && self.num_ref_idx_l0_default_active_minus1 < 15
            && self.num_ref_idx_l1_default_active_minus1 < 15
            && (-26..=25).contains(&self.init_qp_minus26)
            && self.num_delta_pocs_of_ref_rps_idx == 0
            && self.num_bits_for_short_term_rps_in_slice < 1024
            && (-12..=12).contains(&self.cb_qp_offset)
            && (-12..=12).contains(&self.cr_qp_offset)
            && (-6..=6).contains(&self.beta_offset_div2)
            && (-6..=6).contains(&self.tc_offset_div2)
            && self.has_no_tiles()
            && self.reserved_bits_2 == 0
            && self.reserved_bits_5 == 0
            && self.reserved_bits_6 == 0
            && self.reserved_bits_7 == 0
    }

    /// The blocks have a size that exists, and together they are exactly as big
    /// as the picture.
    fn has_possible_blocks(&self, header: &Header) -> bool {
        let smallest = 3 + self.log2_min_coding_block_size_minus3 as u32;
        let biggest = smallest + self.log2_diff_max_min_coding_block_size as u32;
        let smallest_transform = 2 + self.log2_min_transform_block_size_minus2 as u32;
        let biggest_transform = smallest_transform + self.log2_diff_max_min_transform_block_size as u32;
        let deepest = biggest.saturating_sub(smallest_transform);
        (4..=6).contains(&biggest)
            && smallest_transform < smallest
            && biggest_transform <= biggest.min(5)
            && self.max_transform_hierarchy_depth_inter as u32 <= deepest
            && self.max_transform_hierarchy_depth_intra as u32 <= deepest
            && self.diff_cu_qp_delta_depth <= self.log2_diff_max_min_coding_block_size
            && self.log2_parallel_merge_level_minus2 as u32 + 2 <= biggest
            && (self.pic_width_in_min_cbs as u32) << smallest == header.coded_width
            && (self.pic_height_in_min_cbs as u32) << smallest == header.coded_height
    }

    /// A keyframe is built from nothing, every other frame from the picture before
    /// it. If the picture is cut into halves, the newest picture of the other
    /// half is named as well, see `converter/hevc`.
    fn has_possible_references(&self, header: &Header, surface: u32) -> bool {
        let is_keyframe = self.coding_setting_picture_property_flags & settings::ONLY_INTRA != 0;
        let part = header.part_of(surface);
        let names_other_half = header.cut == Cut::Halves && (part > 0 || !is_keyframe);
        let mut named = self.ref_pic_list.into_iter().zip(self.order_list);
        let mut names = |part: u32, newest: i32| {
            named.next().is_some_and(|(number, order)| {
                let number = number as u32;
                number < header.surfaces && number != surface && header.part_of(number) == part && order <= newest
            })
        };
        let [first, others @ ..] = self.ref_pic_set_before;
        self.current_picture as u32 == surface
            && (self.max_dec_pic_buffering_minus1 as u32) < header.surfaces
            && first == if is_keyframe { NOTHING } else { 0 }
            && (is_keyframe || names(part, self.current_order.saturating_sub(1)))
            && (!names_other_half || names(1 - part, self.current_order))
            && named.all(|unused| unused == (NOTHING, 0))
            && others == [NOTHING; 7]
            && self.ref_pic_set_after == [NOTHING; 8]
            && self.ref_pic_set_long_term == [NOTHING; 8]
    }

    fn has_no_tiles(&self) -> bool {
        self.num_tile_columns_minus1 == 0
            && self.num_tile_rows_minus1 == 0
            && self.column_width_minus1 == [0; 19]
            && self.row_height_minus1 == [0; 21]
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::pack::Codec;

    /// What the converter writes for an ordinary frame of such a video.
    pub fn ordinary(header: &Header, surface: u8) -> PictureParameters {
        let mut ref_pic_list = [NOTHING; 15];
        ref_pic_list[0] = surface ^ 1;
        if header.cut == Cut::Halves {
            // The bottom of the last picture for the top, and the top of this one
            // for the bottom.
            ref_pic_list[1] = if surface < 2 { (surface ^ 1) + 2 } else { surface - 2 };
        }
        let mut ref_pic_set_before = [NOTHING; 8];
        ref_pic_set_before[0] = 0;
        PictureParameters {
            pic_width_in_min_cbs: (header.coded_width / 16) as u16,
            pic_height_in_min_cbs: (header.coded_height / 16) as u16,
            format_and_sequence_info_flags: format::ALWAYS | 4 << format::ORDER_BITS,
            current_picture: surface,
            max_dec_pic_buffering_minus1: 1,
            log2_min_coding_block_size_minus3: 1,
            log2_diff_max_min_coding_block_size: 1,
            log2_diff_max_min_transform_block_size: 3,
            max_transform_hierarchy_depth_inter: 3,
            max_transform_hierarchy_depth_intra: 3,
            num_short_term_ref_pic_sets: 1,
            current_order: 1,
            ref_pic_list,
            ref_pic_set_before,
            ref_pic_set_after: [NOTHING; 8],
            ref_pic_set_long_term: [NOTHING; 8],
            ..Default::default()
        }
    }

    #[test]
    fn only_what_we_could_have_written_gets_through() {
        let header =
            Header { codec: Codec::Hevc, coded_width: 1920, coded_height: 1088, surfaces: 2, ..Default::default() };
        let good = ordinary(&header, 0);
        assert!(good.is_plausible(&header, 0));
        assert!(PictureParameters::from_bytes(good.to_bytes()).is_plausible(&header, 0));
        assert!(!good.is_plausible(&header, 1), "decodes into another surface");

        let change = |change: fn(&mut PictureParameters)| {
            let mut bad = good;
            change(&mut bad);
            !bad.is_plausible(&header, 0)
        };
        assert!(change(|p| p.pic_width_in_min_cbs = 65535), "a picture as wide as a street");
        assert!(change(|p| p.pic_height_in_min_cbs += 1), "one row of blocks more than there is memory");
        assert!(change(|p| p.log2_min_coding_block_size_minus3 = 2), "the same number of blocks, but bigger ones");
        assert!(change(|p| p.log2_min_coding_block_size_minus3 = 255), "a block as big as the world");
        assert!(change(|p| p.log2_diff_max_min_coding_block_size = 3), "blocks of 128 pixels");
        assert!(change(|p| p.log2_diff_max_min_transform_block_size = 4), "a transform that does not exist");
        assert!(change(|p| p.max_transform_hierarchy_depth_intra = 9), "blocks smaller than a pixel");
        assert!(change(|p| p.log2_parallel_merge_level_minus2 = 9), "more than a block");
        assert!(change(|p| p.current_picture = 0x80), "a long-term picture");
        assert!(change(|p| p.max_dec_pic_buffering_minus1 = 15), "more pictures than surfaces");
        assert!(change(|p| p.ref_pic_list[0] = 2), "a picture that does not exist");
        assert!(change(|p| p.ref_pic_list[0] = 0), "built from itself");
        assert!(change(|p| p.ref_pic_list[14] = 126), "a picture that does not exist, in the last slot");
        assert!(change(|p| p.ref_pic_set_before[0] = 1), "a slot without a picture");
        assert!(change(|p| p.ref_pic_set_before[0] = NOTHING), "a picture that nobody uses");
        assert!(change(|p| p.ref_pic_set_before[7] = 15), "a slot behind the end of the list");
        assert!(change(|p| p.ref_pic_set_after[0] = 0), "a picture from the future");
        assert!(change(|p| p.order_list[0] = 1), "a picture that is not older");
        assert!(change(|p| p.order_list[14] = 1), "an order without a picture");
        assert!(change(|p| p.ref_pic_set_long_term[0] = 0), "a long-term picture");
        assert!(change(|p| p.format_and_sequence_info_flags |= 2 << 3), "needs twice the memory");
        assert!(change(|p| p.format_and_sequence_info_flags ^= 3), "another color format");
        assert!(change(|p| p.format_and_sequence_info_flags |= 15 << 9), "more bits than allowed");
        assert!(change(|p| p.coding_param_tool_flags |= 1), "scaling lists that nobody hands over");
        assert!(change(|p| p.coding_param_tool_flags |= 1 << 3), "blocks without compression");
        assert!(change(|p| p.coding_setting_picture_property_flags |= 1 << 7), "tiles");
        assert!(change(|p| p.coding_setting_picture_property_flags |= 1 << 31), "a reserved bit");
        assert!(change(|p| p.coding_setting_picture_property_flags |= settings::ONLY_INTRA), "a keyframe with a past");
        let no_past =
            |p: &mut PictureParameters| (p.ref_pic_list, p.ref_pic_set_before) = ([NOTHING; 15], [NOTHING; 8]);
        assert!(change(no_past), "only keyframes come from nothing");
        assert!(change(|p| p.num_tile_columns_minus1 = 200), "more tiles than fit into the list");
        assert!(change(|p| p.row_height_minus1[20] = 1), "tiles");
        assert!(change(|p| p.num_ref_idx_l0_default_active_minus1 = 200), "more references than fit into the list");
        assert!(change(|p| p.init_qp_minus26 = 127), "an impossible quality");
        assert!(change(|p| p.beta_offset_div2 = -7), "an impossible filter");
    }

    #[test]
    fn each_half_names_the_other_one() {
        let header = Header {
            codec: Codec::Hevc,
            cut: Cut::Halves,
            coded_width: 1920,
            coded_height: 576,
            surfaces: 4,
            ..Default::default()
        };
        let survives = |surface: u8, change: fn(&mut PictureParameters)| {
            let mut parameters = ordinary(&header, surface);
            change(&mut parameters);
            parameters.is_plausible(&header, surface as u32)
        };
        let to_keyframe = |p: &mut PictureParameters| {
            p.coding_setting_picture_property_flags |= settings::ONLY_INTRA;
            p.ref_pic_set_before = [NOTHING; 8];
            p.ref_pic_list = [NOTHING; 15];
        };
        for surface in 0..4 {
            assert!(survives(surface, |_| {}));
            assert!(!survives(surface, |p| p.ref_pic_list[1] = NOTHING), "the driver would forget it");
            assert!(!survives(surface, |p| p.ref_pic_list.swap(0, 1)), "built from the other half");
            assert!(!survives(surface, |p| p.ref_pic_list[1] = p.ref_pic_list[0]), "the same picture twice");
            assert!(!survives(surface, |p| p.ref_pic_list[2] = 0), "one picture too many");
            assert!(!survives(surface, |p| p.ref_pic_list[1] = 4), "a picture that does not exist");
            assert!(!survives(surface, |p| p.order_list[1] = 2), "a picture from the future");
            assert!(!survives(surface, |p| p.ref_pic_set_before[1] = 1), "built from both");
            // A keyframe of the bottom comes when that of the top has just been painted.
            assert_eq!(survives(surface, to_keyframe), surface < 2);
        }
        let mut bottom = ordinary(&header, 2);
        to_keyframe(&mut bottom);
        bottom.ref_pic_list[0] = 0;
        assert!(bottom.is_plausible(&header, 2));
        assert!(!bottom.is_plausible(&Header { surfaces: 2, cut: Cut::Whole, ..header }, 0));
    }
}
