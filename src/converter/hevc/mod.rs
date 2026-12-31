//! Describes HEVC frames in the words of the graphics card
//! (`DXVA_PicParams_HEVC`).
//!
//! HEVC is only worth it when it is light. So every frame has to be built from
//! the one before it and from nothing else, or the stream is refused.
//!
//! If the picture is cut into halves, each of them is a stream of its own, but
//! the player has a single decoder for both. So their surfaces get different
//! numbers here.

mod headers;

use super::bits::Refusal;
use super::digest::{self, Description, Shape, whole_order};
use crate::pack::Cut;
use crate::pack::hevc::{NOTHING, settings};
pub use headers::is_slice;
use headers::{Picture, Sequence, SliceHead, unit_type};

pub struct Describer {
    /// One for each part of the picture.
    streams: Vec<Stream>,
}

#[derive(Default)]
struct Stream {
    sequence: Option<Sequence>,
    pictures: Vec<Picture>,
    newest: Option<Reference>,
}

/// A picture that the next one is built from.
#[derive(Clone, Copy)]
struct Reference {
    surface: u8,
    /// Its place in the display order, see [`whole_order`].
    order: (i32, i32),
}

/// The newest picture and the one that is being made.
const SURFACES_OF_A_STREAM: u8 = 2;

impl Describer {
    pub fn new(cut: Cut) -> Self {
        Self { streams: (0..cut.count()).map(|_| Stream::default()).collect() }
    }

    /// The other half of the picture that comes next. The driver forgets
    /// everything about a picture that a frame does not name, and then it paints
    /// the next one that is built from it wrong. So every frame also names the
    /// newest picture of the other half, unless a keyframe follows there.
    fn other_half(&self, part: usize, is_keyframe: bool) -> Option<Reference> {
        let is_still_needed = part > 0 || !is_keyframe;
        let mut others = self.streams.iter().enumerate().filter(|(other, _)| *other != part);
        others.next().and_then(|(_, stream)| stream.newest).filter(|_| is_still_needed)
    }
}

impl digest::Describer for Describer {
    fn describe(&mut self, units: &[&[u8]], part: usize, number: u32) -> Result<Description, Refusal> {
        self.streams[part].take_settings(units)?;
        let stream = &self.streams[part];
        let sequence = stream.sequence.as_ref().ok_or("frames before the sequence parameters")?;
        let slices = units.iter().filter(|unit| is_slice(unit));
        let slices: Vec<_> =
            slices.map(|unit| SliceHead::parse(unit, sequence, &stream.pictures)).collect::<Result<_, _>>()?;
        let (first, others) = slices.split_first().ok_or("a frame without slices")?;
        if !first.starts_picture || others.iter().any(|slice| slice.starts_picture) {
            return Err("not exactly one picture in a frame");
        }
        if others.iter().any(|slice| (slice.picture_id, slice.is_keyframe) != (first.picture_id, first.is_keyframe)) {
            return Err("slices with different settings in one frame");
        }
        let picture = stream.pictures.iter().find(|p| p.id == first.picture_id).ok_or("a slice without parameters")?;
        let mut parameters = picture.parameters;
        (parameters.ref_pic_list, parameters.ref_pic_set_before) = ([NOTHING; 15], [NOTHING; 8]);
        (parameters.ref_pic_set_after, parameters.ref_pic_set_long_term) = ([NOTHING; 8], [NOTHING; 8]);

        let (mut surface, mut order) = (part as u8 * SURFACES_OF_A_STREAM, (0, 0));
        let mut named = Vec::new();
        if first.is_keyframe {
            use settings::*;
            parameters.coding_setting_picture_property_flags |= KEYFRAME | FRESH_START | ONLY_INTRA;
        } else {
            let previous = stream.newest.ok_or("built from nothing")?;
            surface = previous.surface ^ 1;
            order = whole_order(first.order_low_bits, sequence.order_bits, previous.order);
            let distance = order.0 + order.1 - previous.order.0 - previous.order.1;
            if first.references != [(distance, true)] {
                return Err("not built from the frame before it");
            }
            named.push(previous);
            parameters.ref_pic_set_before[0] = 0;
            parameters.num_bits_for_short_term_rps_in_slice = first.reference_bits as u16;
        }
        named.extend(self.other_half(part, first.is_keyframe));
        for (place, picture) in named.iter().enumerate() {
            parameters.ref_pic_list[place] = picture.surface;
            parameters.order_list[place] = picture.order.0 + picture.order.1;
        }
        parameters.current_picture = surface;
        parameters.current_order = order.0 + order.1;
        parameters.status_report_feedback_number = number;
        let surfaces = SURFACES_OF_A_STREAM as u32 * self.streams.len() as u32;
        let shape = Shape { coded_width: sequence.width, coded_height: sequence.height, surfaces };
        let (is_keyframe, qp) = (first.is_keyframe, first.qp);
        self.streams[part].newest = Some(Reference { surface, order });
        Ok(Description { shape, surface, is_keyframe, qp, parameters: parameters.to_bytes().into() })
    }
}

impl Stream {
    fn take_settings(&mut self, units: &[&[u8]]) -> Result<(), Refusal> {
        for unit in units {
            match unit_type(unit) {
                headers::SEQUENCE_PARAMETERS => self.take_sequence(Sequence::parse(unit)?)?,
                headers::PICTURE_PARAMETERS => {
                    let sequence = self.sequence.as_ref().ok_or("settings before the sequence parameters")?;
                    let picture = Picture::parse(unit, sequence)?;
                    self.pictures.retain(|known| known.id != picture.id);
                    self.pictures.push(picture);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Encoders repeat this unit in front of every keyframe.
    fn take_sequence(&mut self, sequence: Sequence) -> Result<(), Refusal> {
        let is_same = self.sequence.as_ref().is_none_or(|known| *known == sequence);
        self.sequence = Some(sequence);
        if is_same { Ok(()) } else { Err("the encoder changed its mind midway") }
    }
}

#[cfg(test)]
pub mod tests {
    use super::digest::Describer as _;
    pub use super::headers::tests::{PICTURE, SEQUENCE};
    use super::*;
    use crate::pack::hevc::PictureParameters;

    // The beginnings of the first three frames of a real wallpaper.
    pub const KEYFRAME: &[u8] = &[0x26, 0x01, 0xAF, 0x13, 0x80, 0xF7, 0x09, 0xFF];
    pub const SECOND: &[u8] = &[0x02, 0x01, 0xD0, 0x08, 0xBE, 0x44, 0xE0, 0xF3];
    const THIRD: &[u8] = &[0x02, 0x01, 0xD0, 0x10, 0xBE, 0x44, 0xE0, 0xF3];

    fn parameters(description: &Description) -> PictureParameters {
        PictureParameters::from_bytes(description.parameters[..].try_into().unwrap())
    }

    #[test]
    fn every_frame_is_built_from_the_one_before_it() {
        let mut describer = Describer::new(Cut::Whole);
        let first = describer.describe(&[SEQUENCE, PICTURE, KEYFRAME], 0, 1).unwrap();
        assert!(first.is_keyframe);
        assert_eq!(first.qp, Some(22), "that is what the encoder was told");
        assert_eq!((first.shape.coded_width, first.shape.coded_height, first.shape.surfaces), (2560, 1440, 2));
        assert_eq!((parameters(&first).ref_pic_list, parameters(&first).current_order), ([NOTHING; 15], 0));

        for (number, unit) in [(1, SECOND), (2, THIRD)] {
            let frame = describer.describe(&[unit], 0, number + 1).unwrap();
            let surface = (number % 2) as u8;
            assert_eq!((frame.surface, frame.is_keyframe, frame.qp), (surface, false, Some(22)));
            let parameters = parameters(&frame);
            assert_eq!((parameters.current_picture, parameters.current_order), (surface, number as i32));
            assert_eq!((parameters.ref_pic_list[0], parameters.order_list[0]), (1 - surface, number as i32 - 1));
            assert_eq!((parameters.ref_pic_set_before[0], parameters.ref_pic_set_before[1]), (0, NOTHING));
            assert_eq!(parameters.num_bits_for_short_term_rps_in_slice, 7);
        }
        assert!(describer.describe(&[SEQUENCE, PICTURE, KEYFRAME], 0, 4).unwrap().is_keyframe, "it starts over");
    }

    #[test]
    fn the_halves_do_not_get_in_the_way_of_each_other() {
        let mut describer = Describer::new(Cut::Halves);
        let mut next = |units: &[&[u8]], part| {
            let frame = describer.describe(units, part, 1).unwrap();
            assert_eq!(frame.shape.surfaces, 4);
            let parameters = parameters(&frame);
            assert_eq!(parameters.current_picture, frame.surface);
            let (list, orders) = (parameters.ref_pic_list, parameters.order_list);
            assert_eq!((list[2], orders[2]), (NOTHING, 0));
            (frame.surface, [list[0], list[1]], [orders[0], orders[1]], parameters.ref_pic_set_before[0])
        };
        const START: &[&[u8]] = &[SEQUENCE, PICTURE, KEYFRAME];
        for _ in 0..2 {
            assert_eq!(next(START, 0), (0, [NOTHING; 2], [0, 0], NOTHING), "nothing before it is needed any more");
            assert_eq!(next(START, 1), (2, [0, NOTHING], [0, 0], NOTHING), "the top is, but not to build from it");
            assert_eq!(next(&[SECOND], 0), (1, [0, 2], [0, 0], 0));
            assert_eq!(next(&[SECOND], 1), (3, [2, 1], [0, 1], 0));
            assert_eq!(next(&[THIRD], 0), (0, [1, 3], [1, 1], 0));
            assert_eq!(next(&[THIRD], 1), (2, [3, 0], [1, 2], 0));
        }
    }

    #[test]
    fn other_streams_are_refused() {
        let start = || {
            let mut describer = Describer::new(Cut::Whole);
            describer.describe(&[SEQUENCE, PICTURE, KEYFRAME], 0, 1).unwrap();
            describer
        };
        let fresh = || Describer::new(Cut::Whole);
        assert!(start().describe(&[THIRD], 0, 2).is_err(), "built from a frame that never came");
        assert!(start().describe(&[SECOND, SECOND], 0, 2).is_err(), "two pictures in one frame");
        assert!(start().describe(&[], 0, 2).is_err(), "no picture at all");
        assert!(fresh().describe(&[KEYFRAME], 0, 1).is_err(), "nobody knows the size");
        assert!(fresh().describe(&[PICTURE, KEYFRAME], 0, 1).is_err(), "settings of nothing");
        assert!(fresh().describe(&[SEQUENCE, PICTURE, SECOND], 0, 1).is_err(), "built from nothing");
    }
}
