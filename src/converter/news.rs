//! What the converter tells the porter.
//!
//! The converter sits in the sandbox, where window messages and the log file
//! are out of reach. A pipe is not. One line of text per message: a number is
//! the progress in percent, anything else belongs into the log.
//!
//! Whoever takes over the converter can write here as well. So the porter reads
//! only so much at once, and nothing in here can do more than fill a few lines
//! of the log.

use crate::platform::log;
use std::fs::File;
use std::io::{PipeReader, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::sync::OnceLock;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::PeekNamedPipe;

static PORTER: OnceLock<File> = OnceLock::new();

/// From now on [`tell`] and the log go to the porter.
pub fn start(porter: File) {
    let _ = PORTER.set(porter);
    log::start_with(tell);
}

pub fn tell(text: &str) {
    if let Some(mut porter) = PORTER.get() {
        let _ = porter.write_all(format!("{}\n", text.replace('\n', " ")).as_bytes());
    }
}

/// What the porter has heard.
#[derive(Debug, Default, PartialEq)]
pub struct News {
    /// Only the newest number counts.
    pub percent: Option<u8>,
    pub notes: Vec<String>,
}

/// The porter's end of the pipe.
pub struct Inbox {
    pipe: PipeReader,
    /// The beginning of a line that is still on its way.
    unread: Vec<u8>,
    /// How many more notes we are willing to take.
    patience: usize,
}

/// A normal video causes two or three.
const MOST_NOTES: usize = 50;
/// Bytes. Longer lines get cut into pieces.
const LONGEST_LINE: usize = 1000;
/// Bytes per look, or somebody could keep the porter busy for ever.
const MOST_AT_ONCE: usize = 64 * 1024;

impl Inbox {
    pub fn new(pipe: PipeReader) -> Self {
        Self { pipe, unread: Vec::new(), patience: MOST_NOTES }
    }

    /// What has arrived since the last look. Never waits.
    pub fn look(&mut self) -> News {
        let mut news = News::default();
        let mut bytes = [0; 4096];
        for _ in 0..MOST_AT_ONCE / bytes.len() {
            if !self.has_mail() {
                break;
            }
            let length = self.pipe.read(&mut bytes).unwrap_or(0);
            for &byte in &bytes[..length] {
                if byte != b'\n' {
                    self.unread.push(byte);
                }
                if byte == b'\n' || self.unread.len() == LONGEST_LINE {
                    self.finish_line(&mut news);
                }
            }
        }
        news
    }

    fn has_mail(&self) -> bool {
        let mut waiting = 0;
        let pipe = HANDLE(self.pipe.as_raw_handle());
        unsafe { PeekNamedPipe(pipe, None, 0, None, Some(&mut waiting), None) }.is_ok() && waiting > 0
    }

    fn finish_line(&mut self, news: &mut News) {
        let line = std::mem::take(&mut self.unread);
        // Without these a line could pretend to be several.
        let line: String = String::from_utf8_lossy(&line).chars().filter(|c| !c.is_control()).collect();
        if let Ok(percent) = line.parse::<u8>() {
            news.percent = Some(percent.min(99));
        } else if self.patience > 0 {
            self.patience -= 1;
            news.notes.push(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news_from(bytes: &[u8]) -> News {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let mut inbox = Inbox::new(reader);
        assert_eq!(inbox.look(), News::default(), "no mail, and no waiting for it");
        let mut news = News::default();
        for part in bytes.chunks(1000) {
            writer.write_all(part).unwrap();
            let more = inbox.look();
            news.percent = more.percent.or(news.percent);
            news.notes.extend(more.notes);
        }
        news
    }

    #[test]
    fn numbers_are_progress_and_words_are_notes() {
        let news = news_from("3\n4\nwallpaper is ready: 1920x1080\nفيديو\n5\n6".as_bytes());
        assert_eq!(news.percent, Some(5), "the 6 has not arrived completely");
        assert_eq!(news.notes, ["wallpaper is ready: 1920x1080", "فيديو"]);
    }

    #[test]
    fn a_liar_gets_nowhere() {
        assert_eq!(news_from(b"250\n").percent, Some(99));
        assert_eq!(news_from(b"nice\r\x1B[2J\x00 try\n").notes, ["nice[2J try"]);
        assert_eq!(news_from(&b"spam\n".repeat(5000)).notes.len(), MOST_NOTES);
        let endless = news_from(&[b'x'; 200_000]);
        assert!(endless.notes.len() <= MOST_NOTES && endless.notes.iter().all(|note| note.len() == LONGEST_LINE));
    }
}
