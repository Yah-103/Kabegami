//! The queue of videos that wait for their light copy. One at a time, because
//! two at once would be no faster and make the computer sluggish.

use crate::converter::Failure;
use crate::platform::log;
use crate::platform::process::Family;
use crate::porter::Job;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::process::Child;

#[derive(Default)]
pub struct Workshop {
    /// The porter, which ends when the wallpaper is ready.
    running: Option<(u32, Child)>,
    waiting: VecDeque<Job>,
}

impl Workshop {
    pub fn add(&mut self, job: Job, family: &Family) {
        let is_known = self.current().is_some_and(|id| id == job.id) || self.waiting.iter().any(|j| j.id == job.id);
        if !is_known {
            self.waiting.push_back(job);
            self.start_next(family);
        }
    }

    pub fn cancel(&mut self, id: u32, family: &Family) {
        self.waiting.retain(|job| job.id != id);
        if self.current() == Some(id) {
            self.stop();
            self.start_next(family);
        }
    }

    /// Ends what is being done right now, and only that.
    pub fn stop(&mut self) {
        if let Some((_, mut porter)) = self.running.take() {
            // The converter ends together with its porter.
            let _ = porter.kill();
            let _ = porter.wait();
        }
    }

    pub fn process(&self) -> Option<&Child> {
        self.running.as_ref().map(|(_, porter)| porter)
    }

    /// If a wallpaper has been finished, tells which one it was and how it went,
    /// and starts with the next video.
    pub fn take_result(&mut self, family: &Family) -> Option<(u32, Result<(), Failure>)> {
        let (id, porter) = self.running.as_mut()?;
        let status = porter.try_wait().ok()??;
        let result = match Failure::from_exit_code(status.code().unwrap_or(-1) as u32) {
            None => Ok(()),
            Some(failure) => Err(failure),
        };
        let id = *id;
        self.running = None;
        self.start_next(family);
        Some((id, result))
    }

    /// The wallpaper that is being prepared right now.
    pub fn current(&self) -> Option<u32> {
        self.running.as_ref().map(|(id, _)| *id)
    }

    fn start_next(&mut self, family: &Family) {
        while self.running.is_none()
            && let Some(job) = self.waiting.pop_front()
        {
            let mut arguments = vec![OsString::from("--porter")];
            arguments.extend(job.to_arguments());
            match family.spawn(&arguments) {
                Ok(porter) => self.running = Some((job.id, porter)),
                Err(error) => log::line(&format!("cannot start the porter: {error}")),
            }
        }
    }
}
