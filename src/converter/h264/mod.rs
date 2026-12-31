//! Describes H.264 frames in the words of the graphics card
//! (`DXVA_PicParams_H264`).

mod headers;

use super::bits::Refusal;
use super::digest::{self, Description, Shape, whole_order};
use crate::pack::h264::{NO_PICTURE, PictureParameters};
use headers::{Picture, Sequence, SliceHead, unit_type};

pub fn is_slice(unit: &[u8]) -> bool {
    matches!(unit_type(unit), headers::SLICE | headers::KEYFRAME_SLICE)
}

#[derive(Default)]
pub struct Describer {
    sequence: Option<Sequence>,
    pictures: Vec<Picture>,
    /// Pictures that later ones may be built from, the oldest first.
    references: Vec<Reference>,
    order: DisplayOrder,
}

/// A decoded picture that is still needed.
#[derive(Clone, Copy)]
struct Reference {
    surface: u8,
    frame_num: u32,
    order: i32,
}

impl digest::Describer for Describer {
    /// Pictures in H.264 are never cut, so there is only one part.
    fn describe(&mut self, units: &[&[u8]], _: usize, number: u32) -> Result<Description, Refusal> {
        for unit in units {
            match unit_type(unit) {
                headers::SEQUENCE_PARAMETERS => self.take_sequence(Sequence::parse(unit)?)?,
                headers::PICTURE_PARAMETERS => {
                    let picture = Picture::parse(unit)?;
                    self.pictures.retain(|known| known.id != picture.id);
                    self.pictures.push(picture);
                }
                _ => {}
            }
        }
        let sequence = self.sequence.as_ref().ok_or("frames before the sequence parameters")?;
        let slices = units.iter().filter(|unit| is_slice(unit));
        let slices: Vec<_> =
            slices.map(|unit| SliceHead::parse(unit, sequence, &self.pictures)).collect::<Result<_, _>>()?;
        let first = slices.first().ok_or("a frame without slices")?;
        if !first.starts_picture {
            return Err("a frame that starts in the middle");
        }
        if slices.iter().any(|slice| slice.picture_id != first.picture_id) {
            return Err("slices with different settings in one frame");
        }
        let is_intra = slices.iter().all(|slice| !slice.is_predicted);
        let picture = self.pictures.iter().find(|p| p.id == first.picture_id).ok_or("a slice without parameters")?;

        if first.is_keyframe {
            self.references.clear();
        }
        let order = self.order.of(first, sequence);
        // There is always a free one, because there is one more than references.
        let surface = free_surface(|surface| self.references.iter().any(|reference| reference.surface == surface));
        let mut parameters = settings(sequence, picture);
        parameters.current_picture = surface;
        parameters.bit_fields |= (first.is_reference as u16) << 6 | (is_intra as u16) << 15;
        parameters.status_report_feedback_number = number;
        parameters.curr_field_order_cnt = [order; 2];
        parameters.frame_num = first.frame_num as u16;
        self.list_references(&mut parameters);

        if first.is_reference {
            // The sliding window of the standard: the oldest picture falls out.
            self.references.push(Reference { surface, frame_num: first.frame_num, order });
            if self.references.len() > sequence.reference_frames as usize {
                self.references.remove(0);
            }
        }
        let shape = Shape {
            coded_width: sequence.blocks_wide * 16,
            coded_height: sequence.blocks_high * 16,
            surfaces: sequence.reference_frames + 1,
        };
        let parameters = parameters.to_bytes().into();
        Ok(Description { shape, surface, is_keyframe: first.is_keyframe, qp: first.qp, parameters })
    }
}

impl Describer {
    /// Encoders repeat this unit in front of every keyframe.
    fn take_sequence(&mut self, sequence: Sequence) -> Result<(), Refusal> {
        let is_same = self.sequence.as_ref().is_none_or(|known| *known == sequence);
        self.sequence = Some(sequence);
        if is_same { Ok(()) } else { Err("the encoder changed its mind midway") }
    }

    fn list_references(&self, parameters: &mut PictureParameters) {
        let (mut surfaces, mut frame_nums, mut orders) = ([NO_PICTURE; 16], [0; 16], [[0; 2]; 16]);
        for (slot, reference) in self.references.iter().rev().enumerate() {
            surfaces[slot] = reference.surface;
            frame_nums[slot] = reference.frame_num as u16;
            orders[slot] = [reference.order; 2];
        }
        parameters.ref_frame_list = surfaces;
        parameters.frame_num_list = frame_nums;
        parameters.field_order_cnt_list = orders;
        // Two bits per reference: both fields of the frame are in use.
        parameters.used_for_reference_flags = (0..self.references.len()).map(|slot| 0b11 << (2 * slot)).sum();
    }
}

/// The first surface that no picture lives in which is still needed.
fn free_surface(is_taken: impl Fn(u8) -> bool) -> u8 {
    (0..u8::MAX).find(|surface| !is_taken(*surface)).unwrap_or(u8::MAX)
}

/// What is the same for all pictures with these settings.
fn settings(sequence: &Sequence, picture: &Picture) -> PictureParameters {
    let flags = [
        (picture.constrained_intra as u32, 7),
        (picture.weighted_prediction as u32, 8),
        (picture.weighted_bipred, 9),
        (picture.transform_8x8 as u32, 13),
        ((sequence.level >= 31) as u32, 14),
    ];
    PictureParameters {
        frame_width_in_mbs_minus1: sequence.blocks_wide as u16 - 1,
        frame_height_in_mbs_minus1: sequence.blocks_high as u16 - 1,
        num_ref_frames: sequence.reference_frames as u8,
        bit_fields: PictureParameters::ALWAYS | flags.iter().map(|(value, shift)| value << shift).sum::<u32>() as u16,
        reserved_16_bits: PictureParameters::RESERVED,
        pic_init_qs_minus26: picture.initial_qs as i8,
        chroma_qp_index_offset: picture.chroma_qp_offset as i8,
        second_chroma_qp_index_offset: picture.second_chroma_qp_offset as i8,
        continuation_flag: 1,
        pic_init_qp_minus26: picture.initial_qp as i8,
        num_ref_idx_l0_active_minus1: picture.references_l0 as u8 - 1,
        num_ref_idx_l1_active_minus1: picture.references_l1 as u8 - 1,
        log2_max_frame_num_minus4: sequence.frame_num_bits as u8 - 4,
        pic_order_cnt_type: sequence.order_type as u8,
        log2_max_pic_order_cnt_lsb_minus4: sequence.order_bits.saturating_sub(4) as u8,
        direct_8x8_inference_flag: sequence.direct_8x8_inference as u8,
        entropy_coding_mode_flag: picture.cabac as u8,
        pic_order_present_flag: picture.order_present as u8,
        deblocking_filter_control_present_flag: picture.deblocking_control as u8,
        redundant_pic_cnt_present_flag: picture.redundant_pictures as u8,
        ..Default::default()
    }
}

/// Works out the "picture order count" of each frame (chapter 8.2.1).
#[derive(Default)]
struct DisplayOrder {
    high: i32,
    low: i32,
    previous_frame_num: u32,
}

impl DisplayOrder {
    fn of(&mut self, slice: &SliceHead, sequence: &Sequence) -> i32 {
        if slice.is_keyframe {
            *self = Self::default();
        }
        if sequence.order_type == 2 {
            // Frames are shown in the order they are stored.
            if slice.frame_num < self.previous_frame_num {
                self.high += 1 << sequence.frame_num_bits;
            }
            self.previous_frame_num = slice.frame_num;
            return 2 * (self.high + slice.frame_num as i32) - !slice.is_reference as i32;
        }
        let order = whole_order(slice.order_low_bits, sequence.order_bits, (self.high, self.low));
        if slice.is_reference {
            (self.high, self.low) = order;
        }
        order.0 + order.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(is_keyframe: bool, frame_num: u32, order_low_bits: u32) -> SliceHead {
        SliceHead {
            starts_picture: true,
            is_keyframe,
            is_predicted: !is_keyframe,
            is_reference: true,
            picture_id: 0,
            frame_num,
            order_low_bits,
            qp: None,
        }
    }

    #[test]
    fn order_keeps_growing_when_frame_numbers_wrap() {
        let sequence = Sequence { order_type: 2, frame_num_bits: 4, ..Default::default() };
        let mut order = DisplayOrder::default();
        assert_eq!(order.of(&slice(true, 0, 0), &sequence), 0);
        let orders: Vec<i32> = (1..40).map(|n| order.of(&slice(false, n % 16, 0), &sequence)).collect();
        assert_eq!(orders, (1..40).map(|n| n * 2).collect::<Vec<_>>());
        assert_eq!(order.of(&slice(true, 0, 0), &sequence), 0, "a keyframe starts over");
    }

    #[test]
    fn order_keeps_growing_when_the_low_bits_wrap() {
        let sequence = Sequence { order_type: 0, order_bits: 4, frame_num_bits: 4, ..Default::default() };
        let mut order = DisplayOrder::default();
        assert_eq!(order.of(&slice(true, 0, 0), &sequence), 0);
        let orders: Vec<i32> = (1..40).map(|n| order.of(&slice(false, n % 16, n * 2 % 16), &sequence)).collect();
        assert_eq!(orders, (1..40).map(|n| n * 2).collect::<Vec<_>>());
    }

    #[test]
    fn a_picture_never_overwrites_one_that_is_needed() {
        assert_eq!(free_surface(|_| false), 0);
        assert_eq!(free_surface(|surface| [0, 1, 3].contains(&surface)), 2);
    }
}
