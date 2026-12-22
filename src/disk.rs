//! System disk throughput (KiB/s) from /proc/diskstats, whole physical disks only.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

const DISKSTATS: &str = "/proc/diskstats";
const SYS_BLOCK: &str = "/sys/block";

/// Whole-disk sectors are counted in 512-byte units, so two sectors make one KiB.
fn sector_kib(sectors: u64) -> u128 {
    (sectors / 2) as u128
}

/// Parse /proc/diskstats rows into (name, sectors_read, sectors_written).
/// Every well-formed row is kept; physical-device filtering happens in `tick`.
fn parse_diskstats(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 14 {
                return None;
            }
            let name = fields[2].to_string();
            let reads = fields[5].parse().ok()?;
            let writes = fields[9].parse().ok()?;
            Some((name, reads, writes))
        })
        .collect()
}

/// True when `<name>` is a physical whole disk: /sys/block/<name>/device exists.
/// Partitions, zram, loop and dm devices have no such entry.
fn is_whole_disk(name: &str) -> bool {
    Path::new(SYS_BLOCK).join(name).join("device").exists()
}

/// Aggregate KiB/s read/write rates from two sector-count snapshots taken
/// `elapsed_micros` apart. Devices missing from either snapshot are skipped
/// (device changes); counters that went backwards (resets) contribute zero.
fn rates_from(
    prev: &HashMap<String, (u64, u64)>,
    curr: &HashMap<String, (u64, u64)>,
    elapsed_micros: u128,
) -> Option<(u64, u64)> {
    if elapsed_micros == 0 || !curr.keys().any(|name| prev.contains_key(name)) {
        return None;
    }
    let mut read_kib: u128 = 0;
    let mut write_kib: u128 = 0;
    for (name, &(cur_reads, cur_writes)) in curr {
        if let Some(&(prev_reads, prev_writes)) = prev.get(name) {
            read_kib += sector_kib(cur_reads.saturating_sub(prev_reads));
            write_kib += sector_kib(cur_writes.saturating_sub(prev_writes));
        }
    }
    Some((
        (read_kib * 1_000_000 / elapsed_micros) as u64,
        (write_kib * 1_000_000 / elapsed_micros) as u64,
    ))
}

/// Samples whole-physical-disk read/write throughput in KiB per second.
#[derive(Default)]
pub struct DiskSampler {
    last_tick: Option<Instant>,
    last_sectors: HashMap<String, (u64, u64)>,
    /// Cached /sys/block metadata per device name so partitions and virtual
    /// devices are probed once, not on every sample.
    known_disks: HashMap<String, bool>,
    pub rates: Option<(u64, u64)>,
}

impl DiskSampler {
    pub fn tick(&mut self) {
        let text = fs::read_to_string(DISKSTATS).unwrap_or_default();
        self.update(&text, Instant::now(), is_whole_disk);
    }

    fn update(&mut self, text: &str, now: Instant, is_disk: impl Fn(&str) -> bool) {
        let rows = parse_diskstats(text);
        let mut current = HashMap::new();
        for (name, reads, writes) in rows {
            if *self
                .known_disks
                .entry(name.clone())
                .or_insert_with(|| is_disk(&name))
            {
                current.insert(name, (reads, writes));
            }
        }
        self.rates = self.last_tick.and_then(|then| {
            rates_from(
                &self.last_sectors,
                &current,
                now.saturating_duration_since(then).as_micros(),
            )
        });
        self.last_tick = Some(now);
        self.last_sectors = current;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counters(pairs: &[(&str, u64, u64)]) -> HashMap<String, (u64, u64)> {
        pairs
            .iter()
            .map(|&(n, r, w)| (n.to_string(), (r, w)))
            .collect()
    }

    #[test]
    fn parses_diskstats_name_and_sector_fields() {
        // fields: major minor name reads merges sectors_read ms_read writes ...
        let text = " 259       0 nvme0n1 100 0 2000 5 300 0 6000 7 0 0 0 0 0 0\n\
                     253       0 dm-0 1 0 8 0 2 0 16 0 0 0 0 0 0 0\n\
                     malformed line\n";
        // Parsing keeps every well-formed row; physical filtering happens later.
        let parsed = parse_diskstats(text);
        assert_eq!(
            parsed,
            vec![
                ("nvme0n1".to_string(), 2000, 6000),
                ("dm-0".to_string(), 8, 16)
            ]
        );
    }

    #[test]
    fn rates_convert_sector_deltas_to_kib_per_second() {
        // 2048 sectors = 1024 KiB over 500_000 us => ~2048 KiB/s reads.
        let prev = counters(&[("sda", 1000, 500)]);
        let curr = counters(&[("sda", 1000 + 2048, 500 + 1024)]);
        let rates = rates_from(&prev, &curr, 500_000);
        assert_eq!(rates, Some((2048, 1024)));
    }

    #[test]
    fn first_tick_has_no_rates_and_missing_devices_contribute_nothing() {
        let empty = counters(&[]);
        let curr = counters(&[("sda", 10, 10)]);
        assert_eq!(rates_from(&empty, &curr, 1_000_000), None);
        // sdb absent from prev (device change): skipped, sda delta counts.
        let prev = counters(&[("sda", 0, 0), ("sdb", 99, 99)]);
        let curr = counters(&[("sda", 2000, 0)]);
        assert_eq!(rates_from(&prev, &curr, 1_000_000), Some((1000, 0)));
    }

    #[test]
    fn counter_reset_contributes_zero_not_underflow() {
        let prev = counters(&[("sda", 5000, 5000)]);
        let curr = counters(&[("sda", 10, 10)]);
        assert_eq!(rates_from(&prev, &curr, 1_000_000), Some((0, 0)));
    }

    #[test]
    fn missing_or_replaced_disks_are_not_measured_idle() {
        let prev = counters(&[("nvme0n1", 10, 20)]);
        assert_eq!(rates_from(&prev, &HashMap::new(), 1_000_000), None);
        assert_eq!(
            rates_from(&prev, &counters(&[("sdb", 30, 50)]), 1_000_000),
            None
        );
        assert_eq!(rates_from(&prev, &prev, 0), None);
    }

    #[test]
    fn tick_filters_partitions_and_virtual_disks_without_host_dependencies() {
        let mut sampler = DiskSampler::default();
        let now = Instant::now();
        let fixture = |sectors| {
            ["sda", "sda1", "zram0", "loop0"]
                .iter()
                .map(|dev| format!("8 0 {dev} 0 0 {sectors} 0 0 0 0 0 0 0 0\n"))
                .collect::<String>()
        };
        sampler.update(&fixture(0), now, |name| name == "sda");
        assert_eq!(sampler.rates, None);
        sampler.update(
            &fixture(40),
            now + std::time::Duration::from_secs(1),
            |_| panic!("expected cached probe"),
        );
        assert_eq!(sampler.rates, Some((20, 0)));
    }
}
