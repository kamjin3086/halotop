use libamdgpu_top::AMDGPU::MetricsInfo;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, GpuDevice, Section, gpu_pool};
use crate::gauge::{self, Kind};
use crate::theme::{SectionBox, UtilKind};

use super::{render_bar, section_block};

fn activity_note(busy: Option<u16>, has_time: bool, kfd: bool) -> Option<&'static str> {
    if busy? == 0 || has_time {
        return None;
    }
    Some(if kfd {
        "no engine attribution"
    } else {
        "no engine time reported"
    })
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &App) {
    let unattributed = app.gpu_unattributed_bytes();
    let identity = if app.gpus.len() == 1 {
        format!(" · {}", short_name(&app.gpus[0].device_path.device_name))
    } else {
        format!(" · {} devices", app.gpus.len())
    };
    let mut title = format!("GPU{identity}");
    if unattributed >= (512 << 20) {
        let gib = unattributed as f64 / (1u64 << 30) as f64;
        title.push_str(&format!(" · {gib:.1}G unattributed"));
    }
    let note = app.active_apps().find_map(|a| {
        let clients = &a.stat.fdinfo.proc_usage;
        let has_time = clients
            .iter()
            .any(|c| c.usage.gfx > 0 || c.usage.compute > 0 || c.usage.dma > 0);
        activity_note(
            a.stat.activity.gfx,
            has_time,
            clients.iter().any(|c| c.is_kfd_process),
        )
    });
    let title = note.map_or(title.clone(), |note| format!("{title} · {note}"));
    let block = section_block(app, Section::Gpu, &title, SectionBox::Gpu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let compact = usize::from(inner.height) < 7 * app.gpus.len();
    let mut lines = Vec::new();
    if app.gpus.is_empty() {
        lines.push(Line::from("No GPU detected"));
    }
    for (index, device) in app.gpus.iter().enumerate() {
        let name = short_name(&device.device_path.device_name);
        let sleeping = device.is_sleeping();
        let Some(a) = device.app.as_ref().filter(|_| !sleeping) else {
            let label = Span::styled(
                format!("GPU{index}  {}  ", unavailable_status(sleeping)),
                Style::default().fg(app.theme.inactive_fg()),
            );
            if compact {
                lines.push(Line::from(label));
            } else {
                lines.push(Line::from(vec![label, Span::raw(name)]));
                lines.push(Line::from(unavailable_detail(sleeping)));
                lines.extend(std::iter::repeat_n(Line::default(), 5));
            }
            continue;
        };
        let pools = &a.stat.vram_usage.0;
        let (vram_used, vram_total) = gpu_pool(&pools.vram);
        let (gtt_used, gtt_total) = gpu_pool(&pools.gtt);
        let vram = pool_text("VRAM", vram_used, vram_total);
        let gtt = pool_text("GTT", gtt_used, gtt_total);
        let gfx = a.stat.activity.gfx.map(f64::from);
        if compact {
            let mut summary = Line::default();
            let load = gfx.map_or_else(|| "-".into(), |p| format!("{p:.0}%"));
            let color = gfx.map_or(app.theme.inactive_fg(), |p| {
                app.theme.util_color(p, UtilKind::Gpu)
            });
            summary.spans.push(Span::styled(
                format!("GPU{index} {load}  "),
                Style::default().fg(color),
            ));
            // Keep allocation limits and real VRAM headroom; append sensors only
            // when the narrow right-hand column still has room.
            let details = [
                compact_pool("VRAM", vram_used, vram_total, false),
                compact_pool("GTT", gtt_used, gtt_total, true),
            ];
            for detail in details {
                let width = detail.chars().count();
                if summary.width() + width + 2 <= inner.width as usize {
                    summary.spans.push(Span::styled(
                        format!(" {detail} "),
                        Style::default().fg(app.theme.main_fg()),
                    ));
                }
            }
            for span in thermal_spans(a, app) {
                if summary.width() + span.width() > inner.width as usize {
                    break;
                }
                summary.spans.push(span);
            }
            lines.push(summary);
            continue;
        }
        let w = inner.width as usize;
        let mut gauge = render_bar(
            app,
            gauge::Bar::new(&format!("GPU{index}"), gfx, w, Kind::Gpu)
                .with_value(&name, name.chars().count()),
        );
        gauge.style = Style::default().add_modifier(Modifier::BOLD);
        lines.push(gauge);
        lines.push(history_line(app, device, w, false));
        for (label, value, used, total) in [
            ("VRAM", &vram, vram_used, vram_total),
            ("GTT ", &gtt, gtt_used, gtt_total),
        ] {
            let pct = (total > 0).then(|| 100.0 * used as f64 / total as f64);
            lines.push(render_bar(
                app,
                gauge::Bar::new(label, pct, w, Kind::Mem).with_value(value, 26),
            ));
        }
        lines.push(history_line(app, device, w, true));
        let (sclk, mclk, fan) = gpu_clocks_fan(a);
        let mut sensors = thermal_spans(a, app);
        sensors.push(Span::styled(
            format!("{sclk}  {mclk}  "),
            Style::default().fg(app.theme.clock()),
        ));
        if !fan.ends_with('-') {
            sensors.push(Span::styled(fan, Style::default().fg(app.theme.fan())));
        }
        lines.push(Line::from(sensors));
        let mut bandwidth = Line::from(Span::styled(
            gpu_memory_bandwidth(a),
            Style::default().fg(app.theme.bandwidth()),
        ));
        if let Some(link) = pcie_link_text(
            a.stat
                .sensors
                .as_ref()
                .and_then(|s| s.max_dpm_link)
                .map(|l| (l.r#gen, l.width)),
        ) {
            bandwidth.spans.push(Span::styled(
                format!("  {link}"),
                Style::default().fg(app.theme.graph_text()),
            ));
        }
        lines.push(bandwidth);
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn thermal_spans(a: &libamdgpu_top::app::AppAmdgpuTop, app: &App) -> Vec<Span<'static>> {
    gpu_thermal_metrics(a)
        .into_iter()
        .map(|metric| {
            let (text, color) = match metric {
                ThermalMetric::Power(text) => (text, app.theme.power()),
                ThermalMetric::Temperature(text) => (text, app.theme.temp().sample(0.5)),
            };
            Span::styled(format!("{text}  "), Style::default().fg(color))
        })
        .collect()
}

fn history_line(app: &App, gpu: &GpuDevice, width: usize, memory: bool) -> Line<'static> {
    let apu = gpu.app.as_ref().is_some_and(|a| a.device_info.is_apu);
    let (label, history, gradient) = if memory {
        (
            if apu { "GTT  " } else { "VRAM " },
            &gpu.hist_mem,
            app.theme.used(),
        )
    } else {
        ("GPU  ", &gpu.hist_gpu, app.theme.gpu())
    };
    let mut line = Line::from(Span::styled(
        label,
        Style::default().fg(app.theme.graph_text()),
    ));
    if let Some(graph) = history
        .braille_graph(width.saturating_sub(label.len()), 1, gradient)
        .pop()
    {
        line.spans.extend(graph.spans);
    }
    line
}

fn unavailable_status(is_sleeping: bool) -> &'static str {
    if is_sleeping {
        "sleeping"
    } else {
        "telemetry unavailable"
    }
}

fn unavailable_detail(is_sleeping: bool) -> &'static str {
    if is_sleeping {
        "telemetry resumes when the device wakes"
    } else {
        "telemetry initialization failed; retrying"
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ThermalMetric {
    Power(String),
    Temperature(String),
}

fn gpu_thermal_metrics(a: &libamdgpu_top::app::AppAmdgpuTop) -> Vec<ThermalMetric> {
    let Some(sensors) = a.stat.sensors.as_ref() else {
        return Vec::new();
    };

    thermal_metrics(
        sensors.any_hwmon_power().map(|power| power.value),
        sensors
            .power_cap
            .as_ref()
            .and_then(|cap| effective_power_cap(cap.current, cap.default)),
        sensors
            .edge_temp
            .as_ref()
            .map(|temperature| temperature.current),
        sensors
            .memory_temp
            .as_ref()
            .map(|temperature| temperature.current),
    )
}

fn thermal_metrics(
    power_watts: Option<u32>,
    cap_watts: Option<u32>,
    gpu_temperature: Option<i64>,
    memory_temperature: Option<i64>,
) -> Vec<ThermalMetric> {
    let mut metrics = Vec::with_capacity(3);
    if let Some(power_watts) = power_watts {
        metrics.push(ThermalMetric::Power(power_text(
            Some(power_watts),
            cap_watts,
        )));
    }
    if let Some(temperature) = gpu_temperature {
        metrics.push(ThermalMetric::Temperature(format!("GPU {temperature}°C")));
    }
    if let Some(temperature) = memory_temperature {
        metrics.push(ThermalMetric::Temperature(format!("MEM {temperature}°C")));
    }
    metrics
}

fn effective_power_cap(current_watts: u32, default_watts: u32) -> Option<u32> {
    [current_watts, default_watts]
        .into_iter()
        .find(|watts| *watts > 0)
}

fn power_text(average_watts: Option<u32>, cap_watts: Option<u32>) -> String {
    match (average_watts, cap_watts) {
        (Some(average), Some(cap)) => format!("{average}/{cap}W"),
        (Some(average), None) => format!("{average}W"),
        _ => "  -".into(),
    }
}

fn gpu_clocks_fan(a: &libamdgpu_top::app::AppAmdgpuTop) -> (String, String, String) {
    let Some(s) = a.stat.sensors.as_ref() else {
        return ("sclk -".into(), "mclk -".into(), "fan -".into());
    };
    let sclk = s
        .sclk
        .map_or("sclk -".into(), |value| format!("sclk {value}M"));
    let mclk = s
        .mclk
        .map_or("mclk -".into(), |value| format!("mclk {value}M"));
    let fan = s
        .fan_rpm
        .map_or("fan -".into(), |value| format!("fan {value}r"));
    (sclk, mclk, fan)
}

fn gpu_memory_bandwidth(a: &libamdgpu_top::app::AppAmdgpuTop) -> String {
    let (dram_reads, dram_writes) = a.stat.metrics.as_ref().map_or((None, None), |metrics| {
        (
            metrics.get_average_dram_reads(),
            metrics.get_average_dram_writes(),
        )
    });

    memory_bandwidth_text(a.stat.activity.umc, dram_reads, dram_writes)
}

fn memory_bandwidth_text(
    umc_percent: Option<u16>,
    dram_reads_mb_s: Option<u16>,
    dram_writes_mb_s: Option<u16>,
) -> String {
    let utilization = supported_metric(umc_percent).map(|percent| format!("MBW {percent}%"));

    let reads = supported_metric(dram_reads_mb_s);
    let writes = supported_metric(dram_writes_mb_s);
    let throughput = (reads.is_some() || writes.is_some()).then(|| {
        let reads = reads.map_or("-".into(), fmt_bandwidth_rate);
        let writes = writes.map_or("-".into(), fmt_bandwidth_rate);
        format!("DRAM R{reads} W{writes}")
    });

    match (utilization, throughput) {
        (Some(utilization), Some(throughput)) => format!("{utilization} | {throughput}"),
        (Some(utilization), None) => utilization,
        (None, Some(throughput)) => throughput,
        (None, None) => String::new(),
    }
}

fn supported_metric(value: Option<u16>) -> Option<u16> {
    value.filter(|value| *value != u16::MAX)
}

fn fmt_bandwidth_rate(mb_per_second: u16) -> String {
    if mb_per_second >= 1_000 {
        format!("{:.1}G/s", f64::from(mb_per_second) / 1_000.0)
    } else {
        format!("{mb_per_second}M/s")
    }
}

fn pcie_link_text(link: Option<(u8, u8)>) -> Option<String> {
    link.map(|(generation, width)| format!("PCIe{generation}.0×{width}"))
}

fn compact_pool(label: &str, used: u64, total: u64, limit: bool) -> String {
    if total == 0 {
        return format!("{label} -");
    }
    let brief = |bytes: u64| fmt_bytes(bytes).replace(".0G", "G");
    if limit {
        format!("{label} {}/{} limit", brief(used), brief(total))
    } else {
        format!(
            "{label} {}/{} {} free",
            brief(used),
            brief(total),
            brief(total.saturating_sub(used))
        )
    }
}

fn pool_text(label: &str, used: u64, total: u64) -> String {
    if total == 0 {
        return "-".into();
    }
    let ratio = format!("{}/{}", fmt_bytes(used), fmt_bytes(total));
    if label == "GTT" {
        format!("{ratio} limit")
    } else {
        format!("{ratio}  {} free", fmt_bytes(total.saturating_sub(used)))
    }
}

fn fmt_bytes(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    if bytes >= GIB {
        format!("{:.1}G", bytes as f64 / GIB as f64)
    } else {
        format!("{}M", bytes / MIB)
    }
}

fn short_name(s: &str) -> String {
    s.replace("AMD Radeon Graphics", "Radeon")
        .replace("AMD Radeon", "Radeon")
        .chars()
        .take(26)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ThermalMetric, effective_power_cap, fmt_bandwidth_rate, fmt_bytes, memory_bandwidth_text,
        pcie_link_text, power_text, short_name, thermal_metrics, unavailable_detail,
        unavailable_status,
    };

    #[test]
    fn attribution_note_is_not_a_claim_about_a_specific_pid() {
        assert_eq!(super::activity_note(None, false, false), None);
        assert_eq!(super::activity_note(Some(0), false, true), None);
        assert_eq!(super::activity_note(Some(100), true, false), None);
        assert!(
            super::activity_note(Some(100), false, true)
                .unwrap()
                .contains("attribution")
        );
        assert!(
            super::activity_note(Some(87), false, false)
                .unwrap()
                .contains("no engine")
        );
    }

    #[test]
    fn pool_headroom_distinguishes_missing_and_full() {
        assert_eq!(
            super::pool_text("VRAM", 1 << 30, 4 << 30),
            "1.0G/4.0G  3.0G free"
        );
        assert_eq!(
            super::compact_pool("VRAM", 3 << 30, 4 << 30, false),
            "VRAM 3G/4G 1G free"
        );
        assert_eq!(
            super::compact_pool("GTT", 35 << 30, 124 << 30, true),
            "GTT 35G/124G limit"
        );
        assert_eq!(super::compact_pool("VRAM", 100, 0, false), "VRAM -");
        assert_eq!(super::pool_text("VRAM", 100, 0), "-");
        assert!(super::pool_text("GTT", 9, 8).ends_with("limit"));
    }

    #[test]
    fn maximum_pcie_link_uses_compact_identity_text() {
        assert_eq!(pcie_link_text(Some((4, 16))), Some("PCIe4.0×16".into()));
        assert_eq!(pcie_link_text(None), None);
    }

    #[test]
    fn byte_formatting_uses_binary_units() {
        assert_eq!(fmt_bytes(512 << 20), "512M");
        assert_eq!(fmt_bytes(3 << 30), "3.0G");
    }

    #[test]
    fn bandwidth_combines_memory_utilization_and_dram_throughput() {
        assert_eq!(
            memory_bandwidth_text(Some(42), Some(10_860), Some(5_257)),
            "MBW 42% | DRAM R10.9G/s W5.3G/s"
        );
        assert_eq!(memory_bandwidth_text(Some(42), None, None), "MBW 42%");
    }

    #[test]
    fn bandwidth_falls_back_to_dram_throughput() {
        assert_eq!(
            memory_bandwidth_text(None, Some(10_860), Some(5_257)),
            "DRAM R10.9G/s W5.3G/s"
        );
        assert_eq!(
            memory_bandwidth_text(None, Some(890), Some(0)),
            "DRAM R890M/s W0M/s"
        );
        assert_eq!(fmt_bandwidth_rate(999), "999M/s");
        assert_eq!(fmt_bandwidth_rate(1_000), "1.0G/s");
    }

    #[test]
    fn bandwidth_handles_unsupported_metrics() {
        assert_eq!(memory_bandwidth_text(None, None, None), "");
        assert_eq!(
            memory_bandwidth_text(None, Some(u16::MAX), Some(u16::MAX)),
            ""
        );
        assert_eq!(
            memory_bandwidth_text(None, Some(u16::MAX), Some(512)),
            "DRAM R- W512M/s"
        );
    }

    #[test]
    fn thermal_metrics_are_power_first_and_omit_missing_values() {
        assert_eq!(
            thermal_metrics(Some(57), Some(303), Some(45), Some(70)),
            vec![
                ThermalMetric::Power("57/303W".into()),
                ThermalMetric::Temperature("GPU 45°C".into()),
                ThermalMetric::Temperature("MEM 70°C".into()),
            ]
        );
        assert_eq!(
            thermal_metrics(None, None, None, Some(70)),
            vec![ThermalMetric::Temperature("MEM 70°C".into())]
        );
        assert!(thermal_metrics(None, None, None, None).is_empty());
    }

    #[test]
    fn zero_power_caps_fall_back_to_the_default_limit() {
        assert_eq!(effective_power_cap(0, 303), Some(303));
        assert_eq!(effective_power_cap(280, 303), Some(280));
        assert_eq!(effective_power_cap(0, 0), None);
        assert_eq!(power_text(Some(9), Some(303)), "9/303W");
        assert_eq!(power_text(None, Some(303)), "  -");
    }

    #[test]
    fn unavailable_gpu_status_distinguishes_sleep_from_initialization_failure() {
        assert_eq!(unavailable_status(true), "sleeping");
        assert_eq!(unavailable_status(false), "telemetry unavailable");
        assert_eq!(
            unavailable_detail(true),
            "telemetry resumes when the device wakes"
        );
        assert_eq!(
            unavailable_detail(false),
            "telemetry initialization failed; retrying"
        );
    }

    #[test]
    fn gpu_names_are_shortened_for_the_layout() {
        assert_eq!(short_name("AMD Radeon Graphics"), "Radeon");
        assert!(short_name(&"x".repeat(40)).chars().count() <= 26);
    }
}
