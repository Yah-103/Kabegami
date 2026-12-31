//! Hands back the memory that not every picture needs.
//!
//! Nearly all memory of the player belongs to the driver of the graphics card,
//! and much of it is used in turns. NVIDIA's driver has 24 places for its orders
//! to the decoder, so each of them is used once in 24 frames and lies around in
//! between. Sending everything away would help, but what every picture needs
//! comes straight back, and that costs time. So we find out what that is, and
//! send away only the rest.

use crate::platform::{memory, process};
use std::ops::Range;
use std::time::{Duration, Instant};

pub struct Housekeeper {
    /// So many pictures were shown since this round has begun.
    pictures: u32,
    /// The pages that every picture needs, in rising order.
    needed: Vec<usize>,
    /// The pages that are used in turns. Neighbours are in one range.
    in_turns: Vec<Range<usize>>,
    next_look: Instant,
    /// Then everything is found out again, because the needs may have changed.
    next_round: Instant,
}

impl Housekeeper {
    const FIRST_ROUND: Duration = Duration::from_secs(1);
    const ROUND: Duration = Duration::from_secs(30);
    /// Windows needs half a millisecond to list our pages.
    const LOOK_EVERY: Duration = Duration::from_secs(1);
    /// Halves need some things only for every other picture.
    const FIRST_SAMPLE: u32 = 2;
    /// This one is longer, because some things are needed for every third or
    /// fourth picture. They would come back all the time.
    const SECOND_SAMPLE: u32 = Self::FIRST_SAMPLE + 6;
    /// Then every place has been used since the second sample.
    const FULL_TURN: u32 = Self::SECOND_SAMPLE + 24;
    /// Each time takes 0.05 milliseconds. More often saves less than it costs.
    const TIDY_EVERY: u32 = 6;

    pub fn new() -> Self {
        Self::for_one_round(Self::FIRST_ROUND)
    }

    fn for_one_round(length: Duration) -> Self {
        let now = Instant::now();
        let (next_look, next_round) = (now + Self::LOOK_EVERY, now + length);
        Self { pictures: 0, needed: Vec::new(), in_turns: Vec::new(), next_look, next_round }
    }

    /// Wants to be called after every picture.
    pub fn tidy(&mut self) {
        let now = Instant::now();
        if now >= self.next_round {
            process::release_unused_memory();
            *self = Self::for_one_round(Self::ROUND);
            return;
        }
        self.pictures += 1;
        match self.pictures {
            Self::FIRST_SAMPLE => {
                self.needed = memory::private_pages();
                process::release_unused_memory();
            }
            // The two samples have used different places, so what is in both of
            // them is needed every time.
            Self::SECOND_SAMPLE => {
                let pages = memory::private_pages();
                self.needed.retain(|page| pages.binary_search(page).is_ok());
            }
            pictures if pictures == Self::FULL_TURN || now >= self.next_look => self.sweep(),
            pictures if pictures % Self::TIDY_EVERY == 0 => memory::hand_back(&self.in_turns),
            _ => {}
        }
    }

    /// Sends away what not every picture needs. Until all places have had their
    /// turn, it also remembers what that was.
    fn sweep(&mut self) {
        let mut pages = memory::private_pages();
        pages.retain(|page| self.needed.binary_search(page).is_err());
        let ranges = join(&pages, &self.needed);
        memory::hand_back(&ranges);
        if self.pictures <= Self::FULL_TURN {
            self.in_turns.extend(ranges);
        }
        self.next_look = Instant::now() + Self::LOOK_EVERY;
    }
}

/// Pages that follow each other become one range, because few calls are cheaper
/// than many. A single page between them may go along if it is not `needed`.
fn join(pages: &[usize], needed: &[usize]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for &page in pages {
        let is_near = |end: usize| page == end || page == end + 1 && needed.binary_search(&end).is_err();
        match ranges.last_mut() {
            Some(range) if is_near(range.end) => range.end = page + 1,
            _ => ranges.push(page..page + 1),
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::memory::PAGE;
    use crate::platform::process::run_alone;

    #[test]
    fn neighbours_are_joined() {
        assert_eq!(join(&[], &[]), []);
        assert_eq!(join(&[4, 7], &[]), [4..5, 7..8]);
        assert_eq!(join(&[1, 2, 3, 6, 7], &[]), [1..4, 6..8]);
    }

    #[test]
    fn a_page_between_two_ranges_goes_along_unless_it_is_needed() {
        assert_eq!(join(&[1, 3, 5, 6, 9], &[]), [1..7, 9..10]);
        assert_eq!(join(&[1, 3, 5, 6, 9], &[4]), [1..4, 5..7, 9..10]);
    }

    #[test]
    fn only_what_every_picture_needs_stays() {
        run_alone("player::housekeeper::tests::a_driver_with_24_places");
    }

    #[test]
    #[ignore = "only makes sense when `only_what_every_picture_needs_stays` runs it"]
    fn a_driver_with_24_places() {
        const PLACE: usize = 8 * PAGE;
        let mut always = vec![0u8; 100 * PAGE];
        let mut places = vec![0u8; 24 * PLACE];
        let mut only_once = vec![0u8; 500 * PAGE];
        let in_memory = |block: &[u8]| {
            let start = block.as_ptr() as usize / PAGE;
            let block = start..start + block.len() / PAGE;
            memory::private_pages().iter().filter(|page| block.contains(page)).count()
        };
        // With a slow video there is a look after every picture.
        for is_slow in [false, true] {
            let mut housekeeper = Housekeeper::for_one_round(Duration::ZERO);
            // The first picture begins the round, and the last one ends with tidying up.
            for picture in 0..=120 {
                always.fill(picture as u8);
                places[picture % 24 * PLACE..][..PLACE].fill(picture as u8);
                if picture == 60 {
                    only_once.fill(60);
                }
                if is_slow {
                    housekeeper.next_look = Instant::now();
                }
                housekeeper.tidy();
            }
            let (needed, in_turns) = (in_memory(&always), in_memory(&places));
            assert!(needed >= 99, "{needed} of 100 pages are there that every picture needs");
            assert!(in_turns <= 8, "{in_turns} pages of the places are left");
            housekeeper.next_look = Instant::now();
            housekeeper.tidy();
            assert_eq!(in_memory(&only_once), 0, "nobody has needed them for sixty pictures");
            let is_complete = always.iter().all(|byte| *byte == 120) && only_once.iter().all(|byte| *byte == 60);
            assert!(is_complete && places[5 * PLACE] == 101, "something got lost");
        }
    }
}
