//! The colors of the panel: always dark blue.

/// `0xAARRGGBB`
pub type Color = u32;

pub struct Theme {
    pub is_dark: bool,
    pub background: Color,
    /// An empty tile, and buttons under the mouse.
    pub surface: Color,
    pub surface_hot: Color,
    pub text: Color,
    pub quiet_text: Color,
    /// Whatever is switched on.
    pub accent: Color,
    pub on_accent: Color,
    pub danger: Color,
}

/// The color of the program.
pub const ACCENT: Color = 0xFF4DA3FF;

static DARK_BLUE: Theme = Theme {
    is_dark: true,
    background: 0xFF0B1630,
    surface: 0xFF142445,
    surface_hot: 0xFF1D3261,
    text: 0xFFE6EEFF,
    quiet_text: 0xFF8A9CC4,
    accent: ACCENT,
    on_accent: 0xFF06122B,
    danger: 0xFFE5484D,
};

pub fn current() -> &'static Theme {
    &DARK_BLUE
}
