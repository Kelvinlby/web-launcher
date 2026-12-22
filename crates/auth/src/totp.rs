//! Codes from an authenticator app: RFC 6238 with SHA-1, 6 digits and 30 seconds, the only variant that every app reads.

use ring::hmac;
use subtle::ConstantTimeEq;

const STEP_MS: u64 = 30_000;

#[derive(Debug, PartialEq)]
pub enum Check {
    /// The time step of the code. Store it: no code of this step or an earlier one may be accepted again.
    Good(u64),
    Used,
    Wrong,
}

pub fn code(secret: &[u8], step: u64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let tag = tag.as_ref();
    let at = (tag[19] & 15) as usize;
    let number = u32::from_be_bytes([tag[at], tag[at + 1], tag[at + 2], tag[at + 3]]) & 0x7fff_ffff;
    format!("{:06}", number % 1_000_000)
}

pub fn step(now: u64) -> u64 {
    now / STEP_MS
}

/// Accepts the current code and its neighbours, for clocks that are up to 30 seconds off.
pub fn check(secret: &[u8], given: &str, now: u64, last_step: u64) -> Check {
    let now = step(now);
    let mut result = Check::Wrong;
    for step in now.saturating_sub(1)..=now + 1 {
        if bool::from(code(secret, step).as_bytes().ct_eq(given.as_bytes())) {
            result = if step > last_step { Check::Good(step) } else { Check::Used };
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn matches_the_rfc() {
        // RFC 6238 appendix B, cut to 6 digits.
        for (seconds, expected) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1111111111, "050471"),
            (1234567890, "005924"),
            (2000000000, "279037"),
            (20000000000, "353130"),
        ] {
            assert_eq!(code(SECRET, step(seconds * 1000)), expected);
        }
    }

    #[test]
    fn allows_one_step_of_drift_and_each_code_once() {
        let now = 1_234_567_890_000;
        let at = step(now);
        assert_eq!(check(SECRET, &code(SECRET, at - 2), now, 0), Check::Wrong);
        assert_eq!(check(SECRET, &code(SECRET, at - 1), now, 0), Check::Good(at - 1));
        assert_eq!(check(SECRET, &code(SECRET, at), now, at - 1), Check::Good(at));
        assert_eq!(check(SECRET, &code(SECRET, at + 1), now, at), Check::Good(at + 1));
        assert_eq!(check(SECRET, &code(SECRET, at + 2), now, 0), Check::Wrong);
        assert_eq!(check(SECRET, &code(SECRET, at), now, at), Check::Used);
        assert_eq!(check(SECRET, &code(SECRET, at - 1), now, at), Check::Used);
        assert_eq!(check(SECRET, "", now, 0), Check::Wrong);
    }
}
