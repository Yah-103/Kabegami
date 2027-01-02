//! What the panel looks like.

use super::canvas::{Bitmap, Canvas, Font};
use super::layout::{self, Contents, Item, Layout, Scale};
use super::settings::Settings;
use super::theme::{self, Color, Theme};
use crate::app;
use crate::converter::Failure;
use crate::library::{Library, Wallpaper};
use crate::picture::Picture;
use crate::platform::geometry::{Rect, Size};
use crate::platform::paths;
use crate::platform::screens::{self, Screen};
use crate::player::Trouble;
use crate::words::Words;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::w;

pub struct View {
    pub library: Library,
    pub screens: Vec<Screen>,
    pub layout: Layout,
    pub message: Option<Message>,
    /// `None` while the settings are closed.
    pub settings: Option<Settings>,
    /// Under the mouse.
    pub hot: Option<Item>,
    /// Chosen with the keyboard.
    pub focus: Option<Item>,
    cards: Vec<Card>,
    theme: &'static Theme,
    scale: Scale,
    font: Font,
    small_font: Font,
}

/// What went wrong last.
#[derive(Clone, Copy, PartialEq)]
pub enum Message {
    /// With a video that should become a wallpaper.
    Video(Failure),
    /// With the wallpaper that should play.
    Wallpaper(Trouble),
}

/// What we remember about the tile of a wallpaper.
struct Card {
    id: u32,
    picture: Option<Bitmap>,
    is_ready: bool,
    percent: isize,
}

fn fonts(scale: Scale) -> (Font, Font) {
    let font = |height| Font::new(w!("Segoe UI"), scale.pixels(height));
    (font(13), font(11))
}

const VEIL: Color = 0xA6000000;
const WHITE: Color = 0xFFFFFFFF;
const FAINT_WHITE: Color = 0x55FFFFFF;

impl View {
    pub fn new(dpi: u32) -> Self {
        let scale = Scale { dpi };
        let (font, small_font) = fonts(scale);
        Self {
            library: Library::load().unwrap_or_default(),
            screens: screens::all(),
            layout: Layout::default(),
            message: None,
            settings: None,
            hot: None,
            focus: None,
            cards: Vec::new(),
            theme: theme::current(),
            scale,
            font,
            small_font,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.theme.is_dark
    }

    pub fn words(&self) -> &'static Words {
        self.library.language.words()
    }

    pub fn follow_windows_theme(&mut self) {
        self.theme = theme::current();
    }

    /// The guardian has changed the library. Call `arrange` afterwards.
    pub fn reload(&mut self) {
        if let Ok(library) = Library::load() {
            self.library = library;
        }
    }

    /// The window has moved to a screen with another scale. Call `arrange`
    /// afterwards.
    pub fn set_dpi(&mut self, dpi: u32) {
        self.scale = Scale { dpi };
        (self.font, self.small_font) = fonts(self.scale);
    }

    /// Finds the right place for everything. `room` is the free part of the
    /// screen.
    pub fn arrange(&mut self, room: Size) {
        let ids: Vec<u32> = self.library.wallpapers.iter().map(|wallpaper| wallpaper.id).collect();
        let (screens, has_settings) = (self.screens.len(), self.settings.is_some());
        let mut contents = Contents { wallpapers: &ids, screens, has_settings, message: 0 };
        if let Some(text) = self.message_text() {
            let width = layout::message_width(&contents, room, self.scale);
            contents.message = self.font.height_of(text, width, self.message_format());
        }
        let old_tile = self.tile_side();
        self.layout = layout::arrange(&contents, room, self.scale);
        // Nobody can press with the keyboard what is not there any more.
        self.focus = self.focus.filter(|item| self.layout.place_of(*item).is_some());

        let mut old = std::mem::take(&mut self.cards);
        if old_tile != self.tile_side() {
            old.iter_mut().for_each(|card| card.picture = None);
        }
        for wallpaper in &self.library.wallpapers {
            let known = old.iter().position(|card| card.id == wallpaper.id).map(|index| old.swap_remove(index));
            let mut card = known.unwrap_or(Card { id: wallpaper.id, picture: None, is_ready: false, percent: 0 });
            let is_ready = wallpaper.is_ready();
            if is_ready != card.is_ready {
                // The converter may have found a better picture since.
                card.picture = None;
            }
            card.is_ready = is_ready;
            card.load_picture(self.tile_side());
            self.cards.push(card);
        }
    }

    fn tile_side(&self) -> i32 {
        self.layout.place_of(Item::Add).map_or(0, |place| place.width())
    }

    pub fn set_progress(&mut self, id: u32, percent: isize) {
        let side = self.tile_side();
        if let Some(card) = self.cards.iter_mut().find(|card| card.id == id) {
            card.percent = percent;
            // The converter makes the picture first, so it can be shown early.
            card.load_picture(side);
        }
    }

    /// What the tooltip says.
    pub fn explanation(&self, item: Item) -> String {
        let words = self.words();
        match item {
            Item::Hide => words.hide.into(),
            Item::Exit => words.exit_hint.into(),
            Item::Add => words.add.into(),
            Item::Delete(_) => words.remove.into(),
            Item::Screen(_) => words.screen.into(),
            Item::Settings => words.settings.into(),
            Item::Wallpaper(id) => {
                let name = self.library.get(id).map(Wallpaper::name).unwrap_or_default();
                if self.screens.len() > 1 { format!("{name}\n{}", words.right_click) } else { name }
            }
            // Its text stands right next to it.
            Item::StartWithWindows => String::new(),
        }
    }

    pub fn paint(&self, window: HWND) {
        let mut client = RECT::default();
        let _ = unsafe { GetClientRect(window, &mut client) };
        let canvas = Canvas::begin(window, Size { width: client.right as u32, height: client.bottom as u32 });
        canvas.clear(self.theme.background);
        if let Some(settings) = &self.settings {
            self.paint_settings(&canvas, settings);
        }
        // While the window grows, its buttons stay in their corner.
        let corner = client.right - self.layout.window.width as i32;
        for &(item, place) in &self.layout.items {
            let is_hot = self.hot == Some(item);
            match item {
                Item::Wallpaper(id) => self.paint_wallpaper(&canvas, id, place, is_hot),
                Item::Delete(_) => self.paint_delete(&canvas, place, is_hot),
                Item::Add => self.paint_plus(&canvas, place, is_hot),
                Item::Screen(number) => self.paint_screen(&canvas, number, place, is_hot),
                Item::Settings => self.paint_gear(&canvas, place, is_hot),
                Item::StartWithWindows => self.paint_check_box(&canvas, place, is_hot),
                Item::Hide => self.paint_hide(&canvas, place.moved(corner, 0), is_hot),
                Item::Exit => self.paint_exit(&canvas, place.moved(corner, 0), is_hot),
            }
            if self.focus == Some(item) {
                self.outline_around(&canvas, place, 2, self.theme.text);
            }
        }
        if let Some(text) = self.message_text() {
            canvas.text(text, self.layout.message, &self.font, self.theme.danger, self.message_format());
        }
        let mut footer = self.layout.footer;
        footer.right = client.right - self.scale.pixels(12);
        let format = DT_RIGHT | DT_VCENTER | DT_SINGLELINE;
        canvas.text(app::VERSION, footer, &self.small_font, self.theme.quiet_text, format);
    }

    fn message_text(&self) -> Option<&'static str> {
        let words = self.words();
        self.message.map(|message| match message {
            Message::Video(failure) => words.failure(failure),
            Message::Wallpaper(trouble) => words.trouble(trouble),
        })
    }

    fn message_format(&self) -> DRAW_TEXT_FORMAT {
        DT_CENTER | DT_WORDBREAK | self.reading_direction()
    }

    fn reading_direction(&self) -> DRAW_TEXT_FORMAT {
        if self.library.language.is_right_to_left() { DT_RTLREADING } else { DRAW_TEXT_FORMAT(0) }
    }

    /// One line of text, where reading begins or where it ends.
    fn line_format(&self, is_at_the_end: bool) -> DRAW_TEXT_FORMAT {
        let side = if self.library.language.is_right_to_left() == is_at_the_end { DT_LEFT } else { DT_RIGHT };
        side | DT_VCENTER | DT_SINGLELINE | self.reading_direction()
    }

    fn corner(&self) -> f32 {
        self.scale.fine(12.0)
    }

    fn outline_around(&self, canvas: &Canvas, place: Rect, distance: i32, color: Color) {
        let distance = self.scale.pixels(distance);
        let corner = self.corner().min(place.height() as f32 / 4.0) + distance as f32;
        canvas.outline(place.inflated(distance), corner, self.scale.fine(2.0), color);
    }

    fn paint_wallpaper(&self, canvas: &Canvas, id: u32, place: Rect, is_hot: bool) {
        let Some(card) = self.cards.iter().find(|card| card.id == id) else { return };
        match &card.picture {
            Some(picture) => canvas.picture(place, self.corner(), picture),
            None => canvas.fill(place, self.corner(), self.theme.surface),
        }
        if !card.is_ready {
            canvas.fill(place, self.corner(), VEIL);
            let ring = Rect::at((place.left + place.right) / 2, (place.top + place.bottom) / 2, 0, 0);
            let ring = ring.inflated(self.scale.pixels(24));
            let width = self.scale.fine(3.5);
            canvas.arc(ring, 1.0, width, FAINT_WHITE);
            canvas.arc(ring, card.percent as f32 / 100.0, width, theme::ACCENT);
            let format = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
            canvas.text(&format!("{}%", card.percent), ring, &self.font, WHITE, format);
        }
        if self.library.is_on_a_screen(id, &self.screens) {
            self.outline_around(canvas, place, 4, self.theme.accent);
        } else if is_hot {
            self.outline_around(canvas, place, 4, self.theme.surface_hot);
        }
    }

    fn paint_delete(&self, canvas: &Canvas, place: Rect, is_hot: bool) {
        let place = place.inflated(-self.scale.pixels(2));
        canvas.fill(place, place.width() as f32, if is_hot { self.theme.danger } else { VEIL });
        self.cross(canvas, place, 3.5, WHITE);
    }

    fn paint_plus(&self, canvas: &Canvas, place: Rect, is_hot: bool) {
        canvas.fill(place, self.corner(), if is_hot { self.theme.surface_hot } else { self.theme.surface });
        let (x, y) = middle(place);
        let arm = place.width() as f32 / 8.0;
        let color = if is_hot { self.theme.accent } else { self.theme.quiet_text };
        canvas.lines(&[[x - arm, y, x + arm, y], [x, y - arm, x, y + arm]], self.scale.fine(3.0), color);
    }

    fn paint_screen(&self, canvas: &Canvas, number: usize, place: Rect, is_hot: bool) {
        let chosen = self.library.chosen_screens(&self.screens);
        let is_chosen = self.screens.get(number).is_some_and(|screen| chosen.contains(screen));
        let (surface, text) = match (is_chosen, is_hot) {
            (true, _) => (self.theme.accent, self.theme.on_accent),
            (false, true) => (self.theme.surface_hot, self.theme.text),
            (false, false) => (self.theme.surface, self.theme.quiet_text),
        };
        canvas.fill(place, self.scale.fine(4.0), surface);
        // With a foot below it, everybody sees that this is a screen.
        let ((x, _), arm) = (middle(place), self.scale.fine(4.0));
        let foot = place.bottom as f32 + self.scale.fine(3.0);
        canvas.lines(&[[x - arm, foot, x + arm, foot]], self.scale.fine(2.0), surface);
        let format = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        canvas.text(&(number + 1).to_string(), place, &self.small_font, text, format);
    }

    /// The card and the memory on it. The check box is an item of its own.
    fn paint_settings(&self, canvas: &Canvas, settings: &Settings) {
        let (words, theme, line) = (self.words(), self.theme, self.layout.memory);
        let memory = words.megabytes.replace("{}", &settings.memory);
        canvas.fill(self.layout.settings, self.corner(), theme.surface);
        canvas.text(words.memory, line, &self.font, theme.text, self.line_format(false));
        canvas.text(&memory, line, &self.font, theme.text, self.line_format(true));
        let format = DT_WORDBREAK | self.reading_direction();
        let side = if self.library.language.is_right_to_left() { DT_RIGHT } else { DT_LEFT };
        let help = self.layout.help;
        canvas.text(self.words().how_to_use, help, &self.small_font, theme.quiet_text, format | side);
    }

    fn paint_check_box(&self, canvas: &Canvas, place: Rect, is_hot: bool) {
        if is_hot {
            canvas.fill(place, self.scale.fine(8.0), self.theme.surface_hot);
        }
        let side = self.scale.pixels(16);
        let inset = (place.height() - side) / 2;
        let is_rtl = self.library.language.is_right_to_left();
        let left = if is_rtl { place.right - inset - side } else { place.left + inset };
        let square = Rect::at(left, place.top + inset, side, side);
        let corner = self.scale.fine(4.0);
        if self.settings.as_ref().is_some_and(|settings| settings.starts_with_windows) {
            canvas.fill(square, corner, self.theme.accent);
            let ((x, y), unit) = (middle(square), self.scale.fine(1.0));
            let (low_x, low_y) = (x - unit, y + 2.5 * unit);
            let hook = [[x - 3.5 * unit, y, low_x, low_y], [low_x, low_y, x + 3.5 * unit, y - 2.5 * unit]];
            canvas.lines(&hook, self.scale.fine(1.6), self.theme.on_accent);
        } else {
            canvas.outline(square, corner, self.scale.fine(1.3), self.theme.quiet_text);
        }
        let text = if is_rtl {
            Rect { right: square.left - inset, ..place }
        } else {
            Rect { left: square.right + inset, ..place }
        };
        canvas.text(self.words().start_with_windows, text, &self.font, self.theme.text, self.line_format(false));
    }

    fn paint_gear(&self, canvas: &Canvas, place: Rect, is_hot: bool) {
        if is_hot {
            canvas.fill(place, self.scale.fine(6.0), self.theme.surface_hot);
        }
        let color = match (self.settings.is_some(), is_hot) {
            (true, _) => self.theme.accent,
            (false, true) => self.theme.text,
            (false, false) => self.theme.quiet_text,
        };
        canvas.gear(middle(place), self.scale.fine(7.0), color);
    }

    fn paint_hide(&self, canvas: &Canvas, place: Rect, is_hot: bool) {
        if is_hot {
            canvas.fill(place, self.scale.fine(6.0), self.theme.surface_hot);
        }
        let ((x, y), arm) = (middle(place), self.scale.fine(5.0));
        canvas.lines(&[[x - arm, y, x + arm, y]], self.scale.fine(1.3), self.theme.text);
    }

    fn paint_exit(&self, canvas: &Canvas, place: Rect, is_hot: bool) {
        if is_hot {
            canvas.fill(place, self.scale.fine(6.0), self.theme.danger);
        }
        self.cross(canvas, place, 4.5, if is_hot { WHITE } else { self.theme.text });
    }

    fn cross(&self, canvas: &Canvas, place: Rect, arm: f32, color: Color) {
        let ((x, y), arm) = (middle(place), self.scale.fine(arm));
        let lines = [[x - arm, y - arm, x + arm, y + arm], [x - arm, y + arm, x + arm, y - arm]];
        canvas.lines(&lines, self.scale.fine(1.3), color);
    }
}

impl Card {
    fn load_picture(&mut self, side: i32) {
        if self.picture.is_none()
            && let Ok(picture) = Picture::load(&paths::thumbnail_file(self.id))
        {
            self.picture = Some(Bitmap::resized(&picture, side));
        }
    }
}

fn middle(place: Rect) -> (f32, f32) {
    ((place.left + place.right) as f32 / 2.0, (place.top + place.bottom) as f32 / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    #[test]
    fn the_tile_looks_for_a_better_picture_when_the_wallpaper_is_ready() {
        super::super::canvas::start();
        let room = Size { width: 1920, height: 1080 };
        let mut view = View::new(96);
        // The other tests do not use this number.
        let id = 9001;
        view.library.wallpapers = vec![Wallpaper { id, source: "fades in from black.mp4".into(), attempts: 0 }];
        let (pack, picture) = (paths::pack_file(id), paths::thumbnail_file(id));
        let _ = std::fs::remove_file(&pack);

        let black = Picture { size: Size { width: 4, height: 4 }, pixels: vec![0; 16] };
        black.save(&mut File::create(&picture).unwrap()).unwrap();
        view.arrange(room);
        assert!(view.cards[0].picture.is_some(), "the first picture is shown at once");

        // Now there is no picture any more, so an old one would be noticed.
        std::fs::remove_file(&picture).unwrap();
        view.arrange(room);
        assert!(view.cards[0].picture.is_some(), "while it is prepared, it stays");
        File::create(&pack).unwrap();
        view.arrange(room);
        assert!(view.cards[0].picture.is_none(), "it is read again when the wallpaper is ready");
        std::fs::remove_file(&pack).unwrap();
    }
}
