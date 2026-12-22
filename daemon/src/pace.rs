//! Decides how many frames may be under way to the page. Too few and a distant server cannot reach 60 fps; too many and
//! a slow link builds up delay. The right number is what the link carries in the shortest time a frame took lately, which
//! is its own delay without what queues in it.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_micros(16_667);
/// How long a shortest time counts. After that it is measured again, since routes change.
const TRUST: Duration = Duration::from_secs(15);
/// More than the shortest time by this means frames are queueing.
const QUEUE: Duration = Duration::from_millis(15);

pub struct Pace {
    /// Frames under way, by number, and when they left.
    sent: VecDeque<(u32, Instant)>,
    shortest: Duration,
    measured: Instant,
    /// The time between frames at the page, smoothed: what the link really carries.
    between: Duration,
    last: Instant,
    probe: Probe,
}

/// Measures the shortest time again on a link that is never empty: lets everything arrive, then sends one frame alone.
#[derive(PartialEq)]
enum Probe {
    No,
    Emptying,
    Alone(u32),
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self { sent: VecDeque::new(), shortest: Duration::ZERO, measured: now, between: FRAME, last: now, probe: Probe::No }
    }

    pub fn sent(&mut self, frame: u32, now: Instant) {
        if self.probe == Probe::Emptying && self.sent.is_empty() {
            self.probe = Probe::Alone(frame);
        }
        self.sent.push_back((frame, now));
    }

    /// The page has drawn every frame up to this one.
    pub fn drawn(&mut self, frame: u32, now: Instant) {
        let (mut took, mut count) = (None, 0);
        while let Some((_, left)) = self.sent.pop_front_if(|(n, _)| *n <= frame) {
            took = Some(now - left);
            count += 1;
        }
        let Some(took) = took else { return };
        let each = ((now - self.last) / count).min(Duration::from_millis(200));
        self.between = (self.between * 7 + each) / 8;
        self.last = now;
        let probed = matches!(self.probe, Probe::Alone(n) if n <= frame);
        let old = now - self.measured > TRUST;
        if took <= self.shortest || self.shortest.is_zero() || probed || old && took < self.shortest + QUEUE {
            (self.shortest, self.measured, self.probe) = (took, now, Probe::No);
        } else if old && self.probe == Probe::No {
            self.probe = Probe::Emptying;
        }
    }

    /// Whether the next frame has to wait.
    pub fn full(&self) -> bool {
        let covers = self.shortest.as_micros().div_ceil(self.between.max(FRAME).as_micros()) as usize;
        self.sent.len() > if self.probe == Probe::No { (1 + covers).min(40) } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a link that takes `delay` one way and back, and `each` for a frame; returns the fps and the last frame's age.
    fn run(delay: u64, each: u64, seconds: u64) -> (u64, u64) {
        let start = Instant::now();
        let ms = |t: u64| start + Duration::from_millis(t);
        let (mut pace, mut free, mut acks, mut frames, mut age) = (Pace::new(start), 0, VecDeque::new(), 0u32, 0);
        for t in 0..seconds * 1000 {
            while let Some((n, left, _)) = acks.pop_front_if(|a: &mut (u32, u64, u64)| a.2 <= t) {
                pace.drawn(n, ms(t));
                age = t - left;
            }
            if t % 17 == 0 && !pace.full() {
                frames += 1;
                pace.sent(frames, ms(t));
                free = free.max(t) + each;
                acks.push_back((frames, t, free + delay));
            }
        }
        (frames as u64 / seconds, age)
    }

    #[test]
    fn a_distant_server_keeps_its_frame_rate() {
        for delay in [2, 40, 100, 250] {
            assert!(run(delay, 1, 40).0 >= 55, "{delay} ms: {:?}", run(delay, 1, 40));
        }
    }

    #[test]
    fn a_slow_link_lowers_the_frame_rate_instead_of_building_up_delay() {
        for delay in [2, 100] {
            let (fps, age) = run(delay, 40, 90);
            assert!((20..=26).contains(&fps) && age < delay + 40 * 10, "{delay} ms: {fps} fps, {age} ms");
        }
    }
}
