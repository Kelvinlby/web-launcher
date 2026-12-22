//! Slows down guessing without letting a guesser lock the owner out.
//!
//! Attempts are counted per source. A browser that has fully signed in before carries a device cookie and has a count
//! of its own, which strangers cannot raise. Strangers share a count, whose longest delay is short enough to wait for.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A browser that has signed in here before.
    Device(String),
    /// Someone signed in who is asked for the password again.
    Session(String),
    /// An address as told by a reverse proxy.
    Address(String),
    /// All requests that came through a reverse proxy, in case it lets clients make up their address.
    Proxied,
    /// All requests that did not, such as through an SSH tunnel.
    Direct,
}

pub struct Policy {
    /// Failures before the first delay, which is one second and doubles from there.
    pub free: u32,
    pub longest_ms: u64,
    /// A count is dropped after this long without an attempt.
    pub forget_ms: u64,
}

const MINUTE: u64 = 60_000;

pub fn password(source: &Source) -> Policy {
    let (free, longest_ms) = match source {
        Source::Device(_) | Source::Session(_) | Source::Address(_) => (5, 5 * MINUTE),
        // About 8600 guesses a day at most, hopeless against 10 characters and a second factor.
        Source::Proxied => (30, MINUTE / 6),
        Source::Direct => (5, MINUTE / 2),
    };
    Policy { free, longest_ms, forget_ms: 60 * MINUTE }
}

/// Only reached with the right password. At 4 guesses an hour, 3 of a million codes being valid, a guesser has a
/// chance of 1 in 10 after a year. Passkeys are not limited, so they still work meanwhile.
pub fn second(_: &Source) -> Policy {
    Policy { free: 5, longest_ms: 15 * MINUTE, forget_ms: 24 * 60 * MINUTE }
}

struct Count {
    failures: u32,
    last: u64,
}

pub struct Limiter {
    policy: fn(&Source) -> Policy,
    counts: HashMap<Source, Count>,
}

impl Limiter {
    pub fn new(policy: fn(&Source) -> Policy) -> Self {
        Self { policy, counts: HashMap::new() }
    }

    /// Counts a failure up front, so that attempts sent all at once do not slip through; `succeeded` takes it back.
    /// Otherwise gives the milliseconds to wait. A refused attempt does not lengthen the delay.
    pub fn attempt(&mut self, sources: &[Source], now: u64) -> Result<(), u64> {
        let policy = self.policy;
        self.counts.retain(|source, count| now.saturating_sub(count.last) < policy(source).forget_ms);
        let wait = sources.iter().filter_map(|source| {
            let count = self.counts.get(source)?;
            let Policy { free, longest_ms, .. } = policy(source);
            let over = count.failures.checked_sub(free)?;
            let delay = 1000u64.checked_shl(over.min(30)).unwrap_or(u64::MAX).min(longest_ms);
            // A clock that was set back must not lengthen the wait.
            Some(delay.saturating_sub(now.saturating_sub(count.last))).filter(|&wait| wait > 0)
        });
        if let Some(wait) = wait.max() {
            return Err(wait);
        }
        for source in sources {
            let count = self.counts.entry(source.clone()).or_insert(Count { failures: 0, last: now });
            count.failures = count.failures.saturating_add(1);
            count.last = now;
        }
        Ok(())
    }

    pub fn succeeded(&mut self, sources: &[Source]) {
        for source in sources {
            self.counts.remove(source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_to_a_limit_and_are_forgotten() {
        let mut limiter = Limiter::new(password);
        let me = [Source::Device("a".into())];
        let mut now = 1_000_000;
        for _ in 0..5 {
            assert_eq!(limiter.attempt(&me, now), Ok(()));
        }
        for expected in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
            assert_eq!(limiter.attempt(&me, now), Err(expected * 1000));
            assert_eq!(limiter.attempt(&me, now + expected * 1000 - 1), Err(1));
            now += expected * 1000;
            assert_eq!(limiter.attempt(&me, now), Ok(()));
        }
        now += 60 * MINUTE;
        for _ in 0..5 {
            assert_eq!(limiter.attempt(&me, now), Ok(()));
        }
        limiter.succeeded(&me);
        assert_eq!(limiter.attempt(&me, now), Ok(()));
    }

    #[test]
    fn a_flood_leaves_known_browsers_alone_and_the_wait_short() {
        let mut limiter = Limiter::new(password);
        let mut let_through = 0;
        // Ten made-up addresses a second for an hour.
        for i in 0..36_000u64 {
            let from = [Source::Address(i.to_string()), Source::Proxied];
            let_through += limiter.attempt(&from, i * 100).is_ok() as u32;
        }
        assert!((300..420).contains(&let_through), "{let_through}");
        assert!(limiter.counts.len() < 420);
        let now = 3_600_000;
        assert_eq!(limiter.attempt(&[Source::Device("owner".into())], now), Ok(()));
        assert_eq!(limiter.attempt(&[Source::Direct], now), Ok(()));
        assert!(limiter.attempt(&[Source::Address("new".into()), Source::Proxied], now).unwrap_err() <= 10_000);
    }

    #[test]
    fn a_clock_set_back_does_not_block() {
        let mut limiter = Limiter::new(second);
        for _ in 0..6 {
            let _ = limiter.attempt(&[Source::Direct], 10_000_000);
        }
        assert_eq!(limiter.attempt(&[Source::Direct], 1000), Err(1000));
    }
}
