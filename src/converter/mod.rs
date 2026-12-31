//! The converter role: makes the light copy of a video, once, and exits.
//!
//! ```text
//! video or GIF -> Source (read, resize) -> Encoder (cut, HEVC or H.264) -> Digester -> .kwp
//! ```
//!
//! This is the only part of the program that looks into files from strangers.
//! So it works in a sandbox (`platform/sandbox.rs`), where it cannot open files,
//! send messages or write into the log. Everything it needs comes from the
//! porter, already open, and everything it has to say goes there.

mod bits;
mod cover;
mod digest;
mod encoder;
mod h264;
mod hevc;
mod media;
pub mod news;
mod precision;
mod scissors;
mod source;
mod time;

use crate::pack::{self, Codec, Cut, Header, RECIPE};
use crate::platform::geometry::Size;
use crate::platform::gpu::{self, Adapter, Gpu};
use crate::platform::{log, sandbox};
use cover::CoverPicker;
use digest::{Digester, Trouble};
use encoder::Encoder;
use media::Worker;
use precision::{ANYTHING, Allowance, Inspector, Objection, PRECISIONS, Precision, Wording};
use source::{Facts, Source};
use std::ffi::OsString;
use std::fs::File;
use std::io::Seek;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use time::{FrameThinner, Timeline, calm_frame_rate, length_of_a_frame};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;

/// What the porter hands in. All of the files are open already.
pub struct Task {
    pub video: File,
    pub pack: File,
    pub cover: File,
    /// Where the [`news`] go.
    pub news: File,
    /// How many bytes the copy may take. If it needs more, it has to be less
    /// exact.
    pub room: u64,
    /// False if the driver of the graphics card has brought down the last
    /// converter.
    pub may_use_card: bool,
    pub screens: Vec<Size>,
}

impl Task {
    pub fn handles(&self) -> [HANDLE; 4] {
        [&self.video, &self.pack, &self.cover, &self.news].map(|file| HANDLE(file.as_raw_handle()))
    }

    /// The handles have the same numbers in the process that inherits them.
    pub fn to_arguments(&self) -> String {
        let handles = self.handles().map(|handle| (handle.0 as usize).to_string());
        let limits = [self.room.to_string(), self.may_use_card.to_string()];
        let screens = self.screens.iter().map(|screen| format!("{}x{}", screen.width, screen.height));
        handles.into_iter().chain(limits).chain(screens).collect::<Vec<_>>().join(" ")
    }

    pub fn from_arguments(arguments: &[OsString]) -> Option<Self> {
        let (handles, others) = arguments.split_at_checked(4)?;
        let [room, may_use_card, screens @ ..] = others else { return None };
        let mut files = handles.iter().map(|handle| {
            let handle: usize = handle.to_str()?.parse().ok()?;
            // SAFETY: the porter has opened them for us, and nobody else in
            // this process knows about them.
            Some(unsafe { File::from_raw_handle(handle as *mut _) })
        });
        let mut next = || files.next().flatten();
        let size = |text: &OsString| {
            let (width, height) = text.to_str()?.split_once('x')?;
            Some(Size { width: width.parse().ok()?, height: height.parse().ok()? })
        };
        Some(Self {
            video: next()?,
            pack: next()?,
            cover: next()?,
            news: next()?,
            room: room.to_str()?.parse().ok()?,
            may_use_card: may_use_card.to_str()?.parse().ok()?,
            screens: screens.iter().map(size).collect::<Option<_>>()?,
        })
    }
}

/// Why a video did not become a wallpaper. The number is the exit code of the
/// converter, and of the porter after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    NotAVideo = 11,
    /// Windows knows the file, but not how its pictures are packed.
    MissingCodec = 12,
    Damaged = 13,
    DiskFull = 14,
    /// Neither the graphics card nor Windows could encode it.
    NoEncoder = 15,
    /// Without one we do not even look at the video.
    NoSandbox = 16,
    /// Nobody could look at it, because it is gone or on another disk.
    NotHere = 17,
}

impl Failure {
    /// `None` means everything went well.
    pub fn from_exit_code(code: u32) -> Option<Self> {
        match code {
            0 => None,
            11 => Some(Self::NotAVideo),
            12 => Some(Self::MissingCodec),
            14 => Some(Self::DiskFull),
            15 => Some(Self::NoEncoder),
            16 => Some(Self::NoSandbox),
            17 => Some(Self::NotHere),
            _ => Some(Self::Damaged),
        }
    }
}

pub fn run(task: Task) -> Result<(), Failure> {
    let Task { video, pack, cover, news, room, may_use_card, screens } = task;
    news::start(news);
    if !sandbox::is_inside() {
        log::line("refuses to work outside of the sandbox");
        return Err(Failure::NoSandbox);
    }
    if let Err(error) = media::start() {
        log::line(&format!("Media Foundation did not start: {error}"));
        return Err(Failure::NoEncoder);
    }
    // This only reads what the file says about itself. Nothing is decoded yet.
    let source = open(&video, &Worker::Cpu)?;
    let &Facts { size, frame_rate, duration, most_scale } = source.facts();
    let size = fitting_size(size, &screens, most_scale);
    let frame_rate = calm_frame_rate(frame_rate);
    let pictures = (duration.max(0) / length_of_a_frame(frame_rate)) as u64;
    let progress = Progress { duration, percent: -1 };
    let mut order = Order { video, pack, cover, size, allowance: Allowance { room, size, pictures }, progress };
    drop(source);

    // The lightest copy first. If anything at all goes wrong, once more in a
    // way that asks less of the graphics card, and at last without it: slower,
    // but that works everywhere.
    let gpu = if may_use_card { Worker::gpu().ok() } else { None };
    let needs_hevc = gpu.is_some() && !is_little_work(size, frame_rate) && hevc_is_lighter();
    let kinds = if needs_hevc { &KINDS } else { &KINDS[2..] };
    let with_gpu = gpu.iter().flat_map(|gpu| kinds.iter().map(move |kind| (gpu, *kind)));
    let (mut stubborn, mut result) = (None, Err(Failure::NoEncoder));
    for (worker, kind) in with_gpu.chain([(&Worker::Cpu, KINDS[2])]) {
        let stop = match order.best_copy(worker, kind) {
            Ok(()) => return Ok(()),
            Err(stop) => stop,
        };
        log::line(&format!("{kind:?} on {worker:?} did not work: {stop:?}"));
        match stop {
            Stop::Failure(Failure::DiskFull) => return Err(Failure::DiskFull),
            Stop::Failure(failure) => result = Err(failure),
            Stop::Objection(_) => _ = stubborn.get_or_insert((worker, kind)),
        }
    }
    // A coarse picture is better than none.
    match stubborn {
        Some((worker, kind)) => {
            order.copy(worker, kind, (ANYTHING, Wording::Quality), None).map_err(Stop::into_failure)
        }
        None => result,
    }
}

/// All kinds of light copies. HEVC in halves needs a fifth less of the memory of
/// the graphics card than in one piece.
const KINDS: [(Codec, Cut); 3] = [(Codec::Hevc, Cut::Halves), (Codec::Hevc, Cut::Whole), (Codec::H264, Cut::Whole)];

/// True for a video that keeps an NVIDIA card busy for less than a tenth of its
/// time, even in H.264. HEVC would save a quarter of that, but even in halves it
/// takes a quarter more of the memory of the card.
fn is_little_work(size: Size, (frames, seconds): (u32, u32)) -> bool {
    /// What the screen of a laptop needs with 60 frames per second.
    const LITTLE: u64 = 1920 * 1200 * 60;
    size.width as u64 * size.height as u64 * frames as u64 <= LITTLE * seconds as u64
}

/// True if the graphics cards that will play the wallpaper have less to do with
/// HEVC. Those are the ones that the screens are plugged into, and they need not
/// be the one that encodes.
fn hevc_is_lighter() -> bool {
    let adapters = gpu::adapters().unwrap_or_default();
    let mut players = adapters.iter().filter(|adapter| !adapter.screens.is_empty()).peekable();
    players.peek().is_some() && players.all(likes_hevc)
}

/// An NVIDIA card needs less time for it, from 2018 on little more than half.
/// An Intel chip gains next to nothing for 10 MB more. AMD is not measured yet.
fn likes_hevc(adapter: &Adapter) -> bool {
    // Some older cards only pretend: they decode HEVC with the part that games
    // need. The ones that also know 10 bits per color have a real block for it.
    let has_block_for_it = |gpu: Gpu| {
        gpu.has_profile(D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10)
            && gpu.video_decoder(D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, pack::LARGEST).is_ok()
    };
    adapter.driver.is_nvidia() && adapter.open().is_ok_and(has_block_for_it)
}

fn open(video: &File, worker: &Worker) -> Result<Box<dyn Source>, Failure> {
    let video = video.try_clone().map_err(|error| failure_of(error.into()))?;
    source::open(video, worker).map_err(|error| cannot_read(&error))
}

/// Why there is no copy.
#[derive(Debug)]
enum Stop {
    Failure(Failure),
    /// There could be one, but it is not what we want.
    Objection(Objection),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failure(failure)
    }
}

impl From<Objection> for Stop {
    fn from(objection: Objection) -> Self {
        Self::Objection(objection)
    }
}

impl Stop {
    fn into_failure(self) -> Failure {
        match self {
            Self::Failure(failure) => failure,
            Self::Objection(_) => Failure::NoEncoder,
        }
    }
}

/// What stays the same, however often we have to try.
struct Order {
    video: File,
    pack: File,
    cover: File,
    /// How big the pictures of the copy are.
    size: Size,
    allowance: Allowance,
    progress: Progress,
}

impl Order {
    /// Makes the most exact copy that does not become too big.
    fn best_copy(&mut self, worker: &Worker, kind: (Codec, Cut)) -> Result<(), Stop> {
        let mut result = Err(Failure::NoEncoder.into());
        for wording in [Wording::Qp, Wording::Quality] {
            for precision in PRECISIONS {
                // The coarsest one may take what it needs.
                let allowance = (precision != PRECISIONS[PRECISIONS.len() - 1]).then_some(self.allowance);
                result = self.copy(worker, kind, (precision, wording), allowance);
                if !matches!(result, Err(Stop::Objection(Objection::TooBig))) {
                    break;
                }
                log::line(&format!("{precision:?} takes too much space, so it has to be less"));
            }
            // Maybe it understands the other way of saying it.
            let is_misunderstood =
                matches!(result, Err(Stop::Objection(Objection::TooCoarse) | Stop::Failure(Failure::NoEncoder)));
            if !is_misunderstood {
                break;
            }
            log::line(&format!("{kind:?} on {worker:?} does not listen to a number for {wording:?}"));
        }
        result
    }

    fn copy(
        &mut self,
        worker: &Worker,
        kind: (Codec, Cut),
        order: (Precision, Wording),
        allowance: Option<Allowance>,
    ) -> Result<(), Stop> {
        let disk = |error: std::io::Error| failure_of(error.into());
        let mut pack = self.pack.try_clone().map_err(disk)?;
        // There may be half a pack from an earlier attempt.
        pack.set_len(0).and_then(|()| pack.rewind()).map_err(disk)?;

        let size = self.size;
        let mut source = open(&self.video, worker)?;
        let frames = source.deliver(size).map_err(|error| cannot_read(&error))?;
        let &Facts { size: source_size, frame_rate, .. } = source.facts();
        let calm = calm_frame_rate(frame_rate);
        let mut encoder = Encoder::new(worker, kind, order, &frames, size, calm).map_err(|error| {
            log::line(&format!("no encoder for {size:?}: {error}"));
            Failure::NoEncoder
        })?;
        let mut digester = Digester::new(pack, kind, size, source_size);
        let mut inspector = Inspector::new(order.0, allowance);
        let mut take_finished_pictures = |encoder: &Encoder| {
            let mut finished = std::iter::from_fn(|| encoder.next_output());
            finished.try_for_each(|parts| {
                let bytes = parts.iter().map(|(encoded, _)| encoded.len()).sum();
                let qps = digester.picture(&parts).map_err(failure_of)?;
                inspector.look(bytes, qps).map_err(Stop::from)
            })
        };

        let mut cover = CoverPicker::new(&self.cover);
        let mut timeline = Timeline::new(length_of_a_frame(frame_rate));
        let mut thinner = FrameThinner::default();
        let mut end = 0;
        while let Some(picture) = source.next().map_err(|error| damaged(&error))? {
            let time = timeline.place(picture.time);
            end = time + picture.length;
            self.progress.report(time);
            if thinner.keeps(time) {
                cover.look(&picture.frame, size, time);
                encoder.encode(&picture.frame, time).map_err(|error| damaged(&error))?;
                take_finished_pictures(&encoder)?;
            }
        }
        encoder.finish().map_err(|error| damaged(&error))?;
        take_finished_pictures(&encoder)?;
        inspector.finish()?;
        let header = digester.finish(end).map_err(failure_of)?;
        log::line(&format!("ready with {:?}: {header:?}", order.0));
        Ok(())
    }
}

/// Tells how far we are. Nobody likes to see that number go down, so it stands
/// still while a second attempt catches up with the first one.
struct Progress {
    duration: i64,
    percent: i64,
}

impl Progress {
    fn report(&mut self, time: i64) {
        let percent = time.saturating_mul(100).checked_div(self.duration).unwrap_or(0).clamp(0, 99);
        if percent > self.percent {
            self.percent = percent;
            news::tell(&percent.to_string());
        }
    }
}

/// The size of the light copy: big enough to fill every screen, but never more
/// than `most_scale` times as wide and high as the file.
fn fitting_size(video: Size, screens: &[Size], most_scale: f64) -> Size {
    let (width, height) = (video.width as f64, video.height as f64);
    let needed = screens
        .iter()
        .map(|screen| (screen.width as f64 / width).max(screen.height as f64 / height))
        .fold(0.0, f64::max);
    let allowed = (pack::LARGEST.width as f64 / width).min(pack::LARGEST.height as f64 / height).min(most_scale);
    let scale = if needed > 0.0 { needed.min(allowed) } else { allowed };
    let even = |length: f64| ((length * scale / 2.0).round() as u32 * 2).max(2);
    Size { width: even(width), height: even(height) }
}

/// True if a copy that is made today would be better than this one: more exact,
/// or bigger because there is a bigger screen now.
pub fn could_be_better(copy: &Header, screens: &[Size]) -> bool {
    let source = Size { width: copy.source_width, height: copy.source_height };
    // A tenth more is hard to see.
    let is_too_small = fitting_size(source, screens, 1.0).width as u64 * 10 > copy.width as u64 * 11;
    copy.recipe < RECIPE || is_too_small
}

fn cannot_read(error: &windows::core::Error) -> Failure {
    log::line(&format!("cannot read the video: {error}"));
    match error.code() {
        MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE | MF_E_UNSUPPORTED_FORMAT => Failure::MissingCodec,
        _ => Failure::NotAVideo,
    }
}

fn damaged(error: &windows::core::Error) -> Failure {
    log::line(&format!("stopped in the middle of the video: {error}"));
    Failure::Damaged
}

fn failure_of(trouble: Trouble) -> Failure {
    log::line(&format!("cannot write the pack: {trouble}"));
    match trouble {
        Trouble::Refused(_) => Failure::NoEncoder,
        Trouble::Disk(_) => Failure::DiskFull,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn size(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    #[test]
    fn a_big_video_shrinks_to_the_biggest_screen() {
        assert_eq!(fitting_size(size(3840, 2160), &[size(1920, 1080), size(2560, 1440)], 1.0), size(2560, 1440));
    }

    #[test]
    fn a_small_video_is_never_enlarged() {
        assert_eq!(fitting_size(size(1280, 720), &[size(2560, 1440)], 1.0), size(1280, 720));
    }

    #[test]
    fn a_small_gif_is() {
        let full_hd = [size(1920, 1080)];
        assert_eq!(fitting_size(size(500, 250), &full_hd, 100.0), size(2160, 1080), "until it fills the screen");
        assert_eq!(fitting_size(size(500, 250), &full_hd, 3.0), size(1500, 750), "or as far as it may");
        assert_eq!(fitting_size(size(3840, 2160), &full_hd, 3.0), size(1920, 1080), "a big one becomes smaller");
        assert_eq!(fitting_size(size(1, 1), &[size(3840, 2160)], 1920.0), size(1920, 1920));
        assert_eq!(fitting_size(size(1000, 1), &full_hd, 60.0), size(4096, 4), "a line");
    }

    #[test]
    fn a_portrait_screen_needs_the_full_height() {
        assert_eq!(fitting_size(size(3840, 2160), &[size(1080, 1920)], 1.0), size(3414, 1920));
    }

    #[test]
    fn huge_videos_fit_the_video_block() {
        assert_eq!(fitting_size(size(7680, 4320), &[size(7680, 4320)], 1.0), size(4096, 2304));
    }

    #[test]
    fn strange_shapes_still_have_a_size() {
        assert_eq!(fitting_size(size(16, 4_000_000), &[size(2560, 1440)], 1.0), size(2, 2304));
        assert_eq!(fitting_size(size(u32::MAX, u32::MAX), &[], 1.0), size(2304, 2304));
    }

    #[test]
    fn old_and_small_copies_could_be_better() {
        let copy = |source: Size, screen: Size, recipe| {
            let Size { width, height } = fitting_size(source, &[screen], 1.0);
            Header {
                width,
                height,
                source_width: source.width,
                source_height: source.height,
                recipe,
                ..Header::default()
            }
        };
        let (full_hd, uhd) = (size(1920, 1080), size(3840, 2160));
        assert!(!could_be_better(&copy(uhd, full_hd, RECIPE), &[full_hd]));
        assert!(could_be_better(&copy(uhd, full_hd, 0), &[full_hd]), "from before there were recipes");
        assert!(could_be_better(&copy(uhd, full_hd, RECIPE), &[full_hd, size(2560, 1440)]), "a bigger screen");
        assert!(!could_be_better(&copy(uhd, uhd, RECIPE), &[full_hd]), "a smaller screen");
        assert!(!could_be_better(&copy(full_hd, full_hd, RECIPE), &[uhd]), "the video has no more pixels");
        assert!(!could_be_better(&copy(uhd, full_hd, RECIPE), &[size(2000, 1125)]), "hardly bigger");
    }

    #[test]
    fn only_a_lot_of_work_is_worth_the_memory_for_hevc() {
        let is_little = |width, height, frames: u32| is_little_work(size(width, height), (frames * 1000, 1001));
        assert!(is_little(1920, 1080, 60) && is_little(1920, 1200, 60));
        assert!(is_little(2560, 1440, 30) && !is_little(2560, 1440, 60));
        assert!(!is_little(3840, 2160, 24));
        assert!(is_little(4096, 144, 60), "and the video block plays nothing smaller than this in HEVC");
        assert!(!is_little_work(size(4096, 2304), (u32::MAX, 1)), "no number is too big");
    }

    #[test]
    fn a_task_survives_the_command_line() {
        let open = || File::open(std::env::current_exe().unwrap()).unwrap();
        let screens = vec![size(2560, 1440), size(1080, 1920)];
        let (room, may_use_card) = (u64::MAX, true);
        let task = Task { video: open(), pack: open(), cover: open(), news: open(), room, may_use_card, screens };
        let arguments: Vec<OsString> = task.to_arguments().split(' ').map(OsString::from).collect();
        assert_eq!(arguments[5..], ["true", "2560x1440", "1080x1920"]);
        let copy = std::mem::ManuallyDrop::new(Task::from_arguments(&arguments).unwrap());
        assert_eq!((copy.handles(), &copy.screens), (task.handles(), &task.screens));
        assert_eq!((copy.room, copy.may_use_card), (room, may_use_card));
        assert!(Task::from_arguments(&arguments[..3]).is_none());
        assert!(Task::from_arguments(&arguments[..5]).is_none());
    }

    #[test]
    fn every_failure_survives_as_an_exit_code() {
        use Failure::*;
        for failure in [NotAVideo, MissingCodec, Damaged, DiskFull, NoEncoder, NoSandbox, NotHere] {
            assert_eq!(Failure::from_exit_code(failure as u32), Some(failure));
        }
        assert_eq!(Failure::from_exit_code(0), None);
        assert_eq!(Failure::from_exit_code(0xC000_0005), Some(Damaged), "it crashed");
    }
}
