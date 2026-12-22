//! What the game printed since it was last started.
use crate::store::now;
use serde::Serialize;
use std::collections::VecDeque;

const KEPT: usize = 8000;
const LONGEST: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, Serialize)]
pub struct Line {
    pub n: u64,
    pub time: u64,
    pub level: Level,
    pub text: String,
}

pub struct Log {
    lines: VecDeque<Line>,
    /// Numbers go on over restarts, so that a page can tell new lines from ones it has.
    next: u64,
    last: Level,
    secret: Option<String>,
}

/// Takes the secret out of a text.
pub fn redact(text: &str, secret: Option<&str>) -> String {
    secret.map_or_else(|| text.to_owned(), |s| text.replace(s, "[hidden]"))
}

/// The level in a line such as `[14:21:55] [Render thread/WARN]: text`. Other lines, as in a stack trace, have none.
fn level_of(text: &str) -> Option<Level> {
    if text.starts_with("Exception in thread") || text.starts_with("Error: ") || text.starts_with("# A fatal error") {
        return Some(Level::Error);
    }
    let head = text.strip_prefix('[')?.split_once("]:")?.0;
    match head.rsplit_once('/')?.1.trim_end_matches(']') {
        "FATAL" | "ERROR" => Some(Level::Error),
        "WARN" => Some(Level::Warn),
        "INFO" | "DEBUG" | "TRACE" => Some(Level::Info),
        _ => None,
    }
}

impl Log {
    pub fn new() -> Self {
        Self { lines: VecDeque::new(), next: 1, last: Level::Info, secret: None }
    }

    /// Begins a new run.
    pub fn restart(&mut self) {
        *self = Self { next: self.next, ..Self::new() };
    }

    /// From now on this text never gets into the log.
    pub fn hide(&mut self, secret: Option<String>) {
        self.secret = secret;
    }

    /// Adds a line of the game's.
    pub fn game(&mut self, text: &str) {
        self.last = level_of(text).unwrap_or(self.last);
        self.push(self.last, text);
    }

    /// Adds a line of the launcher's own.
    pub fn say(&mut self, level: Level, text: &str) {
        self.push(level, &format!("[Web Launcher] {text}"));
    }

    fn push(&mut self, level: Level, text: &str) {
        let mut text = redact(text, self.secret.as_deref());
        text.truncate(text.floor_char_boundary(LONGEST));
        if self.lines.len() == KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { n: self.next, time: now(), level, text });
        self.next += 1;
    }

    pub fn last_n(&self) -> u64 {
        self.next - 1
    }

    /// Up to `limit` lines after line `n`.
    pub fn after(&self, n: u64, limit: usize) -> Vec<Line> {
        let from = self.lines.partition_point(|l| l.n <= n);
        self.lines.range(from..).take(limit).cloned().collect()
    }

    /// The last `limit` lines before line `n`.
    pub fn before(&self, n: u64, limit: usize) -> Vec<Line> {
        let to = self.lines.partition_point(|l| l.n < n);
        self.lines.range(to.saturating_sub(limit)..to).cloned().collect()
    }

    pub fn texts(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.text.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_pages_and_secrets() {
        let mut log = Log::new();
        log.game("[14:21:55] [main/INFO]: old");
        log.restart();
        log.hide(Some("abcdef".into()));
        log.game("[14:21:55] [Render thread/WARN]: token abcdef");
        log.game("\tat a stack trace");
        log.game("[14:21:55] [Worker-Main-6/INFO]: [x/ERROR]: fine");
        let lines = log.before(u64::MAX, 10);
        assert_eq!(lines.iter().map(|l| l.level).collect::<Vec<_>>(), [Level::Warn, Level::Warn, Level::Info]);
        assert_eq!(lines[0].text, "[14:21:55] [Render thread/WARN]: token [hidden]");
        assert_eq!(lines[0].n, 2, "numbers go on over restarts");
        assert_eq!(log.before(4, 1)[0].n, 3);
        assert_eq!(log.after(3, 10)[0].n, 4);
        for _ in 0..KEPT {
            log.game("x");
        }
        assert_eq!(log.before(u64::MAX, KEPT * 2).len(), KEPT);
    }
}
