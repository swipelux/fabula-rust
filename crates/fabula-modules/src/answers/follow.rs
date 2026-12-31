//! Threads in channels where a reply needs not name us, as we were named there a while ago. Held in memory alone: after a start a thread waits to be
//! named in again.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// After so many replies it takes a name again.
const MOST: u32 = 10;
/// So many in a row that were meant for somebody else: people went on to talk among themselves.
const QUIET: u32 = 3;

pub struct Followed {
    hours: Duration,
    threads: Mutex<BTreeMap<(String, String), Thread>>,
}

struct Thread {
    named: Instant,
    heard: u32,
    silent: u32,
}

impl Followed {
    pub fn new(hours: u64) -> Self {
        Self { hours: Duration::from_secs(hours * 3600), threads: Mutex::default() }
    }

    fn threads(&self) -> MutexGuard<'_, BTreeMap<(String, String), Thread>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// We were named there: it is followed from now on, and all counts begin anew.
    pub fn named(&self, channel: &str, thread: &str, now: Instant) {
        if self.hours.is_zero() {
            return;
        }
        let mut threads = self.threads();
        threads.retain(|_, thread| now.duration_since(thread.named) < self.hours);
        threads.insert((channel.into(), thread.into()), Thread { named: now, heard: 0, silent: 0 });
    }

    /// Whether a reply there is heard. Each that is counts.
    pub fn is(&self, channel: &str, thread: &str, now: Instant) -> bool {
        let mut threads = self.threads();
        let Some(thread) = threads.get_mut(&(channel.to_owned(), thread.to_owned())) else { return false };
        let heard =
            now.duration_since(thread.named) < self.hours && thread.heard < MOST && thread.silent < QUIET;
        thread.heard += u32::from(heard);
        heard
    }

    /// We may not speak there.
    pub fn forget(&self, channel: &str, thread: &str) {
        self.threads().remove(&(channel.to_owned(), thread.to_owned()));
    }

    pub fn was_silent(&self, channel: &str, thread: &str) {
        self.change(channel, thread, |thread| thread.silent += 1);
    }

    pub fn answered(&self, channel: &str, thread: &str) {
        self.change(channel, thread, |thread| thread.silent = 0);
    }

    fn change(&self, channel: &str, thread: &str, change: impl FnOnce(&mut Thread)) {
        if let Some(thread) = self.threads().get_mut(&(channel.to_owned(), thread.to_owned())) {
            change(thread);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_is_followed_for_a_while_and_not_when_people_went_on_among_themselves() {
        let begun = Instant::now();
        let later = |minutes: u64| begun + Duration::from_secs(minutes * 60);
        let followed = Followed::new(4);
        assert!(!followed.is("C1", "1.0", begun), "we were not named there");
        followed.named("C1", "1.0", begun);
        assert!(followed.is("C1", "1.0", later(239)));
        assert!(!followed.is("C1", "2.0", later(1)) && !followed.is("C2", "1.0", later(1)));
        assert!(!followed.is("C1", "1.0", later(240)));
        for _ in 0..2 {
            followed.was_silent("C1", "1.0");
        }
        followed.answered("C1", "1.0");
        for _ in 0..2 {
            followed.was_silent("C1", "1.0");
        }
        assert!(followed.is("C1", "1.0", later(1)));
        followed.was_silent("C1", "1.0");
        assert!(!followed.is("C1", "1.0", later(1)));
        followed.named("C1", "1.0", begun);
        assert_eq!((0..20).filter(|_| followed.is("C1", "1.0", later(1))).count(), 10);
        followed.named("C1", "1.0", begun);
        followed.forget("C1", "1.0");
        assert!(!followed.is("C1", "1.0", begun));
        let never = Followed::new(0);
        never.named("C1", "1.0", begun);
        assert!(!never.is("C1", "1.0", begun));
    }
}
