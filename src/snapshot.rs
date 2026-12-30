//! One-shot plain-text snapshot for scripts and AI agents: `halotop --print`,
//! with `--detail` adding per-process PSS, systemd unit and command lines.
//!
//! The layout is deliberately line-oriented `key: value` text so a model can
//! scan it without terminal control sequences.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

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

/// Machine-readable twin of [`render`]: same data with bytes as integers
/// and `null` for unknown. `schema_version` pins the shape for consumers;
/// breaking changes bump it (see docs/agent-query.md).
pub fn render_json(app: &App, detail: bool) -> io::Result<String> {
    let mut text =
        serde_json::to_string_pretty(&snapshot_json(app, detail)).map_err(io::Error::other)?;
    text.push('\n');
    Ok(text)
}

/// Temperatures arrive signed from the kernel; a negative reading is a sensor
/// fault, not a wrap-around candidate. Per the JSON contract, unknown becomes
/// `null` instead of a huge unsigned number.
fn non_neg_u32(raw: i64) -> Option<u32> {
    u32::try_from(raw).ok()
}

/// CPU package temperature arrives in milli-degrees. Check the sign before
/// dividing: truncating first would turn a −999…−1 m°C fault reading into
/// `0`, which the JSON contract reserves for a real zero degrees.
fn temp_u32_from_milli(milli: i64) -> Option<u32> {
    if milli >= 0 {
        Some((milli / 1000) as u32)
    } else {
        None
    }
}

#[derive(Serialize)]
struct SnapshotJson {
    schema_version: u8,
    tool: &'static str,
    version: &'static str,
    timestamp: TimestampJson,
    cpu: CpuJson,
    mem: MemJson,
    tmpfs: Vec<MountJson>,
    psi10_pct: Option<f64>,
    swap: SwapJson,
    gpu: Vec<GpuJson>,
    npu: Option<NpuJson>,
    procs_top: usize,
    processes: Vec<ProcJson>,
}

#[derive(Serialize)]
struct TimestampJson {
    epoch: u64,
    utc: String,
}

#[derive(Serialize)]
struct CpuJson {
    model: String,
    busy_pct: Option<f64>,
    idle_pct: Option<f64>,
    load1: f64,
    load5: f64,
    load15: f64,
    freq_ghz: Option<f64>,
    temp_c: Option<u32>,
    power_w: Option<u32>,
    cores: Vec<CoreJson>,
}

#[derive(Serialize)]
struct CoreJson {
    id: usize,
    busy_pct: Option<f64>,
}

#[derive(Serialize)]
struct MemJson {
    total_bytes: u64,
    used_bytes: u64,
    avail_bytes: u64,
    used_pct: f64,
    shared_bytes: Option<u64>,
    cache_bytes: Option<u64>,
    dirty_bytes: Option<u64>,
}

#[derive(Serialize)]
struct MountJson {
    mount: &'static str,
    used_bytes: u64,
    total_bytes: u64,
}

#[derive(Serialize)]
struct SwapJson {
    present: bool,
    total_bytes: u64,
    used_bytes: u64,
    used_pct: Option<f64>,
    in_kbps: Option<u64>,
    out_kbps: Option<u64>,
}

#[derive(Serialize)]
struct GpuJson {
    index: usize,
    name: String,
    status: &'static str,
    util_pct: Option<f64>,
    temp_c: Option<u32>,
    power_w: Option<u32>,
    vram_used_bytes: Option<u64>,
    vram_total_bytes: Option<u64>,
    vram_free_bytes: Option<u64>,
    gtt_used_bytes: Option<u64>,
    gtt_total_bytes: Option<u64>,
}

#[derive(Serialize)]
struct NpuJson {
    name: String,
    telemetry: bool,
    util_pct: f64,
    clients: usize,
    mem_bytes: u64,
}

#[derive(Serialize)]
struct ProcJson {
    pid: i32,
    name: String,
    sum_bytes: u64,
    rss_bytes: u64,
    cpu_pct: Option<f32>,
    gtt_bytes: Option<u64>,
    vram_bytes: Option<u64>,
    swap_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<ProcDetailJson>,
}

#[derive(Serialize)]
struct ProcDetailJson {
    pss_bytes: Option<u64>,
    unit: String,
    cmd: String,
}

fn snapshot_json(app: &App, detail: bool) -> SnapshotJson {
    let m = &app.mem;
    let epoch = epoch_secs();
    let sensors = app
        .active_apps()
        .find(|a| a.device_info.is_apu)
        .and_then(|a| a.stat.sensors.as_ref());
    let cpu = CpuJson {
        model: app.cpu_model.clone(),
        busy_pct: app.cpu.cpu_percent,
        idle_pct: app.cpu.cpu_percent.map(|busy| 100.0 - busy),
        load1: m.load1,
        load5: m.load5,
        load15: m.load15,
        freq_ghz: sensors
            .and_then(|s| s.all_cpu_core_freq_info.iter().map(|core| core.cur).max())
            .filter(|freq| *freq > 0)
            .map(|freq| f64::from(freq) / 1000.0),
        temp_c: sensors.and_then(|s| s.tctl).and_then(temp_u32_from_milli),
        power_w: sensors
            .and_then(|s| s.average_power.as_ref())
            .map(|power| power.value),
        cores: app
            .cpu
            .cores
            .iter()
            .map(|core| CoreJson {
                id: core.id,
                busy_pct: core.percent,
            })
            .collect(),
    };
    let mem = MemJson {
        total_bytes: m.mem_total_kb * 1024,
        used_bytes: m.mem_total_kb.saturating_sub(m.available().unwrap_or(0)) * 1024,
        avail_bytes: m.available().unwrap_or(m.mem_avail_kb) * 1024,
        used_pct: m.mem_used_pct(),
        shared_bytes: m.shared_kb.map(|kb| kb * 1024),
        cache_bytes: m.cached_kb.map(|kb| kb * 1024),
        dirty_bytes: m.dirty_kb.map(|kb| kb * 1024),
    };
    let tmpfs = [("/tmp", m.activity.tmp), ("/dev/shm", m.activity.shm)]
        .into_iter()
        .filter_map(|(mount, usage)| {
            usage.map(|(used, total)| MountJson {
                mount,
                used_bytes: used * 1024,
                total_bytes: total * 1024,
            })
        })
        .collect();
    let swap = SwapJson {
        present: m.has_swap_info,
        total_bytes: m.swap_total_kb * 1024,
        used_bytes: m.swap_total_kb.saturating_sub(m.swap_free_kb) * 1024,
        used_pct: m.has_swap_info.then(|| m.swap_used_pct()),
        in_kbps: m.activity.swap_kbps.map(|(i, _)| i),
        out_kbps: m.activity.swap_kbps.map(|(_, o)| o),
    };
    let gpu = app
        .gpus
        .iter()
        .enumerate()
        .map(|(index, device)| {
            let name = device.device_path.device_name.clone();
            let Some(a) = device.app.as_ref().filter(|_| !device.is_sleeping()) else {
                return GpuJson {
                    index,
                    name,
                    status: if device.is_sleeping() {
                        "sleeping"
                    } else {
                        "telemetry unavailable"
                    },
                    util_pct: None,
                    temp_c: None,
                    power_w: None,
                    vram_used_bytes: None,
                    vram_total_bytes: None,
                    vram_free_bytes: None,
                    gtt_used_bytes: None,
                    gtt_total_bytes: None,
                };
            };
            let pools = &a.stat.vram_usage.0;
            let (vram_used, vram_total) = crate::app::gpu_pool(&pools.vram);
            let (gtt_used, gtt_total) = crate::app::gpu_pool(&pools.gtt);
            GpuJson {
                index,
                name,
                status: "active",
                util_pct: a.stat.activity.gfx.map(f64::from),
                temp_c: a
                    .stat
                    .sensors
                    .as_ref()
                    .and_then(|s| s.edge_temp.as_ref())
                    .and_then(|temp| non_neg_u32(temp.current)),
                power_w: a
                    .stat
                    .sensors
                    .as_ref()
                    .and_then(|s| s.any_hwmon_power())
                    .map(|power| power.value),
                vram_used_bytes: (vram_total > 0).then_some(vram_used),
                vram_total_bytes: (vram_total > 0).then_some(vram_total),
                vram_free_bytes: (vram_total > 0).then(|| vram_total.saturating_sub(vram_used)),
                gtt_used_bytes: (gtt_total > 0).then_some(gtt_used),
                gtt_total_bytes: (gtt_total > 0).then_some(gtt_total),
            }
        })
        .collect();
    let npu = app.npu_info.as_ref().map(|info| NpuJson {
        name: info.name.trim_start_matches("NPU ").to_string(),
        telemetry: info.fdinfo_supported,
        util_pct: app.hist_npu.latest() as f64,
        clients: app
            .active_apps()
            .map(|a| a.stat.xdna_fdinfo.proc_usage.len())
            .sum(),
        mem_bytes: app
            .active_apps()
            .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
            .map(|p| p.usage.total_memory)
            .sum(),
    });
    let limit = if detail { 20 } else { 10 };
    let processes = app
        .proc_rows
        .iter()
        .take(limit)
        .map(|row| ProcJson {
            pid: row.pid,
            name: row.name.clone(),
            sum_bytes: row.total_kb() * 1024,
            rss_bytes: row.mem_kb * 1024,
            cpu_pct: row.cpu_percent,
            gtt_bytes: row.gtt_kb().map(|kb| kb * 1024),
            vram_bytes: row.vram_kb().map(|kb| kb * 1024),
            swap_bytes: row.swap_kb * 1024,
            detail: detail
                .then(|| {
                    processes::collect_detail(row.pid).map(|detail| ProcDetailJson {
                        pss_bytes: detail.pss_kb.map(|kb| kb * 1024),
                        unit: detail.unit,
                        cmd: detail.cmd,
                    })
                })
                .flatten(),
        })
        .collect();
    SnapshotJson {
        schema_version: 1,
        tool: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
        timestamp: TimestampJson {
            epoch,
            utc: iso_utc(epoch),
        },
        cpu,
        mem,
        tmpfs,
        psi10_pct: m.activity.psi10,
        swap,
        gpu,
        npu,
        procs_top: limit,
        processes,
    }
}

/// ISO-8601 UTC timestamp (years from the days algorithm, leap-safe).
fn iso_utc(epoch: u64) -> String {
    let days = (epoch / 86400) as i64;
    let secs = epoch % 86400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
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

    /// The JSON mirror must be machine-readable: bytes as integers, nulls for
    /// unknown, schema version pinned for consumers.
    #[test]
    fn json_snapshot_is_machine_readable_with_byte_units() {
        let value: serde_json::Value =
            serde_json::from_str(&render_json(&test_app(), false).expect("serializes"))
                .expect("valid JSON");
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["tool"], "halotop");
        assert_eq!(value["mem"]["total_bytes"], 32i64 << 30);
        assert_eq!(value["mem"]["used_bytes"], 12i64 << 30);
        assert_eq!(value["tmpfs"][0]["mount"], "/tmp");
        assert_eq!(value["tmpfs"][0]["used_bytes"], 6i64 << 30);
        assert_eq!(value["swap"]["present"], true);
        assert_eq!(value["swap"]["used_bytes"], 1i64 << 30);
        assert_eq!(value["gpu"], serde_json::json!([]));
        assert!(value["npu"].is_null());
        let proc = &value["processes"][0];
        assert_eq!(proc["pid"], 424242);
        assert_eq!(proc["name"], "snapshot-fixture");
        assert_eq!(proc["sum_bytes"], 512i64 << 20);
        assert!(proc["gtt_bytes"].is_null());
        assert!(proc.get("detail").is_none());
    }

    #[test]
    fn milli_degree_temps_never_truncate_faults_to_zero() {
        assert_eq!(super::temp_u32_from_milli(-999), None);
        assert_eq!(super::temp_u32_from_milli(-1000), None);
        assert_eq!(super::temp_u32_from_milli(-1), None);
        assert_eq!(super::temp_u32_from_milli(0), Some(0));
        assert_eq!(super::temp_u32_from_milli(42_500), Some(42));
    }

    #[test]
    fn negative_temperature_readings_map_to_null_instead_of_wrapping() {
        assert_eq!(super::non_neg_u32(-1), None);
        assert_eq!(super::non_neg_u32(i64::MIN), None);
        assert_eq!(super::non_neg_u32(0), Some(0));
        assert_eq!(super::non_neg_u32(42), Some(42));
    }

    #[test]
    fn json_detail_adds_per_process_fields() {
        let mut app = test_app();
        app.proc_rows[0].pid = std::process::id() as i32;
        let value: serde_json::Value =
            serde_json::from_str(&render_json(&app, true).expect("serializes"))
                .expect("valid JSON");
        let detail = &value["processes"][0]["detail"];
        assert!(detail["cmd"].as_str().is_some_and(|cmd| !cmd.is_empty()));
        assert!(detail.get("pss_bytes").is_some());
    }

    #[test]
    fn iso_utc_matches_known_timestamps() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1709164800), "2024-02-29T00:00:00Z");
        assert_eq!(iso_utc(1767062691), "2025-12-30T02:44:51Z");
    }

    #[test]
    fn rates_and_truncation_stay_readable() {
        assert_eq!(rate(0), "0K/s");
        assert_eq!(rate(2048), "2.0M/s");
        assert_eq!(truncate("abcdef", 3), "ab…");
        assert_eq!(truncate("ab", 3), "ab");
    }
}
