//! What this server has, and what the game may use of it.
use serde::Serialize;
use std::fs;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub cpu: String,
    pub cores: usize,
    pub memory_bytes: u64,
}

/// What Java needs beyond its heap, measured with the game.
pub const BESIDE_HEAP_MB: u32 = 1024;
/// Left for the system, Web Launcher and the picture's data.
const SYSTEM_MB: u32 = 768;

fn field(text: &str, name: &str) -> Option<String> {
    let line = text.lines().find(|l| l.starts_with(name))?;
    Some(line.split_once(':')?.1.trim().to_owned())
}

/// A line of /proc/meminfo or /proc/PID/status, in bytes.
pub fn kilobytes(text: &str, name: &str) -> Option<u64> {
    Some(field(text, name)?.trim_end_matches("kB").trim().parse::<u64>().ok()? * 1024)
}

impl Machine {
    pub fn look() -> Self {
        let read = |path| fs::read_to_string(path).unwrap_or_default();
        let memory = kilobytes(&read("/proc/meminfo"), "MemTotal").unwrap_or(2 << 30);
        // A container may have less than the machine under it.
        let limit = read("/sys/fs/cgroup/memory.max").trim().parse().unwrap_or(u64::MAX);
        Self {
            cpu: field(&read("/proc/cpuinfo"), "model name").unwrap_or_else(|| "Unknown processor".into()),
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            memory_bytes: memory.min(limit),
        }
    }

    fn memory_mb(&self) -> u32 {
        (self.memory_bytes >> 20) as u32
    }

    /// The largest heap that leaves the system enough.
    pub fn most_heap_mb(&self) -> u32 {
        (self.memory_mb().saturating_sub(BESIDE_HEAP_MB + SYSTEM_MB) / 256 * 256).max(1024)
    }

    pub fn default_heap_mb(&self) -> u32 {
        // Rounded up, as a machine sold with 8 GB reports a little less.
        (self.memory_mb().div_ceil(1024) * 256).clamp(1024, 4096).min(self.most_heap_mb())
    }

    pub fn default_view_distance(&self) -> u32 {
        match (self.default_heap_mb(), self.cores) {
            (2048.., 4..) => 12,
            (_, 2..) => 10,
            _ => 8,
        }
    }

    pub fn default_simulation_distance(&self) -> u32 {
        if self.cores >= 4 { 8 } else { 6 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_fit_the_machine() {
        let heap = |mb: u64| {
            let machine = Machine { cpu: String::new(), cores: 4, memory_bytes: mb << 20 };
            (machine.default_heap_mb(), machine.most_heap_mb())
        };
        assert_eq!(heap(1900), (1024, 1024));
        assert_eq!(heap(3900), (1024, 2048));
        assert_eq!(heap(7900), (2048, 6144 - 256));
        assert_eq!(heap(64000), (4096, 62208));
    }
}
