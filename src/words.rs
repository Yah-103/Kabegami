//! Every word the user can read, in Indonesian and English.

use crate::converter::Failure;
use crate::player::Trouble;
use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// What the user prefers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LanguageChoice {
    /// The language of Windows.
    #[default]
    Automatic,
    Indonesian,
    English,
}

impl LanguageChoice {
    pub fn code(self) -> &'static str {
        match self {
            Self::Automatic => "auto",
            Self::Indonesian => "ar",
            Self::English => "en",
        }
    }

    pub fn from_code(code: &str) -> Self {
        match code {
            "ar" => Self::Indonesian,
            "en" => Self::English,
            _ => Self::Automatic,
        }
    }

    pub fn is_indonesian(self) -> bool {
        const PRIMARY_LANGUAGE: u16 = 0x3FF;
        const INDONESIAN: u16 = 0x21;
        match self {
            Self::Automatic => (unsafe { GetUserDefaultUILanguage() }) & PRIMARY_LANGUAGE == INDONESIAN,
            other => other == Self::Indonesian,
        }
    }

    /// Neither of our languages is written from right to left.
    pub fn is_right_to_left(self) -> bool {
        false
    }

    pub fn words(self) -> &'static Words {
        if self.is_indonesian() { &INDONESIAN } else { &ENGLISH }
    }
}

pub struct Words {
    pub open: &'static str,
    pub start_with_windows: &'static str,
    /// Shown in the other language, for people who ended up in the wrong one.
    pub other_language: &'static str,
    pub exit: &'static str,
    pub still_here_title: &'static str,
    pub still_here: &'static str,
    pub hide: &'static str,
    pub exit_hint: &'static str,
    pub add: &'static str,
    pub remove: &'static str,
    pub screen: &'static str,
    /// `{}` is the number of a screen.
    pub show_on: &'static str,
    pub right_click: &'static str,
    pub settings: &'static str,
    pub memory: &'static str,
    pub how_to_use: &'static str,
    /// `{}` is a number.
    pub megabytes: &'static str,
    pub videos: &'static str,
    pub all_files: &'static str,
    pub cannot_start: &'static str,
    pub not_as_administrator: &'static str,
    no_room: &'static str,
    cannot_play: &'static str,
    not_a_video: &'static str,
    missing_codec: &'static str,
    damaged: &'static str,
    disk_full: &'static str,
    no_encoder: &'static str,
    no_sandbox: &'static str,
}

impl Words {
    pub fn failure(&self, failure: Failure) -> &'static str {
        match failure {
            Failure::NotAVideo | Failure::NotHere => self.not_a_video,
            Failure::MissingCodec => self.missing_codec,
            Failure::Damaged => self.damaged,
            Failure::DiskFull => self.disk_full,
            Failure::NoEncoder => self.no_encoder,
            Failure::NoSandbox => self.no_sandbox,
        }
    }

    pub fn trouble(&self, trouble: Trouble) -> &'static str {
        match trouble {
            Trouble::NoRoom => self.no_room,
            Trouble::CannotPlay => self.cannot_play,
        }
    }
}

static ENGLISH: Words = Words {
    open: "Open",
    start_with_windows: "Start with Windows",
    other_language: "Indonesia",
    exit: "Exit",
    still_here_title: "Still here",
    still_here: "Your wallpaper keeps playing. Click this icon to open the window again.",
    hide: "Hide. The wallpaper keeps playing",
    exit_hint: "Exit and bring your normal wallpaper back",
    add: "Choose a video or a GIF",
    remove: "Remove. Your own file stays where it is",
    screen: "Show the wallpaper on this screen",
    show_on: "Show on screen {}",
    right_click: "Right-click to choose a screen",
    settings: "Settings",
    memory: "Memory in use",
    how_to_use: "How to use:\n1. Click + or drop a video/GIF\n2. Click a picture to use it\n3. Right-click: one screen only\n4. Numbers below: screens on/off\n5. x on a picture: remove\n6. - button: hide",
    megabytes: "{} MB",
    videos: "Videos and GIFs",
    all_files: "All files",
    cannot_start: "The program could not start. Please try again in a moment.",
    not_as_administrator: "Please open the program with an ordinary double click, not as administrator. It does not need these rights. If this message comes back, restart the computer.",
    no_room: "Windows did not make room for the wallpaper behind the desktop icons. Please restart the computer.",
    cannot_play: "The graphics card could not play the wallpaper. A driver update may help.",
    not_a_video: "Windows cannot read this file as a video.",
    missing_codec: "Windows is missing the codec for this video. For HEVC or AV1 it is in the Microsoft Store.",
    damaged: "This video is damaged and stops in the middle.",
    disk_full: "There is not enough free space on the disk.",
    no_encoder: "This video could not be prepared on this computer.",
    no_sandbox: "Windows could not isolate this video from your files, so it was not opened. If this program is on a network drive, copy it to your computer.",
};

static INDONESIAN: Words = Words {
    open: "Buka",
    start_with_windows: "Jalankan saat Windows mulai",
    other_language: "English",
    exit: "Keluar",
    still_here_title: "Masih di sini",
    still_here: "Wallpaper tetap diputar. Klik ikon ini untuk membuka jendela lagi.",
    hide: "Sembunyikan, wallpaper tetap jalan",
    exit_hint: "Keluar, wallpaper biasa kembali",
    add: "Pilih video atau GIF",
    remove: "Hapus. File aslimu tetap ada",
    screen: "Tampilkan di layar ini",
    show_on: "Tampilkan di layar {}",
    right_click: "Klik kanan untuk pilih layar",
    settings: "Setelan",
    memory: "Memori terpakai",
    how_to_use: "Cara pakai:\n1. Klik + atau seret video/GIF\n2. Klik gambar untuk memasang\n3. Klik kanan: pilih per layar\n4. Angka di bawah: layar on/off\n5. x di gambar: hapus\n6. Tombol - : sembunyikan",
    megabytes: "{} MB",
    videos: "Video dan GIF",
    all_files: "Semua file",
    cannot_start: "Program gagal dimulai. Coba lagi sebentar.",
    not_as_administrator: "Buka program dengan klik ganda biasa, bukan sebagai administrator. Kalau pesan ini muncul lagi, restart komputer.",
    no_room: "Windows tidak memberi tempat untuk wallpaper. Restart komputer.",
    cannot_play: "Kartu grafis tidak bisa memutar wallpaper. Coba update driver.",
    not_a_video: "Windows tidak bisa membaca file ini.",
    missing_codec: "Codec video ini belum ada. Untuk HEVC atau AV1, cek Microsoft Store.",
    damaged: "Video ini rusak dan berhenti di tengah.",
    disk_full: "Ruang disk tidak cukup.",
    no_encoder: "Video ini tidak bisa disiapkan di komputer ini.",
    no_sandbox: "Windows tidak bisa mengisolasi video ini, jadi tidak dibuka. Salin program ke komputer ini.",
};
