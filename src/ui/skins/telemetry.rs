//! Telemetry skin: a green multi-history dashboard over the shared histories.
//!
//! Wide terminals get a boxed focus tab strip, an overview band of two
//! rounded cards (CPU cores left, MEM & GPU right), a compact NPU accent
//! strip and three equal-width braille history panels above the shared
//! process table. Narrow terminals drop the bands and keep a one-row
//! summary plus the table. The skin collects nothing: every reading comes
//! from `App`'s existing samplers and histories, and tabs only name the
//! sections that actually exist.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, GpuDevice, Section, gpu_pool};
use crate::cpu::Core;
use crate::history::History;
use crate::theme::{Gradient, SectionBox, UtilKind};

use crate::ui::{chrome, npu, processes};

/// Width at which the overview band and history panels replace the plain
/// summary layout.
const WIDE_MIN_WIDTH: u16 = 130;
/// Target height of the overview card band.
const OVERVIEW_H: u16 = 8;
/// Below this the overview band is dropped instead of half-drawn.
const OVERVIEW_MIN_H: u16 = 6;
/// Target height of the history panel band.
const CHARTS_H: u16 = 12;
/// A panel band needs borders plus at least one graph row to be worth drawing.
const CHARTS_MIN_HEIGHT: u16 = 3;
/// Process table rows the layout protects whenever the terminal can spare them.
const TABLE_MIN_ROWS: u16 = 10;
/// Compact core cell width: `C0 ████ 100%` with a four-segment mini-bar.
const CORE_CELL_W: usize = 11;
const CORE_BAR_W: usize = 4;
/// Width of the RAM/SWAP segmented bars in the memory card.
const MEM_BAR_W: usize = 8;

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let plan = plan(area, area.width >= WIDE_MIN_WIDTH, app.has_npu);
    chrome::draw_header(f, plan.header, app);
    draw_strip(f, plan.strip, app);
    if plan.overview.height > 0 {
        draw_overview(f, plan.overview, app);
        draw_npu_strip(f, plan.npu, app);
        if plan.panels.height > 0 {
            draw_charts(f, plan.panels, app, active_gpu(app));
        }
    } else {
        draw_summary(f, plan.summary, app);
    }
    processes::draw(f, plan.processes, app);
    chrome::draw_footer(f, plan.footer, app);
}

struct Plan {
    header: Rect,
    strip: Rect,
    summary: Rect,
    overview: Rect,
    npu: Rect,
    panels: Rect,
    processes: Rect,
    footer: Rect,
}

/// Row budget: one chrome row each plus strip, then on wide terminals the
/// overview band (target `OVERVIEW_H`, dropped below `OVERVIEW_MIN_H`), the
/// NPU accent row and the panel band from what spares at least
/// `CHARTS_MIN_HEIGHT` rows beyond the table floor, capped at `CHARTS_H`.
/// Narrow terminals keep only the one-row summary. The table keeps
/// `TABLE_MIN_ROWS` whenever the terminal can spare them.
fn plan(area: Rect, wide: bool, has_npu: bool) -> Plan {
    let mut rest = area;
    let header = take_rows(&mut rest, 1);
    let strip = take_rows(&mut rest, 1);
    let footer = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(1),
        area.width,
        area.height.min(1),
    );
    rest.height = rest.height.saturating_sub(1);
    if !wide {
        let summary = take_rows(&mut rest, 1);
        return Plan {
            header,
            strip,
            summary,
            overview: Rect::default(),
            npu: Rect::default(),
            panels: Rect::default(),
            processes: rest,
            footer,
        };
    }
    let mut spare = rest.height.saturating_sub(TABLE_MIN_ROWS);
    let npu_h = if has_npu && spare > OVERVIEW_MIN_H {
        1
    } else {
        0
    };
    spare = spare.saturating_sub(npu_h);
    let overview_h = if spare >= OVERVIEW_H + CHARTS_MIN_HEIGHT {
        OVERVIEW_H
    } else if spare >= OVERVIEW_MIN_H {
        spare
    } else {
        0
    };
    let overview = take_rows(&mut rest, overview_h);
    let npu = take_rows(&mut rest, npu_h);
    let panels_spare = rest.height.saturating_sub(TABLE_MIN_ROWS);
    let panels_h = if panels_spare >= CHARTS_MIN_HEIGHT {
        panels_spare.min(CHARTS_H)
    } else {
        0
    };
    let panels = take_rows(&mut rest, panels_h);
    Plan {
        header,
        strip,
        summary: Rect::default(),
        overview,
        npu,
        panels,
        processes: rest,
        footer,
    }
}

fn take_rows(rest: &mut Rect, wanted: u16) -> Rect {
    let height = wanted.min(rest.height);
    let rows = Rect { height, ..*rest };
    rest.y = rows.bottom();
    rest.height -= height;
    rows
}

/// First awake device with live telemetry; the overview card and the GPU
/// panels both read from it.
fn active_gpu(app: &App) -> Option<&GpuDevice> {
    app.gpus
        .iter()
        .find(|device| !device.is_sleeping() && device.app.is_some())
}

/// Sections that actually exist get a tab; the skin never invents others.
fn strip_sections(has_npu: bool) -> Vec<(&'static str, Section)> {
    let mut sections = vec![("CPU", Section::Cpu), ("GPU", Section::Gpu)];
    if has_npu {
        sections.push(("NPU", Section::Npu));
    }
    sections.push(("PROCESSES", Section::Processes));
    sections
}

/// Boxed focus tab strip: `[ CPU ] [ GPU ] ...` with the active section
/// highlighted.
fn draw_strip(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let dim = Style::default().fg(app.theme.title());
    let focused = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    for (index, (label, section)) in strip_sections(app.has_npu).into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(
            format!(" [ {label} ] "),
            if app.section == section { focused } else { dim },
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Overview band: rounded CPU card left, rounded MEM & GPU card right.
fn draw_overview(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let halves = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
        .split(area);
    draw_cpu_card(f, halves[0], app);
    draw_mem_gpu_card(f, halves[1], app);
}

fn draw_cpu_card(f: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(app.theme.box_color(SectionBox::Cpu)))
        .title(Span::styled(
            format!(" CPU · {} ", short_cpu_model(&app.cpu_model)),
            Style::default()
                .fg(app.theme.title())
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    // Sensor tail like the compact skin: GHz, temperature, package power.
    let sensors = app
        .active_apps()
        .find(|a| a.device_info.is_apu)
        .and_then(|a| a.stat.sensors.as_ref());
    let mut head: Vec<Span<'static>> = Vec::new();
    if let Some(freq) = sensors
        .and_then(|s| s.all_cpu_core_freq_info.iter().map(|c| c.cur).max())
        .filter(|f| *f > 0)
    {
        head.push(Span::styled(
            format!(" {:.2} GHz", f64::from(freq) / 1000.0),
            Style::default().fg(app.theme.clock()),
        ));
    }
    if let Some(tctl) = sensors.and_then(|s| s.tctl) {
        head.push(Span::styled(
            format!(" {}°C", tctl / 1000),
            Style::default().fg(app.theme.temp().sample(0.6)),
        ));
    }
    if let Some(watts) = sensors
        .and_then(|s| s.average_power.as_ref())
        .map(|power| power.value)
    {
        head.push(Span::styled(
            format!(" {watts}W"),
            Style::default().fg(app.theme.power()),
        ));
    }
    let mut load = Line::default();
    load.spans.extend(head);
    load.spans.push(Span::styled(
        format!(" {}   ", app.mem.load_text()),
        Style::default().fg(app.theme.graph_text()),
    ));
    if let Some(pct) = app.cpu.cpu_percent {
        load.spans.push(Span::styled(
            pct_text(Some(pct)),
            Style::default().fg(app.theme.util_color(pct, UtilKind::Cpu)),
        ));
    }
    let mut lines = vec![load];
    let cores = core_grid_lines(app, &app.cpu.cores, inner.width as usize);
    if inner.height as usize > 1 + cores.len() {
        lines.push(Line::default());
    }
    lines.extend(cores);
    f.render_widget(Paragraph::new(lines), inner);
}

fn short_cpu_model(model: &str) -> String {
    model
        .split(" w/")
        .next()
        .unwrap_or(model)
        .replace("AMD ", "")
        .replace("Processor", "")
        .trim()
        .to_string()
}

/// Compact core grid: `ceil(n/4)` columns capped at eight and shrunk to
/// fit the width; each cell is `C<id> ` plus a segment mini-bar and pct.
fn core_grid_lines(app: &App, cores: &[Core], width: usize) -> Vec<Line<'static>> {
    let cols = core_cols(cores.len(), width);
    if cols == 0 {
        return Vec::new();
    }
    let empty = app.theme.inactive_fg();
    (0..cores.len())
        .step_by(cols)
        .map(|start| {
            let mut spans = Vec::new();
            for (offset, core) in cores[start..(start + cols).min(cores.len())]
                .iter()
                .enumerate()
            {
                if offset > 0 {
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::raw(format!("{:<3}", format!("C{}", core.id))));
                let full = core
                    .percent
                    .map_or(empty, |pct| app.theme.util_color(pct, UtilKind::Cpu));
                spans.extend(bar_spans(core.percent, CORE_BAR_W, full, empty));
                spans.push(Span::styled(
                    format!("{:>4}", pct_text(core.percent)),
                    Style::default().fg(app.theme.main_fg()),
                ));
            }
            Line::from(spans)
        })
        .collect()
}

/// Column count: eight for a 32-core host (`ceil/4`), then smaller steps
/// shrunk until the cells fit; zero when even one cell does not.
fn core_cols(core_count: usize, width: usize) -> usize {
    if core_count == 0 || width < CORE_CELL_W {
        return 0;
    }
    let desired = core_count.div_ceil(4);
    const CANDIDATES: [usize; 7] = [8, 6, 5, 4, 3, 2, 1];
    CANDIDATES
        .into_iter()
        .filter(|cols| *cols <= desired)
        .find(|cols| *cols * CORE_CELL_W + (cols - 1) <= width)
        .unwrap_or(1)
}

/// Segmented mini-bar: filled blocks tinted by the reading, empty blocks dim.
fn bar_spans(pct: Option<f64>, width: usize, full: Color, empty: Color) -> Vec<Span<'static>> {
    let filled = pct
        .map(|p| (p / 100.0 * width as f64).round() as usize)
        .unwrap_or(0)
        .clamp(0, width);
    let mut spans = Vec::new();
    if filled > 0 {
        spans.push(Span::styled("█".repeat(filled), Style::default().fg(full)));
    }
    if filled < width {
        spans.push(Span::styled(
            "░".repeat(width - filled),
            Style::default().fg(empty),
        ));
    }
    spans
}

/// Combined memory/GPU card: RAM and SWAP bars, then the first awake GPU's
/// name, one metrics line and a compact memory history when there is room.
fn draw_mem_gpu_card(f: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(app.theme.box_color(SectionBox::Gpu)))
        .title(Span::styled(
            " MEM & GPU ",
            Style::default()
                .fg(app.theme.title())
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let main = Style::default().fg(app.theme.main_fg());
    let label = Style::default().fg(app.theme.graph_text());
    let mut lines = Vec::new();

    let mut ram = Line::from(Span::styled(" RAM ", label));
    ram.spans.extend(bar_spans(
        Some(app.mem.mem_used_pct()),
        MEM_BAR_W,
        app.theme.util_color(app.mem.mem_used_pct(), UtilKind::Mem),
        app.theme.inactive_fg(),
    ));
    ram.spans.push(Span::styled(
        format!(
            " {:.0}%  {:.1}G / {:.1}G, avail {} ",
            app.mem.mem_used_pct(),
            app.mem.mem_used_gb(),
            app.mem.mem_total_gb(),
            app.mem
                .available()
                .map(|kib| processes::fmt_kib(Some(kib)))
                .unwrap_or_else(|| "-".into()),
        ),
        main,
    ));
    lines.push(ram);

    if app.mem.has_swap_info && app.mem.swap_total_gb() > 0.0 {
        let mut swap = Line::from(Span::styled(" SWAP ", label));
        swap.spans.extend(bar_spans(
            Some(app.mem.swap_used_pct()),
            MEM_BAR_W,
            app.theme.util_color(app.mem.swap_used_pct(), UtilKind::Mem),
            app.theme.inactive_fg(),
        ));
        swap.spans.push(Span::styled(
            format!(
                " {:.1}G / {:.1}G ",
                app.mem.swap_used_gb(),
                app.mem.swap_total_gb()
            ),
            main,
        ));
        lines.push(swap);
    }

    // Shared/tmpfs/PSI/swap-rate facts every other skin surfaces.
    if inner.height >= 6 {
        let m = &app.mem;
        let mount = |label: &str, usage: Option<(u64, u64)>| match usage {
            Some((used, _)) => format!("{label} {}", processes::fmt_kib(Some(used))),
            None => format!("{label} -"),
        };
        let (swap_in, swap_out) = m.activity.swap_kbps.unwrap_or((0, 0));
        lines.push(Line::from(Span::styled(
            format!(
                " shared {} · cache {} · dirty {} · {} · {}",
                processes::fmt_kib(m.shared_kb),
                processes::fmt_kib(m.cached_kb),
                processes::fmt_kib(m.dirty_kb),
                mount("tmpfs", m.activity.tmp),
                mount("/dev/shm", m.activity.shm),
            ),
            label,
        )));
        lines.push(Line::from(Span::styled(
            format!(
                " PSI10 {} · in {}K/s · out {}K/s",
                m.activity
                    .psi10
                    .map_or_else(|| "-".to_string(), |p| format!("{p:.2}%")),
                swap_in,
                swap_out
            ),
            label,
        )));
    }

    let gpu = active_gpu(app);
    match gpu {
        Some(device) => {
            if inner.height > 7 {
                lines.push(Line::default());
            }
            lines.push(Line::from(Span::styled(
                format!(" GPU · {} ", device.device_path.device_name),
                Style::default()
                    .fg(app.theme.title())
                    .add_modifier(Modifier::BOLD),
            )));
            if let Some(a) = device.app.as_ref() {
                lines.push(gpu_metrics_line(app, a));
            }
        }
        None => lines.push(Line::from(Span::styled(
            " GPU · none ",
            Style::default().fg(app.theme.inactive_fg()),
        ))),
    }

    f.render_widget(Paragraph::new(lines), inner);
}

/// One GPU metrics line: utilization, edge temperature, power with cap,
/// VRAM headroom and the GTT allocation limit, joined only from real
/// readings.
fn gpu_metrics_line(app: &App, a: &libamdgpu_top::app::AppAmdgpuTop) -> Line<'static> {
    let mut line = Line::from(Span::raw(" "));
    let mut first = true;
    let mut push = |span: Span<'static>| {
        if !first {
            line.spans.push(Span::raw(" | "));
        }
        first = false;
        line.spans.push(span);
    };
    if let Some(gfx) = a.stat.activity.gfx {
        push(Span::styled(
            format!("GPU {gfx}%"),
            Style::default().fg(app.theme.util_color(f64::from(gfx), UtilKind::Gpu)),
        ));
    }
    if let Some(temperature) = a
        .stat
        .sensors
        .as_ref()
        .and_then(|s| s.edge_temp.as_ref())
        .map(|t| t.current)
    {
        push(Span::styled(
            format!("temp {temperature}°C"),
            Style::default().fg(app.theme.temp().sample(0.5)),
        ));
    }
    if let Some(sensors) = a.stat.sensors.as_ref() {
        if let Some(watts) = sensors.any_hwmon_power().map(|power| power.value) {
            let cap = sensors
                .power_cap
                .as_ref()
                .and_then(|cap| [cap.current, cap.default].into_iter().find(|w| *w > 0));
            push(Span::styled(
                match cap {
                    Some(cap) => format!("power {watts}/{cap}W"),
                    None => format!("power {watts}W"),
                },
                Style::default().fg(app.theme.power()),
            ));
        }
        let pools = &a.stat.vram_usage.0;
        let (vram_used, vram_total) = gpu_pool(&pools.vram);
        push(Span::styled(
            format!(
                "VRAM free {}",
                fmt_bytes(vram_total.saturating_sub(vram_used))
            ),
            Style::default().fg(app.theme.main_fg()),
        ));
        let (_, gtt_total) = gpu_pool(&pools.gtt);
        push(Span::styled(
            format!("GTT limit {}", fmt_bytes(gtt_total)),
            Style::default().fg(app.theme.main_fg()),
        ));
    }
    line
}

/// One-row NPU accent strip: name, load, client count and client RAM.
fn draw_npu_strip(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let name = app
        .npu_info
        .as_ref()
        .map_or("NPU", |info| info.name.trim_start_matches("NPU ").trim());
    let mut spans = vec![Span::styled(
        "▍ ",
        Style::default()
            .fg(app
                .theme
                .util_color(app.hist_npu.latest() as f64, UtilKind::Npu))
            .add_modifier(Modifier::BOLD),
    )];
    if app
        .npu_info
        .as_ref()
        .is_some_and(|info| info.fdinfo_supported)
    {
        let pct = app.hist_npu.latest();
        let clients = npu::npu_ctx_count(app);
        let ram_kib = app
            .active_apps()
            .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
            .map(|p| p.usage.total_memory)
            .sum::<u64>();
        spans.push(Span::styled(
            "NPU",
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw(format!(" · {name} · ")));
        spans.push(Span::styled(
            format!("{pct}%"),
            Style::default().fg(app.theme.util_color(pct as f64, UtilKind::Npu)),
        ));
        spans.push(Span::styled(
            format!(
                " · clients {clients} · RAM {}",
                processes::fmt_kib(Some(ram_kib))
            ),
            Style::default().fg(app.theme.graph_text()),
        ));
    } else {
        spans.push(Span::styled(
            format!("NPU · {name} · telemetry unavailable"),
            Style::default().fg(app.theme.inactive_fg()),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// One summary chip: label, formatted value, and the utilization kind that
/// tints the value (`None` keeps it neutral).
struct SummaryPart {
    label: &'static str,
    value: String,
    tint: Option<(f64, UtilKind)>,
}

/// GPU reading for the summary band.
struct GpuReading {
    util: Option<u16>,
    vram: (u64, u64),
    gtt: (u64, u64),
}

fn summary_parts(
    cpu_pct: Option<f64>,
    loadavg: &str,
    mem_avail: Option<u64>,
    mem_total_gb: f64,
    gpu: Option<GpuReading>,
    npu: Option<u64>,
) -> Vec<SummaryPart> {
    let mut parts = vec![
        SummaryPart {
            label: "CPU",
            value: pct_text(cpu_pct),
            tint: cpu_pct.map(|pct| (pct, UtilKind::Cpu)),
        },
        SummaryPart {
            label: "load",
            value: loadavg.trim_start_matches("load ").to_string(),
            tint: None,
        },
        SummaryPart {
            label: "MEM",
            value: match mem_avail {
                Some(avail) => format!(
                    "avail {} / {:.0}G",
                    processes::fmt_kib(Some(avail)),
                    mem_total_gb
                ),
                None => "avail -".to_string(),
            },
            tint: None,
        },
    ];
    if let Some(gpu) = gpu {
        parts.push(SummaryPart {
            label: "GPU",
            value: pct_text(gpu.util.map(f64::from)),
            tint: gpu.util.map(|util| (f64::from(util), UtilKind::Gpu)),
        });
        parts.push(SummaryPart {
            label: "VRAM",
            value: pool_text(gpu.vram),
            tint: None,
        });
        parts.push(SummaryPart {
            label: "GTT",
            value: pool_text(gpu.gtt),
            tint: None,
        });
    }
    if let Some(pct) = npu {
        parts.push(SummaryPart {
            label: "NPU",
            value: format!("{pct}%"),
            tint: Some((pct as f64, UtilKind::Npu)),
        });
    }
    parts
}

fn pool_text(used_total: (u64, u64)) -> String {
    let (used, total) = used_total;
    if total == 0 {
        "-".to_string()
    } else {
        format!("{}/{}", fmt_bytes(used), fmt_bytes(total))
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

fn draw_summary(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let gpu = active_gpu(app)
        .and_then(|device| device.app.as_ref())
        .map(|a| {
            let pools = &a.stat.vram_usage.0;
            GpuReading {
                util: a.stat.activity.gfx,
                vram: gpu_pool(&pools.vram),
                gtt: gpu_pool(&pools.gtt),
            }
        });
    let npu = (app.has_npu
        && app
            .npu_info
            .as_ref()
            .is_some_and(|info| info.fdinfo_supported))
    .then(|| app.hist_npu.latest());
    let parts = summary_parts(
        app.cpu.cpu_percent,
        &app.mem.load_text(),
        app.mem.available(),
        app.mem.mem_total_gb(),
        gpu,
        npu,
    );
    // Chips are dropped, not clipped, once the row runs out: a short honest
    // band beats a half-rendered number.
    let mut spans = Vec::new();
    let mut width = 0usize;
    for part in parts {
        let chip = format!("{} {}  ", part.label, part.value);
        if width + chip.chars().count() > area.width as usize {
            break;
        }
        width += chip.chars().count();
        let style = match part.tint {
            Some((pct, kind)) => Style::default().fg(app.theme.util_color(pct, kind)),
            None => Style::default().fg(app.theme.main_fg()),
        };
        spans.push(Span::styled(chip, style));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// One bordered history panel: title, current reading top-left, braille
/// graph, and `0s` / `60s` window labels on the bottom row.
struct Chart<'a> {
    label: &'a str,
    current: String,
    history: &'a History,
    gradient: &'a Gradient,
    kind: SectionBox,
}

/// Equal-width history panels over the existing histories: CPU load, then
/// GPU memory and GPU activity when a device is awake, else the NPU load.
fn draw_charts(f: &mut Frame, area: Rect, app: &App, gpu: Option<&GpuDevice>) {
    let mut charts = vec![Chart {
        label: "CPU Load History",
        current: pct_text(app.cpu.cpu_percent),
        history: &app.hist_cpu,
        gradient: app.theme.cpu(),
        kind: SectionBox::Cpu,
    }];
    if let Some(device) = gpu {
        charts.push(Chart {
            label: "GPU Memory History",
            current: pct_text(Some(device.hist_mem.latest() as f64)),
            history: &device.hist_mem,
            gradient: app.theme.used(),
            kind: SectionBox::Gpu,
        });
        charts.push(Chart {
            label: "GPU Activity",
            current: pct_text(
                device
                    .app
                    .as_ref()
                    .and_then(|a| a.stat.activity.gfx)
                    .map(f64::from),
            ),
            history: &device.hist_gpu,
            gradient: app.theme.gpu(),
            kind: SectionBox::Gpu,
        });
    } else if app.has_npu
        && app
            .npu_info
            .as_ref()
            .is_some_and(|info| info.fdinfo_supported)
    {
        charts.push(Chart {
            label: "NPU Load History",
            current: format!("{}%", app.hist_npu.latest()),
            history: &app.hist_npu,
            gradient: app.theme.npu(),
            kind: SectionBox::Npu,
        });
    }
    let areas = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![
            Constraint::Ratio(1, charts.len() as u32);
            charts.len()
        ])
        .split(area);
    for (chart, chart_area) in charts.into_iter().zip(areas.iter()) {
        draw_chart(f, *chart_area, app, &chart);
    }
}

fn draw_chart(f: &mut Frame, area: Rect, app: &App, chart: &Chart) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(app.theme.box_color(chart.kind)))
        .title(Span::styled(
            format!(" {} ", chart.label),
            Style::default()
                .fg(app.theme.title())
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let text = Style::default().fg(app.theme.graph_text());
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            chart.current.clone(),
            Style::default().fg(app.theme.main_fg()),
        ))),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    // Graph stays between three and four rows when the band allows it.
    let graph_h = inner.height.saturating_sub(2);
    if graph_h > 0 {
        f.render_widget(
            Paragraph::new(chart.history.braille_graph(
                inner.width as usize,
                graph_h as usize,
                chart.gradient,
            )),
            Rect::new(inner.x, inner.y + 1, inner.width, graph_h),
        );
    }
    if inner.height >= 3 {
        let bottom = inner.bottom() - 1;
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("0s", text))),
            Rect::new(inner.x, bottom, 2, 1),
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("60s", text))),
            Rect::new(inner.right().saturating_sub(3), bottom, 3, 1),
        );
    }
}

/// One decimal below 10%, whole percent above; "-" without a reading.
fn pct_text(pct: Option<f64>) -> String {
    match pct {
        None => "-".to_string(),
        Some(p) if p < 9.95 => format!("{p:.1}%"),
        Some(p) => format!("{:.0}%", p.round()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CHARTS_H, GpuReading, OVERVIEW_H, TABLE_MIN_ROWS, core_cols, pct_text, plan, pool_text,
        strip_sections, summary_parts,
    };
    use crate::app::Section;
    use crate::theme::UtilKind;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, backend::TestBackend};

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// fixed memory sizes and a ramping CPU history so panels draw dots.
    fn fixture() -> crate::app::App {
        let mut app = crate::app::App::init_without_hardware();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.collapse = crate::config::CollapseState::default();
        app.theme = crate::theme::Theme::load("__halotop_test_missing_theme__");
        app.cpu_model = "Test CPU".to_string();
        app.cpu.tick();
        for (index, core) in app.cpu.cores.iter_mut().enumerate() {
            core.percent = Some(if index == 0 { 0.0 } else { 42.0 });
        }
        app.mem.mem_total_kb = 32 << 20;
        app.mem.mem_avail_kb = 20 << 20;
        for value in [0u64, 25, 50, 75, 100, 60, 30, 10] {
            app.hist_cpu.push(value);
        }
        app
    }

    fn row_text(buf: &ratatui::buffer::Buffer, width: u16, y: u16) -> String {
        let start = y as usize * width as usize;
        buf.content()[start..start + width as usize]
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn all_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn has_braille(text: &str) -> bool {
        text.chars().any(|c| matches!(c, '\u{2800}'..='\u{28ff}'))
    }

    fn render(app: &mut crate::app::App, w: u16, h: u16) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, w, h), app))
            .unwrap();
        terminal
    }

    #[test]
    fn plan_caps_the_panel_band_and_protects_the_table_floor() {
        let wide = plan(Rect::new(0, 0, 206, 56), true, false);
        assert_eq!(wide.header.height, 1);
        assert_eq!(wide.strip.height, 1);
        assert_eq!(wide.overview.height, OVERVIEW_H);
        assert_eq!(wide.panels.height, CHARTS_H);
        assert!(wide.processes.height >= TABLE_MIN_ROWS);
        // The table starts below the overview, NPU slot and chart band
        // instead of the old summary-height start.
        assert!(wide.processes.y >= 20, "{}", wide.processes.y);
        assert_eq!(wide.processes.y, wide.panels.bottom());
        assert_eq!(wide.processes.bottom(), 55);
        assert_eq!(wide.footer.y, 55);

        let with_npu = plan(Rect::new(0, 0, 206, 56), true, true);
        assert_eq!(with_npu.npu.height, 1);
        assert_eq!(with_npu.overview.height, OVERVIEW_H);
        assert_eq!(with_npu.panels.height, CHARTS_H);
        assert!(with_npu.processes.height >= TABLE_MIN_ROWS);

        let mid = plan(Rect::new(0, 0, 120, 32), true, false);
        assert_eq!(mid.panels.height, 11);
        assert!(mid.processes.height >= TABLE_MIN_ROWS);
        assert_eq!(mid.processes.bottom(), 31);

        // Narrow terminals never draw the overview or panel bands.
        let narrow = plan(Rect::new(0, 0, 80, 24), false, false);
        assert_eq!(narrow.overview.height, 0);
        assert_eq!(narrow.panels.height, 0);
        assert_eq!(narrow.summary.height, 1);
        assert!(narrow.processes.height >= 8);
        assert_eq!(narrow.processes.bottom(), 23);
    }

    #[test]
    fn plan_degrades_without_panels_when_the_table_floor_would_break() {
        // Only the chart minimum is spare: the overview drops entirely.
        let low = plan(Rect::new(0, 0, 120, 17), true, false);
        assert_eq!(low.overview.height, 0);
        assert_eq!(low.panels.height, 4);
        assert_eq!(low.processes.height, TABLE_MIN_ROWS);
        // Below that the panels yield entirely.
        let tiny = plan(Rect::new(0, 0, 40, 10), true, false);
        assert_eq!(tiny.panels.height, 0);
        assert!(tiny.processes.height >= 4);
        assert_eq!(tiny.footer.y, 9);
    }

    #[test]
    fn core_grid_columns_prefer_eight_then_shrink_to_fit() {
        assert_eq!(core_cols(32, 101), 8);
        assert_eq!(core_cols(32, 78), 6);
        assert_eq!(core_cols(32, 63), 5);
        assert_eq!(core_cols(32, 50), 4);
        assert_eq!(core_cols(16, 101), 4);
        assert_eq!(core_cols(32, 10), 0);
    }

    #[test]
    fn percent_text_matches_the_shared_gauge_format() {
        assert_eq!(pct_text(None), "-");
        assert_eq!(pct_text(Some(4.24)), "4.2%");
        assert_eq!(pct_text(Some(9.94)), "9.9%");
        assert_eq!(pct_text(Some(9.96)), "10%");
        assert_eq!(pct_text(Some(42.0)), "42%");
        assert_eq!(pct_text(Some(100.0)), "100%");
    }

    #[test]
    fn summary_parts_list_cpu_load_and_memory_without_gpu_or_npu() {
        let parts = summary_parts(
            Some(42.0),
            "load 1.20 0.10 0.03",
            Some(20 << 20),
            32.0,
            None,
            None,
        );
        let labels: Vec<_> = parts.iter().map(|part| part.label).collect();
        assert_eq!(labels, ["CPU", "load", "MEM"]);
        assert_eq!(parts[0].value, "42%");
        assert!(matches!(parts[0].tint, Some((p, UtilKind::Cpu)) if p == 42.0));
        assert_eq!(parts[1].value, "1.20 0.10 0.03");
        assert!(parts[1].tint.is_none());
        assert_eq!(parts[2].value, "avail 20.0G / 32G");
    }

    #[test]
    fn summary_parts_append_gpu_pools_and_npu_when_present() {
        let gpu = GpuReading {
            util: Some(35),
            vram: (1 << 30, 8 << 30),
            gtt: (0, 32 << 30),
        };
        let parts = summary_parts(None, "load -", None, 0.0, Some(gpu), Some(12));
        let labels: Vec<_> = parts.iter().map(|part| part.label).collect();
        assert_eq!(labels, ["CPU", "load", "MEM", "GPU", "VRAM", "GTT", "NPU"]);
        assert_eq!(parts[0].value, "-");
        assert!(parts[0].tint.is_none());
        assert_eq!(parts[3].value, "35%");
        assert!(matches!(parts[3].tint, Some((p, UtilKind::Gpu)) if p == 35.0));
        assert_eq!(parts[4].value, "1.0G/8.0G");
        // A zero-total pool reads "-"; zero usage against a real total is honest.
        assert_eq!(pool_text((0, 32 << 30)), "0M/32.0G");
        assert_eq!(pool_text((5 << 20, 0)), "-");
        assert_eq!(parts[5].value, "0M/32.0G");
        assert_eq!(parts[6].value, "12%");
        assert!(matches!(parts[6].tint, Some((p, UtilKind::Npu)) if p == 12.0));
    }

    #[test]
    fn strip_sections_only_offer_real_sections() {
        let labels: Vec<_> = strip_sections(false)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(labels, ["CPU", "GPU", "PROCESSES"]);
        let labels: Vec<_> = strip_sections(true)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(labels, ["CPU", "GPU", "NPU", "PROCESSES"]);
    }

    #[test]
    fn wide_render_chrome_strip_overview_charts_and_table() {
        let mut app = fixture();
        app.section = Section::Cpu;
        let terminal = render(&mut app, 206, 56);
        let buf = terminal.backend().buffer();
        assert!(row_text(buf, 206, 0).contains(env!("CARGO_PKG_NAME")));
        let strip = row_text(buf, 206, 1);
        assert!(
            strip.contains("[ CPU ]")
                && strip.contains("[ GPU ]")
                && strip.contains("[ PROCESSES ]"),
            "{strip}"
        );
        assert!(
            !strip.contains("Network") && !strip.contains("Disk"),
            "{strip}"
        );
        // The focused section tab is highlighted with the theme's hi_fg.
        let cpu_x = strip.find("CPU").unwrap() as u16;
        assert_eq!(buf.cell((cpu_x, 1)).unwrap().fg, app.theme.hi_fg());
        // Overview band: CPU card title and compact core grid.
        let overview = (2..10).map(|y| row_text(buf, 206, y)).collect::<String>();
        assert!(overview.contains("Test CPU"), "{overview}");
        assert!(overview.contains("C0"), "{overview}");
        assert!(overview.contains("42%"), "{overview}");
        assert!(overview.contains("MEM & GPU"), "{overview}");
        // Chart band: titled CPU panel plus braille history rows.
        let band = (10..22).map(|y| row_text(buf, 206, y)).collect::<Vec<_>>();
        assert!(
            band.iter().any(|row| row.contains("CPU Load History")),
            "{band:?}"
        );
        assert!(band.iter().skip(1).any(|row| has_braille(row)), "{band:?}");
        assert!(
            band.iter()
                .any(|row| row.contains("0s") && row.contains("60s")),
            "{band:?}"
        );
        // Shared process table below the band, chrome footer at the bottom.
        let table = format!("{}{}", row_text(buf, 206, 22), row_text(buf, 206, 23));
        assert!(
            table.contains("no processes") || table.contains("RSS"),
            "{table}"
        );
        assert!(row_text(buf, 206, 55).contains("q quit"));
    }

    #[test]
    fn narrow_render_drops_panels_and_keeps_processes_usable() {
        let mut app = fixture();
        for (w, h) in [(80u16, 24u16), (100, 30)] {
            let terminal = render(&mut app, w, h);
            let text = all_text(&terminal);
            assert!(!has_braille(&text), "{w}x{h} draws history panels");
            let buf = terminal.backend().buffer();
            assert!(row_text(buf, w, 2).contains("MEM"), "{w}x{h} summary");
            assert!(
                text.contains("no processes") || text.contains("RSS"),
                "{w}x{h} table"
            );
            assert!(row_text(buf, w, h - 1).contains("q quit"), "{w}x{h}");
        }
    }

    #[test]
    fn npu_appears_in_the_strip_and_accent_row_only_when_present() {
        let mut app = fixture();
        app.has_npu = true;
        app.npu_info = Some(crate::app::NpuInfo {
            name: "NPU Test".into(),
            bdf: "00:00".into(),
            fw_version: None,
            fdinfo_supported: true,
        });
        app.hist_npu.push(12);
        let terminal = render(&mut app, 206, 56);
        let buf = terminal.backend().buffer();
        assert!(row_text(buf, 206, 1).contains("NPU"));
        let strip_row = row_text(buf, 206, 10);
        assert!(strip_row.contains("NPU · Test"), "{strip_row}");
        assert!(strip_row.contains("12%"), "{strip_row}");
    }

    /// The MEM & GPU card must carry the shared memory/tmpfs/PSI/swap-rate
    /// facts the other skins surface, not just the RAM and SWAP bars.
    #[test]
    fn mem_card_reports_shared_tmpfs_psi_and_swap_traffic() {
        let terminal = render(&mut fixture(), 206, 56);
        let text = all_text(&terminal);
        for needle in ["shared", "tmpfs", "/dev/shm", "PSI10", "K/s"] {
            assert!(text.contains(needle), "missing {needle}: {text}");
        }
    }

    #[test]
    fn render_survives_tiny_terminals() {
        let mut app = fixture();
        for (w, h) in [(40u16, 10u16), (60, 12)] {
            let terminal = render(&mut app, w, h);
            let buf = terminal.backend().buffer();
            assert!(
                row_text(buf, w, h - 1).contains("q quit"),
                "{w}x{h}: {}",
                row_text(buf, w, h - 1)
            );
        }
    }
}
