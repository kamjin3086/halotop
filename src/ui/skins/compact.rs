//! Compact dashboard: wide terminals merge the resources into two combined
//! outer cards over the top ~42% of the frame — CPU plus its NPU footer on
//! the left, MEM above GPU on the right — with the shared process table
//! underneath down to the footer. Narrow or short terminals fall back to the
//! stacked shared dashboard. Placement only: data, interaction and styling
//! all come from the shared modules.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, GpuDevice, Section};
use crate::cpu::Core;
use crate::gauge;
use crate::theme::{SectionBox, UtilKind};
use crate::ui::{
    Dashboard, chrome, collapse_indicator, cpu, gpu, mem_block, npu, processes, section_block,
};

/// Both dimensions must clear these for the combined two-card band.
const WIDE_MIN_WIDTH: u16 = 128;
const WIDE_MIN_HEIGHT: u16 = 26;
/// The combined band takes ~42% of the frame height, clamped so the cards
/// stay readable and the process table keeps its floor.
const BAND_PERCENT: u32 = 42;
const BAND_MIN: u16 = 14;
const BAND_MAX: u16 = 23;
/// A core cell reserves label(4) + bar + gutter(1) + percent(5); below ~11
/// columns the bar degenerates, so cells never get narrower.
const CORE_CELL_MIN: u16 = 11;
/// Histories stay compact panels; extra band height never turns into a chart.
const HISTORY_MAX_ROWS: usize = 2;

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    if area.width >= WIDE_MIN_WIDTH && area.height >= WIDE_MIN_HEIGHT {
        draw_combined(f, area, app);
    } else {
        draw_stacked(f, area, app);
    }
}

/// Shared stacked dashboard, used whenever the combined band cannot fit.
fn draw_stacked(f: &mut Frame, area: Rect, app: &mut App) {
    let collapsed = app.is_collapsed(Section::Npu);
    let npu_rows = if !app.has_npu {
        0
    } else if collapsed {
        1
    } else {
        let contexts = npu::npu_ctx_count(app);
        if contexts == 0 {
            4
        } else {
            7 + contexts.min(6) as u16
        }
    };
    let panels = Dashboard::new(
        area,
        app.cpu.cores.len(),
        app.gpus.len(),
        npu_rows,
        app.is_collapsed(Section::Cpu),
        app.is_collapsed(Section::Gpu),
    );
    chrome::draw_header(f, panels.header, app);
    cpu::draw(f, panels.cpu, app);
    cpu::draw_memory(f, panels.mem, app);
    cpu::draw_core_grid(f, panels.cores, app, panels.cores.width);
    gpu::draw(f, panels.gpu, app);
    if app.has_npu {
        npu::draw(f, panels.npu, app);
    }
    processes::draw(f, panels.processes, app);
    chrome::draw_footer(f, panels.footer, app);
}

/// Header, the combined card band, the process table and the footer.
fn draw_combined(f: &mut Frame, area: Rect, app: &mut App) {
    let header = Rect::new(area.x, area.y, area.width, area.height.min(1));
    let footer = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(1),
        area.width,
        area.height.min(1),
    );
    let band = ((area.height as u32 * BAND_PERCENT / 100) as u16)
        .clamp(BAND_MIN, BAND_MAX)
        .min(area.height.saturating_sub(header.height + footer.height));
    let left = Rect::new(area.x, area.y + header.height, area.width / 2, band);
    let right = Rect::new(
        area.x + left.width + 1,
        left.y,
        area.width - left.width - 1,
        band,
    );
    let table = Rect::new(
        area.x,
        left.bottom(),
        area.width,
        footer.y.saturating_sub(left.bottom()),
    );
    chrome::draw_header(f, header, app);
    draw_cpu_card(f, left, app, area.height < 40);
    draw_mem_gpu_card(f, right, app);
    processes::draw(f, table, app);
    chrome::draw_footer(f, footer, app);
}

/// LEFT card: CPU summary, usage track, load with history, the core grid and
/// the NPU footer. Optional rows drop in a fixed order when the band is short.
fn draw_cpu_card(f: &mut Frame, area: Rect, app: &App, short_grid: bool) {
    let block = section_block(app, Section::Cpu, "CPU", SectionBox::Cpu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width as usize;
    let height = inner.height as usize;
    if width == 0 || height == 0 {
        return;
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.is_collapsed(Section::Cpu) {
        lines.push(cpu_summary_line(app));
        if app.has_npu {
            lines.push(separator_line(width, app.theme.box_color(SectionBox::Npu)));
            lines.push(npu_line(app));
        }
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }
    let cores = app.cpu.cores.len();
    let max_cols = (width as u16 / CORE_CELL_MIN).max(1) as usize;
    let mut cols = if short_grid {
        cores.div_ceil(4)
    } else {
        cores.div_ceil(7)
    }
    .clamp(1, max_cols);
    let mut rows = cores.div_ceil(cols);
    let npu_rows = usize::from(app.has_npu) * 2;
    let mut budget = height.saturating_sub(3 + npu_rows);
    if rows > budget {
        // Drop the load row first, then widen the grid, then clip it.
        if budget == 0 {
            budget += 1;
        }
        if rows > budget && budget > 0 {
            cols = cores.div_ceil(budget).clamp(1, max_cols);
            rows = cores.div_ceil(cols);
        }
        if rows > budget {
            rows = budget;
        }
    }
    let show_load = budget > 0;
    let bar_room = usize::from(app.has_npu);
    lines.push(model_line(app));
    lines.push(usage_line(app, width));
    if show_load {
        let load = app.mem.load_text();
        let graph =
            app.hist_cpu
                .braille_graph(width.saturating_sub(load.len() + 2), 1, app.theme.cpu());
        let mut first = Line::from(vec![Span::styled(
            format!("{load}  "),
            Style::default().fg(app.theme.graph_text()),
        )]);
        if let Some(row) = graph.first() {
            first.spans.extend(row.spans.clone());
        }
        lines.push(first);
    }
    let core_rows: Vec<Line<'static>> = (0..rows)
        .map(|row| core_row_line(app, row, cols, rows, width))
        .collect();
    let mut npu_block: Vec<Line<'static>> = Vec::new();
    if app.has_npu {
        npu_block.push(separator_line(width, app.theme.box_color(SectionBox::Npu)));
        npu_block.push(npu_line(app));
        if bar_room == 1 {
            let pct = app
                .npu_info
                .as_ref()
                .is_some_and(|npu| npu.fdinfo_supported)
                .then(|| app.hist_npu.latest() as f64);
            npu_block.push(plain_track_line(app, pct, width, UtilKind::Npu));
        }
    }
    // Fill leftover card height with air between core rows (and before NPU),
    // never with giant braille blocks.
    let gaps = rows.saturating_sub(1) + usize::from(!npu_block.is_empty());
    let extra = height.saturating_sub(lines.len() + core_rows.len() + npu_block.len());
    let mut blanks = vec![0usize; gaps];
    if gaps > 0 {
        for slot in blanks.iter_mut().take(extra.min(gaps)) {
            *slot = 1;
        }
        let mut rest = extra.saturating_sub(gaps);
        let mut at = 0;
        while rest > 0 && gaps > 0 {
            blanks[at % gaps] += 1;
            rest -= 1;
            at += 1;
        }
    }
    let mut gap = 0;
    for (row, line) in core_rows.into_iter().enumerate() {
        lines.push(line);
        if row + 1 < rows {
            for _ in 0..blanks[gap] {
                lines.push(Line::default());
            }
            gap += 1;
        }
    }
    if !npu_block.is_empty() {
        for _ in 0..blanks.get(gap).copied().unwrap_or(0) {
            lines.push(Line::default());
        }
        lines.extend(npu_block);
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// RIGHT card: MEM gauges above a GPU divider, metrics and compact histories.
fn draw_mem_gpu_card(f: &mut Frame, area: Rect, app: &App) {
    let block = mem_block(app);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width as usize;
    let height = inner.height as usize;
    if width == 0 || height == 0 {
        return;
    }
    let m = &app.mem;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut headline = vec![
        Span::styled("avail ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!(
                "{} / {}",
                processes::fmt_kib(m.available()),
                fmt_gb(m.mem_total_gb())
            ),
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        ),
    ];
    // tmpfs is kept distinct from RAM so the totals are not confused.
    if m.activity.tmp.is_some() || m.activity.shm.is_some() {
        headline.push(Span::styled(
            " · tmpfs ",
            Style::default().fg(app.theme.proc_misc()),
        ));
        for (path, usage) in [("/tmp", m.activity.tmp), ("/dev/shm", m.activity.shm)] {
            let text = usage.map_or_else(
                || "-".to_owned(),
                |(used, total)| {
                    format!(
                        "{}/{}",
                        processes::fmt_kib(Some(used)),
                        processes::fmt_kib(Some(total))
                    )
                },
            );
            headline.push(Span::styled(
                format!("{path} {text} "),
                Style::default().fg(app.theme.main_fg()),
            ));
        }
    }
    lines.push(Line::from(headline));
    let psi = m
        .activity
        .psi10
        .map_or_else(|| "-".to_owned(), |p| format!("{p:.2}%"));
    let swap = if !m.has_swap_info {
        "-".into()
    } else if m.swap_total_kb == 0 {
        "off".into()
    } else {
        format!("{}/{}", fmt_gb(m.swap_used_gb()), fmt_gb(m.swap_total_gb()))
    };
    let (incoming, outgoing) = m
        .activity
        .swap_kbps
        .map_or_else(|| ("-".into(), "-".into()), |(i, o)| (rate(i), rate(o)));
    lines.push(Line::from(vec![
        Span::styled("PSI10 ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(format!("{psi}  "), Style::default().fg(app.theme.main_fg())),
        Span::styled("· swap ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!("{swap}  "),
            Style::default().fg(app.theme.main_fg()),
        ),
        Span::styled("· in ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!("{incoming}  "),
            Style::default().fg(app.theme.main_fg()),
        ),
        Span::styled("· out ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(outgoing, Style::default().fg(app.theme.main_fg())),
    ]));
    lines.push(labeled_track_line(
        app,
        "RAM",
        m.available().map(|_| m.mem_used_pct()),
        width,
        UtilKind::Mem,
        false,
    ));
    lines.push(metrics_line(app));
    // Swap stays quiet without traffic or pressure, like the shared MEM box.
    let quiet = m.activity.swap_kbps.is_none_or(|(i, o)| i + o == 0)
        && m.activity.psi10.is_none_or(|p| p <= 0.0);
    lines.push(labeled_track_line(
        app,
        "SWP",
        m.has_swap_info.then(|| m.swap_used_pct()),
        width,
        UtilKind::Mem,
        quiet,
    ));
    let name = app
        .gpus
        .first()
        .map(|gpu| short_gpu_name(&gpu.device_path.device_name))
        .unwrap_or_default();
    let indicator = collapse_indicator(app.is_collapsed(Section::Gpu));
    let title = Span::styled(
        format!(" {indicator} GPU · {name} "),
        Style::default()
            .fg(if app.section == Section::Gpu {
                app.theme.hi_fg()
            } else {
                app.theme.title()
            })
            .add_modifier(Modifier::BOLD),
    );
    let pad = "─".repeat(width.saturating_sub(title.width()));
    lines.push(Line::from(vec![
        title,
        Span::styled(
            pad,
            Style::default().fg(app.theme.box_color(SectionBox::Gpu)),
        ),
    ]));
    if !app.is_collapsed(Section::Gpu) {
        if app.gpus.is_empty() {
            lines.push(Line::from(Span::styled(
                " No GPU detected",
                Style::default().fg(app.theme.inactive_fg()),
            )));
        } else {
            for (index, device) in app.gpus.iter().enumerate() {
                lines.push(gpu_metrics_line(app, index, device));
            }
        }
        let mut spare = height.saturating_sub(lines.len());
        for device in &app.gpus {
            if spare < 2 {
                break;
            }
            let rows = (spare / 2).clamp(1, HISTORY_MAX_ROWS);
            lines.extend(history_rows(app, device, width, rows, false));
            lines.extend(history_rows(app, device, width, rows, true));
            spare -= rows * 2;
        }
    }
    lines.truncate(height);
    let spare = height.saturating_sub(lines.len());
    if lines.len() > 1 && spare > 0 {
        let gaps = lines.len() - 1;
        let base = spare / gaps;
        let extra = spare % gaps;
        let mut spaced = Vec::with_capacity(height);
        for (index, line) in lines.into_iter().enumerate() {
            spaced.push(line);
            if index < gaps {
                for _ in 0..base + usize::from(index < extra) {
                    spaced.push(Line::default());
                }
            }
        }
        lines = spaced;
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// One core row of the grid, column-major like btop, padded to the inner width.
fn core_row_line(app: &App, row: usize, cols: usize, rows: usize, width: usize) -> Line<'static> {
    let cell_w = width.saturating_sub(cols.saturating_sub(1)) / cols;
    let mut spans: Vec<Span<'static>> = Vec::new();
    for col in 0..cols {
        let idx = col * rows + row;
        let Some(core) = app.cpu.cores.get(idx) else {
            break;
        };
        if col > 0 {
            spans.push(Span::raw(" "));
        }
        spans.extend(core_cell_spans(app, core, cell_w));
    }
    let used: usize = spans.iter().map(Span::width).sum();
    if used < width {
        spans.push(Span::raw(" ".repeat(width - used)));
    }
    Line::from(spans)
}

/// Label, segment bar and percent for one logical core; idle cores are dimmed.
fn core_cell_spans(app: &App, core: &Core, cell_w: usize) -> Vec<Span<'static>> {
    let label = format!("C{}", core.id);
    let bar_w = cell_w.saturating_sub(10).max(1);
    let pct = core.percent.map_or_else(|| "   -".to_owned(), pct_text);
    let (filled, empty) = track_fill(app, core.percent, bar_w);
    let mut spans = vec![
        Span::styled(
            format!("{label:<3} "),
            Style::default().fg(app.theme.graph_text()),
        ),
        Span::styled(
            filled,
            Style::default().fg(app
                .theme
                .util_color(core.percent.unwrap_or_default(), UtilKind::Cpu)),
        ),
        Span::styled(empty, Style::default().fg(app.theme.inactive_fg())),
        Span::styled(
            format!(" {pct}"),
            Style::default().fg(app
                .theme
                .util_color(core.percent.unwrap_or_default(), UtilKind::Cpu)),
        ),
    ];
    if core.percent.is_none_or(|p| p == 0.0) {
        for span in &mut spans {
            span.style = span.style.fg(app.theme.inactive_fg());
        }
    }
    spans
}

/// CPU model line with the sensor tail: GHz, temperature and package power.
fn model_line(app: &App) -> Line<'static> {
    let mut spans = vec![Span::styled(
        short_model(&app.cpu_model),
        Style::default()
            .fg(app.theme.title())
            .add_modifier(Modifier::BOLD),
    )];
    let sensors = app
        .active_apps()
        .find(|app| app.device_info.is_apu)
        .and_then(|app| app.stat.sensors.as_ref());
    let freq = sensors
        .and_then(|sensors| {
            sensors
                .all_cpu_core_freq_info
                .iter()
                .map(|core| core.cur)
                .max()
        })
        .unwrap_or(0);
    let mut stats = Vec::new();
    if freq > 0 {
        stats.push(Span::styled(
            format!(" {:.2} GHz", f64::from(freq) / 1000.0),
            Style::default().fg(app.theme.clock()),
        ));
    }
    if let Some(tctl) = sensors.and_then(|sensors| sensors.tctl) {
        stats.push(Span::styled(
            format!(" {}°C", tctl / 1000),
            Style::default().fg(app.theme.temp().sample(0.6)),
        ));
    }
    if let Some(watts) = sensors
        .and_then(|sensors| sensors.average_power.as_ref())
        .map(|power| power.value)
    {
        stats.push(Span::styled(
            format!(" {watts}W"),
            Style::default().fg(app.theme.power()),
        ));
    }
    for stat in stats {
        spans.push(Span::styled(
            " ·",
            Style::default().fg(app.theme.graph_text()),
        ));
        spans.push(stat);
    }
    Line::from(spans)
}

/// Full-width CPU track with the percent and idle share at the right edge.
fn usage_line(app: &App, width: usize) -> Line<'static> {
    let pct = app.cpu.cpu_percent;
    let idle = pct.map_or_else(|| app.cpu.status().to_owned(), idle_text);
    let right = format!("{}  {idle}", pct.map_or_else(|| "N/A".to_owned(), pct_text));
    let track = width.saturating_sub(right.chars().count() + 2).max(1);
    let (filled, empty) = track_fill(app, pct, track);
    let mut spans = vec![
        Span::styled(
            filled,
            Style::default().fg(app.theme.util_color(pct.unwrap_or_default(), UtilKind::Cpu)),
        ),
        Span::styled(empty, Style::default().fg(app.theme.inactive_fg())),
        Span::styled(
            format!("  {right}"),
            Style::default().fg(app.theme.graph_text()),
        ),
    ];
    let used: usize = spans.iter().map(Span::width).sum();
    if used < width {
        spans.push(Span::raw(" ".repeat(width - used)));
    }
    Line::from(spans)
}

/// Folded CPU keeps a single summary row inside the combined card.
fn cpu_summary_line(app: &App) -> Line<'static> {
    let usage = app
        .cpu
        .cpu_percent
        .map(pct_text)
        .unwrap_or_else(|| app.cpu.status().to_owned());
    let swap = if app.mem.has_swap_info {
        format!("{:.0}%", app.mem.swap_used_pct())
    } else {
        "-".into()
    };
    Line::from(Span::styled(
        format!(
            " {usage}  {}  avail {}  SWP {swap}",
            app.mem.load_text(),
            processes::fmt_kib(app.mem.available()),
        ),
        Style::default().fg(app.theme.graph_text()),
    ))
}

/// RAM/SWAP style gauge: label, bracketed track and percent at the right.
fn labeled_track_line(
    app: &App,
    label: &str,
    pct: Option<f64>,
    width: usize,
    util: UtilKind,
    dim: bool,
) -> Line<'static> {
    let right = pct.map(pct_text).unwrap_or_else(|| "N/A".to_owned());
    let track = width
        .saturating_sub(label.chars().count() + right.chars().count() + 4)
        .max(1);
    let (filled, empty) = track_fill(app, pct, track);
    let fill_color = app.theme.util_color(pct.unwrap_or_default(), util);
    let mut spans = vec![
        Span::styled(
            format!("{label} "),
            Style::default().fg(app.theme.graph_text()),
        ),
        Span::styled("[", Style::default().fg(app.theme.inactive_fg())),
        Span::styled(filled, Style::default().fg(fill_color)),
        Span::styled(empty, Style::default().fg(app.theme.inactive_fg())),
        Span::styled("]", Style::default().fg(app.theme.inactive_fg())),
        Span::styled(
            format!(" {right}"),
            Style::default().fg(if pct.is_some() {
                fill_color
            } else {
                app.theme.inactive_fg()
            }),
        ),
    ];
    if dim {
        for span in &mut spans {
            span.style = span.style.fg(app.theme.inactive_fg());
        }
    }
    let used: usize = spans.iter().map(Span::width).sum();
    if used < width {
        spans.push(Span::raw(" ".repeat(width - used)));
    }
    Line::from(spans)
}

/// Unlabeled track; a gray idle bar when the reading is missing.
fn plain_track_line(app: &App, pct: Option<f64>, width: usize, util: UtilKind) -> Line<'static> {
    let (filled, empty) = track_fill(app, pct, width);
    Line::from(vec![
        Span::styled(
            filled,
            Style::default().fg(app.theme.util_color(pct.unwrap_or_default(), util)),
        ),
        Span::styled(empty, Style::default().fg(app.theme.inactive_fg())),
    ])
}

/// Block-glyph track fill with the active block style's fractional edge.
fn track_fill(app: &App, pct: Option<f64>, track: usize) -> (String, String) {
    let style = gauge::block_style(app.block_style);
    let Some(pct) = pct else {
        return (String::new(), style.empty.repeat(track));
    };
    let steps = ((track as f64) * (pct / 100.0).clamp(0.0, 1.0) * 8.0).round() as usize;
    let (mut whole, remainder) = (steps / 8, steps % 8);
    let partial = match style.ramp {
        Some(ramp) if remainder > 0 => ramp[remainder],
        _ => {
            if remainder >= 4 {
                whole += 1;
            }
            ""
        }
    };
    let whole = whole.min(track);
    let used = whole + partial.chars().count();
    (
        format!("{}{partial}", style.full.repeat(whole)),
        style.empty.repeat(track.saturating_sub(used)),
    )
}

/// used / shared / cache / dirty counters under the RAM gauge.
fn metrics_line(app: &App) -> Line<'static> {
    let m = &app.mem;
    let used = m
        .available()
        .map(|_| fmt_gb(m.mem_used_gb()))
        .unwrap_or_else(|| "-".into());
    let mut spans = Vec::new();
    for (label, value) in [
        ("used", used),
        ("shared", processes::fmt_kib(m.shared_kb)),
        ("cache", processes::fmt_kib(m.cached_kb)),
        ("dirty", processes::fmt_kib(m.dirty_kb)),
    ] {
        spans.push(Span::styled(
            format!("{label} "),
            Style::default().fg(app.theme.proc_misc()),
        ));
        spans.push(Span::styled(
            format!("{value}  "),
            Style::default().fg(app.theme.main_fg()),
        ));
    }
    Line::from(spans)
}

/// One GPU summary row: utilization, VRAM headroom, GTT limit, power, temp.
fn gpu_metrics_line(app: &App, index: usize, device: &GpuDevice) -> Line<'static> {
    let Some(a) = device.app.as_ref().filter(|_| !device.is_sleeping()) else {
        let status = if device.is_sleeping() {
            "sleeping"
        } else {
            "telemetry unavailable"
        };
        return Line::from(Span::styled(
            format!(" GPU{index}  {status} "),
            Style::default().fg(app.theme.inactive_fg()),
        ));
    };
    let gfx = a.stat.activity.gfx.map(f64::from);
    let util = gfx.map_or(app.theme.inactive_fg(), |p| {
        app.theme.util_color(p, UtilKind::Gpu)
    });
    let mut spans = vec![
        Span::styled(
            format!("GPU{index} "),
            Style::default()
                .fg(app.theme.graph_text())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            gfx.map_or_else(|| "-".to_owned(), |p| format!("{p:.0}%")),
            Style::default().fg(util).add_modifier(Modifier::BOLD),
        ),
    ];
    let pools = &a.stat.vram_usage.0;
    let (vram_used, vram_total) = crate::app::gpu_pool(&pools.vram);
    let (gtt_used, gtt_total) = crate::app::gpu_pool(&pools.gtt);
    if vram_total > 0 {
        spans.push(Span::styled(
            format!(
                " · VRAM {}/{} · {} free",
                fmt_bytes(vram_used),
                fmt_bytes(vram_total),
                fmt_bytes(vram_total.saturating_sub(vram_used)),
            ),
            Style::default().fg(app.theme.main_fg()),
        ));
    }
    if gtt_total > 0 {
        spans.push(Span::styled(
            format!(
                " · GTT {}/{} limit",
                fmt_bytes(gtt_used),
                fmt_bytes(gtt_total)
            ),
            Style::default().fg(app.theme.main_fg()),
        ));
    }
    if let Some(sensors) = a.stat.sensors.as_ref() {
        let cap = sensors.power_cap.as_ref().and_then(|cap| {
            [cap.current, cap.default]
                .into_iter()
                .find(|watts| *watts > 0)
        });
        match sensors.any_hwmon_power().map(|power| power.value) {
            Some(watts) => spans.push(Span::styled(
                format!(" · {watts}W"),
                Style::default().fg(app.theme.power()),
            )),
            None => {
                if let Some(cap) = cap {
                    spans.push(Span::styled(
                        format!(" · limit {cap}W"),
                        Style::default().fg(app.theme.power()),
                    ));
                }
            }
        }
        if let Some(temp) = sensors.edge_temp.as_ref().map(|temp| temp.current) {
            spans.push(Span::styled(
                format!(" · {temp}°C"),
                Style::default().fg(app.theme.temp().sample(0.5)),
            ));
        }
    }
    Line::from(spans)
}

/// `height` rows of one device history; the label heads the first row only.
fn history_rows(
    app: &App,
    device: &GpuDevice,
    width: usize,
    height: usize,
    memory: bool,
) -> Vec<Line<'static>> {
    let (label, history, gradient) = if memory {
        ("VRAM ", &device.hist_mem, app.theme.used())
    } else {
        ("GPU  ", &device.hist_gpu, app.theme.gpu())
    };
    history
        .braille_graph(
            width.saturating_sub(label.chars().count()),
            height,
            gradient,
        )
        .into_iter()
        .enumerate()
        .map(|(row, line)| {
            if row == 0 {
                let mut spans = vec![Span::styled(
                    label,
                    Style::default().fg(app.theme.graph_text()),
                )];
                spans.extend(line.spans);
                Line::from(spans)
            } else {
                line
            }
        })
        .collect()
}

/// The single NPU footer line under the core grid.
fn npu_line(app: &App) -> Line<'static> {
    let npu = app.npu_info.as_ref();
    let name: String = npu
        .map(|npu| npu.name.trim_start_matches("NPU ").trim().to_owned())
        .unwrap_or_else(|| "XDNA".to_owned());
    let mut spans = vec![
        Span::styled(
            "NPU",
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  ", Style::default().fg(app.theme.graph_text())),
        Span::styled(name, Style::default().fg(app.theme.npu().sample(0.6))),
        Span::styled(" · ", Style::default().fg(app.theme.graph_text())),
    ];
    if npu.is_some_and(|npu| npu.fdinfo_supported) {
        let pct = app.hist_npu.latest() as f64;
        let memory = app
            .active_apps()
            .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
            .map(|p| p.usage.total_memory)
            .sum::<u64>();
        spans.push(Span::styled(
            format!("{pct:.0}%"),
            Style::default()
                .fg(app.theme.util_color(pct, UtilKind::Npu))
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(
                " · clients {} · {}",
                npu::npu_ctx_count(app),
                processes::fmt_kib(Some(memory))
            ),
            Style::default().fg(app.theme.proc_misc()),
        ));
    } else {
        spans.push(Span::styled(
            "N/A · telemetry unavailable",
            Style::default().fg(app.theme.inactive_fg()),
        ));
    }
    Line::from(spans)
}

fn separator_line(width: usize, color: Color) -> Line<'static> {
    Line::from(Span::styled("─".repeat(width), Style::default().fg(color)))
}

/// Percent text: one decimal below 10%, whole percent above.
fn pct_text(pct: f64) -> String {
    if pct < 9.95 {
        format!("{pct:.1}%")
    } else {
        format!("{pct:.0}%")
    }
}

/// Idle text: one decimal while either the load or the idle stays low.
fn idle_text(pct: f64) -> String {
    let idle = 100.0 - pct;
    if pct < 9.95 || idle < 10.0 {
        format!("idle {idle:.1}%")
    } else {
        format!("idle {idle:.0}%")
    }
}

fn rate(kib: u64) -> String {
    if kib < 1024 {
        format!("{kib}K/s")
    } else {
        format!("{:.1}M/s", kib as f64 / 1024.0)
    }
}

fn fmt_gb(gb: f64) -> String {
    format!("{gb:.1}G")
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

fn short_model(name: &str) -> String {
    name.split(" w/")
        .next()
        .unwrap_or(name)
        .replace("AMD ", "")
        .replace("Processor", "")
        .trim()
        .to_string()
}

fn short_gpu_name(name: &str) -> String {
    name.split(" w/")
        .next()
        .unwrap_or(name)
        .trim()
        .chars()
        .take(24)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::draw;
    use crate::app::App;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// swap filled but quiet, and one idle plus one busy core per host line.
    fn test_app() -> App {
        let mut app = App::init_without_hardware();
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
        for id in app.cpu.cores.iter().map(|core| core.id).collect::<Vec<_>>() {
            app.hist_cores
                .entry(id)
                .or_insert_with(|| crate::history::History::new(4));
        }
        app.mem.mem_total_kb = 32 << 20;
        app.mem.mem_avail_kb = 20 << 20;
        app.mem.has_swap_info = true;
        app.mem.swap_total_kb = 8 << 20;
        app.mem.swap_free_kb = 7 << 20;
        app.mem.activity.psi10 = Some(0.0);
        app.mem.activity.swap_kbps = Some((0, 0));
        app
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        buf.content().iter().map(|cell| cell.symbol()).collect()
    }

    fn row_text(buf: &ratatui::buffer::Buffer, width: u16, y: u16) -> String {
        let start = y as usize * width as usize;
        buf.content()[start..start + width as usize]
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn band_height(h: u16) -> u16 {
        ((h as u32 * 42 / 100) as u16)
            .clamp(14, 23)
            .min(h.saturating_sub(2))
    }

    #[test]
    fn combined_cards_bring_the_table_below_the_band() {
        for (w, h) in [(128, 30), (160, 40), (206, 56)] {
            let mut app = test_app();
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| draw(frame, Rect::new(0, 0, w, h), &mut app))
                .unwrap();
            let buf = terminal.backend().buffer();
            let text = buffer_text(buf);
            assert!(text.contains(env!("CARGO_PKG_NAME")), "{w}x{h}");
            assert!(text.contains("PROCESSES"), "{w}x{h}");
            assert!(text.contains("q quit"), "{w}x{h}");
            // Both cards share row 1 and the table starts right below the band.
            let row = row_text(buf, w, 1);
            assert!(row.contains("CPU"), "{w}x{h}: {row}");
            assert!(row.contains("MEM"), "{w}x{h}: {row}");
            let row = row_text(buf, w, 1 + band_height(h));
            assert!(row.contains("PROCESSES"), "{w}x{h}: {row}");
        }
    }

    #[test]
    fn core_grid_and_mem_gauges_live_inside_the_band() {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(128, 30)).unwrap();
        terminal
            .draw(|frame| draw(frame, Rect::new(0, 0, 128, 30), &mut app))
            .unwrap();
        let buf = terminal.backend().buffer();
        let band = band_height(30);
        let text = buffer_text(buf);
        assert!(text.contains("RAM"), "128x30");
        assert!(text.contains("SWP"), "128x30");
        let c0 = (0..30).find(|y| row_text(buf, 128, *y).contains("C0"));
        assert!(c0.is_some_and(|y| y < 1 + band), "128x30");
        let swp = (0..30)
            .find(|y| row_text(buf, 128, *y).contains("SWP"))
            .expect("SWP gauge");
        assert!(swp < 1 + band, "128x30");
    }

    #[test]
    fn npu_footer_stays_inside_the_cpu_card() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(crate::app::NpuInfo {
            name: "NPU Strix Halo".into(),
            bdf: "04:00.0".into(),
            fw_version: None,
            fdinfo_supported: true,
        });
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let buf = terminal.backend().buffer();
        let band = 1 + band_height(56);
        let npu = (0..56)
            .find(|y| row_text(buf, 206, *y).contains("NPU"))
            .expect("NPU footer");
        assert!(npu < band, "206x56: row {npu} escapes the band");
        assert!(
            buffer_text(buf).contains("clients"),
            "NPU footer carries the context count"
        );
    }

    #[test]
    fn narrow_and_short_terminals_keep_the_stacked_dashboard() {
        for (w, h) in [(40, 10), (80, 24), (127, 40), (206, 25)] {
            let mut app = test_app();
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| draw(frame, Rect::new(0, 0, w, h), &mut app))
                .unwrap();
            let footer = row_text(terminal.backend().buffer(), w, h - 1);
            assert!(footer.contains("q quit"), "{w}x{h}: {footer}");
            assert!(footer.contains("? help"), "{w}x{h}: {footer}");
        }
    }
}
