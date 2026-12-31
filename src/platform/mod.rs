//! Thin, safe wrappers around the parts of Windows that several roles share.

pub mod autostart;
pub mod controls;
mod empty_desktop;
pub mod geometry;
pub mod gpu;
pub mod icon;
pub mod log;
pub mod memory;
pub mod paths;
pub mod process;
pub mod rights;
pub mod sandbox;
pub mod screens;
pub mod system;
pub mod window;
