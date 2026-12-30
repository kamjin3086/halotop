//! One-shot plain-text snapshot for scripts and AI agents: `amdtop --print`,
//! with `--detail` adding per-process PSS, systemd unit and command lines.
//!
//! The layout is deliberately line-oriented `key: value` text so a model can
//! scan it without terminal control sequences.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::app::{App, GpuDevice};
use crate::processes::{self, ProcRow};
use crate::ui::processes::fmt_kib;

/// Render the current app state as compact plain text.
pub fn render(app: &App, detail: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mo, d, hh, mm, ss) = unix_utc(epoch_secs());
    out.push(format!(
        "{} {} | {mo:02}-{d:02} {hh:02}:{mm:02}:{ss:02} UTC",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    ));
    out.push(cpu_line(app));
    out.extend(mem_section(app));
    for (index, device) in app.gpus.iter().enumerate() {
        out.push(gpu_line(index, device));
    }
    if let Some(line) = npu_line(app) {
        out.push(line);
    }
    let limit = if detail { 20 } else { 10 };
    out.push(format!("procs top {limit} by total:"));
    for row in app.proc_rows.iter().take(limit) {
        out.push(proc_line(row, detail));
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

fn cpu_line(app: &App) -> String {
    let m = &app.mem;
    let mut line = format!(
        "cpu: {} | load {:.2} {:.2} {:.2}",
        app.cpu_model, m.load1, m.load5, m.load15
    );
    if let Some(pct) = app.cpu.cpu_percent {
        line.push_str(&format!(" | {:.1}% idle {:.1}%", pct, 100.0 - pct));
    }
    // libamdgpu_top exposes CPU sensors only through an APU device.
    let sensors = app
        .active_apps()
        .find(|a| a.device_info.is_apu)
        .and_then(|a| a.stat.sensors.as_ref());
    if let Some(freq) = sensors
        .and_then(|s| s.all_cpu_core_freq_info.iter().map(|core| core.cur).max())
        .filter(|freq| *freq > 0)
    {
        line.push_str(&format!(" | {:.2} GHz", f64::from(freq) / 1000.0));
    }
    if let Some(tctl) = sensors.and_then(|s| s.tctl) {
        line.push_str(&format!(" {}°C", tctl / 1000));
    }
    if let Some(power) = sensors
        .and_then(|s| s.average_power.as_ref())
        .map(|power| power.value)
    {
        line.push_str(&format!(" {power}W"));
    }
    line
}

fn mem_section(app: &App) -> Vec<String> {
    let m = &app.mem;
    let used = m.mem_total_kb.saturating_sub(m.available().unwrap_or(0));
    let mut out = vec![format!(
        "mem: used {}/{} {:.0}% | avail {} | shared {} cache {} dirty {}",
        kib(used),
        kib(m.mem_total_kb),
        m.mem_used_pct(),
        kib(m.available().unwrap_or(m.mem_avail_kb)),
        m.shared_kb.map_or_else(|| "-".to_string(), kib),
        m.cached_kb.map_or_else(|| "-".to_string(), kib),
        m.dirty_kb.map_or_else(|| "-".to_string(), kib),
    )];
    if m.activity.tmp.is_some() || m.activity.shm.is_some() {
        out.push(format!(
            "tmpfs: {} | {} | psi10 {}",
            mount("/tmp", m.activity.tmp),
            mount("/dev/shm", m.activity.shm),
            m.activity
                .psi10
                .map_or_else(|| "-".to_string(), |p| format!("{p:.2}%")),
        ));
    }
    if !m.has_swap_info {
        out.push("swap: off".to_string());
    } else {
        let (incoming, outgoing) = m.activity.swap_kbps.map_or_else(
            || ("-".to_string(), "-".to_string()),
            |(i, o)| (rate(i), rate(o)),
        );
        out.push(format!(
            "swap: {}/{} {:.0}% | in {incoming} out {outgoing}",
            kib(m.swap_total_kb.saturating_sub(m.swap_free_kb)),
            kib(m.swap_total_kb),
            m.swap_used_pct(),
        ));
    }
    out
}

fn gpu_line(index: usize, device: &GpuDevice) -> String {
    let name = &device.device_path.device_name;
    let Some(a) = device.app.as_ref().filter(|_| !device.is_sleeping()) else {
        let status = if device.is_sleeping() {
            "sleeping"
        } else {
            "telemetry unavailable"
        };
        return format!("gpu{index}: {name} | {status}");
    };
    let util = a
        .stat
        .activity
        .gfx
        .map_or_else(|| "-".to_string(), |p| format!("{p:.0}%"));
    let mut line = format!("gpu{index}: {name} | {util}");
    if let Some(temp) = a
        .stat
        .sensors
        .as_ref()
        .and_then(|s| s.edge_temp.as_ref())
        .map(|temp| temp.current)
    {
        line.push_str(&format!(" | {temp}°C"));
    }
    if let Some(power) = a
        .stat
        .sensors
        .as_ref()
        .and_then(|s| s.any_hwmon_power())
        .map(|power| power.value)
    {
        line.push_str(&format!(" {power}W"));
    }
    let pools = &a.stat.vram_usage.0;
    let (vram_used, vram_total) = crate::app::gpu_pool(&pools.vram);
    let (gtt_used, gtt_total) = crate::app::gpu_pool(&pools.gtt);
    if vram_total > 0 {
        line.push_str(&format!(
            " | VRAM {}/{} free {}",
            gib(vram_used),
            gib(vram_total),
            gib(vram_total.saturating_sub(vram_used)),
        ));
    }
    if gtt_total > 0 {
        line.push_str(&format!(" | GTT {}/{}", gib(gtt_used), gib(gtt_total),));
    }
    line
}

fn npu_line(app: &App) -> Option<String> {
    let npu = app.npu_info.as_ref()?;
    let name = npu.name.trim_start_matches("NPU ");
    if !npu.fdinfo_supported {
        return Some(format!("npu: {name} | telemetry unavailable"));
    }
    let clients = app
        .active_apps()
        .map(|a| a.stat.xdna_fdinfo.proc_usage.len())
        .sum::<usize>();
    let memory = app
        .active_apps()
        .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
        .map(|p| p.usage.total_memory)
        .sum::<u64>();
    Some(format!(
        "npu: {name} | {}% | clients {clients} | mem {}",
        app.hist_npu.latest(),
        kib(memory),
    ))
}

fn proc_line(row: &ProcRow, detail: bool) -> String {
    let mut line = format!(
        "  {} {} sum={} rss={} cpu={} gtt={} vram={} swap={}",
        row.pid,
        row.name,
        kib(row.total_kb()),
        kib(row.mem_kb),
        row.cpu_percent
            .map_or_else(|| "-".to_string(), |c| format!("{c:.1}%")),
        row.gtt_kb().map_or_else(|| "-".to_string(), kib),
        row.vram_kb().map_or_else(|| "-".to_string(), kib),
        kib(row.swap_kb),
    );
    if detail && let Some(detail) = processes::collect_detail(row.pid) {
        line.push_str(&format!(
            " | pss={} unit={} cmd={}",
            detail.pss_kb.map_or_else(|| "-".to_string(), kib),
            if detail.unit.is_empty() {
                "-"
            } else {
                &detail.unit
            },
            truncate(&detail.cmd, 120),
        ));
    }
    line
}

fn mount(label: &str, usage: Option<(u64, u64)>) -> String {
    usage.map_or_else(
        || format!("{label} -"),
        |(used, total)| format!("{label} {}/{}", kib(used), kib(total)),
    )
}

fn kib(kb: u64) -> String {
    fmt_kib(Some(kb))
}

/// Byte formatting matching the GPU cards: one decimal above 1 GiB, else M.
fn gib(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    if bytes >= GIB {
        format!("{:.1}G", bytes as f64 / GIB as f64)
    } else {
        format!("{}M", bytes / MIB)
    }
}

fn rate(kbps: u64) -> String {
    if kbps >= 1024 {
        format!("{:.1}M/s", kbps as f64 / 1024.0)
    } else {
        format!("{kbps}K/s")
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    // The ellipsis counts toward the limit.
    let mut end = limit.saturating_sub(1);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Civil date from a UNIX timestamp, mirroring the classic header clock.
fn unix_utc(secs: u64) -> (u64, u64, u64, u64, u64) {
    let days = secs / 86400;
    let secs = secs % 86400;
    let (hh, mm, ss) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    // Days since 1970-01-01 to a civil year/month/day.
    let mut year = 1970;
    let mut remaining = days;
    loop {
        let len = if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
            366
        } else {
            365
        };
        if remaining < len {
            break;
        }
        remaining -= len;
        year += 1;
    }
    let months = [
        31,
        if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
            29
        } else {
            28
        },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for len in months {
        if remaining < len {
            break;
        }
        remaining -= len;
        month += 1;
    }
    (month, remaining + 1, hh, mm, ss)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> App {
        let mut app = App::init_without_hardware();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.theme = crate::theme::Theme::load("__halotop_test_missing_theme__");
        app.cpu_model = "Test CPU".to_string();
        app.cpu.tick();
        app.mem.mem_total_kb = 32 << 20;
        app.mem.mem_avail_kb = 20 << 20;
        app.mem.has_swap_info = true;
        app.mem.swap_total_kb = 8 << 20;
        app.mem.swap_free_kb = 7 << 20;
        app.mem.activity.tmp = Some((6 << 20, 64 << 20));
        app.mem.activity.shm = Some((256 << 10, 64 << 20));
        app.mem.activity.psi10 = Some(0.0);
        app.mem.activity.swap_kbps = Some((0, 0));
        app.proc_rows = vec![ProcRow {
            pid: 424242,
            name: "snapshot-fixture".into(),
            mem_kb: 512 << 10,
            ..Default::default()
        }];
        app
    }

    /// The overview must carry the same facts the skins show, one line each.
    #[test]
    fn overview_covers_cpu_mem_swap_and_processes() {
        let text = render(&test_app(), false);
        for needle in [
            "cpu: Test CPU | load",
            "mem: used 12.0G/32.0G",
            "avail 20.0G",
            "shared",
            "tmpfs: /tmp 6.0G/64.0G",
            "/dev/shm 256M/64.0G",
            "psi10 0.00%",
            "swap: 1.0G/8.0G",
            "in 0K/s out 0K/s",
            "procs top 10 by total:",
            "424242 snapshot-fixture",
        ] {
            assert!(text.contains(needle), "missing {needle}: {text}");
        }
        assert!(!text.contains("gpu"), "{text}");
        assert!(!text.contains("pss="), "{text}");
    }

    /// `--detail` adds PSS, unit and command line per process.
    #[test]
    fn detail_adds_pss_unit_and_command() {
        let mut app = test_app();
        app.proc_rows[0].pid = std::process::id() as i32;
        let text = render(&app, true);
        assert!(text.contains("pss="), "{text}");
        assert!(text.contains("cmd="), "{text}");
        assert!(text.contains("procs top 20"), "{text}");
    }

    #[test]
    fn rates_and_truncation_stay_readable() {
        assert_eq!(rate(0), "0K/s");
        assert_eq!(rate(2048), "2.0M/s");
        assert_eq!(truncate("abcdef", 3), "ab…");
        assert_eq!(truncate("ab", 3), "ab");
    }
}
