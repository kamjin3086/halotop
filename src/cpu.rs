//! CPU utilization (/proc/stat) + system memory/load (/proc/meminfo, /proc/loadavg).

use std::fs;
type Counters = (u64, u64);

#[derive(Default)]
pub struct CpuSampler {
    previous: Option<Counters>,
    pub cpu_percent: Option<f64>,
    pub cores: Vec<Core>,
    unavailable: bool,
}

pub struct Core {
    pub id: usize,
    counters: Counters,
    pub percent: Option<f64>,
}

fn usage((total, idle): Counters, previous: Counters) -> Option<f64> {
    let elapsed = total.checked_sub(previous.0)?;
    let idle = idle.checked_sub(previous.1)?;
    let busy = elapsed.checked_sub(idle)?;
    (elapsed != 0).then(|| 100.0 * busy as f64 / elapsed as f64)
}

fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let mut count = 0;
    let mut total = 0_u64;
    let mut idle = 0_u64;
    let mut guest = 0_u64;
    let mut guest_nice = 0_u64;

    for (index, field) in line.split_whitespace().skip(1).enumerate() {
        let value = field.parse::<u64>().ok()?;
        count += 1;
        total = total.saturating_add(value);
        match index {
            3 | 4 => idle = idle.saturating_add(value),
            8 => guest = value,
            9 => guest_nice = value,
            _ => {}
        }
    }
    if count < 4 {
        return None;
    }

    // guest/guest_nice are already counted in user/nice; avoid double count.
    Some((total.saturating_sub(guest).saturating_sub(guest_nice), idle))
}

impl CpuSampler {
    pub fn tick(&mut self) {
        // App::sample already runs on the sampling clock, not on redraws.
        self.update(&fs::read_to_string("/proc/stat").unwrap_or_default());
    }

    pub fn status(&self) -> &'static str {
        if self.unavailable {
            "unavailable"
        } else {
            "sampling"
        }
    }

    fn update(&mut self, content: &str) {
        let mut lines = content.lines();
        let Some(current) = lines
            .next()
            .filter(|line| line.split_whitespace().next() == Some("cpu"))
            .and_then(parse_cpu_line)
        else {
            // Keep the last valid baseline so the next read can recover immediately.
            self.unavailable = true;
            self.cpu_percent = None;
            for core in &mut self.cores {
                core.percent = None;
            }
            return;
        };
        self.unavailable = false;
        self.cpu_percent = self
            .previous
            .replace(current)
            .and_then(|old| usage(current, old));
        // Linux lists online CPUs in ID order. A hotplug or skipped line must
        // not pair the next core with a different processor's counters.
        self.cores = lines
            .take_while(|line| line.starts_with("cpu"))
            .filter_map(|line| {
                let id = line
                    .split_whitespace()
                    .next()?
                    .strip_prefix("cpu")?
                    .parse()
                    .ok()?;
                let counters = parse_cpu_line(line)?;
                let percent = self
                    .cores
                    .binary_search_by_key(&id, |core| core.id)
                    .ok()
                    .and_then(|i| usage(counters, self.cores[i].counters));
                Some(Core {
                    id,
                    counters,
                    percent,
                })
            })
            .collect();
    }
}

/// Read the CPU model name from /proc/cpuinfo (first "model name" line).
pub fn cpu_model() -> String {
    if let Ok(s) = fs::read_to_string("/proc/cpuinfo") {
        for line in s.lines() {
            if let Some(rest) = line.strip_prefix("model name")
                && let Some(v) = rest.split(':').nth(1)
            {
                return v.trim().to_string();
            }
        }
    }
    "CPU".to_string()
}

#[derive(Default)]
pub struct SystemMem {
    pub has_swap_info: bool,
    pub activity: crate::memory::MemoryActivity,
    pub shared_kb: Option<u64>,
    pub cached_kb: Option<u64>,
    pub dirty_kb: Option<u64>,
    has_load: bool,
    pub mem_total_kb: u64,
    pub mem_avail_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
}

impl SystemMem {
    pub fn tick(&mut self) {
        self.activity.tick();
        self.update_meminfo(&fs::read_to_string("/proc/meminfo").unwrap_or_default());
        self.update_loadavg(&fs::read_to_string("/proc/loadavg").unwrap_or_default());
    }

    fn update_meminfo(&mut self, contents: &str) {
        self.shared_kb = None;
        self.cached_kb = None;
        self.dirty_kb = None;
        let (mut total, mut avail, mut swap, mut free) = (None, None, None, None);
        for line in contents.lines() {
            let mut fields = line.split_whitespace();
            let Some(key) = fields.next() else { continue };
            let Some(value) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
                continue;
            };
            match key {
                "MemTotal:" => total = Some(value),
                "MemAvailable:" => avail = Some(value),
                "SwapTotal:" => swap = Some(value),
                "SwapFree:" => free = Some(value),
                "Shmem:" => self.shared_kb = Some(value),
                "Cached:" => self.cached_kb = Some(value),
                "Dirty:" => self.dirty_kb = Some(value),
                _ => {}
            }
        }
        (self.mem_total_kb, self.mem_avail_kb) = total.zip(avail).unwrap_or_default();
        self.has_swap_info = swap.is_some() && free.is_some();
        (self.swap_total_kb, self.swap_free_kb) = swap.zip(free).unwrap_or_default();
    }

    pub fn available(&self) -> Option<u64> {
        (self.mem_total_kb > 0).then_some(self.mem_avail_kb)
    }

    fn update_loadavg(&mut self, contents: &str) {
        self.has_load = false;
        let mut fields = contents.split_whitespace();
        let values = (
            fields.next().and_then(|value| value.parse().ok()),
            fields.next().and_then(|value| value.parse().ok()),
            fields.next().and_then(|value| value.parse().ok()),
        );
        if let (Some(load1), Some(load5), Some(load15)) = values {
            self.has_load = true;
            (self.load1, self.load5, self.load15) = (load1, load5, load15);
        }
    }

    pub fn load_text(&self) -> String {
        if self.has_load {
            format!(
                "load {:.2} {:.2} {:.2}",
                self.load1, self.load5, self.load15
            )
        } else {
            "load -".into()
        }
    }

    pub fn mem_used_pct(&self) -> f64 {
        let total = self.mem_total_kb.max(1);
        ((1.0 - self.mem_avail_kb as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    }
    pub fn swap_used_pct(&self) -> f64 {
        if self.swap_total_kb == 0 {
            0.0
        } else {
            ((1.0 - self.swap_free_kb as f64 / self.swap_total_kb as f64) * 100.0).clamp(0.0, 100.0)
        }
    }
    pub fn mem_used_gb(&self) -> f64 {
        (self.mem_total_kb.saturating_sub(self.mem_avail_kb)) as f64 / 1_048_576.0
    }
    pub fn mem_total_gb(&self) -> f64 {
        self.mem_total_kb as f64 / 1_048_576.0
    }
    pub fn swap_used_gb(&self) -> f64 {
        (self.swap_total_kb.saturating_sub(self.swap_free_kb)) as f64 / 1_048_576.0
    }
    pub fn swap_total_gb(&self) -> f64 {
        self.swap_total_kb as f64 / 1_048_576.0
    }
}

#[cfg(test)]
mod tests {
    use super::{CpuSampler, SystemMem, parse_cpu_line};

    #[test]
    fn cpu_needs_a_pair_and_recovers_after_a_bad_read() {
        let mut cpu = CpuSampler::default();
        cpu.update("cpu 100 0 0 900\ncpu0 100 0 0 900");
        assert_eq!(cpu.cpu_percent, None);
        assert_eq!(cpu.cores[0].percent, None);
        assert_eq!(cpu.status(), "sampling");
        cpu.update("cpu 120 0 0 980\ncpu0 120 0 0 980");
        assert_eq!(cpu.cpu_percent, Some(20.0));
        cpu.update("intr 123 0 0 0");
        assert_eq!(cpu.status(), "unavailable");
        assert_eq!(cpu.cpu_percent, None);
        assert_eq!(cpu.cores[0].percent, None);
        cpu.update("cpu 120 0 0 1080\ncpu0 120 0 0 1080");
        assert_eq!(cpu.cpu_percent, Some(0.0));
        assert_eq!(cpu.cores[0].percent, Some(0.0));
    }

    #[test]
    fn cpu_rebaselines_reset_counters_and_matches_online_core_ids() {
        let mut cpu = CpuSampler::default();
        cpu.update("cpu 110 0 0 190\ncpu0 100 0 0 100\ncpu2 10 0 0 90");
        cpu.update("cpu 20 0 0 90\ncpu2 20 0 0 90");
        assert_eq!(cpu.cpu_percent, None);
        assert_eq!(cpu.cores[0].id, 2);
        assert_eq!(cpu.cores[0].percent, Some(100.0));
        cpu.update("cpu 25 0 0 95\ncpu2 25 0 0 95");
        assert_eq!(cpu.cpu_percent, Some(50.0));
    }

    #[test]
    fn parse_cpu_line_counts_idle_and_excludes_guest_times() {
        let (total, idle) =
            parse_cpu_line("cpu 100 20 30 400 50 6 7 8 9 10").expect("valid aggregate CPU line");

        assert_eq!(total, 621);
        assert_eq!(idle, 450);
    }

    #[test]
    fn parse_cpu_line_rejects_incomplete_or_invalid_data() {
        assert_eq!(parse_cpu_line("cpu 1 2 3"), None);
        assert_eq!(parse_cpu_line("cpu 1 2 invalid 4"), None);
    }

    #[test]
    fn memory_breakdown_is_not_added_to_used_ram() {
        let mut mem = SystemMem::default();
        mem.update_meminfo(
            "MemTotal: 1024 kB
MemAvailable: 256 kB
Cached: 512 kB
Shmem: 320 kB
Dirty: 4 kB",
        );
        assert_eq!(mem.mem_used_pct(), 75.0);
        assert_eq!(
            (mem.shared_kb, mem.cached_kb, mem.dirty_kb),
            (Some(320), Some(512), Some(4))
        );
        assert_eq!(mem.load_text(), "load -");
        mem.update_loadavg("1.20 0.1 0.03 1/9 42");
        assert_eq!(mem.load_text(), "load 1.20 0.10 0.03");
    }

    #[test]
    fn system_memory_parsers_update_known_fields() {
        let mut memory = SystemMem::default();
        memory.update_meminfo(
            "MemTotal: 1048576 kB\nMemAvailable: 262144 kB\n\
             SwapTotal: 524288 kB\nSwapFree: 131072 kB\nIgnored: 99 kB\n",
        );
        memory.update_loadavg("1.25 2.50 3.75 1/100 123\n");

        assert_eq!(memory.mem_total_kb, 1_048_576);
        assert_eq!(memory.mem_avail_kb, 262_144);
        assert_eq!(memory.swap_total_kb, 524_288);
        assert_eq!(memory.swap_free_kb, 131_072);
        assert_eq!(
            (memory.load1, memory.load5, memory.load15),
            (1.25, 2.5, 3.75)
        );
        assert_eq!(memory.mem_used_pct(), 75.0);
        assert_eq!(memory.swap_used_pct(), 75.0);
    }

    #[test]
    fn malformed_load_average_preserves_previous_values() {
        let mut memory = SystemMem {
            load1: 1.0,
            load5: 2.0,
            load15: 3.0,
            ..SystemMem::default()
        };
        memory.update_loadavg("invalid 4.0 5.0");
        assert_eq!((memory.load1, memory.load5, memory.load15), (1.0, 2.0, 3.0));
    }

    #[test]
    fn a_partial_snapshot_does_not_keep_showing_old_values() {
        let mut mem = SystemMem::default();
        mem.update_meminfo("MemTotal: 1000 kB\nMemAvailable: 800 kB\nShmem: 300 kB");
        mem.update_loadavg("1.25 2.50 3.75");
        mem.update_meminfo("MemTotal: 1000 kB");
        mem.update_loadavg("");
        assert_eq!(mem.shared_kb, None);
        assert_eq!(mem.available(), None);
        assert!(!mem.has_swap_info);
        assert_eq!(mem.load_text(), "load -");
    }

    #[test]
    fn memory_percentages_are_bounded() {
        let memory = SystemMem {
            mem_total_kb: 10,
            mem_avail_kb: 20,
            swap_total_kb: 10,
            swap_free_kb: 20,
            ..SystemMem::default()
        };
        assert_eq!(memory.mem_used_pct(), 0.0);
        assert_eq!(memory.swap_used_pct(), 0.0);
    }
}
