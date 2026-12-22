//! Linux tmpfs usage, memory pressure and swap activity.

use std::ffi::CStr;
use std::fs;
use std::mem::MaybeUninit;
use std::time::Instant;

#[derive(Default)]
pub struct MemoryActivity {
    /// Used and total KiB, only when /tmp is on tmpfs.
    pub tmp: Option<(u64, u64)>,
    /// Used and total KiB, only when /dev/shm is on tmpfs.
    pub shm: Option<(u64, u64)>,
    /// Memory PSI `some` over the last 10 seconds, in percent.
    pub psi10: Option<f64>,
    /// Swap in and out in KiB/s, once two samples are available.
    pub swap_kbps: Option<(u64, u64)>,
    previous_swap: Option<(Instant, u64, u64)>,
}

impl MemoryActivity {
    pub fn tick(&mut self) {
        self.tmp = read_tmpfs(c"/tmp");
        self.shm = read_tmpfs(c"/dev/shm");
        self.psi10 = fs::read_to_string("/proc/pressure/memory")
            .ok()
            .and_then(|text| parse_psi10(&text));
        let pages = fs::read_to_string("/proc/vmstat")
            .ok()
            .and_then(|text| parse_swap_pages(&text));
        // SAFETY: _SC_PAGESIZE is a valid sysconf selector with no pointer arguments.
        let page_bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        self.update_swap(
            pages,
            Instant::now(),
            u64::try_from(page_bytes).unwrap_or(0) / 1024,
        );
    }

    fn update_swap(&mut self, pages: Option<(u64, u64)>, now: Instant, page_kb: u64) {
        self.swap_kbps = self.previous_swap.and_then(|(then, prev_in, prev_out)| {
            let (pages_in, pages_out) = pages?;
            let elapsed = now.checked_duration_since(then)?;
            if elapsed.is_zero() || page_kb == 0 {
                return None;
            }
            let rate =
                |delta: u64| (delta as f64 * page_kb as f64 / elapsed.as_secs_f64()).round() as u64;
            Some((
                rate(pages_in.checked_sub(prev_in)?),
                rate(pages_out.checked_sub(prev_out)?),
            ))
        });
        self.previous_swap = pages.map(|(pages_in, pages_out)| (now, pages_in, pages_out));
    }
}

fn read_tmpfs(path: &CStr) -> Option<(u64, u64)> {
    let mut stats = MaybeUninit::uninit();
    // SAFETY: path is NUL-terminated and statfs initializes the output on success.
    let stats = unsafe {
        if libc::statfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return None;
        }
        stats.assume_init()
    };
    tmpfs_usage(&stats)
}

fn tmpfs_usage(stats: &libc::statfs) -> Option<(u64, u64)> {
    if stats.f_type != libc::TMPFS_MAGIC || stats.f_bsize <= 0 || stats.f_blocks == 0 {
        return None;
    }
    let used = stats.f_blocks.checked_sub(stats.f_bfree)?;
    let kib = |blocks| u64::try_from(u128::from(blocks) * stats.f_bsize as u128 / 1024).ok();
    Some((kib(used)?, kib(stats.f_blocks)?))
}

fn parse_psi10(text: &str) -> Option<f64> {
    let some = text.lines().find_map(|line| line.strip_prefix("some "))?;
    let value = some
        .split_ascii_whitespace()
        .find_map(|field| field.strip_prefix("avg10="))?
        .parse()
        .ok()?;
    (0.0..=100.0).contains(&value).then_some(value)
}

fn parse_swap_pages(text: &str) -> Option<(u64, u64)> {
    let (mut pages_in, mut pages_out) = (None, None);
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        match fields.next() {
            Some("pswpin") => pages_in = Some(fields.next()?.parse().ok()?),
            Some("pswpout") => pages_out = Some(fields.next()?.parse().ok()?),
            _ => continue,
        }
        if let Some(pages) = pages_in.zip(pages_out) {
            return Some(pages);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tmpfs_usage_requires_tmpfs_and_reports_used_and_total_kib() {
        // SAFETY: statfs is a C record of integer fields and arrays.
        let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
        stats.f_blocks = 10;
        stats.f_bfree = 7;
        stats.f_bsize = 4096;
        assert_eq!(tmpfs_usage(&stats), None);
        stats.f_type = libc::TMPFS_MAGIC;
        assert_eq!(tmpfs_usage(&stats), Some((12, 40)));
        stats.f_bfree = 11;
        assert_eq!(tmpfs_usage(&stats), None);
    }

    #[test]
    fn parse_psi10_uses_only_the_some_average() {
        let input = "full avg10=1.00 avg60=2.00\nsome avg60=4.00 avg10=3.25 total=100\n";
        assert_eq!(parse_psi10(input), Some(3.25));
        assert_eq!(parse_psi10("some avg10=0.00"), Some(0.0));
        for input in [
            "full avg10=1.00",
            "some avg60=2",
            "some avg10=NaN",
            "some avg10=101",
        ] {
            assert_eq!(parse_psi10(input), None);
        }
    }

    #[test]
    fn parse_swap_pages_requires_both_vmstat_counters() {
        let input = "pgpgin 100\npswpout 64\npswpin  37\npgfault 21\n";
        assert_eq!(parse_swap_pages(input), Some((37, 64)));
        assert_eq!(parse_swap_pages("pswpin 7"), None);
        assert_eq!(parse_swap_pages("pswpin bad\npswpout 2"), None);
    }

    #[test]
    fn swap_rates_use_page_size_and_elapsed_time() {
        let mut memory = MemoryActivity::default();
        let start = Instant::now();
        memory.update_swap(Some((20, 10)), start, 16);
        assert_eq!(memory.swap_kbps, None);
        memory.update_swap(Some((23, 11)), start + Duration::from_millis(500), 16);
        assert_eq!(memory.swap_kbps, Some((96, 32)));
        memory.update_swap(Some((23, 11)), start + Duration::from_secs(1), 16);
        assert_eq!(memory.swap_kbps, Some((0, 0)));
    }

    #[test]
    fn swap_rates_rebase_after_counter_reset_or_missing_sample() {
        let mut memory = MemoryActivity::default();
        let start = Instant::now();
        let mut sample = |seconds, pages| {
            memory.update_swap(pages, start + Duration::from_secs(seconds), 4);
            memory.swap_kbps
        };
        assert_eq!(sample(0, Some((9, 8))), None);
        assert_eq!(sample(0, Some((10, 9))), None);
        assert_eq!(sample(1, Some((11, 1))), None);
        assert_eq!(sample(2, Some((12, 3))), Some((4, 8)));
        assert_eq!(sample(3, None), None);
        assert_eq!(sample(4, Some((20, 9))), None);
        assert_eq!(sample(5, Some((22, 9))), Some((8, 0)));
    }
}
