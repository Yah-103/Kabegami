//! Where everything in the panel goes. Pure arithmetic, no drawing.
//!
//! The window is a square with one tile. Every wallpaper adds a tile and the
//! window grows with it, first to the right and then downwards. There is no
//! scroll bar on purpose: when the screen is full, the tiles get smaller. The
//! settings open below the tiles.

use crate::platform::geometry::{Rect, Size};

/// Something in the panel that can be clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Hide,
    Exit,
    Wallpaper(u32),
    Delete(u32),
    Add,
    /// The number of a screen, counted from the left.
    Screen(usize),
    /// The gear that opens and closes the settings.
    Settings,
    StartWithWindows,
}

/// What there is to arrange.
pub struct Contents<'a> {
    pub wallpapers: &'a [u32],
    pub screens: usize,
    pub has_settings: bool,
    /// The height of the message in pixels, 0 if there is none.
    pub message: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub window: Size,
    /// In the order of the keyboard. Later ones lie on top of earlier ones.
    pub items: Vec<(Item, Rect)>,
    pub message: Rect,
    /// The card with the settings. Empty while they are closed.
    pub settings: Rect,
    /// The line on that card with the memory in use.
    pub memory: Rect,
    /// How to use the program, below the memory.
    pub help: Rect,
    pub footer: Rect,
}

// All lengths are for a screen at 100 %.
const HEADER: i32 = 40;
const FOOTER: i32 = 40;
const MARGIN: i32 = 40;
const GAP: i32 = 16;
/// The first size that has enough room is used.
const TILE_SIZES: [i32; 4] = [144, 112, 88, 64];
/// Wider than this looks odd, so then a second row begins.
const COMFORTABLE_COLUMNS: usize = 4;
/// Width and height.
const HEADER_BUTTON: (i32, i32) = (36, 26);
const DELETE_BUTTON: i32 = 26;
/// Width and height.
const SCREEN_CHIP: (i32, i32) = (28, 18);
/// Width and height. Just narrow enough for the smallest window.
const SETTINGS: (i32, i32) = (200, 184);

/// Converts lengths to the pixels of a screen with `dpi` dots per inch.
#[derive(Clone, Copy)]
pub struct Scale {
    pub dpi: u32,
}

impl Scale {
    pub fn pixels(self, length: i32) -> i32 {
        (length * self.dpi as i32 + 48) / 96
    }

    pub fn fine(self, length: f32) -> f32 {
        length * self.dpi as f32 / 96.0
    }
}

/// The width in which a message has to fit.
pub fn message_width(contents: &Contents, room: Size, scale: Scale) -> i32 {
    let grid = Grid::fitting(contents, room, scale);
    grid.width() + 2 * scale.pixels(MARGIN) - 2 * scale.pixels(GAP)
}

/// `room` is the free part of the screen, the window will not get bigger.
pub fn arrange(contents: &Contents, room: Size, scale: Scale) -> Layout {
    let px = |length| scale.pixels(length);
    let grid = Grid::fitting(contents, room, scale);
    let width = grid.width() + 2 * px(MARGIN);
    let mut items = Vec::new();

    let tiles_top = px(HEADER);
    let tile = |index| grid.tile(index).moved(px(MARGIN), tiles_top);
    for (index, &id) in contents.wallpapers.iter().enumerate() {
        let tile = tile(index);
        let (side, inset) = (px(DELETE_BUTTON), px(5));
        items.push((Item::Wallpaper(id), tile));
        items.push((Item::Delete(id), Rect::at(tile.right - side - inset, tile.top + inset, side, side)));
    }
    items.push((Item::Add, tile(contents.wallpapers.len())));

    let mut bottom = tiles_top + grid.height();
    let mut message = Rect::default();
    if contents.message > 0 {
        message = Rect::at(px(GAP), bottom + px(GAP), width - 2 * px(GAP), contents.message);
        bottom = message.bottom;
    }
    let (mut settings, mut check_box, mut memory) = (Rect::default(), None, Rect::default());
    let mut help = Rect::default();
    if contents.has_settings {
        let (card_width, card_height) = (px(SETTINGS.0).min(width), px(SETTINGS.1));
        settings = Rect::at((width - card_width) / 2, bottom + px(GAP), card_width, card_height);
        let line = |inset, top, height| {
            Rect::at(settings.left + px(inset), settings.top + px(top), card_width - 2 * px(inset), px(height))
        };
        check_box = Some((Item::StartWithWindows, line(4, 4, 32)));
        memory = line(12, 40, 20);
        help = line(12, 68, 108);
        bottom = settings.bottom;
    }
    let footer = Rect::at(0, bottom, width, px(FOOTER));

    // With a single screen there is nothing to choose.
    if contents.screens > 1 {
        let (chip_width, chip_height) = (px(SCREEN_CHIP.0), px(SCREEN_CHIP.1));
        let (count, gap) = (contents.screens as i32, px(6));
        let left = (width - count * chip_width - (count - 1) * gap) / 2;
        let top = footer.top + (footer.height() - chip_height) / 2;
        for number in 0..count {
            let place = Rect::at(left + number * (chip_width + gap), top, chip_width, chip_height);
            items.push((Item::Screen(number as usize), place));
        }
    }

    let (button_width, button_height) = (px(HEADER_BUTTON.0), px(HEADER_BUTTON.1));
    items.push((Item::Settings, Rect::at(px(4), px(4), button_width, button_height)));
    items.extend(check_box);
    let exit = Rect::at(width - button_width - px(4), px(4), button_width, button_height);
    items.push((Item::Hide, exit.moved(-button_width, 0)));
    items.push((Item::Exit, exit));

    let window = Size { width: width as u32, height: footer.bottom as u32 };
    Layout { window, items, message, settings, memory, help, footer }
}

impl Layout {
    pub fn item_at(&self, x: i32, y: i32) -> Option<Item> {
        self.items.iter().rev().find(|(_, place)| place.contains(x, y)).map(|(item, _)| *item)
    }

    pub fn place_of(&self, wanted: Item) -> Option<Rect> {
        self.items.iter().find(|(item, _)| *item == wanted).map(|(_, place)| *place)
    }
}

/// Rows and columns of square tiles.
struct Grid {
    columns: usize,
    rows: usize,
    tile: i32,
    gap: i32,
}

impl Grid {
    fn fitting(contents: &Contents, room: Size, scale: Scale) -> Self {
        let count = contents.wallpapers.len() + 1;
        let gap = scale.pixels(GAP);
        let width = room.width as i32 - 2 * scale.pixels(MARGIN);
        let settings = if contents.has_settings { SETTINGS.1 + GAP } else { 0 };
        // One gap more, for a message below the tiles.
        let height = room.height as i32 - scale.pixels(HEADER + settings + FOOTER + 3 * GAP);
        let mut grid = Self { columns: 1, rows: 1, tile: 0, gap };
        for size in TILE_SIZES {
            grid.tile = scale.pixels(size);
            let most_columns = grid.how_many(width);
            let most_rows = grid.how_many(height);
            grid.columns = count.min(COMFORTABLE_COLUMNS).max(count.div_ceil(most_rows)).min(most_columns);
            grid.rows = count.div_ceil(grid.columns);
            if grid.rows <= most_rows {
                break;
            }
        }
        grid
    }

    fn how_many(&self, length: i32) -> usize {
        ((length + self.gap) / (self.tile + self.gap)).max(1) as usize
    }

    fn length(&self, count: usize) -> i32 {
        count as i32 * (self.tile + self.gap) - self.gap
    }

    fn width(&self) -> i32 {
        self.length(self.columns)
    }

    fn height(&self) -> i32 {
        self.length(self.rows)
    }

    fn tile(&self, index: usize) -> Rect {
        let step = self.tile + self.gap;
        let (column, row) = (index % self.columns, index / self.columns);
        Rect::at(column as i32 * step, row as i32 * step, self.tile, self.tile)
    }
}

/// Gives a window a new size without leaving `room`. It grows to both sides,
/// but only downwards, so that the gear stays under the mouse.
pub fn grow(window: Rect, size: Size, room: Rect) -> Rect {
    let (width, height) = (size.width as i32, size.height as i32);
    let left = window.left + (window.width() - width) / 2;
    let top = window.top;
    Rect::at(left.min(room.right - width).max(room.left), top.min(room.bottom - height).max(room.top), width, height)
}

/// The place for a new window, in the middle of `room`.
pub fn middle_of(room: Rect, size: Size) -> Rect {
    let top = room.top + (room.height() - size.height as i32) / 2;
    grow(Rect { top, ..room }, size, room)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Size = Size { width: 1920, height: 1040 };
    const NORMAL: Scale = Scale { dpi: 96 };

    fn layout(wallpapers: usize, screens: usize) -> Layout {
        let wallpapers: Vec<u32> = (1..=wallpapers as u32).collect();
        arrange(&Contents { wallpapers: &wallpapers, screens, has_settings: false, message: 0 }, ROOM, NORMAL)
    }

    #[test]
    fn it_starts_as_a_square_with_a_plus_in_the_middle() {
        let layout = layout(0, 1);
        assert_eq!(layout.window.width, layout.window.height);
        let (plus, size) = (layout.place_of(Item::Add).unwrap(), layout.window);
        assert_eq!(plus.left + plus.right, size.width as i32);
        assert_eq!(plus.top + plus.bottom, size.height as i32);
        assert_eq!(layout.items.len(), 4, "only the plus, the gear, hide and exit");
    }

    #[test]
    fn it_grows_with_every_wallpaper_first_wide_then_high() {
        let sizes: Vec<Size> = (0..5).map(|count| layout(count, 1).window).collect();
        assert!(sizes[0].width < sizes[1].width && sizes[1].width < sizes[2].width);
        assert_eq!(sizes[0].height, sizes[3].height);
        assert_eq!(sizes[3].width, sizes[4].width);
        assert!(sizes[4].height > sizes[3].height);
    }

    #[test]
    fn the_plus_comes_after_the_last_wallpaper() {
        let layout = layout(1, 1);
        let (wallpaper, plus) = (layout.place_of(Item::Wallpaper(1)).unwrap(), layout.place_of(Item::Add).unwrap());
        assert_eq!(wallpaper.top, plus.top);
        assert!(plus.left > wallpaper.right);
    }

    #[test]
    fn deleting_wins_over_selecting() {
        let layout = layout(1, 1);
        let delete = layout.place_of(Item::Delete(1)).unwrap();
        assert_eq!(layout.item_at(delete.left + 2, delete.top + 2), Some(Item::Delete(1)));
        assert_eq!(layout.item_at(delete.left - 20, delete.top + 40), Some(Item::Wallpaper(1)));
        assert_eq!(layout.item_at(1, 1), None);
    }

    #[test]
    fn screens_can_only_be_chosen_when_there_are_several() {
        assert_eq!(layout(1, 1).place_of(Item::Screen(0)), None);
        let layout = layout(1, 2);
        assert!(layout.place_of(Item::Screen(1)).unwrap().left > layout.place_of(Item::Screen(0)).unwrap().right);
    }

    #[test]
    fn even_a_hundred_wallpapers_fit_the_screen() {
        for (count, dpi) in [(12, 96), (40, 96), (100, 96), (40, 144)] {
            for has_settings in [false, true] {
                let wallpapers: Vec<u32> = (0..count).collect();
                let contents = Contents { wallpapers: &wallpapers, screens: 2, has_settings, message: 0 };
                let layout = arrange(&contents, ROOM, Scale { dpi });
                assert!(layout.window.width <= ROOM.width && layout.window.height <= ROOM.height, "{count} at {dpi}");
                assert_eq!(layout.items.len(), count as usize * 2 + 6 + has_settings as usize);
            }
        }
    }

    #[test]
    fn the_settings_open_below_the_tiles() {
        for (count, dpi) in [(0, 96), (0, 120), (3, 96), (9, 192), (30, 168)] {
            let wallpapers: Vec<u32> = (0..count).collect();
            let contents = |has_settings| Contents { wallpapers: &wallpapers, screens: 2, has_settings, message: 30 };
            let [closed, open] = [false, true].map(|is_open| arrange(&contents(is_open), ROOM, Scale { dpi }));
            assert_eq!(closed.place_of(Item::StartWithWindows), None);
            assert_eq!(closed.place_of(Item::Settings), open.place_of(Item::Settings), "the gear stays where it is");
            assert!(open.window.height > closed.window.height || count == 30, "{count} at {dpi}");

            let card = open.settings;
            assert!(card.top > open.message.bottom && card.bottom <= open.footer.top);
            assert!(card.left >= 0 && card.right <= open.window.width as i32);
            let check_box = open.place_of(Item::StartWithWindows).unwrap();
            assert!([check_box, open.memory, open.help].iter().all(|line| card.covers(line) && !line.is_empty()));
            assert!(check_box.bottom <= open.memory.top && open.memory.bottom <= open.help.top);
        }
    }

    #[test]
    fn the_keyboard_goes_from_the_gear_to_what_it_has_opened() {
        let contents = Contents { wallpapers: &[], screens: 1, has_settings: true, message: 0 };
        let items: Vec<Item> = arrange(&contents, ROOM, NORMAL).items.iter().map(|(item, _)| *item).collect();
        assert_eq!(items, [Item::Add, Item::Settings, Item::StartWithWindows, Item::Hide, Item::Exit]);
    }

    #[test]
    fn the_window_grows_sideways_and_downwards_but_stays_on_the_screen() {
        let room = Rect::at(0, 0, 1000, 800);
        let size = Size { width: 400, height: 300 };
        assert_eq!(grow(Rect::at(400, 300, 200, 200), size, room), Rect::at(300, 300, 400, 300));
        assert_eq!(grow(Rect::at(790, 590, 200, 200), size, room), Rect::at(600, 500, 400, 300));
        assert_eq!(middle_of(room, size), Rect::at(300, 250, 400, 300));
    }
}
