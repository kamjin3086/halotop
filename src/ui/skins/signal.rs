//! Signal: warm alert-oriented dashboard. A wide terminal splits into a card
//! column on the left and an anomaly banner above the shared process table on
//! the right; narrow terminals stack the same pieces. The banner reports only
//! facts that can be derived from shared readings, never invented incidents.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, Section, gpu_mem_info, gpu_pool};
use crate::gauge::{self, Kind};
use crate::processes::ProcRow;
use crate::theme::{SectionBox, UtilKind};
use crate::ui::processes::fmt_kib;
use crate::ui::{chrome, npu, processes};

/// Width from which the two-column layout is used.
const WIDE_MIN: u16 = 150;
/// Share of the width given to the card column in the wide layout.
const LEFT_PERCENT: u32 = 34;
/// Banner rows: two borders plus the status and swap-consumer lines.
const ALERT_HEIGHT: u16 = 4;
/// The narrow stack degrades cards before the table drops below this.
const TABLE_MIN_NARROW: u16 = 8;
/// Core grid columns in the CPU card.
const CORE_COLS: usize = 4;
/// Name budget inside the swap-consumer line.
const CONSUMER_NAME_MAX: usize = 16;
/// MEM card natural height: two borders plus six content rows.
const MEM_ROWS: u16 = 8;
/// MEM card floor: headline, RAM bar and swap bar.
const MEM_MIN: u16 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Severity {
    Nominal,
    Watch,
    Pressure,
}

#[derive(Debug, PartialEq)]
struct Alert {
    severity: Severity,
    headline: String,
    detail: String,
}

#[derive(Default)]
struct AlertInput {
    avail_pct: Option<f64>,
    psi10: Option<f64>,
    swap_kbps: Option<(u64, u64)>,
    gpu_pct: Option<f64>,
    top_name: Option<String>,
    top_total_kb: u64,
    top_gtt_name: Option<String>,
    top_gtt_kb: u64,
}

fn build_alert(input: &AlertInput) -> Alert {
    let swap_busy = input
        .swap_kbps
        .is_some_and(|(i, o)| i.saturating_add(o) >= 1024);
    let pressure = input.psi10.is_some_and(|psi| psi >= 10.0)
        || swap_busy
        || input.avail_pct.is_some_and(|avail| avail < 10.0)
        || input.gpu_pct.is_some_and(|pct| pct >= 90.0);
    if pressure {
        let (headline, detail) = if input.psi10.is_some_and(|psi| psi >= 10.0) {
            (
                "MEMORY PRESSURE",
                format!(
                    "PSI10 {:.2}% — tasks are stalling on memory",
                    input.psi10.unwrap_or(0.0)
                ),
            )
        } else if swap_busy {
            let (i, o) = input.swap_kbps.unwrap_or((0, 0));
            (
                "ACTIVE SWAPPING",
                format!("Swap in {}K/s · out {}K/s", i, o),
            )
        } else if input.avail_pct.is_some_and(|avail| avail < 10.0) {
            (
                "LOW AVAILABLE MEMORY",
                format!(
                    "Only {:.1}% of RAM is available",
                    input.avail_pct.unwrap_or(0.0)
                ),
            )
        } else {
            (
                "GPU MEMORY NEAR LIMIT",
                format!("GPU pool is {:.0}% allocated", input.gpu_pct.unwrap_or(0.0)),
            )
        };
        return Alert {
            severity: Severity::Pressure,
            headline: headline.into(),
            detail,
        };
    }
    let watch = input.avail_pct.is_some_and(|avail| avail < 20.0)
        || input.psi10.is_some_and(|psi| psi > 1.0)
        || input.gpu_pct.is_some_and(|pct| pct >= 75.0);
    if watch {
        return Alert {
            severity: Severity::Watch,
            headline: "RESOURCE WATCH".into(),
            detail: format!(
                "Available {:.0}% · PSI10 {:.2}% · GPU pool {:.0}%",
                input.avail_pct.unwrap_or(0.0),
                input.psi10.unwrap_or(0.0),
                input.gpu_pct.unwrap_or(0.0),
            ),
        };
    }
    let detail = if input.top_gtt_kb > 0 {
        format!(
            "No active memory pressure or paging · top GTT {} {}",
            fmt_kib(Some(input.top_gtt_kb)),
            input.top_gtt_name.as_deref().unwrap_or("process"),
        )
    } else if let Some(name) = &input.top_name {
        format!(
            "No active memory pressure or paging · top allocation {} {}",
            fmt_kib(Some(input.top_total_kb)),
            name,
        )
    } else {
        "No active memory pressure or active paging detected".into()
    };
    Alert {
        severity: Severity::Nominal,
        headline: "SYSTEM NOMINAL".into(),
        detail,
    }
}

fn alert_for(app: &App) -> Alert {
    let gpu_pct = app.gpus.iter().find_map(|device| {
        (!device.is_sleeping())
            .then_some(device.app.as_ref())
            .flatten()
            .map(|gpu| gpu_mem_info(gpu).percent)
    });
    let top = app
        .proc_rows
        .iter()
        .filter(|row| row.pid > 0)
        .max_by_key(|row| row.total_kb());
    let top_gtt = app
        .proc_rows
        .iter()
        .filter(|row| row.pid > 0)
        .max_by_key(|row| row.gtt_kb().unwrap_or(0));
    build_alert(&AlertInput {
        avail_pct: app.mem.available().map(|_| 100.0 - app.mem.mem_used_pct()),
        psi10: app.mem.activity.psi10,
        swap_kbps: app.mem.activity.swap_kbps,
        gpu_pct,
        top_name: top.map(|row| row.name.clone()),
        top_total_kb: top.map_or(0, |row| row.total_kb()),
        top_gtt_name: top_gtt.map(|row| row.name.clone()),
        top_gtt_kb: top_gtt.and_then(|row| row.gtt_kb()).unwrap_or(0),
    })
}

fn severity_color(app: &App, severity: Severity) -> Color {
    match severity {
        Severity::Nominal => app.theme.hi_fg(),
        Severity::Watch => app.theme.temp().sample(0.45),
        Severity::Pressure => app.theme.temp().sample(0.9),
    }
}

/// Top three processes holding swapped pages, largest first.
fn swap_consumers(app: &App) -> String {
    let mut rows: Vec<&ProcRow> = app.proc_rows.iter().filter(|row| row.swap_kb > 0).collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.swap_kb));
    rows.truncate(3);
    if rows.is_empty() {
        return "HIGH SWAP CONSUMERS: none".to_string();
    }
    let entries: Vec<String> = rows
        .iter()
        .map(|row| {
            let name: String = row.name.chars().take(CONSUMER_NAME_MAX).collect();
            format!("{name} {}", fmt_kib(Some(row.swap_kb)))
        })
        .collect();
    format!("HIGH SWAP CONSUMERS: {}", entries.join(", "))
}

fn draw_alert(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let alert = alert_for(app);
    let amber = app.theme.temp().sample(0.5);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(amber))
        .title(Span::styled(
            " ANOMALY CALLOUT BANNER ",
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height > 0 {
        let status = severity_color(app, alert.severity);
        f.render_widget(
            Paragraph::new(vec![
                Line::from(vec![
                    Span::styled(
                        format!("{}: ", alert.headline),
                        Style::default().fg(status).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(alert.detail, Style::default().fg(app.theme.main_fg())),
                ]),
                Line::from(Span::styled(
                    swap_consumers(app),
                    Style::default().fg(amber),
                )),
            ]),
            inner,
        );
    }
}

/// Rounded card frame. Collapsible sections carry the disclosure indicator so
/// `Space` folding stays visible, matching the shared section blocks.
fn card_block(
    app: &App,
    section: Option<Section>,
    title: &str,
    kind: SectionBox,
) -> Block<'static> {
    let focused = section.is_some_and(|s| app.section == s);
    let indicator = section.map_or(' ', |s| if app.is_collapsed(s) { '▸' } else { '▾' });
    Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(if focused {
            app.theme.hi_fg()
        } else {
            app.theme.box_color(kind)
        }))
        .title(Span::styled(
            format!(" {indicator} {title} "),
            Style::default()
                .fg(if focused {
                    app.theme.hi_fg()
                } else {
                    app.theme.title()
                })
                .add_modifier(Modifier::BOLD),
        ))
}

/// Row budget of every card in the left column. Zero means "card skipped".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CardPlan {
    cpu: u16,
    mem: u16,
    gpu: u16,
    npu: u16,
}

impl CardPlan {
    fn cards(self) -> [(usize, u16); 4] {
        [(0, self.cpu), (1, self.mem), (2, self.gpu), (3, self.npu)]
    }

    /// Card rows plus the blank gap rows between neighbouring cards.
    fn total(self) -> u16 {
        self.cpu + self.mem + self.gpu + self.npu + if self.npu > 0 { 3 } else { 2 }
    }
}

/// Natural heights: CPU stats + usage bar + core grid, MEM five rows, GPU two
/// rows per device, NPU stats + idle bar.
fn card_naturals(app: &App) -> (CardPlan, usize) {
    let cores = app.cpu.cores.len();
    let grid = if app.is_collapsed(Section::Cpu) || cores == 0 {
        0
    } else {
        cores.div_ceil(CORE_COLS)
    };
    let cpu = if app.is_collapsed(Section::Cpu) {
        1
    } else {
        2 + 2 + grid as u16
    };
    let gpu_content = if app.gpus.is_empty() {
        1
    } else {
        2 * app.gpus.len()
    };
    let gpu = if app.is_collapsed(Section::Gpu) {
        1
    } else {
        2 + gpu_content as u16
    };
    let npu = if !app.has_npu {
        0
    } else if app.is_collapsed(Section::Npu) {
        1
    } else {
        4
    };
    (
        CardPlan {
            cpu,
            mem: MEM_ROWS,
            gpu,
            npu,
        },
        grid,
    )
}

/// Shrink the stack to fit `budget`, trading optional detail in a fixed order
/// so the core grid goes before swap detail and the NPU card before the CPU
/// usage bar.
fn fit_cards(app: &App, budget: u16) -> (CardPlan, usize) {
    let (mut plan, mut grid) = card_naturals(app);
    let gpu_min = if app.gpus.is_empty() {
        3
    } else {
        2 + app.gpus.len() as u16
    };
    loop {
        if plan.total() <= budget {
            return (plan, grid);
        }
        if grid > 0 {
            let dropped = grid as u16;
            grid = 0;
            plan.cpu = plan.cpu.saturating_sub(dropped);
        } else if plan.mem > MEM_MIN {
            plan.mem = MEM_MIN;
        } else if plan.gpu > gpu_min {
            plan.gpu = gpu_min;
        } else if plan.npu > 0 {
            plan.npu = 0;
        } else if plan.cpu > 3 {
            plan.cpu = 3;
        } else {
            return (plan, grid);
        }
    }
}

/// Allow each card a small amount of breathing room. Leftover rows stay below
/// the stack rather than turning one card into a mostly empty panel.
fn distribute_surplus(plan: &mut CardPlan, surplus: u16) {
    let mut left = surplus;
    for (slot, cap) in [
        (&mut plan.cpu, 7u16),
        (&mut plan.mem, 5),
        (&mut plan.gpu, 4),
        (&mut plan.npu, 2),
    ] {
        let add = left.min(cap);
        *slot += add;
        left -= add;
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

/// Card-title form of the CPU model: drop vendor noise and the GPU suffix.
fn short_model(s: &str) -> String {
    let s = s.split(" w/").next().unwrap_or(s);
    s.replace("AMD ", "")
        .replace("Processor", "")
        .trim()
        .to_string()
}

fn idle_text(pct: f64) -> String {
    let idle = 100.0 - pct;
    if pct < 9.95 || idle < 10.0 {
        format!("idle {idle:.1}%")
    } else {
        format!("idle {idle:.0}%")
    }
}

/// One core grid row: `C0 ● 1.0%` cells padded to equal columns. Idle and
/// unavailable cores are dimmed; measured load uses the CPU gradient.
fn core_grid_lines(app: &App, grid: usize, inner_width: u16) -> Vec<Line<'static>> {
    let cores = &app.cpu.cores;
    if grid == 0 || cores.is_empty() {
        return Vec::new();
    }
    let cols = cores.len().min(CORE_COLS);
    let col_w = (inner_width as usize / cols).max(1);
    (0..grid)
        .map(|row| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for col in 0..cols {
                let Some(core) = cores.get(row * cols + col) else {
                    break;
                };
                let dim = core.percent.is_none_or(|p| p == 0.0);
                let color = core.percent.map_or(app.theme.inactive_fg(), |p| {
                    app.theme.util_color(p, UtilKind::Cpu)
                });
                let color = if dim { app.theme.inactive_fg() } else { color };
                let label = format!("C{}", core.id);
                let pct = core.percent.map_or_else(
                    || "   -".to_string(),
                    |p| {
                        let text = if p < 9.95 {
                            format!("{p:.1}%")
                        } else {
                            format!("{p:.0}%")
                        };
                        format!("{text:>4}")
                    },
                );
                spans.push(Span::styled(
                    format!("{label} "),
                    Style::default().fg(app.theme.graph_text()),
                ));
                spans.push(Span::styled("● ", Style::default().fg(color)));
                spans.push(Span::styled(pct, Style::default().fg(color)));
                let used = label.chars().count() + 1 + 2 + 4;
                if col + 1 < cols {
                    spans.push(Span::raw(" ".repeat(col_w.saturating_sub(used))));
                }
            }
            Line::from(spans)
        })
        .collect()
}

fn cpu_lines(app: &App, width: u16, grid: usize) -> Vec<Line<'static>> {
    let m = &app.mem;
    let pct = app.cpu.cpu_percent;
    let pct_text = pct.map_or_else(
        || "-".to_string(),
        |p| {
            if p < 9.95 {
                format!("{p:.1}%")
            } else {
                format!("{p:.0}%")
            }
        },
    );
    let sensors = app
        .active_apps()
        .find(|a| a.device_info.is_apu)
        .and_then(|a| a.stat.sensors.as_ref());
    let temp = sensors
        .and_then(|s| s.tctl)
        .map_or_else(|| "-".to_string(), |t| format!("{}°C", t / 1000));
    let power = sensors
        .and_then(|s| s.average_power.as_ref())
        .map_or_else(|| "-".to_string(), |p| format!("{}W", p.value));
    let mut lines = vec![Line::from(vec![
        Span::styled(
            format!("{pct_text} | {temp} | {power} | "),
            Style::default().fg(app.theme.main_fg()),
        ),
        Span::styled(m.load_text(), Style::default().fg(app.theme.graph_text())),
    ])];
    let idle = pct.map(idle_text).unwrap_or_default();
    lines.push(gauge::bar(
        gauge::Bar::new("CPU", pct, width as usize, Kind::Cpu)
            .with_value(&idle, idle.chars().count()),
        &app.theme,
        gauge::block_style(app.block_style),
    ));
    lines.extend(core_grid_lines(app, grid, width));
    lines
}

fn mem_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let m = &app.mem;
    let w = width as usize;
    let mut lines = Vec::with_capacity(5);
    lines.push(Line::from(vec![
        Span::styled(
            format!(
                "{:.0}% | {}/{}",
                m.mem_used_pct(),
                fmt_gb(m.mem_used_gb()),
                fmt_gb(m.mem_total_gb())
            ),
            Style::default().fg(app.theme.main_fg()),
        ),
        Span::styled("  avail ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            fmt_kib(m.available()),
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        ),
    ]));
    // Dotted track: the RAM gauge keeps the selected fill glyph but swaps the
    // empty cells for dots, like the reference banner.
    let ram_style = gauge::BlockStyle {
        name: "signal-ram",
        full: gauge::block_style(app.block_style).full,
        empty: "·",
        ramp: None,
    };
    lines.push(gauge::bar(
        gauge::Bar::new("RAM", Some(m.mem_used_pct()), w, Kind::Mem),
        &app.theme,
        &ram_style,
    ));
    let counter = |label: &'static str| {
        Span::styled(
            format!("{label} "),
            Style::default().fg(app.theme.proc_misc()),
        )
    };
    let value =
        |kib: Option<u64>| Span::styled(fmt_kib(kib), Style::default().fg(app.theme.main_fg()));
    lines.push(Line::from(vec![
        counter("shared"),
        value(m.shared_kb),
        Span::styled(" · cache ", Style::default().fg(app.theme.proc_misc())),
        value(m.cached_kb),
        Span::styled(" · dirty ", Style::default().fg(app.theme.proc_misc())),
        value(m.dirty_kb),
    ]));
    // Pressure and swap traffic belong on the MEM card like the compact skin.
    let psi = m
        .activity
        .psi10
        .map_or_else(|| "-".to_string(), |p| format!("{p:.2}%"));
    let (swap_in, swap_out) = m.activity.swap_kbps.unwrap_or((0, 0));
    lines.push(Line::from(vec![
        Span::styled("PSI10 ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(psi, Style::default().fg(app.theme.main_fg())),
        Span::styled(
            format!(" · in {swap_in}K/s · out {swap_out}K/s"),
            Style::default().fg(app.theme.main_fg()),
        ),
    ]));
    let (pct, swap_value) = if !m.has_swap_info {
        (None, String::new())
    } else if m.swap_total_kb == 0 {
        (Some(0.0), "off".to_string())
    } else {
        (
            Some(m.swap_used_pct()),
            format!("{}/{}", fmt_gb(m.swap_used_gb()), fmt_gb(m.swap_total_gb())),
        )
    };
    lines.push(gauge::bar(
        gauge::Bar::new("SWAP", pct, w, Kind::Mem)
            .with_value(&swap_value, swap_value.chars().count()),
        &app.theme,
        gauge::block_style(app.block_style),
    ));
    let tmpfs = |usage: Option<(u64, u64)>| {
        usage.map_or_else(
            || "-".to_string(),
            |(used, total)| format!("{}/{}", fmt_kib(Some(used)), fmt_kib(Some(total))),
        )
    };
    lines.push(Line::from(vec![
        Span::styled("tmpfs ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!(
                "/tmp {} · /dev/shm {}",
                tmpfs(m.activity.tmp),
                tmpfs(m.activity.shm)
            ),
            Style::default().fg(app.theme.main_fg()),
        ),
    ]));
    lines
}

fn gpu_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let w = width as usize;
    if app.gpus.is_empty() {
        return vec![Line::from(Span::styled(
            "no GPU detected",
            Style::default().fg(app.theme.inactive_fg()),
        ))];
    }
    let mut lines = Vec::with_capacity(2 * app.gpus.len());
    for (index, device) in app.gpus.iter().enumerate() {
        let label = format!("GPU{index}");
        let Some(a) = device.app.as_ref().filter(|_| !device.is_sleeping()) else {
            lines.push(Line::from(Span::styled(
                format!("{label} telemetry unavailable"),
                Style::default().fg(app.theme.inactive_fg()),
            )));
            continue;
        };
        let gfx = a.stat.activity.gfx.map(f64::from);
        let util_color = gfx.map_or(app.theme.inactive_fg(), |p| {
            app.theme.util_color(p, UtilKind::Gpu)
        });
        let sensors = a.stat.sensors.as_ref();
        let temp = sensors
            .and_then(|s| s.edge_temp.as_ref())
            .map_or_else(|| "-".to_string(), |t| format!("{}°C", t.current));
        let power = sensors
            .and_then(|s| s.any_hwmon_power())
            .map_or_else(|| "-".to_string(), |p| format!("{}W", p.value));
        let pools = &a.stat.vram_usage.0;
        let (vram_used, vram_total) = gpu_pool(&pools.vram);
        let (gtt_used, gtt_total) = gpu_pool(&pools.gtt);
        lines.push(Line::from(vec![
            Span::styled(
                format!(
                    "{} | {temp} | {power} | ",
                    gfx.map_or_else(|| "-".to_string(), |p| format!("{p:.0}%"))
                ),
                Style::default().fg(util_color),
            ),
            Span::styled(
                format!(
                    "VRAM {}/{} | GTT {}/{}",
                    fmt_bytes(vram_used),
                    fmt_bytes(vram_total),
                    fmt_bytes(gtt_used),
                    fmt_bytes(gtt_total)
                ),
                Style::default().fg(app.theme.main_fg()),
            ),
        ]));
        lines.push(gauge::bar(
            gauge::Bar::new(&format!("{label} load"), gfx, w, Kind::Gpu),
            &app.theme,
            gauge::block_style(app.block_style),
        ));
    }
    lines
}

fn npu_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let w = width as usize;
    let fdinfo = app.npu_info.as_ref().is_some_and(|n| n.fdinfo_supported);
    let mut lines = Vec::with_capacity(2);
    if fdinfo {
        let pct = app.hist_npu.latest();
        let clients = npu::npu_ctx_count(app);
        let mem: u64 = app
            .active_apps()
            .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
            .map(|p| p.usage.total_memory)
            .sum();
        lines.push(Line::from(vec![
            Span::styled(
                format!("{pct}% | "),
                Style::default().fg(app.theme.util_color(pct as f64, UtilKind::Npu)),
            ),
            Span::styled(
                format!("clients {clients} | "),
                Style::default().fg(app.theme.graph_text()),
            ),
            Span::styled(fmt_kib(Some(mem)), Style::default().fg(app.theme.main_fg())),
        ]));
    } else {
        lines.push(Line::from(Span::styled(
            "telemetry unavailable",
            Style::default().fg(app.theme.inactive_fg()),
        )));
    }
    lines.push(gauge::bar(
        gauge::Bar::new(
            "idle",
            fdinfo.then(|| app.hist_npu.latest() as f64),
            w,
            Kind::Npu,
        ),
        &app.theme,
        gauge::block_style(app.block_style),
    ));
    lines
}

/// Balance short content inside a stretched card instead of leaving a large
/// gap only under it.
fn centered_lines(lines: Vec<Line<'static>>, height: u16) -> Vec<Line<'static>> {
    let spare = (height as usize).saturating_sub(lines.len());
    if lines.len() < 2 || spare == 0 {
        return lines;
    }
    // Keep the first row near the top and place breathing space between rows,
    // like a compact card rather than a large empty footer.
    let gaps = lines.len() - 1;
    let base = spare / gaps;
    let extra = spare % gaps;
    let mut out = Vec::with_capacity(height as usize);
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

fn draw_cpu_card(f: &mut Frame, area: Rect, app: &App, grid: usize) {
    if area.height == 0 {
        return;
    }
    let title = format!("CPU · {}", short_model(&app.cpu_model));
    let block = card_block(app, Some(Section::Cpu), &title, SectionBox::Cpu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.is_collapsed(Section::Cpu) || inner.height == 0 {
        return;
    }
    let lines = centered_lines(cpu_lines(app, inner.width, grid), inner.height);
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_mem_card(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let block = card_block(app, None, "MEM · SYSTEM MEMORY", SectionBox::Cpu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let lines = centered_lines(mem_lines(app, inner.width), inner.height);
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_gpu_card(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let title = if app.gpus.is_empty() {
        "GPU".to_string()
    } else if app.gpus.len() == 1 {
        format!("GPU · {}", app.gpus[0].device_path.device_name)
    } else {
        format!("GPU · {} devices", app.gpus.len())
    };
    let block = card_block(app, Some(Section::Gpu), &title, SectionBox::Gpu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let lines = centered_lines(gpu_lines(app, inner.width), inner.height);
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_npu_card(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let name = app
        .npu_info
        .as_ref()
        .map_or("XDNA", |n| n.name.trim_start_matches("NPU ").trim());
    // Collapsed cards still carry the stats so no skin shows a bare name.
    let title = if app.is_collapsed(Section::Npu) {
        let pct = app.hist_npu.latest();
        let clients = npu::npu_ctx_count(app);
        let memory: u64 = app
            .active_apps()
            .flat_map(|a| &a.stat.xdna_fdinfo.proc_usage)
            .map(|p| p.usage.total_memory)
            .sum();
        format!(
            "NPU · {name} · {pct}% · clients {clients} · {}",
            fmt_kib(Some(memory))
        )
    } else {
        format!("NPU · {name}")
    };
    let block = card_block(app, Some(Section::Npu), &title, SectionBox::Npu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.is_collapsed(Section::Npu) || inner.height == 0 {
        return;
    }
    let lines = centered_lines(npu_lines(app, inner.width), inner.height);
    f.render_widget(Paragraph::new(lines), inner);
}

fn render_card(f: &mut Frame, rect: Rect, app: &App, index: usize, grid: usize) {
    match index {
        0 => draw_cpu_card(f, rect, app, grid),
        1 => draw_mem_card(f, rect, app),
        2 => draw_gpu_card(f, rect, app),
        3 => draw_npu_card(f, rect, app),
        _ => {}
    }
}

/// Split `area` into the active cards separated by one blank gap row each.
fn draw_card_stack(f: &mut Frame, area: Rect, app: &App, plan: &CardPlan, grid: usize) {
    let active: Vec<(usize, u16)> = plan
        .cards()
        .into_iter()
        .filter(|(_, height)| *height > 0)
        .collect();
    let mut constraints: Vec<Constraint> = Vec::with_capacity(active.len() * 2);
    for (position, (_, height)) in active.iter().enumerate() {
        constraints.push(Constraint::Length(*height));
        if position + 1 < active.len() {
            constraints.push(Constraint::Length(1));
        }
    }
    let rects = Layout::vertical(constraints).split(area);
    for (position, (index, _)) in active.iter().enumerate() {
        render_card(f, rects[position * 2], app, *index, grid);
    }
}

struct SignalPlan {
    header: Rect,
    footer: Rect,
    alert: Rect,
    /// Wide only: card column. Default in the narrow stack.
    left: Rect,
    /// Wide only: process table. Narrow: the whole stack below the banner.
    right: Rect,
    /// Wide only: process table area. Narrow: same as `right`.
    processes: Rect,
}

fn plan(area: Rect) -> SignalPlan {
    let header = Rect {
        height: area.height.min(1),
        ..area
    };
    let mut rest = Rect {
        y: area.y + header.height,
        height: area.height.saturating_sub(header.height),
        ..area
    };
    let footer = Rect {
        y: rest.bottom().saturating_sub(1),
        height: rest.height.min(1),
        ..rest
    };
    rest.height = rest.height.saturating_sub(footer.height);
    if area.width >= WIDE_MIN {
        let left_width = (u32::from(rest.width) * LEFT_PERCENT / 100) as u16;
        let left = Rect {
            width: left_width,
            ..rest
        };
        let right = Rect {
            x: rest.x + left_width + 1,
            width: rest.width.saturating_sub(left_width + 1),
            ..rest
        };
        let alert_height = right.height.min(ALERT_HEIGHT);
        let alert = Rect {
            height: alert_height,
            ..right
        };
        let processes = Rect {
            y: right.y + alert_height,
            height: right.height.saturating_sub(alert_height),
            ..right
        };
        return SignalPlan {
            header,
            footer,
            alert,
            left,
            right,
            processes,
        };
    }
    let alert_height = rest.height.min(ALERT_HEIGHT);
    let alert = Rect {
        height: alert_height,
        ..rest
    };
    let stack = Rect {
        y: rest.y + alert_height,
        height: rest.height.saturating_sub(alert_height),
        ..rest
    };
    SignalPlan {
        header,
        footer,
        alert,
        left: Rect::default(),
        right: stack,
        processes: stack,
    }
}

fn draw_wide(f: &mut Frame, plan: &SignalPlan, app: &mut App) {
    draw_alert(f, plan.alert, app);
    if plan.left.height > 0 {
        let (mut card_plan, grid) = fit_cards(app, plan.left.height);
        let used = card_plan.total();
        if used < plan.left.height {
            distribute_surplus(&mut card_plan, plan.left.height - used);
        }
        draw_card_stack(f, plan.left, app, &card_plan, grid);
    }
    processes::draw(f, plan.processes, app);
}

fn draw_stacked(f: &mut Frame, area: Rect, app: &mut App) {
    if area.height == 0 {
        return;
    }
    let table = area.height.min(TABLE_MIN_NARROW);
    let budget = area.height.saturating_sub(table);
    let (plan, grid) = fit_cards(app, budget);
    draw_card_stack(f, area, app, &plan, grid);
    // The table keeps the rows left over after the cards and gaps.
    let used = plan.total();
    let table_area = Rect {
        y: area.y + used,
        height: area.height.saturating_sub(used),
        ..area
    };
    processes::draw(f, table_area, app);
}

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    if area.width < 100 {
        // Small terminals keep the dense shared dashboard; theme and skin stay Signal.
        return crate::ui::skins::compact::draw(f, area, app);
    }
    let plan = plan(area);
    chrome::draw_header(f, plan.header, app);
    if area.width >= WIDE_MIN {
        draw_wide(f, &plan, app);
    } else {
        draw_alert(f, plan.alert, app);
        draw_stacked(f, plan.right, app);
    }
    chrome::draw_footer(f, plan.footer, app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// fixed memory sizes and one idle plus one busy core per host line.
    fn test_app() -> App {
        let mut app = App::init();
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

    fn all_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn alert_is_nominal_when_no_pressure_exists() {
        let a = build_alert(&AlertInput {
            avail_pct: Some(60.0),
            psi10: Some(0.0),
            swap_kbps: Some((0, 0)),
            gpu_pct: Some(20.0),
            top_gtt_name: Some("python".into()),
            top_gtt_kb: 1024,
            ..Default::default()
        });
        assert_eq!(a.severity, Severity::Nominal);
        assert!(
            a.detail.contains("python")
                && a.detail
                    .to_lowercase()
                    .contains("no active memory pressure")
        );
    }

    #[test]
    fn alert_reports_actual_pressure_not_just_usage() {
        let psi = build_alert(&AlertInput {
            psi10: Some(12.5),
            ..Default::default()
        });
        assert_eq!(psi.severity, Severity::Pressure);
        assert!(psi.detail.contains("12.50"));
        let page = build_alert(&AlertInput {
            swap_kbps: Some((4096, 0)),
            ..Default::default()
        });
        assert_eq!(page.headline, "ACTIVE SWAPPING");
        let watch = build_alert(&AlertInput {
            avail_pct: Some(15.0),
            ..Default::default()
        });
        assert_eq!(watch.severity, Severity::Watch);
    }

    #[test]
    fn swap_consumers_list_the_top_three_or_none() {
        let mut app = test_app();
        assert_eq!(swap_consumers(&app), "HIGH SWAP CONSUMERS: none");
        let row = |pid: i32, name: &str, swap_kb: u64| ProcRow {
            pid,
            name: name.into(),
            swap_kb,
            ..Default::default()
        };
        app.proc_rows = vec![
            row(1, "alpha", 100 << 10),
            row(2, "beta", 300 << 10),
            row(3, "gamma", 200 << 10),
            row(4, "delta", 50 << 10),
            row(5, "quiet", 0),
        ];
        assert_eq!(
            swap_consumers(&app),
            "HIGH SWAP CONSUMERS: beta 300M, gamma 200M, alpha 100M"
        );
    }

    #[test]
    fn wide_plan_splits_columns_with_the_alert_above_the_table() {
        let plan = plan(Rect::new(0, 0, 206, 56));
        assert_eq!(plan.header.height, 1);
        assert_eq!(plan.footer.y, 55);
        assert_eq!(plan.left.width, 70);
        assert_eq!(plan.right.x, 71);
        assert_eq!(plan.right.width, 135);
        assert_eq!(plan.alert.height, ALERT_HEIGHT);
        assert_eq!(plan.alert.y, plan.right.y);
        assert_eq!(plan.processes.y, plan.alert.bottom());
        assert_eq!(plan.processes.height, 50);
    }

    #[test]
    fn card_budget_drops_the_grid_first_and_keeps_the_table_floor() {
        let app = test_app();
        let (plan, grid) = fit_cards(&app, 0);
        assert_eq!(grid, 0);
        assert_eq!(plan.mem, MEM_MIN);
        assert_eq!(plan.npu, 0);
        assert!(plan.cpu <= 3);
        let body = Rect::new(0, 0, 120, 24);
        let table = body.height.min(TABLE_MIN_NARROW);
        let (plan, _) = fit_cards(&app, body.height - table);
        assert!(plan.total() + table <= body.height);
    }

    #[test]
    fn folded_cpu_card_is_a_single_title_row() {
        let mut app = test_app();
        app.collapse.cpu = true;
        let (plan, grid) = card_naturals(&app);
        assert_eq!(plan.cpu, 1);
        assert_eq!(grid, 0);
    }

    #[test]
    fn wide_render_shows_banner_cards_and_a_plain_core_grid() {
        let mut app = test_app();
        app.proc_rows.push(ProcRow {
            pid: 7,
            name: "swapper".into(),
            swap_kb: 42 << 10,
            ..Default::default()
        });
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let text = all_text(&terminal);
        assert!(text.contains("ANOMALY CALLOUT BANNER"), "{text}");
        assert!(text.contains("HIGH SWAP CONSUMERS: swapper 42M"), "{text}");
        assert!(text.contains("C0"), "{text}");
        assert!(text.contains("PROCESSES"), "{text}");
        assert!(text.contains("q quit"), "{text}");
        // The core grid is plain text with dots, never braille graphs.
        assert!(
            !text.chars().any(|c| matches!(c, '\u{2800}'..='\u{28ff}')),
            "{text}"
        );
    }

    #[test]
    fn narrow_render_keeps_alert_cards_and_table() {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 120, 40), &mut app))
            .unwrap();
        let text = all_text(&terminal);
        assert!(text.contains("ANOMALY CALLOUT BANNER"), "{text}");
        assert!(text.contains("MEM"), "{text}");
        assert!(text.contains("PROCESSES"), "{text}");
        assert!(text.contains("q quit"), "{text}");
    }

    #[test]
    fn npu_card_appears_when_an_npu_is_present() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(crate::app::NpuInfo {
            name: "NPU Strix Halo".into(),
            bdf: "04:00.0".into(),
            fw_version: None,
            fdinfo_supported: false,
        });
        app.collapse.npu_expanded = true;
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let text = all_text(&terminal);
        assert!(text.contains("NPU · Strix Halo"), "{text}");
        assert!(text.contains("telemetry unavailable"), "{text}");
    }

    /// Every skin must report the same memory facts: PSI10 and swap traffic
    /// belong in the MEM card like they are in compact.
    #[test]
    fn mem_card_reports_psi_and_swap_traffic() {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let text = all_text(&terminal);
        assert!(text.contains("PSI10"), "{text}");
        assert!(text.contains("K/s"), "{text}");
    }

    /// The collapsed NPU card still has to carry the clients/memory stats so
    /// no skin shows a bare name while others show details.
    #[test]
    fn collapsed_npu_card_title_carries_clients_and_memory() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(crate::app::NpuInfo {
            name: "NPU Strix Halo".into(),
            bdf: "04:00.0".into(),
            fw_version: None,
            fdinfo_supported: false,
        });
        app.collapse.npu = true;
        let mut terminal = Terminal::new(TestBackend::new(206, 56)).unwrap();
        terminal
            .draw(|frame| super::draw(frame, Rect::new(0, 0, 206, 56), &mut app))
            .unwrap();
        let text = all_text(&terminal);
        assert!(text.contains("clients"), "{text}");
    }
}
