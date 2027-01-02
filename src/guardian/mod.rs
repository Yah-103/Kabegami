//! The guardian role: the only part of the program that is always there, and
//! therefore the smallest. It owns the tray icon and the library, starts the
//! other roles, and decides when the wallpaper plays.
//!
//! One thread, asleep until something happens: a message, the end of a child
//! process, or the time for the next look at the screens.

mod coverage;
mod events;
mod mood;
mod recovery;
mod renewal;
mod runner;
mod session;
mod tray;
mod troupe;
mod watcher;
mod workshop;

use crate::app;
use crate::converter::{self, Failure};
use crate::library::{self, Library, Wallpaper};
use crate::messages::*;
use crate::pack::PackReader;
use crate::panel;
use crate::platform::autostart;
use crate::platform::controls;
use crate::platform::geometry::Rect;
use crate::platform::log;
use crate::platform::paths;
use crate::platform::process::{self, Family};
use crate::platform::sandbox;
use crate::platform::screens::{self, Screen};
use crate::platform::system;
use crate::platform::window::{self, Look};
use crate::player::Trouble;
use crate::porter::Job;
use crate::words::LanguageChoice;
use events::{Event, Events};
use mood::{Mood, Situation, TIME_TO_FALL_ASLEEP};
use renewal::{PROBATION, Renewal, Renewer};
use runner::Scene;
use session::Session;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};
use tray::{Choice, Tray};
use troupe::Troupe;
use watcher::Watcher;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{CreateMutexW, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};
use workshop::Workshop;

/// How often to look at the screens when nothing seems to happen.
const QUIET_PAUSE: Duration = Duration::from_secs(2);
/// Windows glide into place, so after a change we look again soon.
const PAUSE_AFTER_CHANGE: Duration = Duration::from_millis(250);
/// Moving a window causes hundreds of changes per second. This is enough.
const SHORTEST_PAUSE: Duration = Duration::from_millis(100);
/// Windows needs a moment to arrange itself on new screens.
const SCREENS_SETTLE: Duration = Duration::from_secs(1);
/// So long after something has happened nobody needs the memory that it took.
const TIDY_AFTER: Duration = Duration::from_secs(3);
/// Windows goes on working inside of us for some time, for example after a menu
/// was open. This is for what comes late.
const TIDY_EVERY: Duration = Duration::from_secs(60);

/// Returns when the user exits the program.
pub fn run(opens_panel: bool) -> Result<()> {
    if !is_the_only_one() {
        if opens_panel {
            ask_the_other_one_to_open_the_panel();
        }
        return Ok(());
    }
    log::line(&format!("{} {} starts on {}", app::NAME, app::VERSION, system::version()));

    let events = Events::new();
    // An ordinary window that is never shown. The kind that only exists for
    // messages would not hear about new screens or a new Explorer.
    let window = window::create(
        Look {
            class: GUARDIAN_CLASS,
            title: w!("Kabegami"),
            style: WS_POPUP,
            ex_style: WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            bounds: Rect::default(),
            parent: None,
        },
        events.clone(),
    )?;
    let mut guardian = Guardian::new(window)
        .inspect_err(|error| explain(&format!("{}\n\n{error}", LanguageChoice::Automatic.words().cannot_start)))?;
    guardian.library.delete_leftovers();
    guardian.on_library_changed();
    if opens_panel {
        guardian.open_panel();
    }
    while guardian.is_running {
        guardian.sleep_until_something_happens();
        window::dispatch_waiting_messages();
        while let Some(event) = events.next() {
            guardian.on_event(event);
        }
        guardian.check_children();
        guardian.look_if_it_is_time();
        guardian.tidy_if_it_is_time();
    }
    guardian.say_goodbye();
    Ok(())
}

/// Without this the program would just not be there, and nobody would know why.
pub fn explain(text: &str) {
    controls::use_modern_ones();
    let (text, title) = (HSTRING::from(text), HSTRING::from(app::NAME));
    unsafe { MessageBoxW(None, &text, &title, MB_ICONERROR | MB_SETFOREGROUND) };
}

fn is_the_only_one() -> bool {
    unsafe {
        // Windows closes it when we exit, not a moment earlier.
        let _ = CreateMutexW(None, false, w!("Kabegami"));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

fn ask_the_other_one_to_open_the_panel() {
    // It may have been started only a moment ago, so give it some time.
    for _ in 0..20 {
        if let Ok(guardian) = unsafe { FindWindowW(GUARDIAN_CLASS, None) } {
            // The user has clicked on us, so only we may pass the focus on.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            return post(guardian, OPEN_PANEL, 0, 0);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Guardian {
    window: HWND,
    is_running: bool,
    family: Family,
    tray: Tray,
    library: Library,
    workshop: Workshop,
    renewer: Renewer,
    players: Troupe,

    panel: Option<Child>,
    /// Null until the panel says hello.
    panel_window: HWND,
    /// What the user knows about the player.
    reported: Option<Trouble>,

    session: Session,
    watcher: Watcher,
    screens: Vec<Screen>,
    screens_changed: Option<Instant>,

    /// What should be on the screens right now, one scene for each wallpaper.
    scenes: Vec<Scene>,
    /// Since when nobody can see the wallpaper.
    hidden_since: Option<Instant>,
    is_asleep: bool,
    last_look: Instant,
    next_look: Instant,
    next_tidy: Instant,
}

impl Guardian {
    fn new(window: HWND) -> Result<Self> {
        Ok(Self {
            window,
            is_running: true,
            family: Family::new()?,
            tray: Tray::new(window),
            library: Library::load()?,
            workshop: Workshop::default(),
            renewer: Renewer::default(),
            players: Troupe::new(window),
            panel: None,
            panel_window: HWND::default(),
            reported: None,
            session: Session::watch(window),
            watcher: Watcher::start(),
            screens: screens::all(),
            screens_changed: None,
            scenes: Vec::new(),
            hidden_since: None,
            is_asleep: false,
            last_look: Instant::now(),
            next_look: Instant::now(),
            next_tidy: Instant::now() + TIDY_AFTER,
        })
    }

    fn sleep_until_something_happens(&self) {
        let children =
            [self.panel.as_ref(), self.workshop.process()].into_iter().flatten().chain(self.players.processes());
        let children: Vec<HANDLE> = children.map(|child| HANDLE(child.as_raw_handle())).collect();
        let is_unfinished = self.players.is_busy()
            || self.screens_changed.is_some()
            || !self.tray.is_visible
            || self.next_tidy <= Instant::now() + TIDY_AFTER;
        let is_anybody_there = self.session.is_display_on && !self.session.is_locked;
        let must_look = is_unfinished || (!self.scenes.is_empty() && is_anybody_there);
        let pause = if must_look {
            self.next_look.saturating_duration_since(Instant::now()).as_millis() as u32
        } else {
            INFINITE
        };
        unsafe { MsgWaitForMultipleObjectsEx(Some(&children), pause, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::OpenPanel => self.open_panel(),
            Event::OpenMenu => self.open_menu(),
            Event::Quit => self.is_running = false,

            Event::PanelOpened(window) if self.is_our_panel(window) => {
                self.panel_window = window;
                self.reported = None;
            }
            Event::PanelOpened(_) => {}
            Event::Activate(id) => {
                self.library.activate(id);
                self.library.same_everywhere(&screens::all());
                self.on_library_changed();
            }
            Event::Remove(id) => {
                self.workshop.cancel(id, &self.family);
                self.library.remove(id);
                self.on_library_changed();
            }
            Event::StartWithWindows(is_wanted) => self.start_with_windows(is_wanted),
            Event::Letter(Letter::Add(video)) => {
                self.library.add(Path::new(&video));
                self.library.same_everywhere(&screens::all());
                self.on_library_changed();
            }
            Event::Letter(Letter::ToggleScreen(id)) => {
                self.library.toggle_screen(&id.to_string_lossy(), &screens::all());
                self.on_library_changed();
            }

            Event::Letter(Letter::ShowOn { wallpaper, screen }) => {
                self.library.show_on(&screen.to_string_lossy(), wallpaper, &screens::all());
                self.on_library_changed();
            }

            Event::Progress { wallpaper, percent } if self.workshop.current() == Some(wallpaper) => {
                post(self.panel_window, CONVERT_PROGRESS, wallpaper as usize, percent.clamp(0, 99));
            }
            Event::Progress { .. } => {}

            Event::PlayerOpened(player) => self.players.on_opened(player),
            Event::PlayerShowing(player) => {
                self.players.on_showing(player);
                self.look_soon();
            }
            Event::PlayerAsleep { player, position } => self.players.on_asleep(player, position),
            Event::PlayerStumbles(player) => {
                self.players.on_stumbling(player);
                self.look_soon();
            }

            Event::ScreensChanged => self.screens_changed = Some(Instant::now()),
            Event::ExplorerStarted => {
                log::line("Explorer has started again");
                self.tray.show_again();
                self.players.start_over();
                self.look_soon();
            }
            Event::SessionChanged(event) => {
                self.session.on_session_change(event);
                self.look_soon();
            }
            Event::PowerChanged { setting, value } => {
                self.session.on_power_change(setting, value);
                self.look_soon();
            }
        }
        self.next_tidy = Instant::now() + TIDY_AFTER;
    }

    /// Any program can say that it is the panel.
    fn is_our_panel(&self, window: HWND) -> bool {
        self.panel.as_ref().is_some_and(|panel| panel.id() == window::owner_of(window))
    }

    /// The user has decided, in the panel or in the tray menu.
    fn start_with_windows(&mut self, is_wanted: bool) {
        self.library.starts_with_windows = Some(is_wanted);
        if is_wanted {
            autostart::forget_task_manager();
        }
        self.on_library_changed();
    }

    /// Every change of the library ends here.
    fn on_library_changed(&mut self) {
        // Somebody is waiting for a new video. The better copy can wait.
        let is_making_better_copy = self.renewer.current.is_some_and(|renewal| !renewal.is_on_probation);
        if is_making_better_copy && self.library.wallpapers.iter().any(|wallpaper| !wallpaper.is_ready()) {
            self.forget_better_copy();
        }
        self.library.save();
        autostart::set(self.library.wants_to_start_with_windows());
        for wallpaper in self.library.wallpapers.iter().filter(|wallpaper| !wallpaper.is_ready()) {
            let source = wallpaper.source.clone();
            let job = Job { id: wallpaper.id, guardian: self.window, is_asked_for: true, source };
            self.workshop.add(job, &self.family);
        }
        self.set_the_scene();
        post(self.panel_window, LIBRARY_CHANGED, 0, 0);
    }

    /// Works out what should be on the screens. Whatever went wrong before may
    /// work now, so the player gets all its chances again.
    fn set_the_scene(&mut self) {
        let is_ready = |id: &u32| self.library.get(*id).is_some_and(Wallpaper::is_ready);
        let shown = self.shown();
        let wanted: Vec<(Screen, u32)> = self
            .library
            .chosen_screens(&self.screens)
            .into_iter()
            .filter_map(|screen| {
                let wallpaper = match self.library.wallpaper_on(&screen.id) {
                    Some(wanted) if is_ready(&wanted) => Some(wanted),
                    // Still being prepared. The one before it keeps playing until then.
                    Some(_) => shown.iter().find(|(id, _)| *id == screen.id).map(|(_, old)| *old).filter(is_ready),
                    None => None,
                };
                wallpaper.map(|wallpaper| (screen, wallpaper))
            })
            .collect();
        // Only one on the screens gets a better copy.
        let renewal = self.renewer.current;
        if renewal.is_some_and(|renewal| !wanted.iter().any(|(_, wallpaper)| *wallpaper == renewal.old)) {
            self.forget_better_copy();
        }
        self.renewer.on_change();
        let desktop = screens::whole_desktop();
        self.scenes.clear();
        for (screen, wallpaper) in wanted {
            let copy = self.renewer.copy_of(wallpaper);
            match self.scenes.iter_mut().find(|scene| scene.copy == copy) {
                Some(scene) => scene.screens.push(screen),
                None => self.scenes.push(Scene { copy, screens: vec![screen], desktop }),
            }
        }
        self.players.forgive();
        self.look_soon();
    }

    /// Which wallpaper is on which screen right now.
    fn shown(&self) -> Vec<(String, u32)> {
        let on = |scene: &Scene| {
            let wallpaper = self.renewer.wallpaper_of(scene.copy);
            scene.screens.iter().map(|screen| (screen.id.clone(), wallpaper)).collect::<Vec<_>>()
        };
        self.scenes.iter().flat_map(on).collect()
    }

    /// Has a better copy made of the wallpaper on the screens if there can be
    /// one, or ends the probation of the one that is there.
    fn renew_if_it_is_time(&mut self, is_playing: bool) {
        if let Some(renewal) = self.renewer.current.filter(|renewal| renewal.is_on_probation) {
            if self.players.shows(renewal.new).is_some_and(|since| since.elapsed() >= PROBATION) {
                log::line(&format!("wallpaper {} goes on as {}", renewal.old, renewal.new));
                self.library.take_better_copy(renewal.old, renewal.new);
                self.renewer.current = None;
                self.on_library_changed();
            }
            return;
        }
        let is_calm = is_playing && self.workshop.current().is_none();
        if !self.renewer.may_check(is_calm, Instant::now()) {
            return;
        }
        // The first one on the screens that can be better.
        let sizes = screens::sizes();
        let old = self.scenes.iter().map(|scene| self.renewer.wallpaper_of(scene.copy)).find(|id| {
            !self.renewer.had_chance(*id)
                && PackReader::open(&paths::pack_file(*id))
                    .is_ok_and(|copy| converter::could_be_better(copy.header(), &sizes))
        });
        if let Some(old) = old
            && let Some(new) = self.library.begin_better_copy(old)
            && let Some(source) = self.library.get(old).map(|wallpaper| wallpaper.source.clone())
        {
            log::line(&format!("wallpaper {old} gets a better copy with the number {new}"));
            self.library.save();
            self.renewer.begin(old, new);
            let job = Job { id: new, guardian: self.window, is_asked_for: false, source };
            self.workshop.add(job, &self.family);
        }
    }

    /// The porter has finished with a better copy. If there is none, the old one
    /// is as good as ever.
    fn on_better_copy(&mut self, failure: Option<Failure>) {
        match failure {
            None if self.is_of_the_same_video() => self.renewer.try_it(),
            None => self.give_up_better_copy("the file is another video now"),
            // Maybe its disk is plugged in again tomorrow.
            Some(Failure::NotHere) => self.forget_better_copy(),
            Some(failure) => self.give_up_better_copy(&format!("{failure:?}")),
        }
        self.set_the_scene();
    }

    /// Somebody may have given the name to another file. That one must not come
    /// to the desktop without having been chosen. However a copy is made, it has
    /// as many pictures as every other copy of the same video.
    fn is_of_the_same_video(&self) -> bool {
        let Some(Renewal { old, new, .. }) = self.renewer.current else { return false };
        let pictures = |id| PackReader::open(&paths::pack_file(id)).map_or(0, |copy| copy.header().pictures());
        pictures(new) > 0 && pictures(new) == pictures(old)
    }

    fn give_up_better_copy(&mut self, reason: &str) {
        if let Some(renewal) = self.renewer.current.take() {
            log::line(&format!("wallpaper {} keeps its old copy: {reason}", renewal.old));
            library::delete_files(renewal.new);
        }
    }

    /// This is not a good moment, so it gets another chance.
    fn forget_better_copy(&mut self) {
        if let Some(renewal) = self.renewer.current.take() {
            log::line(&format!("wallpaper {} keeps its old copy for now", renewal.old));
            self.workshop.cancel(renewal.new, &self.family);
            library::delete_files(renewal.new);
            self.library.forget_attempt(renewal.old);
            self.library.save();
        }
    }

    /// Notices child processes that have ended.
    fn check_children(&mut self) {
        match self.workshop.take_result(&self.family) {
            Some((id, result)) if self.renewer.is_making(id) => self.on_better_copy(result.err()),
            Some((id, result)) => {
                if let Err(failure) = result {
                    let was_active = self.library.active == Some(id);
                    let shown = self.shown();
                    self.library.remove(id);
                    if was_active {
                        self.library.go_back_to(&shown);
                    }
                    let words = self.library.language.words();
                    self.report(CONVERT_FAILED, failure as isize, words.failure(failure));
                }
                self.on_library_changed();
            }
            None => {}
        }
        if self.players.check_processes() {
            if self.renewer.current.is_some_and(|renewal| renewal.is_on_probation) {
                self.give_up_better_copy("the new one does not play");
                self.set_the_scene();
            }
            self.look_soon();
        }
        self.report_trouble();
        if let Some(panel) = &mut self.panel
            && panel.try_wait().is_ok_and(|status| status.is_some())
        {
            self.panel = None;
            self.panel_window = HWND::default();
            self.point_at_the_tray_icon();
        }
    }

    /// Tells the user why there is no wallpaper, and the panel also when that is
    /// over.
    fn report_trouble(&mut self) {
        // Without a panel nobody is waiting for it. Then only the end counts.
        let is_news = |_: &Trouble| !self.panel_window.is_invalid() || self.players.has_given_up();
        let trouble = self.players.trouble().filter(is_news);
        if trouble != self.reported {
            self.reported = trouble;
            let text = trouble.map_or("", |trouble| self.library.language.words().trouble(trouble));
            self.report(PLAYER_HEALTH, trouble.map_or(0, |trouble| trouble as isize), text);
        }
    }

    /// Tells the user about a problem: in the panel, or else at the tray icon.
    fn report(&self, message: u32, detail: isize, text: &str) {
        if !self.panel_window.is_invalid() {
            post(self.panel_window, message, 0, detail);
        } else if !text.is_empty() {
            self.tray.say(app::NAME, text);
        }
    }

    /// The first time the window goes away, people may wonder where it went.
    fn point_at_the_tray_icon(&mut self) {
        if !self.scenes.is_empty() && !self.library.knows_tray_icon {
            let words = self.library.language.words();
            self.tray.say(words.still_here_title, words.still_here);
            self.library.knows_tray_icon = true;
            self.library.save();
        }
    }

    fn look_soon(&mut self) {
        self.next_look = self.next_look.min(self.last_look + SHORTEST_PAUSE);
    }

    /// Looks at the screens and gives the player its orders.
    fn look_if_it_is_time(&mut self) {
        let has_changed = self.watcher.has_seen_change();
        if has_changed {
            self.look_soon();
            // Never put off, or a busy desktop would do that for ever.
            self.next_tidy = self.next_tidy.min(Instant::now() + TIDY_AFTER);
        }
        let now = Instant::now();
        if now < self.next_look {
            return;
        }
        self.last_look = now;
        self.next_look = now + if has_changed { PAUSE_AFTER_CHANGE } else { QUIET_PAUSE };

        if self.screens_changed.is_some_and(|since| since.elapsed() >= SCREENS_SETTLE) {
            self.screens_changed = None;
            self.screens = screens::all();
            self.set_the_scene();
        }
        let mood = self.mood();
        self.players.arrange(&self.scenes, mood, &self.family);
        self.renew_if_it_is_time(mood == Mood::Play);
        self.watcher.follow_front_window();
        self.tray.show();
    }

    /// We are there all day and do next to nothing. What the menu, the window or
    /// a new wallpaper has needed is in the way of others then. Even hearing
    /// about the windows of other programs takes twice the memory that we have
    /// without that.
    fn tidy_if_it_is_time(&mut self) {
        if Instant::now() >= self.next_tidy {
            process::release_unused_memory();
            self.next_tidy = Instant::now() + TIDY_EVERY;
        }
    }

    fn mood(&mut self) -> Mood {
        if self.scenes.is_empty() {
            return Mood::Sleep;
        }
        let with_wallpaper: Vec<Screen> = self.scenes.iter().flat_map(|scene| scene.screens.clone()).collect();
        let view = coverage::look(&with_wallpaper, &self.screens);
        let situation = Situation {
            visible: view.visible,
            has_full_screen_app: view.has_full_screen_app,
            is_display_on: self.session.is_display_on,
            is_locked: self.session.is_locked,
            is_remote: self.session.is_remote(),
            is_saving_battery: self.session.is_saving_battery,
        };
        let Some(reason) = situation.why_nobody_sees_it() else {
            self.hidden_since = None;
            self.is_asleep = false;
            return situation.mood();
        };
        let since = *self.hidden_since.get_or_insert_with(Instant::now);
        // Only a player that is already there is worth keeping for a while.
        if self.players.is_busy() && since.elapsed() < TIME_TO_FALL_ASLEEP {
            return Mood::Freeze;
        }
        if !self.is_asleep {
            self.is_asleep = true;
            log::line(&format!("nobody can see the wallpaper, {reason}"));
        }
        Mood::Sleep
    }

    fn open_panel(&mut self) {
        if let Some(panel) = &self.panel {
            let _ = unsafe { AllowSetForegroundWindow(panel.id()) };
            post(self.panel_window, OPEN_PANEL, 0, 0);
            return;
        }
        match self.family.spawn(&panel::to_arguments(self.window)) {
            Ok(panel) => {
                let _ = unsafe { AllowSetForegroundWindow(panel.id()) };
                self.panel = Some(panel);
            }
            Err(error) => log::line(&format!("cannot open the panel: {error}")),
        }
    }

    fn open_menu(&mut self) {
        let starts = autostart::is_on();
        match tray::ask(self.window, self.library.language.words(), starts) {
            Some(Choice::Open) => self.open_panel(),
            Some(Choice::ToggleStart) => self.start_with_windows(!starts),
            Some(Choice::ToggleLanguage) => {
                let is_indonesian = self.library.language.is_indonesian();
                self.library.language =
                    if is_indonesian { LanguageChoice::English } else { LanguageChoice::Indonesian };
                self.on_library_changed();
            }
            Some(Choice::Exit) => self.is_running = false,
            None => {}
        }
    }

    /// The other processes end together with us, see [`Family`].
    fn say_goodbye(&mut self) {
        self.players.stop();
        self.tray.remove();
        self.forget_better_copy();
        self.workshop.stop();
        sandbox::delete_leftovers();
        log::line("goodbye");
    }
}
