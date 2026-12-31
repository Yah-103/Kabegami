//! What the graphics card is told about every H.264 frame.

use super::Header;
use std::mem::offset_of;
use std::ops::Range;

/// Stands in a list where no picture is.
pub const NO_PICTURE: u8 = 0xFF;

/// `DXVA_PicParams_H264` from the Windows header `dxva.h`, without the slice
/// group table at its end. Field names are kept so they can be looked up.
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct PictureParameters {
    pub frame_width_in_mbs_minus1: u16,
    pub frame_height_in_mbs_minus1: u16,
    pub current_picture: u8,
    pub num_ref_frames: u8,
    pub bit_fields: u16,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub reserved_16_bits: u16,
    pub status_report_feedback_number: u32,
    pub ref_frame_list: [u8; 16],
    pub curr_field_order_cnt: [i32; 2],
    pub field_order_cnt_list: [[i32; 2]; 16],
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub continuation_flag: u8,
    pub pic_init_qp_minus26: i8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub reserved_8_bits_a: u8,
    pub frame_num_list: [u16; 16],
    pub used_for_reference_flags: u32,
    pub non_existing_frame_flags: u16,
    pub frame_num: u16,
    pub log2_max_frame_num_minus4: u8,
    pub pic_order_cnt_type: u8,
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    pub delta_pic_order_always_zero_flag: u8,
    pub direct_8x8_inference_flag: u8,
    pub entropy_coding_mode_flag: u8,
    pub pic_order_present_flag: u8,
    pub num_slice_groups_minus1: u8,
    pub slice_group_map_type: u8,
    pub deblocking_filter_control_present_flag: u8,
    pub redundant_pic_cnt_present_flag: u8,
    pub reserved_8_bits_b: u8,
    pub slice_group_change_rate_minus1: u16,
}

/// The struct of Windows goes on with a table for slice groups, which our own
/// streams never use.
pub const PICTURE_BYTES: usize = 230;
const _: () = assert!(size_of::<PictureParameters>() == PICTURE_BYTES);

/// `current_picture` and `ref_frame_list`.
pub const PICTURE_NUMBERS: [Range<usize>; 2] = {
    const OWN: usize = offset_of!(PictureParameters, current_picture);
    const OTHERS: usize = offset_of!(PictureParameters, ref_frame_list);
    [OWN..OWN + 1, OTHERS..OTHERS + 16]
};

impl PictureParameters {
    /// The parts of `bit_fields` that are the same for every frame we make:
    /// 4:2:0, all blocks can start on their own, whole frames and no fields.
    pub const ALWAYS: u16 = 1 << 4 | 1 << 11 | 1 << 12;
    /// Bits that may be different from frame to frame.
    const VARIABLE: u16 = 0b1110_0111_1100_0000;
    /// Goes into `reserved_16_bits`. Drivers of Intel take other numbers for a
    /// very old dialect.
    pub const RESERVED: u16 = 3;

    pub fn to_bytes(self) -> [u8; PICTURE_BYTES] {
        // SAFETY: packed, plain integers, and exactly this many bytes.
        unsafe { std::mem::transmute(self) }
    }

    pub fn from_bytes(bytes: [u8; PICTURE_BYTES]) -> Self {
        // SAFETY: the same, and every combination of bits is a valid integer.
        unsafe { std::mem::transmute(bytes) }
    }

    /// True if our own converter could have written this for a frame that is
    /// decoded into `surface`.
    ///
    /// The driver believes every word in here. With a wrong size or a picture
    /// that does not exist it might reach for memory that is not ours, and the
    /// driver works deep inside Windows. So nothing unusual may get that far,
    /// even if somebody has changed the pack or taken over the converter.
    pub fn is_plausible(&self, header: &Header, surface: u32) -> bool {
        // Out of the packed struct, because Rust forbids references into it.
        let Self { ref_frame_list, used_for_reference_flags, bit_fields, .. } = *self;
        let is_known = |picture: u8| (picture as u32) < header.surfaces && picture as u32 != surface;
        let references_exist = ref_frame_list.iter().enumerate().all(|(slot, &picture)| {
            // One bit for each field. We only ever use both of them.
            let fields = used_for_reference_flags >> (2 * slot) & 0b11;
            if picture == NO_PICTURE { fields == 0 } else { fields == 0b11 && is_known(picture) }
        });
        let size = (self.frame_width_in_mbs_minus1 as u32 + 1, self.frame_height_in_mbs_minus1 as u32 + 1);
        let flags = [
            self.delta_pic_order_always_zero_flag,
            self.direct_8x8_inference_flag,
            self.entropy_coding_mode_flag,
            self.pic_order_present_flag,
            self.deblocking_filter_control_present_flag,
            self.redundant_pic_cnt_present_flag,
        ];
        references_exist
            && size == (header.coded_width / 16, header.coded_height / 16)
            && self.current_picture as u32 == surface
            && (self.num_ref_frames as u32) < header.surfaces
            && bit_fields & !Self::VARIABLE == Self::ALWAYS
            && self.bit_depth_luma_minus8 == 0
            && self.bit_depth_chroma_minus8 == 0
            && self.reserved_16_bits == Self::RESERVED
            && self.reserved_8_bits_a == 0
            && self.reserved_8_bits_b == 0
            && self.continuation_flag == 1
            && (-26..=25).contains(&self.pic_init_qp_minus26)
            && (-26..=25).contains(&self.pic_init_qs_minus26)
            && (-12..=12).contains(&self.chroma_qp_index_offset)
            && (-12..=12).contains(&self.second_chroma_qp_index_offset)
            && self.num_ref_idx_l0_active_minus1 < 32
            && self.num_ref_idx_l1_active_minus1 < 32
            && self.non_existing_frame_flags == 0
            && self.log2_max_frame_num_minus4 <= 12
            && matches!(self.pic_order_cnt_type, 0 | 2)
            && self.log2_max_pic_order_cnt_lsb_minus4 <= 12
            && flags.iter().all(|flag| *flag <= 1)
            && self.num_slice_groups_minus1 == 0
            && self.slice_group_map_type == 0
            && self.slice_group_change_rate_minus1 == 0
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What the converter writes for an ordinary frame of such a video.
    pub fn ordinary(header: &Header, surface: u8) -> PictureParameters {
        let mut ref_frame_list = [NO_PICTURE; 16];
        ref_frame_list[0] = 1 - surface;
        PictureParameters {
            frame_width_in_mbs_minus1: (header.coded_width / 16 - 1) as u16,
            frame_height_in_mbs_minus1: (header.coded_height / 16 - 1) as u16,
            current_picture: surface,
            num_ref_frames: 1,
            bit_fields: PictureParameters::ALWAYS,
            reserved_16_bits: PictureParameters::RESERVED,
            continuation_flag: 1,
            ref_frame_list,
            used_for_reference_flags: 0b11,
            ..Default::default()
        }
    }

    #[test]
    fn only_what_we_could_have_written_gets_through() {
        let header = Header { coded_width: 1920, coded_height: 1088, surfaces: 2, ..Default::default() };
        let good = ordinary(&header, 0);
        assert!(good.is_plausible(&header, 0));
        assert!(PictureParameters::from_bytes(good.to_bytes()).is_plausible(&header, 0));
        assert!(!good.is_plausible(&header, 1), "decodes into another surface");

        let change = |change: fn(&mut PictureParameters)| {
            let mut bad = good;
            change(&mut bad);
            !bad.is_plausible(&header, 0)
        };
        assert!(change(|p| p.frame_width_in_mbs_minus1 = 65535), "a picture as wide as a street");
        assert!(change(|p| p.frame_height_in_mbs_minus1 += 1), "one row of blocks more than there is memory");
        assert!(change(|p| p.current_picture = 0x80), "a field instead of a frame");
        assert!(change(|p| p.ref_frame_list[0] = 2), "a picture that does not exist");
        assert!(change(|p| p.ref_frame_list[0] = 0), "built from itself");
        assert!(change(|p| p.ref_frame_list[15] = 126), "a picture that does not exist, in the last slot");
        assert!(change(|p| p.used_for_reference_flags = 0b1111), "in use, but not there");
        assert!(change(|p| p.used_for_reference_flags = 0b01), "only half of a picture");
        assert!(change(|p| p.num_ref_frames = 255), "more references than surfaces");
        assert!(change(|p| p.bit_depth_luma_minus8 = 6), "needs twice the memory");
        assert!(change(|p| p.bit_fields ^= 1), "interlaced");
        assert!(change(|p| p.bit_fields |= 1 << 5), "another color format");
        assert!(change(|p| p.num_slice_groups_minus1 = 7), "slice groups");
        assert!(change(|p| p.reserved_16_bits = 0x34C), "another dialect");
        assert!(change(|p| p.pic_init_qp_minus26 = 127), "an impossible quality");
    }
}
