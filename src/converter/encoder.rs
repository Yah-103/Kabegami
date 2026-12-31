//! Encodes pictures the way our player likes them.

use super::media::{Worker, attributes, video_type};
use super::precision::{Precision, Wording};
use super::scissors::Scissors;
use super::time::length_of_a_frame;
use crate::pack::{Codec, Cut, Part};
use crate::platform::geometry::Size;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{Error, GUID, Interface, Ref, Result, implement};

/// Turns pictures into H.264 or HEVC and collects the result in memory.
///
/// Media Foundation only ever sees a steady beat. If it knew the real times, it
/// would hold back frames that seem to come too early, some of them for ever.
pub struct Encoder {
    /// Every part of the picture becomes a video of its own.
    streams: Vec<(Part, Stream)>,
    /// `None` if there is nothing to cut.
    scissors: Option<Scissors>,
    beat: i64,
    /// The real time of every picture so far.
    times: Vec<i64>,
}

/// One encoded frame, with its time in 100 ns.
pub type Encoded = (Vec<u8>, i64);

impl Encoder {
    /// `frames` is what [`Source::deliver`] returned.
    pub fn new(
        worker: &Worker,
        (codec, cut): (Codec, Cut),
        order: (Precision, Wording),
        frames: &IMFMediaType,
        size: Size,
        frame_rate: (u32, u32),
    ) -> Result<Self> {
        let settings = encoder_settings(order, frame_rate)?;
        let piece = Size { height: cut.lines(size.height), ..size };
        let (frames, scissors) = match (cut, worker) {
            (Cut::Whole, _) => (frames.clone(), None),
            (Cut::Halves, Worker::Gpu(manager)) => {
                let frames = unsafe { video_type(&MFVideoFormat_NV12, piece, frame_rate)? };
                let scissors = Scissors::new(manager, &frames, piece)?;
                (frames, Some(scissors))
            }
            (Cut::Halves, Worker::Cpu) => return Err(E_NOTIMPL.into()),
        };
        let encoded = encoded_type(codec, piece, frame_rate)?;
        let start = |part| Ok((part, Stream::start(worker, codec, &frames, &encoded, &settings)?));
        let streams = cut.parts(size.height).into_iter().map(start).collect::<Result<_>>()?;
        Ok(Self { streams, scissors, beat: length_of_a_frame(frame_rate), times: Vec::new() })
    }

    pub fn encode(&mut self, picture: &IMFSample, time: i64) -> Result<()> {
        let beat = self.times.len() as i64 * self.beat;
        self.times.push(time);
        for (part, stream) in &self.streams {
            let frame = match &self.scissors {
                Some(scissors) => scissors.cut(picture, part)?,
                None => picture.clone(),
            };
            unsafe {
                frame.SetSampleTime(beat)?;
                frame.SetSampleDuration(self.beat)?;
                stream.writer.WriteSample(0, &frame)?;
            }
        }
        Ok(())
    }

    /// Waits until every picture has been encoded.
    pub fn finish(&self) -> Result<()> {
        self.streams.iter().try_for_each(|(_, stream)| unsafe { stream.writer.Finalize() })
    }

    /// The next picture that is encoded with all of its parts.
    pub fn next_output(&self) -> Option<Vec<Encoded>> {
        let mut outputs: Vec<_> = self.streams.iter().map(|(_, stream)| stream.output()).collect();
        if outputs.iter().any(|output| output.is_empty()) {
            return None;
        }
        let parts = outputs.iter_mut().filter_map(|output| output.pop_front());
        Some(parts.map(|(encoded, time)| (encoded, self.real_time(time))).collect())
    }

    fn real_time(&self, time: i64) -> i64 {
        let number = (time + self.beat / 2) / self.beat;
        self.times.get(number as usize).or(self.times.last()).copied().unwrap_or_default()
    }
}

/// An encoder of Windows, and what it has finished.
struct Stream {
    writer: IMFSinkWriter,
    output: Output,
}

type Output = Arc<Mutex<VecDeque<Encoded>>>;

impl Stream {
    /// Turns `frames` into `encoded`, the way the `settings` say.
    fn start(
        worker: &Worker,
        codec: Codec,
        frames: &IMFMediaType,
        encoded: &IMFMediaType,
        settings: &IMFAttributes,
    ) -> Result<Self> {
        unsafe {
            let output = Output::default();
            let sink = MFCreateSampleGrabberSinkActivate(encoded, &collector(&output))?;
            sink.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 1)?;
            let sink: IMFMediaSink = sink.ActivateObject()?;

            let wishes = attributes(3)?;
            if let Worker::Gpu(manager) = worker {
                wishes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                wishes.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, manager)?;
            }
            let writer = MFCreateSinkWriterFromMediaSink(&sink, &wishes)?;
            writer.SetInputMediaType(0, frames, settings)?;
            // The processor would need hours for a long video.
            if codec == Codec::Hevc && !is_done_by_the_card(&writer)? {
                return Err(Error::new(MF_E_TOPO_CODEC_NOT_FOUND, "the graphics card has none"));
            }
            writer.BeginWriting()?;
            Ok(Self { writer, output })
        }
    }

    fn output(&self) -> MutexGuard<'_, VecDeque<Encoded>> {
        self.output.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where the graphics card has no encoder, Windows quietly takes one that uses
/// the processor.
unsafe fn is_done_by_the_card(writer: &IMFSinkWriter) -> Result<bool> {
    let writer: IMFSinkWriterEx = writer.cast()?;
    let mut index = 0;
    loop {
        let (mut category, mut transform) = (GUID::default(), None);
        unsafe { writer.GetTransformForStream(0, index, Some(&mut category), &mut transform)? };
        if let Some(encoder) = transform.filter(|_| category == MFT_CATEGORY_VIDEO_ENCODER) {
            let facts = unsafe { encoder.GetAttributes()? };
            return Ok(unsafe { facts.GetItem(&MFT_ENUM_HARDWARE_URL_Attribute, None) }.is_ok());
        }
        index += 1;
    }
}

/// What the encoder of a `codec` has to make.
fn encoded_type(codec: Codec, size: Size, frame_rate: (u32, u32)) -> Result<IMFMediaType> {
    let (format, profile) = match codec {
        Codec::H264 => (&MFVideoFormat_H264, eAVEncH264VProfile_High.0),
        Codec::Hevc => (&MFVideoFormat_HEVC, eAVEncH265VProfile_Main_420_8.0),
    };
    unsafe {
        let encoded = video_type(format, size, frame_rate)?;
        encoded.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
        // Every encoder insists on a number here, and none of them looks at it as
        // long as it gets a precision.
        encoded.SetUINT32(&MF_MT_AVG_BITRATE, 20_000_000)?;
        Ok(encoded)
    }
}

/// The settings that make a stream light to play, and as exact as it was ordered.
fn encoder_settings((precision, wording): (Precision, Wording), frame_rate: (u32, u32)) -> Result<IMFAttributes> {
    let frames_per_second = frame_rate.0.div_ceil(frame_rate.1);
    let settings = unsafe { attributes(8)? };
    unsafe {
        settings.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
        // Never both. Microsoft's encoder would only listen to the second one.
        match wording {
            Wording::Qp => settings.SetUINT64(&CODECAPI_AVEncVideoEncodeQP, precision.qp as u64)?,
            Wording::Quality => settings.SetUINT32(&CODECAPI_AVEncCommonQuality, precision.quality)?,
        }
        settings.SetUINT32(&CODECAPI_AVEncMPVGOPSize, 2 * frames_per_second)?;
        settings.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
        settings.SetUINT32(&CODECAPI_AVEncVideoMaxNumRefFrame, 1)?;
        settings.SetUINT32(&CODECAPI_AVEncH264CABACEnable, 1)?;
    }
    Ok(settings)
}

/// Receives the encoded frames from Media Foundation.
#[implement(IMFSampleGrabberSinkCallback)]
struct Collector {
    output: Output,
}

fn collector(output: &Output) -> IMFSampleGrabberSinkCallback {
    Collector { output: output.clone() }.into()
}

impl IMFSampleGrabberSinkCallback_Impl for Collector_Impl {
    fn OnSetPresentationClock(&self, _: Ref<IMFPresentationClock>) -> Result<()> {
        Ok(())
    }

    fn OnProcessSample(&self, _: *const GUID, _: u32, time: i64, _: i64, data: *const u8, size: u32) -> Result<()> {
        if data.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Media Foundation promises `size` readable bytes for this call.
        let encoded = unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec();
        self.output.lock().unwrap_or_else(PoisonError::into_inner).push_back((encoded, time));
        Ok(())
    }

    fn OnShutdown(&self) -> Result<()> {
        Ok(())
    }
}

impl IMFClockStateSink_Impl for Collector_Impl {
    fn OnClockStart(&self, _: i64, _: i64) -> Result<()> {
        Ok(())
    }

    fn OnClockStop(&self, _: i64) -> Result<()> {
        Ok(())
    }

    fn OnClockPause(&self, _: i64) -> Result<()> {
        Ok(())
    }

    fn OnClockRestart(&self, _: i64) -> Result<()> {
        Ok(())
    }

    fn OnClockSetRate(&self, _: i64, _: f32) -> Result<()> {
        Ok(())
    }
}
