//! Decides when the next picture appears, and waits for that moment.
//!
//! The wallpaper has no sound to stay in step with, so the plan is relaxed: if a
//! picture comes too late, all others come as much later, and nobody rushes to
//! catch up.

use super::brake::Brake;
use super::rhythm::{Rhythm, SECOND, Stopwatch};
use crate::platform::log;
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Threading::*;
use windows::core::Result;

pub struct Clock {
    timer: HANDLE,
    stopwatch: Stopwatch,
    plan: Plan,
}

impl Clock {
    /// `frequency` is that of the fastest screen that shows the wallpaper.
    pub fn new(frequency: u32) -> Result<Self> {
        let create = |flags| unsafe { CreateWaitableTimerExW(None, None, flags, TIMER_ALL_ACCESS.0) };
        // The precise timer exists since Windows 10 1803. Before that, Windows
        // only looks at its timers 64 times a second, which is not enough for 60
        // pictures. We have to ask it to look every millisecond, and it goes
        // back to normal when this process ends.
        let timer = create(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION).or_else(|_| {
            unsafe { timeBeginPeriod(1) };
            create(0)
        })?;
        // Windows says 0 or 1 if the driver does not tell.
        let frequency = if frequency > 1 { frequency.clamp(20, 1000) } else { 60 };
        let period = SECOND / frequency as i64;
        let stopwatch = Stopwatch::new();
        let plan = Plan::new(period, stopwatch.rhythm(period));
        Ok(Self { timer, stopwatch, plan })
    }

    /// False if this computer cannot show another picture so soon. It would only
    /// keep us waiting, or nobody would see the picture. `duration` is how long
    /// it is meant to stay.
    pub fn has_room_for(&self, duration: u32) -> bool {
        self.plan.has_room_for(duration as i64)
    }

    /// After a break the next picture is late, and nobody is to blame for that.
    pub fn resume(&mut self) {
        self.plan.postpone(self.stopwatch.now());
    }

    /// From now on the next picture can be painted.
    pub fn canvas_is_free(&mut self) {
        self.plan.is_canvas_late = self.stopwatch.now() > self.plan.moment();
    }

    /// Sleeps until the next picture has to be shown, or until `bell` rings.
    pub fn wait(&mut self, bell: HANDLE) {
        let left = self.plan.moment() - self.stopwatch.now();
        if left > 0 {
            unsafe {
                // Negative means "from now on".
                if SetWaitableTimer(self.timer, &-left, 0, None, None, false).is_ok() {
                    WaitForMultipleObjects(&[bell, self.timer], false, INFINITE);
                }
            }
        }
        self.plan.start(self.stopwatch.now());
    }

    /// Runs `show` and learns from how long that takes.
    pub fn watch(&mut self, show: impl FnOnce() -> Result<()>) -> Result<()> {
        let start = self.stopwatch.now();
        show()?;
        self.plan.brake.learn(start, self.stopwatch.now());
        Ok(())
    }

    /// The next picture follows after `duration`, counted in 100 ns.
    pub fn advance(&mut self, duration: u32) {
        let rhythm = self.stopwatch.rhythm(self.plan.period);
        self.plan.advance(duration as i64, rhythm);
        if self.plan.tally.pictures == Tally::ENOUGH {
            log::line(&self.plan.tally.words(rhythm));
        }
    }

    /// True if the video runs in slow motion, because the screens keep us waiting.
    pub fn stumbles(&self) -> bool {
        self.plan.lost > Plan::TOO_MUCH
    }
}

/// The thinking part of the clock. It never asks for the time itself, so that
/// the tests can.
struct Plan {
    /// The time between two refreshes, as far as Windows knows.
    period: i64,
    rhythm: Rhythm,
    brake: Brake,
    /// When the next picture should appear.
    due: i64,
    /// When the last one was shown.
    shown: i64,
    /// How much the newest one has delayed all others. `None` if it is left out.
    delay: Option<i64>,
    /// There was no canvas for it when it should have been shown.
    is_canvas_late: bool,
    /// How much time that has cost us, minus what we forgive.
    lost: i64,
    tally: Tally,
}

impl Plan {
    const TOO_MUCH: i64 = SECOND;
    /// We forgive this part of the time that a picture is meant to stay. With 60
    /// refreshes per second, that is one of them in every second.
    const FORGIVEN: i64 = 50;
    /// A picture may come earlier or later by this part of its duration. Most
    /// videos nearly fit the screens, for example 59.94 pictures per second and
    /// 60 refreshes. If all pictures give in a little, the screens set the pace.
    /// Nobody notices the difference, but everybody sees the hitch when the two
    /// have drifted apart by a whole refresh.
    const GIVE: i64 = 256;

    /// `rhythm` is `None` if the computer does not tell.
    fn new(period: i64, rhythm: Option<Rhythm>) -> Self {
        let rhythm = rhythm.unwrap_or(Rhythm::that_suits(0, period));
        Self {
            period,
            rhythm,
            brake: Brake::new(),
            due: rhythm.pull(0, period),
            shown: -SECOND,
            delay: None,
            is_canvas_late: false,
            lost: 0,
            tally: Tally::new(),
        }
    }

    /// When to hand the next picture over to Windows.
    fn moment(&self) -> i64 {
        let moment = self.rhythm.moment_for(self.due);
        self.brake.earliest().map_or(moment, |earliest| moment.max(self.rhythm.next_moment(earliest)))
    }

    fn has_room_for(&self, duration: i64) -> bool {
        let is_seen = self.rhythm.refresh_of(self.due) > self.rhythm.refresh_of(self.shown);
        is_seen && self.moment() < self.due + duration
    }

    /// The next picture is handed over now.
    fn start(&mut self, now: i64) {
        self.delay = Some(self.postpone(now));
        self.shown = now;
    }

    /// If the moment of the next picture has passed, it and all others come later.
    /// Tells by how much.
    fn postpone(&mut self, now: i64) -> i64 {
        let missed = self.rhythm.refresh_of(now) - self.rhythm.refresh_of(self.moment());
        let delay = missed.max(0) * self.rhythm.period;
        self.due += delay;
        delay
    }

    fn advance(&mut self, duration: i64, rhythm: Option<Rhythm>) {
        let delay = self.delay.take();
        let is_late = delay.is_some_and(|delay| delay > duration / 4);
        self.tally.count(duration, delay.is_some(), is_late);
        // A busy computer also makes us late, but that is not the fault of the
        // screens. And no matter how long it takes, once is nothing.
        let lost = if self.is_canvas_late { delay.unwrap_or(0).min(SECOND / 20) } else { 0 };
        self.lost = (self.lost + lost - duration / Self::FORGIVEN).max(0);

        let due = self.due + duration;
        self.rhythm = match rhythm {
            Some(newer) => self.rhythm.follow(newer),
            None => Rhythm::that_suits(due, self.period),
        };
        self.due = self.rhythm.pull(due, duration / Self::GIVE);
    }
}

/// How the first pictures went. Whoever wants to help somebody with a wallpaper
/// that stutters finds it in the log.
struct Tally {
    pictures: u64,
    shown: u64,
    late: u64,
    /// How long they are meant to stay, at least and at most.
    shortest: i64,
    longest: i64,
}

impl Tally {
    /// Ten seconds at 60 per second.
    const ENOUGH: u64 = 600;

    fn new() -> Self {
        Self { pictures: 0, shown: 0, late: 0, shortest: i64::MAX, longest: 0 }
    }

    fn count(&mut self, duration: i64, is_shown: bool, is_late: bool) {
        self.pictures += 1;
        self.shown += is_shown as u64;
        self.late += is_late as u64;
        self.shortest = self.shortest.min(duration);
        self.longest = self.longest.max(duration);
    }

    fn words(&self, rhythm: Option<Rhythm>) -> String {
        let Self { pictures, shown, late, .. } = self;
        // Writing an ordinary number with a point would make the exe 18 KB bigger.
        let nice = |time: i64| Duration::from_nanos(time as u64 * 100);
        let (shortest, longest) = (nice(self.shortest), nice(self.longest));
        let refresh = rhythm.map_or("unknown".into(), |rhythm| format!("{:?}", nice(rhythm.period)));
        format!(
            "{shown} of {pictures} pictures shown, {late} late, {shortest:?} to {longest:?} each, refresh {refresh}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::rhythm::MILLISECOND;
    use super::*;

    const fn ms(milliseconds: f64) -> i64 {
        (milliseconds * MILLISECOND as f64) as i64
    }

    fn per_second(pictures: f64) -> i64 {
        (SECOND as f64 / pictures) as i64
    }

    /// A video with so many pictures per second. Tells when each of them begins.
    fn video(rate: f64) -> impl Fn(usize) -> i64 {
        move |number| (number as f64 * SECOND as f64 / rate) as i64
    }

    /// The same in a file that only knows whole milliseconds, like every MKV.
    fn rounded_video(rate: f64) -> impl Fn(usize) -> i64 {
        move |number| ms((number as f64 * 1000.0 / rate).round())
    }

    /// A computer that only exists in here.
    #[derive(Clone, Copy)]
    struct Computer {
        /// When its screen takes new pictures, and how wrong we may be about it.
        screen: Rhythm,
        blur: i64,
        /// It does not tell us about its screen, or tells nonsense now and then.
        is_silent: bool,
        is_confused: bool,
        /// How late we wake up at most.
        laziness: i64,
        /// What the driver needs for each picture, at least and at most.
        cost: (i64, i64),
        /// The smallest distance between two pictures that the driver allows.
        brake: i64,
        /// This picture comes much later than planned.
        hiccup: Option<(usize, i64)>,
    }

    impl Computer {
        fn with_screen(frequency: f64) -> Self {
            let screen = Rhythm { tick: 0, period: per_second(frequency) };
            let (cost, laziness) = ((ms(0.1), ms(0.4)), ms(0.8));
            let (is_silent, is_confused) = (false, false);
            Self { screen, blur: ms(0.1), is_silent, is_confused, laziness, cost, brake: 0, hiccup: None }
        }

        /// The same computer, but its screen starts at many different moments.
        fn at_any_moment(self) -> impl Iterator<Item = Self> {
            (0..32).map(move |step| {
                let tick = self.screen.period * step / 32;
                Self { screen: Rhythm { tick, ..self.screen }, ..self }
            })
        }
    }

    #[derive(Default)]
    struct Performance {
        /// For how many refreshes each picture stayed.
        stays: Vec<i64>,
        left_out: usize,
        /// All the time in which the driver held us back.
        stuck: i64,
        /// How long everything took, and how long it was meant to take.
        length: i64,
        planned: i64,
    }

    impl Performance {
        fn count(&self, refreshes: i64) -> usize {
            self.stays.iter().filter(|stay| **stay == refreshes).count()
        }

        /// True if so many pictures in a row always stay for so many refreshes.
        /// Nobody can choose the moment of the first ones.
        fn is_steady(&self, pictures: usize, refreshes: i64, first: usize) -> bool {
            self.stays[first..].windows(pictures).all(|some| some.iter().sum::<i64>() == refreshes)
        }

        fn is_slow_motion(&self) -> bool {
            self.length > self.planned + self.planned / 200
        }
    }

    fn play(computer: Computer, pictures: usize, video: impl Fn(usize) -> i64) -> Performance {
        let Computer { screen, blur, is_silent, is_confused, laziness, cost, brake, hiccup } = computer;
        // Random enough, and the same in every run.
        let mut seed = 1_u32;
        let mut random = |most: i64| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as i64 * most / 0xFFFF
        };
        let mut plan = Plan::new(screen.period, (!is_silent).then_some(screen));
        let mut result = Performance { planned: video(pictures), ..Default::default() };
        let (mut now, mut taken, mut seen): (i64, i64, Option<i64>) = (0, -SECOND, None);
        for number in 0..pictures {
            let duration = video(number + 1) - video(number);
            now += ms(0.2); // for decoding
            now += hiccup.filter(|(late, _)| *late == number).map_or(0, |(_, delay)| delay);
            if plan.has_room_for(duration) {
                now = now.max(plan.moment() + random(laziness));
                plan.start(now);
                let start = now;
                now += cost.0 + random(cost.1 - cost.0);
                // The driver keeps one picture and not more.
                let is_free = seen.map_or(0, |seen| screen.tick + seen * screen.period);
                let free = now.max(taken + brake).max(is_free);
                result.stuck += free - now;
                now = free;
                taken = now;
                plan.brake.learn(start, now);
                let refresh = screen.refresh_of(now) + 1;
                result.stays.extend(seen.map(|before| refresh - before));
                seen = Some(refresh);
            } else {
                result.left_out += 1;
            }
            let nonsense = if is_confused && number % 7 == 0 { random(screen.period) } else { 0 };
            let tick = screen.tick + random(2 * blur) - blur + nonsense;
            plan.advance(duration, (!is_silent).then_some(Rhythm { tick, ..screen }));
        }
        result.length = now;
        result
    }

    #[test]
    fn a_picture_per_refresh_and_none_twice() {
        for (screen, rate) in [(60.0, 60.0), (59.94, 60.0), (60.0, 59.94), (60.003, 60.0)] {
            for computer in Computer::with_screen(screen).at_any_moment() {
                for result in [play(computer, 2000, video(rate)), play(computer, 2000, rounded_video(rate))] {
                    assert_eq!((result.left_out, result.count(1)), (0, 1999), "{rate} on {screen}");
                }
            }
        }
    }

    #[test]
    fn a_film_has_the_same_rhythm_all_the_time() {
        // Two refreshes and a half do not exist, so it has to be two and three in turns.
        let slow = [(60.0, 24.0, 2, 5), (59.94, 23.976, 2, 5), (60.0, 23.976, 2, 5), (59.94, 24.0, 2, 5)];
        let fast = [(120.0, 23.976, 1, 5), (143.86, 24.0, 1, 6), (239.998, 23.976, 1, 10), (60.0, 29.97, 1, 2)];
        for (screen, rate, pictures, refreshes) in slow.into_iter().chain(fast) {
            for computer in Computer::with_screen(screen).at_any_moment() {
                for result in [play(computer, 1000, video(rate)), play(computer, 1000, rounded_video(rate))] {
                    assert!(result.is_steady(pictures, refreshes, 1), "{rate} on {screen}");
                }
            }
        }
    }

    #[test]
    fn a_video_that_does_not_fit_finds_a_steady_rhythm() {
        let fits = [(60.0, 25.0, 5, 12), (75.0, 24.0, 8, 25), (144.0, 60.0, 5, 12), (165.0, 60.0, 4, 11)];
        for (screen, rate, pictures, refreshes) in fits {
            for computer in Computer::with_screen(screen).at_any_moment() {
                let result = play(computer, 1500, video(rate));
                assert!(result.is_steady(pictures, refreshes, 1000), "{rate} on {screen}");
                assert_eq!((result.left_out, result.is_slow_motion()), (0, false), "{rate} on {screen}");
            }
        }
    }

    #[test]
    fn a_confused_computer_keeps_the_rhythm() {
        for (screen, rate, pictures, refreshes) in [(60.0, 60.0, 1, 1), (60.0, 24.0, 2, 5), (143.98, 23.976, 1, 6)] {
            for computer in Computer::with_screen(screen).at_any_moment() {
                let result = play(Computer { is_confused: true, ..computer }, 1000, video(rate));
                assert_eq!(result.left_out, 0);
                assert!(result.is_steady(pictures, refreshes, 1), "{rate} on {screen}");
            }
        }
    }

    #[test]
    fn a_silent_computer_shows_everything_in_time() {
        for (screen, rate) in [(60.0, 60.0), (60.0, 24.0), (144.0, 60.0), (165.0, 30.0)] {
            for laziness in [ms(0.8), ms(4.0)] {
                let computer = Computer { is_silent: true, laziness, ..Computer::with_screen(screen) };
                let result = play(computer, 3000, video(rate));
                assert_eq!((result.left_out, result.is_slow_motion()), (0, false), "{rate} on {screen}");
            }
        }
    }

    #[test]
    fn a_slow_driver_is_no_reason_to_leave_pictures_out() {
        for cost in [0.3, 0.9, 1.1, 1.6, 2.5, 5.0, 8.0] {
            for rate in [24.0, 30.0, 60.0] {
                let cost = (ms(cost), ms(cost * 1.2));
                let result = play(Computer { cost, ..Computer::with_screen(60.0) }, 3000, video(rate));
                // A brake would look the same at first, and to find out costs one.
                assert!(result.left_out <= 1, "{} of {rate} per second with {cost:?}", result.left_out);
                assert!(!result.is_slow_motion(), "slow motion with {cost:?}");
            }
        }
    }

    #[test]
    fn a_brake_never_holds_us_back_for_long() {
        for (limit, share) in [(20.0, 0.33), (30.0, 0.5), (50.0, 0.83), (59.0, 0.98), (60.0, 1.0), (90.0, 1.0)] {
            for (screen, cost) in [(60.0, 0.3), (240.0, 0.3), (60.0, 1.2)] {
                let cost = (ms(cost / 2.0), ms(cost));
                let computer = Computer { brake: per_second(limit), cost, ..Computer::with_screen(screen) };
                let result = play(computer, 3000, video(60.0));
                let shown = result.stays.len() as f64 / 3000.0;
                assert!((shown - share).abs() < 0.08, "{shown:.2} of the pictures with a limit of {limit}");
                let stuck = result.stuck as f64 / result.length as f64;
                assert!(stuck < 0.05, "held back for {stuck:.3} of the time with a limit of {limit}");
                assert!(result.length < result.planned * 103 / 100, "slow motion with a limit of {limit}");
            }
        }
    }

    #[test]
    fn a_brake_can_come_and_go() {
        let duration = per_second(60.0);
        let rhythm = Some(Rhythm { tick: 0, period: duration });
        let mut plan = Plan::new(duration, rhythm);
        let (mut now, mut taken, mut shows) = (0, 0, [0; 3]);
        for number in 0..1800 {
            // Half as many pictures as the video has, but only for ten seconds.
            let brake = if (600..1200).contains(&number) { 2 * duration } else { 0 };
            if plan.has_room_for(duration) {
                let start = plan.moment().max(now);
                plan.start(start);
                now = (start + ms(0.2)).max(taken + brake);
                taken = now;
                plan.brake.learn(start, now);
                shows[number / 600] += 1;
            }
            plan.advance(duration, rhythm);
        }
        assert_eq!(shows[0], 600);
        assert!((300..330).contains(&shows[1]), "{} with the brake", shows[1]);
        assert!(shows[2] > 300, "{} after it", shows[2]);
    }

    #[test]
    fn a_slow_screen_gets_as_many_as_it_can_show() {
        for (screen, shown) in [(30.0, 1500), (50.0, 2500), (24.0, 1200)] {
            for computer in Computer::with_screen(screen).at_any_moment() {
                let result = play(computer, 3000, video(60.0));
                assert!((result.stays.len() as i64 - shown).abs() < 5, "{} on {screen}", result.stays.len());
                assert!(result.stuck < ms(5.0), "held back for {} on {screen}", result.stuck);
            }
        }
    }

    #[test]
    fn after_a_hiccup_nobody_rushes() {
        for (rate, usual) in [(30.0, 2), (60.0, 1)] {
            for delay in [20.0, 45.0, 120.0, 3000.0] {
                let hiccup = Some((100, ms(delay)));
                let result = play(Computer { hiccup, ..Computer::with_screen(60.0) }, 200, video(rate));
                assert_eq!(result.left_out, 0);
                assert!(result.count(usual) >= 198, "more than one is uneven after {delay} ms");
            }
        }
    }

    #[test]
    fn only_screens_that_are_often_late_make_us_stumble() {
        let duration = per_second(30.0);
        // Every so many pictures, one comes so much too late.
        let play = |is_canvas_late, every, delay| {
            let mut plan = Plan::new(per_second(60.0), None);
            for number in 0..2000 {
                let is_late = number % every == 0;
                plan.is_canvas_late = is_late && is_canvas_late;
                plan.start(plan.moment() + if is_late { delay } else { 0 });
                plan.advance(duration, None);
            }
            plan.lost > Plan::TOO_MUCH
        };
        assert!(play(true, 1, ms(17.0)), "half the speed");
        assert!(play(true, 10, ms(17.0)), "three hitches per second");
        assert!(!play(false, 1, ms(17.0)), "the computer is busy");
        assert!(!play(true, 30, ms(17.0)), "a hitch per second");
        assert!(!play(true, 200, 3600 * SECOND), "the driver was stuck for an hour");
    }

    #[test]
    fn nobody_is_to_blame_for_a_break() {
        let mut plan = Plan::new(per_second(60.0), None);
        for _ in 0..200 {
            plan.postpone(plan.moment() + 3 * SECOND);
            plan.is_canvas_late = true;
            plan.start(plan.moment() + ms(1.0));
            plan.advance(per_second(30.0), None);
        }
        assert_eq!((plan.lost, plan.tally.late), (0, 0));
    }
}
