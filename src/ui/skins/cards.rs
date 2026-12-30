//! Cards skin: a split desktop layout modelled on the reference desktop.
//! Wide terminals give the left column (~48%) a stack of rounded resource
//! cards — CPU with a segment-bar core grid, MEM with used/swap bars, GPU
//! with pool metrics and usage bars, and a compact NPU card — separated by a
//! single blank row, and the right column (~52%) a custom process table with
//! a horizontal per-process memory bar. Narrow or short terminals stack the
//! same cards compactly above the shared process table, keeping a protected
//! row floor. Placement, cards and table live here; data and interaction
//! come from the shared `App` state.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};

use crate::app::{App, GpuDevice, Section, gpu_pool};
use crate::cpu::Core;
use crate::proc_groups::RowKind;
use crate::processes::{ProcRow, SortKey};
use crate::theme::{Gradient, SectionBox, UtilKind};

use crate::ui::{chrome, detail, processes};

/// Both dimensions must clear these for the two-column split.
const WIDE_MIN_WIDTH: u16 = 150;
const WIDE_MIN_HEIGHT: u16 = 40;
/// The resource column takes ~48% of the width; the table keeps the rest.
const LEFT_PERCENT: u32 = 48;
/// The narrow stack degrades cards before the table drops below this.
const TABLE_MIN_NARROW: u16 = 8;
/// Core grid columns on the wide left card.
const CORE_COLUMNS: usize = 4;
/// Per-process memory bar width bounds; it absorbs spare table width.
const BAR_MIN_WIDTH: u16 = 20;
const BAR_MAX_WIDTH: u16 = 28;
/// Blank row kept between stacked cards.
const CARD_GAP: u16 = 1;

/// Placement of every card for one frame. A zero height means "skipped".
struct CardsPanels {
    header: Rect,
    cpu: Rect,
    mem: Rect,
    gpu: Rect,
    npu: Rect,
    processes: Rect,
    footer: Rect,
}

/// Pure layout: no drawing, no app state. Wide terminals size the cards to
/// their content and stretch them proportionally so the left stack fills the
/// body exactly; cramped terminals trim cards before the table loses rows.
fn cards_panels(
    area: Rect,
    cores: usize,
    devices: usize,
    has_npu: bool,
    cpu_folded: bool,
    gpu_folded: bool,
    npu_folded: bool,
) -> CardsPanels {
    let wide = area.width >= WIDE_MIN_WIDTH && area.height >= WIDE_MIN_HEIGHT;
    let header = Rect::new(area.x, area.y, area.width, area.height.min(1));
    let footer = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(1),
        area.width,
        area.height.min(1),
    );
    let mut rest = Rect::new(
        area.x,
        area.y + header.height,
        area.width,
        area.height.saturating_sub(header.height + footer.height),
    );
    let left =
        ((area.width as u32 * LEFT_PERCENT / 100) as u16).clamp(1, area.width.saturating_sub(2));
    let card_width = if wide { left - 1 } else { area.width };

    let grid_rows = if cores > 0 && !cpu_folded {
        cores.div_ceil(CORE_COLUMNS) as u16
    } else {
        0
    };
    let mut cpu = if cpu_folded { 3 } else { 2 + 1 + 1 + grid_rows };
    let mut mem: u16 = 8;
    let mut gpu = if devices == 0 || gpu_folded {
        3
    } else {
        2 + 2 * devices.min(4) as u16
    };
    let mut npu = if !has_npu {
        0
    } else if npu_folded {
        1
    } else {
        4
    };
    let mut total = stack_total(cpu, mem, gpu, npu);

    if wide {
        // Fill the body exactly: spare rows stretch every card in proportion
        // to its natural height, so no gray band is left under the stack.
        if total <= rest.height as u32 {
            let surplus = rest.height as u32 - total;
            let add = distribute(surplus as u16, &[cpu, mem, gpu, npu]);
            // Give each card breathing room, not an arbitrarily tall empty box.
            cpu += add[0].min(7);
            mem += add[1].min(4);
            gpu += add[2].min(3);
            npu += add[3].min(2);
        } else {
            trim_stack(&mut cpu, &mut mem, &mut gpu, &mut npu, rest.height as u32);
        }
    } else {
        // Narrow stack: no core grid, summary-only NPU; the table keeps its
        // protected floor.
        cpu = cpu.min(3);
        npu = npu.min(1);
        let cap = rest.height.saturating_sub(TABLE_MIN_NARROW);
        while total > cap as u32 {
            if npu > 0 {
                npu = 0;
            } else if gpu > 3 {
                gpu -= 1;
            } else if mem > 4 {
                mem -= 1;
            } else if cpu > 3 {
                cpu -= 1;
            } else {
                break;
            }
            total = stack_total(cpu, mem, gpu, npu);
        }
    }

    let cpu_rect = take(&mut rest, cpu, card_width);
    skip_gap(&mut rest);
    let mem_rect = take(&mut rest, mem, card_width);
    skip_gap(&mut rest);
    let gpu_rect = take(&mut rest, gpu, card_width);
    let npu_rect = if npu > 0 {
        skip_gap(&mut rest);
        take(&mut rest, npu, card_width)
    } else {
        Rect::new(rest.x, rest.y, card_width, 0)
    };
    let processes = if wide {
        Rect::new(
            area.x + left,
            area.y + header.height,
            area.width.saturating_sub(left),
            area.height.saturating_sub(header.height + footer.height),
        )
    } else {
        rest
    };
    CardsPanels {
        header,
        cpu: cpu_rect,
        mem: mem_rect,
        gpu: gpu_rect,
        npu: npu_rect,
        processes,
        footer,
    }
}

/// Stack footprint including the blank rows between present cards.
fn stack_total(cpu: u16, mem: u16, gpu: u16, npu: u16) -> u32 {
    cpu as u32 + mem as u32 + gpu as u32 + npu as u32 + if npu > 0 { 3 } else { 2 }
}

/// Shrink the stack until it fits, dropping the least informative rows first.
fn trim_stack(cpu: &mut u16, mem: &mut u16, gpu: &mut u16, npu: &mut u16, budget: u32) {
    while stack_total(*cpu, *mem, *gpu, *npu) > budget {
        if *npu > 0 {
            *npu = 0;
        } else if *gpu > 3 {
            *gpu -= 1;
        } else if *mem > 4 {
            *mem -= 1;
        } else if *cpu > 3 {
            *cpu -= 1;
        } else {
            break;
        }
    }
}

/// Largest-remainder split of `surplus` over the card weights, so the parts
/// always sum back to `surplus` deterministically.
fn distribute(surplus: u16, weights: &[u16]) -> Vec<u16> {
    let mut add = vec![0u16; weights.len()];
    let total: u32 = weights.iter().map(|&w| u32::from(w)).sum();
    if total == 0 || surplus == 0 {
        return add;
    }
    let mut remainder = u32::from(surplus);
    let mut fracs: Vec<(u32, usize)> = Vec::with_capacity(weights.len());
    for (index, &weight) in weights.iter().enumerate() {
        let milli = u32::from(surplus) * u32::from(weight) * 1000 / total;
        add[index] = (milli / 1000) as u16;
        remainder -= u32::from(add[index]);
        fracs.push((milli % 1000, index));
    }
    fracs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, index) in fracs {
        if remainder == 0 {
            break;
        }
        add[index] += 1;
        remainder -= 1;
    }
    add
}

/// Consume the blank row between cards without taking a card row.
fn skip_gap(rest: &mut Rect) {
    if rest.height == 0 || CARD_GAP > rest.height {
        rest.height = rest.height.saturating_sub(CARD_GAP);
        return;
    }
    rest.y += CARD_GAP;
    rest.height -= CARD_GAP;
}

/// Carve `height` rows off the top of `rest`, clamped to what is left.
fn take(rest: &mut Rect, height: u16, width: u16) -> Rect {
    let height = height.min(rest.height);
    let rows = Rect {
        height,
        width,
        ..*rest
    };
    rest.y += height;
    rest.height -= height;
    rows
}

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let wide = area.width >= WIDE_MIN_WIDTH && area.height >= WIDE_MIN_HEIGHT;
    let panels = cards_panels(
        area,
        app.cpu.cores.len(),
        app.gpus.len(),
        app.has_npu,
        app.is_collapsed(Section::Cpu),
        app.is_collapsed(Section::Gpu),
        app.is_collapsed(Section::Npu),
    );
    chrome::draw_header(f, panels.header, app);
    if panels.cpu.height > 0 {
        draw_cpu_card(f, panels.cpu, app);
    }
    if panels.mem.height > 0 {
        draw_mem_card(f, panels.mem, app);
    }
    if panels.gpu.height > 0 {
        draw_gpu_card(f, panels.gpu, app);
    }
    if panels.npu.height > 0 && app.has_npu {
        draw_npu_card(f, panels.npu, app);
    }
    if panels.processes.height > 0 {
        if wide {
            draw_process_panel(f, panels.processes, app);
        } else {
            processes::draw(f, panels.processes, app);
        }
    }
    chrome::draw_footer(f, panels.footer, app);
}

/// Rounded card shell with a subtle gray border and a semantic title bullet.
fn card_block(
    app: &App,
    kind: SectionBox,
    label: &str,
    name: &str,
    accent: Color,
) -> Block<'static> {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(app.theme.box_color(kind)));
    let mut title = Line::from(vec![Span::styled(
        format!(" {label} "),
        Style::default().fg(accent).add_modifier(Modifier::BOLD),
    )]);
    if !name.is_empty() {
        title.spans.push(Span::styled(
            format!("· {name} "),
            Style::default().fg(app.theme.graph_text()),
        ));
    }
    block.title(title)
}

fn draw_cpu_card(f: &mut Frame, area: Rect, app: &App) {
    let block = card_block(
        app,
        SectionBox::Cpu,
        "CPU",
        &short_model(&app.cpu_model),
        app.theme.cpu().sample(0.0),
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let mut lines = vec![cpu_sensors_line(app, inner.width)];
    if inner.height > 2 {
        lines.push(Line::default());
    }
    let grid_height = inner.height.saturating_sub(lines.len() as u16);
    if grid_height > 0 {
        lines.extend(core_grid_lines(app, inner.width, grid_height as usize));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// Sensor headline: frequency, temperature and package power from the APU,
/// then loadavg and the aggregate CPU percentage. Trailing spans drop first
/// when the card is narrow.
fn cpu_sensors_line(app: &App, width: u16) -> Line<'static> {
    let sensors = app
        .active_apps()
        .find(|app| app.device_info.is_apu)
        .and_then(|app| app.stat.sensors.as_ref());
    let mut parts: Vec<(String, Style)> = Vec::new();
    if let Some(sensors) = sensors {
        if let Some(freq) = sensors
            .all_cpu_core_freq_info
            .iter()
            .map(|core| core.cur)
            .max()
            .filter(|freq| *freq > 0)
        {
            parts.push((
                format!("{:.2} GHz", f64::from(freq) / 1000.0),
                Style::default().fg(app.theme.clock()),
            ));
        }
        if let Some(temp) = sensors.tctl {
            parts.push((
                format!("{}°C", temp / 1000),
                Style::default().fg(app.theme.temp().sample(0.6)),
            ));
        }
        if let Some(power) = sensors.average_power.as_ref().map(|power| power.value) {
            parts.push((format!("{power}W"), Style::default().fg(app.theme.power())));
        }
    }
    parts.push((
        app.mem.load_text(),
        Style::default().fg(app.theme.graph_text()),
    ));
    parts.push(match app.cpu.cpu_percent {
        Some(pct) => (
            format!("{pct:.1}%"),
            Style::default().fg(app.theme.util_color(pct, UtilKind::Cpu)),
        ),
        None => (
            app.cpu.status().to_string(),
            Style::default().fg(app.theme.inactive_fg()),
        ),
    });
    spans_fit(width as usize, parts)
}

/// Join parts with " · ", clipping the first and dropping trailing parts that
/// would exceed `width` so a single line never wraps.
fn spans_fit(width: usize, parts: Vec<(String, Style)>) -> Line<'static> {
    let mut line = Line::default();
    for (index, (text, style)) in parts.into_iter().enumerate() {
        if index == 0 {
            let clipped: String = text.chars().take(width).collect();
            line.spans.push(Span::styled(clipped, style));
        } else if line.width() + 3 + text.chars().count() <= width {
            line.spans.push(Span::raw(" · "));
            line.spans.push(Span::styled(text, style));
        } else {
            break;
        }
    }
    line
}

/// Column-major core grid; each cell is `Cn [segment bar] x%`, no braille.
fn core_grid_lines(app: &App, width: u16, height: usize) -> Vec<Line<'static>> {
    let cores = &app.cpu.cores;
    if cores.is_empty() || height == 0 || width == 0 {
        return Vec::new();
    }
    let cols = (width as usize / 12)
        .clamp(1, CORE_COLUMNS)
        .min(cores.len());
    let rows = cores.len().div_ceil(cols);
    let shown = rows.min(height);
    let col_width = width as usize / cols;
    // Spread the core rows across the available card height with air between
    // them, so a tall card reads like the reference instead of showing a large
    // blank footer under a dense block.
    let gaps = shown.saturating_sub(1);
    let extra = height.saturating_sub(shown);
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
    let mut lines = Vec::with_capacity(height);
    for row in 0..shown {
        let mut spans: Vec<Span<'static>> = Vec::new();
        for column in 0..cols {
            let index = column * rows + row;
            spans.push(core_cell(cores.get(index), col_width, app));
        }
        lines.push(Line::from(spans));
        if let Some(&gap_after) = blanks.get(row) {
            for _ in 0..gap_after {
                lines.push(Line::default());
            }
        }
    }
    lines
}

/// One core cell padded to exactly `width` columns: label, segment bar and
/// percent. Idle and unavailable cores are deemphasized.
fn core_cell(core: Option<&Core>, width: usize, app: &App) -> Span<'static> {
    let (label, percent) = match core {
        Some(core) => (format!("C{} ", core.id), core.percent),
        None => ("   ".to_string(), None),
    };
    let pct_text = match percent {
        Some(percent) if percent < 9.95 => format!("{percent:.1}%"),
        Some(percent) => format!("{percent:.0}%"),
        None => "-".to_string(),
    };
    let dim = percent.is_none_or(|p| p == 0.0);
    let color = if dim {
        app.theme.inactive_fg()
    } else {
        app.theme
            .util_color(percent.unwrap_or_default(), UtilKind::Cpu)
    };
    let bar_width = width
        .saturating_sub(label.chars().count() + 1 + pct_text.chars().count() + 1)
        .min(12);
    let mut bar = String::new();
    if bar_width > 0 {
        let filled = clamp_filled(percent.unwrap_or_default(), bar_width as u16) as usize;
        bar.push_str(&"█".repeat(filled));
        bar.push_str(&"░".repeat(bar_width - filled));
    }
    let text = format!("{label}{bar} {pct_text}");
    let pad = width.saturating_sub(text.chars().count());
    Span::styled(
        format!("{text}{}", " ".repeat(pad)),
        Style::default().fg(color),
    )
}

/// Vertically balance short card content inside a stretched card.
fn centered_lines(lines: Vec<Line<'static>>, height: usize) -> Vec<Line<'static>> {
    let spare = height.saturating_sub(lines.len());
    if lines.len() < 2 || spare == 0 {
        return lines;
    }
    // Keep the first row near the top and place breathing space between rows,
    // like a compact card rather than a large empty footer.
    let gaps = lines.len() - 1;
    let base = spare / gaps;
    let extra = spare % gaps;
    let mut out = Vec::with_capacity(height);
    for (index, line) in lines.into_iter().enumerate() {
        out.push(line);
        if index < gaps {
            for _ in 0..base + usize::from(index < extra) {
                out.push(Line::default());
            }
        }
    }
    out
}

fn draw_mem_card(f: &mut Frame, area: Rect, app: &App) {
    let block = card_block(
        app,
        SectionBox::Cpu,
        "MEM",
        "SYSTEM MEMORY",
        app.theme.used().sample(0.0),
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    let m = &app.mem;
    let mut lines = vec![spans_fit(
        inner.width as usize,
        vec![(
            format!(
                "{} total · {} available ({:.0}%)",
                fmt_gb(m.mem_total_gb()),
                processes::fmt_kib(m.available()),
                100.0 - m.mem_used_pct()
            ),
            Style::default().fg(app.theme.graph_text()),
        )],
    )];
    lines.push(bar_line(
        app,
        app.theme.used(),
        inner.width,
        clamp_filled(m.mem_used_pct(), inner.width),
        true,
    ));
    lines.push(spans_fit(
        inner.width as usize,
        vec![(
            format!(
                "used {} · shared {} · cache {} · dirty {}",
                fmt_gb(m.mem_used_gb()),
                processes::fmt_kib(m.shared_kb),
                processes::fmt_kib(m.cached_kb),
                processes::fmt_kib(m.dirty_kb),
            ),
            Style::default().fg(app.theme.graph_text()),
        )],
    ));
    if inner.height >= 6 && inner.width >= 36 {
        lines.push(spans_fit(
            inner.width as usize,
            vec![(
                format!(
                    "tmpfs {} · {} · PSI10 {}",
                    m.activity.tmp.map_or_else(
                        || "-".to_string(),
                        |(used, _)| { processes::fmt_kib(Some(used)) }
                    ),
                    m.activity.shm.map_or_else(
                        || "/dev/shm -".to_string(),
                        |(used, _)| { format!("/dev/shm {}", processes::fmt_kib(Some(used))) }
                    ),
                    m.activity
                        .psi10
                        .map_or_else(|| "-".to_string(), |p| format!("{p:.2}%")),
                ),
                Style::default().fg(app.theme.inactive_fg()),
            )],
        ));
    }
    let swap = if !m.has_swap_info {
        "SWAP · -".to_string()
    } else {
        format!(
            "SWAP · {} total ({:.1}% used)",
            fmt_gb(m.swap_total_gb()),
            m.swap_used_pct()
        )
    };
    lines.push(Line::from(Span::styled(
        swap,
        Style::default().fg(app.theme.graph_text()),
    )));
    lines.push(bar_line(
        app,
        app.theme.used(),
        inner.width,
        clamp_filled(m.swap_used_pct(), inner.width),
        true,
    ));
    lines.truncate(inner.height as usize);
    let lines = centered_lines(lines, inner.height as usize);
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_gpu_card(f: &mut Frame, area: Rect, app: &App) {
    let name = if app.gpus.len() == 1 {
        let mut name = short_name(&app.gpus[0].device_path.device_name);
        if let Some(temp) = gpu_temperature(&app.gpus[0]) {
            name.push_str(&format!(" · {temp}°C"));
        }
        name
    } else {
        format!("{} devices", app.gpus.len())
    };
    let block = card_block(
        app,
        SectionBox::Gpu,
        "GPU",
        &name,
        app.theme.gpu().sample(0.0),
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.gpus.is_empty() {
        lines.push(Line::from(Span::styled(
            "No GPU detected",
            Style::default().fg(app.theme.inactive_fg()),
        )));
    }
    for device in &app.gpus {
        let Some(a) = device.app.as_ref().filter(|_| !device.is_sleeping()) else {
            lines.push(Line::from(Span::styled(
                "telemetry unavailable",
                Style::default().fg(app.theme.inactive_fg()),
            )));
            continue;
        };
        let pools = &a.stat.vram_usage.0;
        let (vram_used, vram_total) = gpu_pool(&pools.vram);
        let (gtt_used, gtt_total) = gpu_pool(&pools.gtt);
        let util = a.stat.activity.gfx.map(f64::from);
        let mut parts: Vec<(String, Style)> = Vec::new();
        if let Some(util) = util {
            parts.push((
                format!("{util:.0}%"),
                Style::default().fg(app.theme.util_color(util, UtilKind::Gpu)),
            ));
        }
        parts.push((
            format!("VRAM {} / {}", fmt_bytes(vram_used), fmt_bytes(vram_total)),
            Style::default().fg(app.theme.graph_text()),
        ));
        parts.push((
            format!("GTT {} / {}", fmt_bytes(gtt_used), fmt_bytes(gtt_total)),
            Style::default().fg(app.theme.graph_text()),
        ));
        parts.push((
            format!("{} free", fmt_bytes(vram_total.saturating_sub(vram_used))),
            Style::default().fg(app.theme.graph_text()),
        ));
        if let Some(power) = a
            .stat
            .sensors
            .as_ref()
            .and_then(|s| s.any_hwmon_power())
            .map(|power| power.value)
        {
            parts.push((format!("{power}W"), Style::default().fg(app.theme.power())));
        }
        if let Some(cap) = a
            .stat
            .sensors
            .as_ref()
            .and_then(|s| s.power_cap.as_ref())
            .and_then(|cap| {
                [cap.current, cap.default]
                    .into_iter()
                    .find(|watts| *watts > 0)
            })
        {
            parts.push((
                format!("limit {cap}W"),
                Style::default().fg(app.theme.power()),
            ));
        }
        if let Some(temp) = gpu_temperature(device) {
            parts.push((
                format!("{temp}°C"),
                Style::default().fg(app.theme.temp().sample(0.5)),
            ));
        }
        lines.push(spans_fit(inner.width as usize, parts));
        lines.push(bar_line(
            app,
            app.theme.gpu(),
            inner.width,
            clamp_filled(util.unwrap_or(0.0), inner.width),
            true,
        ));
        // The VRAM bar is spare-height only; the utilization bar is primary.
        if inner.height >= lines.len() as u16 + 2 {
            let vram_pct = if vram_total > 0 {
                (vram_used as f64 / vram_total as f64 * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            lines.push(bar_line(
                app,
                app.theme.used(),
                inner.width,
                clamp_filled(vram_pct, inner.width),
                true,
            ));
        }
    }
    lines.truncate(inner.height as usize);
    let lines = centered_lines(lines, inner.height as usize);
    f.render_widget(Paragraph::new(lines), inner);
}

fn gpu_temperature(device: &GpuDevice) -> Option<i64> {
    device
        .app
        .as_ref()
        .filter(|_| !device.is_sleeping())
        .and_then(|a| a.stat.sensors.as_ref())
        .and_then(|s| s.edge_temp.as_ref())
        .map(|temp| temp.current)
}

fn draw_npu_card(f: &mut Frame, area: Rect, app: &App) {
    let npu = app.npu_info.as_ref();
    let name = npu
        .map(|npu| npu.name.trim_start_matches("NPU ").to_string())
        .unwrap_or_else(|| "XDNA".to_string());
    // A one- or two-row slot keeps the borderless summary line; a stretched
    // folded card must not become an empty box.
    if area.height <= 2 {
        let pct = app.hist_npu.latest();
        let style = Style::default()
            .fg(app.theme.title())
            .add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(format!(" ▸ NPU  {name}  "), style)];
        if npu.is_some_and(|npu| npu.fdinfo_supported) {
            spans.push(Span::styled(
                format!("{pct}%"),
                Style::default().fg(app.theme.util_color(pct as f64, UtilKind::Npu)),
            ));
            spans.push(Span::styled(
                format!(
                    "   clients {}   {}",
                    npu_clients(app),
                    processes::fmt_kib(Some(npu_allocated(app)))
                ),
                Style::default().fg(app.theme.proc_misc()),
            ));
        } else {
            spans.push(Span::styled(
                "telemetry unavailable",
                Style::default().fg(app.theme.inactive_fg()),
            ));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
        return;
    }
    let block = card_block(
        app,
        SectionBox::Npu,
        "NPU",
        &name,
        app.theme.npu().sample(0.0),
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    let pct = app.hist_npu.latest();
    let mut parts: Vec<(String, Style)> = vec![(
        format!(
            "{} allocated · {pct}% usage",
            processes::fmt_kib(Some(npu_allocated(app)))
        ),
        Style::default().fg(app.theme.graph_text()),
    )];
    if inner.width >= 48 {
        parts.push((
            format!("{} clients", npu_clients(app)),
            Style::default().fg(app.theme.proc_misc()),
        ));
    }
    let mut lines = vec![spans_fit(inner.width as usize, parts)];
    lines.push(bar_line(
        app,
        app.theme.npu(),
        inner.width,
        clamp_filled(pct as f64, inner.width),
        true,
    ));
    lines.truncate(inner.height as usize);
    let lines = centered_lines(lines, inner.height as usize);
    f.render_widget(Paragraph::new(lines), inner);
}

fn npu_clients(app: &App) -> usize {
    app.active_apps()
        .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
        .count()
}

fn npu_allocated(app: &App) -> u64 {
    app.active_apps()
        .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
        .map(|client| client.usage.total_memory)
        .sum()
}

/// Visible process columns for a table width, in display order. The memory
/// bar and GPU column drop before identity or numeric columns.
struct ProcessColumns {
    widths: Vec<u16>,
    bar: Option<u16>,
    gpu: bool,
    /// Full numeric set (ΔRSS60/GTT/VRAM/SWAP) so no skin hides data the
    /// others show; drops before the bar and GPU column when narrow.
    rich: bool,
}

fn process_columns(inner: u16) -> ProcessColumns {
    let mut gpu = inner >= 64;
    let mut rich = inner >= 96;
    let mut bar = if inner >= 56 {
        Some(
            inner
                .saturating_sub(60 + u16::from(rich) * 25)
                .clamp(BAR_MIN_WIDTH, BAR_MAX_WIDTH),
        )
    } else {
        None
    };
    // Identity columns survive every width; drop optional columns until the
    // name column stays readable.
    let name = loop {
        let spacing = 4 + u16::from(gpu) + u16::from(bar.is_some());
        let rich_width: u16 = if rich { 6 + 6 + 6 + 7 } else { 0 };
        let fixed: u16 = 8 + 6 + 6 + 5 + rich_width + if gpu { 3 } else { 0 } + bar.unwrap_or(0);
        let name = inner.saturating_sub(fixed + spacing);
        if name >= 4 || (!gpu && bar.is_none() && !rich) {
            break name;
        }
        if gpu {
            gpu = false;
        } else if bar.is_some() {
            bar = None;
        } else {
            rich = false;
        }
    };
    let mut widths: Vec<u16> = vec![8, name, 6];
    if let Some(bar) = bar {
        widths.push(bar);
    }
    widths.push(6);
    if rich {
        widths.push(6);
    }
    widths.push(5);
    if rich {
        widths.push(6);
        widths.push(6);
        widths.push(7);
    }
    if gpu {
        widths.push(3);
    }
    ProcessColumns {
        widths,
        bar,
        gpu,
        rich,
    }
}

fn draw_process_panel(f: &mut Frame, area: Rect, app: &mut App) {
    let block = process_block(app, area.width);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.is_collapsed(Section::Processes) {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {} processes ", app.proc_rows.len()),
                Style::default().fg(app.theme.graph_text()),
            ))),
            inner,
        );
        return;
    }
    if app.proc_rows.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " no processes ",
                Style::default().fg(app.theme.graph_text()),
            ))),
            inner,
        );
        return;
    }
    let columns = process_columns(inner.width);
    let detail_lines = app
        .proc_detail
        .as_ref()
        .map(|detail| detail::lines(app, detail, inner.width));
    let detail_height = detail_lines.as_ref().map_or(0, |lines| {
        ((lines.len() + 1) as u16).min(inner.height.saturating_sub(3))
    });
    let parts =
        Layout::vertical([Constraint::Min(3), Constraint::Length(detail_height)]).split(inner);
    let widths = columns
        .widths
        .iter()
        .map(|&width| Constraint::Length(width));
    let header = header_row(app, &columns);
    let denominator = memory_bar_denominator(app);
    let rows: Vec<Row> = app
        .proc_rows
        .iter()
        .enumerate()
        .map(|(index, row)| process_row(app, row, index, &columns, denominator))
        .collect();
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .row_highlight_style(Style::default().bg(app.theme.selected_bg()));
    f.render_stateful_widget(table, parts[0], &mut app.proc_state);
    if detail_height > 0
        && let Some(lines) = detail_lines
        && let Some(detail) = app.proc_detail.as_ref()
    {
        detail::draw(f, parts[1], app, detail, lines);
    }
}

fn process_block(app: &App, width: u16) -> Block<'static> {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(app.theme.box_color(SectionBox::Proc)))
        .title(Span::styled(
            " PROCESSES ",
            Style::default()
                .fg(app.theme.title())
                .add_modifier(Modifier::BOLD),
        ));
    if let Some(notice) = app.notice() {
        return block.title_top(Line::from(Span::styled(
            format!(" {notice} "),
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        )));
    }
    let sort = match app.proc_sort {
        Some(key) => format!("{}▼", key.label()),
        None => "none".to_string(),
    };
    let scope = if app.proc_all { "all" } else { "gpu" };
    let hints = if app.section == Section::Processes {
        if app.proc_sort.is_some() {
            " · Esc clear "
        } else {
            ""
        }
    } else if width < 96 {
        ""
    } else {
        " · tab to focus "
    };
    let info = format!(" sort {sort} · {scope} {}{hints} ", app.proc_rows.len());
    block.title_top(
        Line::from(Span::styled(
            info,
            Style::default().fg(app.theme.proc_misc()),
        ))
        .alignment(Alignment::Right),
    )
}

fn header_row(app: &App, columns: &ProcessColumns) -> Row<'static> {
    let base = Style::default()
        .fg(app.theme.proc_misc())
        .add_modifier(Modifier::BOLD);
    let active = Style::default()
        .fg(app.theme.selected_fg())
        .bg(app.theme.selected_bg())
        .add_modifier(Modifier::BOLD);
    let mut headers: Vec<(&'static str, Option<SortKey>, Alignment)> = vec![
        ("PID", None, Alignment::Right),
        ("NAME", None, Alignment::Left),
        ("SUM", Some(SortKey::Total), Alignment::Right),
    ];
    if columns.bar.is_some() {
        headers.push(("MEMORY BAR", None, Alignment::Left));
    }
    headers.push(("RSS", Some(SortKey::Mem), Alignment::Right));
    if columns.rich {
        headers.push(("ΔRSS60", None, Alignment::Right));
    }
    headers.push(("CPU%", Some(SortKey::Cpu), Alignment::Right));
    if columns.rich {
        headers.push(("GTT", None, Alignment::Right));
        headers.push(("VRAM", None, Alignment::Right));
        headers.push(("SWAP", None, Alignment::Right));
    }
    if columns.gpu {
        headers.push(("GPU", None, Alignment::Right));
    }
    let cells = headers.into_iter().map(|(label, sort, align)| {
        let is_active = sort.is_some() && sort == app.proc_sort;
        let label = if is_active {
            format!("{label}▼")
        } else {
            label.to_string()
        };
        Cell::from(Line::from(label).alignment(align)).style(if is_active { active } else { base })
    });
    Row::new(cells)
}

fn process_row(
    app: &App,
    row: &ProcRow,
    index: usize,
    columns: &ProcessColumns,
    denominator: u64,
) -> Row<'static> {
    let selected = app.proc_state.selected() == Some(index);
    let fg = if selected {
        app.theme.selected_fg()
    } else if row.has_gpu() {
        app.theme
            .process()
            .sample(row.gpu_activity() as f64 / 100.0)
    } else {
        app.theme.proc_misc()
    };
    let dim = Style::default().fg(app.theme.inactive_fg());
    let (pid, name) = identity_texts(row, app.view.kinds.get(index), app.view.grouped);
    let mut cells = vec![
        right(pid, Alignment::Right),
        Cell::from(name),
        right(processes::fmt_kib(Some(row.total_kb())), Alignment::Right),
    ];
    if let Some(bar) = columns.bar {
        cells.push(Cell::from(memory_bar(
            app,
            row.total_kb(),
            denominator,
            bar,
        )));
    }
    cells.push(right(
        processes::fmt_kib(Some(row.mem_kb)),
        Alignment::Right,
    ));
    if columns.rich {
        cells.push(right(fmt_delta(row.rss_delta_kb), Alignment::Right));
    }
    let cpu = fmt_cpu(row.cpu());
    cells.push(if row.cpu().is_some() {
        right(cpu, Alignment::Right)
    } else {
        Cell::from(Line::from(cpu).alignment(Alignment::Right)).style(dim)
    });
    if columns.rich {
        cells.push(right(processes::fmt_kib(row.gtt_kb()), Alignment::Right));
        cells.push(right(processes::fmt_kib(row.vram_kb()), Alignment::Right));
        cells.push(right(
            processes::fmt_kib(Some(row.swap_kb)),
            Alignment::Right,
        ));
    }
    if columns.gpu {
        let gpu = row
            .gpu_index()
            .map_or_else(|| "-".to_string(), |index| index.to_string());
        cells.push(if row.has_gpu() {
            right(gpu, Alignment::Right)
        } else {
            Cell::from(Line::from(gpu).alignment(Alignment::Right)).style(dim)
        });
    }
    Row::new(cells).style(Style::default().fg(fg))
}

fn right(text: String, align: Alignment) -> Cell<'static> {
    Cell::from(Line::from(text).alignment(align))
}

/// Signed resident-set change like the shared table's ΔRSS60 column.
fn fmt_delta(delta: Option<i64>) -> String {
    match delta {
        None => "-".to_string(),
        Some(0) => "0".to_string(),
        Some(value) if value > 0 => format!("+{}", processes::fmt_kib(Some(value as u64))),
        Some(value) => format!("-{}", processes::fmt_kib(Some((-value) as u64))),
    }
}

/// PID and NAME cells for a row, accounting for the grouped view kinds: a
/// group header carries its expand glyph and member count, children indent.
fn identity_texts(row: &ProcRow, kind: Option<&RowKind>, grouped: bool) -> (String, String) {
    if !grouped {
        return (row.pid.to_string(), row.name.clone());
    }
    match kind {
        Some(RowKind::Group {
            name,
            count,
            expanded,
        }) => (
            format!("{} {count}", if *expanded { "▾" } else { "▸" }),
            name.clone(),
        ),
        Some(RowKind::Child) => (row.pid.to_string(), format!("  {}", row.name)),
        Some(RowKind::Single) | None => (row.pid.to_string(), row.name.clone()),
    }
}

/// Total RAM in bytes is the memory-bar denominator; without it the widest
/// row becomes the scale so bars stay proportional.
fn memory_bar_denominator(app: &App) -> u64 {
    let total = app.mem.mem_total_kb.saturating_mul(1024);
    if total > 0 {
        return total;
    }
    app.proc_rows
        .iter()
        .map(|row| row.total_kb())
        .max()
        .map_or(1, |kib| kib.saturating_mul(1024))
}

fn memory_bar(app: &App, kib: u64, denominator: u64, width: u16) -> Line<'static> {
    bar_line(
        app,
        app.theme.process(),
        width,
        memory_bar_filled(kib, denominator, width),
        false,
    )
}

fn memory_bar_filled(kib: u64, denominator: u64, width: u16) -> u16 {
    if denominator == 0 {
        return 0;
    }
    let bytes = kib.saturating_mul(1024) as f64;
    clamp_filled(bytes / denominator as f64 * 100.0, width)
}

/// Filled cells sweep the gradient across the filled width so the bar ends in
/// the gradient's cap color; `false` sweeps across the whole bar instead.
fn bar_line(
    app: &App,
    gradient: &Gradient,
    width: u16,
    filled: u16,
    sweep_filled: bool,
) -> Line<'static> {
    let width = width as usize;
    let filled = (filled as usize).min(width);
    let mut line = Line::default();
    if filled == 0 {
        line.spans.push(Span::styled(
            "░".repeat(width),
            Style::default().fg(app.theme.inactive_fg()),
        ));
        return line;
    }
    for index in 0..width {
        let (symbol, color) = if index < filled {
            let t = if sweep_filled {
                index as f64 / filled as f64
            } else {
                index as f64 / width as f64
            };
            ("█", gradient.sample(t))
        } else {
            ("░", app.theme.inactive_fg())
        };
        line.spans
            .push(Span::styled(symbol.to_string(), Style::default().fg(color)));
    }
    line
}

fn clamp_filled(percent: f64, width: u16) -> u16 {
    let filled = (percent.clamp(0.0, 100.0) / 100.0 * width as f64).round();
    (filled as u16).min(width)
}

fn fmt_cpu(percent: Option<f32>) -> String {
    match percent {
        Some(percent) if percent < 10.0 => format!("{percent:.1}"),
        Some(percent) => format!("{percent:.0}"),
        None => "-".to_string(),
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

fn short_model(s: &str) -> String {
    let s = s.split(" w/").next().unwrap_or(s);
    s.replace("AMD ", "")
        .replace("Processor", "")
        .trim()
        .to_string()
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
        CardsPanels, cards_panels, clamp_filled, distribute, memory_bar_denominator,
        memory_bar_filled, process_columns,
    };
    use crate::app::App;
    use crate::proc_groups::RowKind;
    use crate::processes::SortKey;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    fn panels(w: u16, h: u16, cores: usize, devices: usize, has_npu: bool) -> CardsPanels {
        let area = Rect::new(0, 0, w, h);
        cards_panels(area, cores, devices, has_npu, false, false, false)
    }

    fn within(p: &CardsPanels, w: u16, h: u16) {
        for rect in [p.header, p.cpu, p.mem, p.gpu, p.npu, p.processes, p.footer] {
            assert!(
                rect.x + rect.width <= w && rect.y + rect.height <= h,
                "{rect:?} exceeds {w}x{h}"
            );
        }
    }

    #[test]
    fn wide_split_fills_the_left_stack_and_keeps_the_table_right() {
        for (w, h) in [(206, 56), (150, 40), (300, 60)] {
            let p = panels(w, h, 32, 1, true);
            within(&p, w, h);
            let pct = p.processes.x as u32 * 100 / w as u32;
            assert!((46..=50).contains(&pct), "{w}x{h}: {pct}%");
            assert_eq!(p.processes.y, 1, "{w}x{h}");
            assert_eq!(p.processes.bottom(), h - 1, "{w}x{h}");
            let left = (w as u32 * 48 / 100) as u16;
            assert_eq!(p.cpu.width, left - 1, "{w}x{h}");
            assert_eq!(p.cpu.y, 1, "{w}x{h}");
            assert_eq!(p.mem.y, p.cpu.bottom() + 1, "{w}x{h}");
            assert_eq!(p.gpu.y, p.mem.bottom() + 1, "{w}x{h}");
            assert_eq!(p.npu.y, p.gpu.bottom() + 1, "{w}x{h}");
            // Cards end above the footer with at most a small breathing margin.
            assert!(p.npu.bottom() < h, "{w}x{h}");
            assert!(p.npu.bottom() >= h - 15, "{w}x{h}");
            assert!(p.cpu.height >= p.mem.height, "{w}x{h}");
            assert!(p.mem.height >= p.gpu.height, "{w}x{h}");
            assert!(p.gpu.height >= p.npu.height, "{w}x{h}");
            assert!(p.processes.height >= 10, "{w}x{h}");
        }
    }

    #[test]
    fn narrow_and_short_terminals_stack_compact_cards_without_the_grid() {
        for (w, h) in [(80, 30), (100, 30), (120, 32), (149, 56), (150, 39)] {
            let p = panels(w, h, 32, 1, true);
            assert!(w < 150 || h < 40, "{w}x{h}");
            within(&p, w, h);
            assert_eq!(p.cpu.height, 3, "{w}x{h}");
            assert!(p.mem.height <= 8, "{w}x{h}");
            assert!(p.gpu.height <= 4, "{w}x{h}");
            assert!(p.npu.height <= 1, "{w}x{h}");
            assert!(p.cpu.y < p.mem.y && p.mem.y < p.gpu.y, "{w}x{h}");
            assert!(p.gpu.y < p.npu.y && p.npu.y <= p.processes.y, "{w}x{h}");
            assert!(p.processes.height >= 8, "{w}x{h}");
            assert_eq!(p.processes.bottom(), h - 1, "{w}x{h}");
        }
    }

    #[test]
    fn cramped_terminals_degrade_cards_before_the_process_table() {
        let p = panels(80, 24, 32, 1, true);
        within(&p, 80, 24);
        assert!(p.processes.height >= 8);
        assert_eq!(p.processes.bottom(), 23);
        assert!(p.gpu.height <= 3, "{:?}", p.gpu);
        assert!(p.mem.height <= 6, "{:?}", p.mem);
        assert!(p.cpu.height >= 3);
        // Wide but core-rich: the grid shrinks, the table keeps its height.
        let p = panels(150, 40, 256, 1, true);
        within(&p, 150, 40);
        assert!(p.cpu.height <= 29, "{:?}", p.cpu);
        assert!(p.processes.height >= 10);
        assert_eq!(p.processes.bottom(), 39);
        // Tiny terminal: everything stays inside the frame.
        let p = panels(40, 10, 8, 1, false);
        within(&p, 40, 10);
    }

    #[test]
    fn folded_sections_still_fit_the_wide_stack() {
        let p = cards_panels(Rect::new(0, 0, 206, 56), 32, 1, true, true, true, true);
        within(&p, 206, 56);
        assert!(p.cpu.height >= 3);
        assert!(p.processes.height >= 10);
        assert!(p.npu.bottom() <= 55 && p.npu.bottom() >= 34);
    }

    #[test]
    fn distribute_is_exact_and_deterministic() {
        assert_eq!(distribute(7, &[12, 8, 4, 4]), [3, 2, 1, 1]);
        assert_eq!(distribute(0, &[4, 4]), [0, 0]);
        assert_eq!(distribute(5, &[0, 0]), [0, 0]);
        let split = distribute(23, &[12, 8, 4, 4]);
        assert_eq!(split.iter().sum::<u16>(), 23);
    }

    #[test]
    fn process_columns_hide_optional_columns_when_narrow() {
        let wide = process_columns(105);
        assert!(wide.bar.is_some());
        let bar = wide.bar.unwrap();
        assert!((20..=28).contains(&bar));
        assert!(wide.gpu);
        assert!(wide.widths.iter().sum::<u16>() + 6 <= 105);
        let narrow = process_columns(40);
        assert!(narrow.bar.is_none());
        assert!(!narrow.gpu);
        assert!(narrow.widths.iter().sum::<u16>() + 4 <= 40);
    }

    #[test]
    fn memory_bar_scales_against_total_ram_and_caps_at_full() {
        assert_eq!(memory_bar_filled(8 << 20, (32 << 20) * 1024, 28), 7);
        assert_eq!(memory_bar_filled(64 << 20, (32 << 20) * 1024, 28), 28);
        assert_eq!(memory_bar_filled(0, 0, 10), 0);
        let mut app = test_app();
        assert_eq!(memory_bar_denominator(&app), (32 << 20) * 1024);
        app.mem.mem_total_kb = 0;
        app.proc_rows = vec![proc_row(1, "a", 100), proc_row(2, "b", 200)];
        assert_eq!(memory_bar_denominator(&app), 200 * 1024);
    }

    #[test]
    fn clamp_filled_caps_at_the_bar_width() {
        assert_eq!(clamp_filled(150.0, 12), 12);
        assert_eq!(clamp_filled(-1.0, 12), 0);
        assert_eq!(clamp_filled(25.0, 28), 7);
    }

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// swap filled but quiet, one idle plus one busy core per host line.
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
        app.proc_rows = vec![
            proc_row(3004925, "flash_serve-qwe", 8 << 20),
            proc_row(3423907, "python", 5 << 19),
        ];
        app.proc_sort = Some(SortKey::Total);
        app.proc_state.select(Some(0));
        app
    }

    fn proc_row(pid: i32, name: &str, mem_kb: u64) -> crate::processes::ProcRow {
        crate::processes::ProcRow {
            pid,
            uid: 1000,
            name: name.to_string(),
            mem_kb,
            swap_kb: 0,
            cpu_percent: Some(0.0),
            gpu: None,
            ..Default::default()
        }
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        buf.content().iter().map(|cell| cell.symbol()).collect()
    }

    fn row_text(buf: &ratatui::buffer::Buffer, width: u16, y: u16) -> String {
        (0..width).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn render_keeps_labels_and_survives_the_required_sizes() {
        for (w, h) in [(80, 24), (120, 32), (206, 56)] {
            let mut app = test_app();
            let area = Rect::new(0, 0, w, h);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| super::draw(frame, area, &mut app))
                .unwrap();
            let text = buffer_text(terminal.backend().buffer());
            assert!(text.contains(env!("CARGO_PKG_NAME")), "{w}x{h}");
            assert!(text.contains("CPU"), "{w}x{h}");
            assert!(text.contains("MEM"), "{w}x{h}");
            assert!(text.contains("GPU"), "{w}x{h}");
            assert!(text.contains("PROCESSES"), "{w}x{h}");
            assert!(text.contains("q quit"), "{w}x{h}");
            if (w, h) == (206, 56) {
                assert!(text.contains("C0"), "{w}x{h}");
                assert!(text.contains("MEMORY BAR"), "{w}x{h}");
                assert!(text.contains("flash_serve-qwe"), "{w}x{h}");
            }
        }
    }

    /// MEM card parity: dirty and /dev/shm belong with shared/cache/tmpfs.
    #[test]
    fn mem_card_reports_dirty_and_dev_shm() {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("dirty"), "{text}");
        assert!(text.contains("/dev/shm"), "{text}");
    }

    /// The process table must not drop the numeric columns the other skins
    /// show: SUM (renamed from MEM), ΔRSS60, GTT, VRAM, SWAP.
    #[test]
    fn process_table_carries_the_full_numeric_columns() {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        for needle in ["SUM", "ΔRSS60", "GTT", "VRAM", "SWAP"] {
            assert!(text.contains(needle), "missing {needle}: {text}");
        }
    }

    #[test]
    fn render_highlights_the_selected_row_and_fills_its_memory_bar() {
        let mut app = test_app();
        let area = Rect::new(0, 0, 206, 56);
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, area, &mut app))
            .unwrap();
        let buf = terminal.backend().buffer();
        let width = area.width;
        let row_y = (0..area.height)
            .find(|&y| row_text(buf, width, y).contains("3004925"))
            .expect("selected pid rendered");
        let text = row_text(buf, width, row_y);
        assert!(text.contains('█'), "memory bar filled: {text}");
        assert!(text.contains('░'), "memory bar remainder: {text}");
        assert!(text.contains("flash_serve-qwe"));
        // The selected row carries the theme selection background.
        let selected_bg = app.theme.selected_bg();
        assert!(
            (0..width).any(|x| buf[(x, row_y)].bg == selected_bg),
            "selection background missing"
        );
        // The next row stays unhighlighted.
        assert!(
            !(0..width).any(|x| buf[(x, row_y + 1)].bg == selected_bg),
            "selection leaked to next row"
        );
    }

    #[test]
    fn render_shows_the_npu_card_when_an_npu_is_present() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(crate::app::NpuInfo {
            name: "XDNA 2".into(),
            bdf: "04:00.0".into(),
            fw_version: None,
            fdinfo_supported: false,
        });
        let area = Rect::new(0, 0, 206, 56);
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, area, &mut app))
            .unwrap();
        assert!(buffer_text(terminal.backend().buffer()).contains("NPU"));
    }

    #[test]
    fn grouped_rows_render_group_glyphs_and_indented_children() {
        let mut app = test_app();
        app.view.grouped = true;
        app.view.kinds = vec![
            RowKind::Group {
                name: "chrome".into(),
                count: 3,
                expanded: true,
            },
            RowKind::Child,
        ];
        app.proc_rows[0] = proc_row(1, "chrome", 1024);
        let area = Rect::new(0, 0, 206, 56);
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, area, &mut app))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains('▾'));
        let buf = terminal.backend().buffer();
        let row_y = (0..area.height)
            .find(|&y| row_text(buf, area.width, y).contains("python"))
            .expect("child pid rendered");
        assert!(row_text(buf, area.width, row_y).contains("  python"));
    }
}
