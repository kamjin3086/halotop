//! Classic strategy: the original stacked full-width dashboard. One bordered
//! box per section between the legacy `halotop N device(s) UTC` header and key
//! hints. The CPU box draws the classic 4-column core grid, the GPU box a
//! classic identity/metrics expansion, and NPU/PROCESSES delegate to the
//! shared drawers.

use libamdgpu_top::AMDGPU::MetricsInfo;
use libamdgpu_top::app::AppAmdgpuTop;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, GpuDevice, Section, gpu_pool};
use crate::gauge::{Bar, Kind};
use crate::theme::{SectionBox, UtilKind};
use crate::ui::{gpu, npu, processes, render_bar, section_block};

/// CPU box rows: two borders plus gauge, sensors, RAM, swap and tmpfs.
const CPU_ROWS: u16 = 7;
const CPU_FOLDED_ROWS: u16 = 3;
/// Detail rows the shared GPU drawer expands into, per device.
const GPU_EXTRA_ROWS: u16 = 6;
/// Table floor: two borders, the header and eight protected rows.
const PROC_ROWS: u16 = 11;
/// Value field after each CPU-band gauge so tracks align.
const VALUE_WIDTH: usize = 15;
/// Classic core grid: column-major with at most eight rows, so the reference
/// 32-core look is four columns. A cell reserves label(4) + gutter(1) +
/// braille graph + gutter(1) + percent(4); the graph never drops below 12
/// columns, so narrow terminals trade columns for graph width first.
const CLASSIC_CORE_CELL_MIN: u16 = 21;
const CLASSIC_CORE_GUTTER: u16 = 2;
/// Classic expanded GPU box: a fixed identity column plus a metrics column,
/// seven content rows per device; below this inner width the shared compact
/// drawer takes over instead of squinting.
const GPU_IDENTITY_WIDTH: u16 = 36;
const GPU_BLOCK_ROWS: u16 = 7;
const GPU_CLASSIC_MIN_WIDTH: u16 = 56;

/// NPU share of the stack: absent, collapsed one line, or a row budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NpuPlan {
    Absent,
    Collapsed,
    Rows(u16),
}

/// Everything the layout needs from `App`, without drawing.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub cores: usize,
    pub devices: usize,
    pub npu: NpuPlan,
    pub cpu_folded: bool,
    pub gpu_folded: bool,
    pub proc_folded: bool,
}

/// Vertical stack of the classic strategy; rows always sum to the area.
#[derive(Clone, Copy, Debug)]
pub struct ClassicStack {
    pub header: Rect,
    pub cpu: Rect,
    /// Core-grid rows budgeted inside the CPU box (chart, shrinks first).
    pub grid_rows: u16,
    pub gpu: Rect,
    pub npu: Rect,
    pub processes: Rect,
    pub footer: Rect,
}

/// Budget the stack: charts (core grid, GPU expansion, NPU detail) give way
/// before the protected process table, which absorbs leftover rows.
fn layout(area: Rect, plan: Plan) -> ClassicStack {
    let header_h = area.height.min(1);
    let footer_h = area.height.saturating_sub(header_h).min(1);
    let avail = area.height.saturating_sub(header_h + footer_h);
    let mut cpu = if plan.cpu_folded {
        CPU_FOLDED_ROWS
    } else {
        CPU_ROWS
    };
    let mut gpu = if plan.devices == 0 {
        3
    } else {
        2 + plan.devices as u16
    };
    let wanted_npu = match plan.npu {
        NpuPlan::Absent => 0,
        NpuPlan::Collapsed => 1,
        NpuPlan::Rows(rows) => rows.min(13),
    };
    let mut npu = wanted_npu;
    let mut proc = if plan.proc_folded { 3 } else { PROC_ROWS };
    let grid_wanted = if plan.cpu_folded || plan.cores == 0 {
        0
    } else {
        classic_grid_dimensions(plan.cores, area.width.saturating_sub(2)).1 as u16
    };
    while cpu + gpu + npu + proc > avail {
        if npu > 1 {
            npu = 1;
        } else if gpu > 2 {
            gpu = 2;
        } else if cpu > CPU_FOLDED_ROWS {
            cpu = CPU_FOLDED_ROWS;
        } else if proc > 3 {
            proc = 3;
        } else {
            break;
        }
    }
    let mut over = (cpu + gpu + npu + proc).saturating_sub(avail);
    for slot in [&mut proc, &mut gpu, &mut cpu, &mut npu] {
        let cut = (*slot).min(over);
        *slot -= cut;
        over -= cut;
        if over == 0 {
            break;
        }
    }
    let mut spare = avail.saturating_sub(cpu + gpu + npu + proc);
    let grid = grid_wanted.min(spare);
    cpu += grid;
    spare -= grid;
    if !plan.gpu_folded && plan.devices > 0 {
        let add = (GPU_EXTRA_ROWS * plan.devices as u16).min(spare);
        gpu += add;
        spare -= add;
    }
    if wanted_npu > npu {
        let add = (wanted_npu - npu).min(spare);
        npu += add;
        spare -= add;
    }
    proc += spare;

    let mut y = area.y;
    let take = |height: u16, y: &mut u16| {
        let rect = Rect::new(area.x, *y, area.width, height);
        *y += height;
        rect
    };
    let header = take(header_h, &mut y);
    let cpu = take(cpu, &mut y);
    let gpu = take(gpu, &mut y);
    let npu = take(npu, &mut y);
    let processes = take(proc, &mut y);
    let footer = Rect::new(
        area.x,
        area.y + area.height - footer_h,
        area.width,
        footer_h,
    );
    ClassicStack {
        header,
        cpu,
        grid_rows: grid,
        gpu,
        npu,
        processes,
        footer,
    }
}

/// NPU share of the stack. Only the explicit `collapse.npu` flag folds the
/// box: an idle NPU (0%, no contexts) still expands to the full row budget so
/// telemetry never hides by itself. The process table keeps its floor.
fn npu_plan(app: &App) -> NpuPlan {
    if !app.has_npu {
        return NpuPlan::Absent;
    }
    if app.collapse.npu {
        return NpuPlan::Collapsed;
    }
    let contexts = npu::npu_ctx_count(app);
    NpuPlan::Rows(8.max(7 + contexts.min(6) as u16))
}

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let stack = layout(
        area,
        Plan {
            cores: app.cpu.cores.len(),
            devices: app.gpus.len(),
            npu: npu_plan(app),
            cpu_folded: app.is_collapsed(Section::Cpu),
            gpu_folded: app.is_collapsed(Section::Gpu),
            proc_folded: app.is_collapsed(Section::Processes),
        },
    );
    draw_header(f, stack.header, app);
    if stack.cpu.height > 0 {
        draw_cpu(f, stack, app);
    }
    if stack.gpu.height > 0 {
        if app.is_collapsed(Section::Gpu) || stack.gpu.width < GPU_CLASSIC_MIN_WIDTH {
            gpu::draw(f, stack.gpu, app);
        } else {
            draw_gpu_classic(f, stack.gpu, app);
        }
    }
    if app.has_npu && stack.npu.height > 0 {
        npu::draw(f, stack.npu, app);
    }
    if stack.processes.height > 0 {
        processes::draw(f, stack.processes, app);
    }
    draw_footer(f, stack.footer, app);
}

/// Legacy CPU box: aggregate gauge, sensor row, RAM and swap gauges, then
/// the per-core grid; folding collapses it to one summary line.
fn draw_cpu(f: &mut Frame, stack: ClassicStack, app: &App) {
    let title = format!("CPU  {}", short_model(&app.cpu_model));
    let block = section_block(app, Section::Cpu, &title, SectionBox::Cpu);
    let inner = block.inner(stack.cpu);
    f.render_widget(block, stack.cpu);
    if inner.height == 0 {
        return;
    }
    if app.is_collapsed(Section::Cpu) {
        let pct = app.cpu.cpu_percent.unwrap_or_default();
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {pct:>3.0}% "),
                    Style::default().fg(app.theme.util_color(pct, UtilKind::Cpu)),
                ),
                Span::styled(
                    format!("{}  ", app.mem.load_text()),
                    Style::default().fg(app.theme.graph_text()),
                ),
                Span::styled(
                    format!(
                        "MEM {:.1}G/{:.0}G  SWP {:.1}G/{:.0}G",
                        app.mem.mem_used_gb(),
                        app.mem.mem_total_gb(),
                        app.mem.swap_used_gb(),
                        app.mem.swap_total_gb()
                    ),
                    Style::default().fg(app.theme.proc_misc()),
                ),
            ])),
            inner,
        );
        return;
    }
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(stack.grid_rows),
        ])
        .split(inner);
    let width = inner.width as usize;
    let gauge = |label: &'static str, pct: Option<f64>, kind: Kind, value: String| {
        Paragraph::new(render_bar(
            app,
            Bar::new(label, pct, width, kind).with_value(&value, VALUE_WIDTH),
        ))
    };
    f.render_widget(
        gauge("CPU", app.cpu.cpu_percent, Kind::Cpu, String::new()),
        rows[0],
    );
    // libamdgpu_top exposes CPU sensors only through an APU device.
    let sensors = app
        .active_apps()
        .find(|app| app.device_info.is_apu)
        .and_then(|app| app.stat.sensors.as_ref());
    let tctl = sensors.and_then(|sensors| sensors.tctl);
    let freq = sensors
        .and_then(|sensors| {
            sensors
                .all_cpu_core_freq_info
                .iter()
                .map(|core| core.cur)
                .max()
        })
        .unwrap_or(0);
    let watts = sensors
        .and_then(|sensors| sensors.average_power.as_ref())
        .map(|power| power.value);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {:.2} GHz ", f64::from(freq) / 1000.0),
                Style::default().fg(app.theme.clock()),
            ),
            Span::styled(
                format!(
                    " {} ",
                    tctl.map_or_else(|| "—".into(), |t| format!("{}°C", t / 1000))
                ),
                Style::default().fg(app.theme.temp().sample(0.6)),
            ),
            Span::styled(
                format!(
                    " {} ",
                    watts.map_or_else(|| "—".into(), |w| format!("{w}W"))
                ),
                Style::default().fg(app.theme.power()),
            ),
            Span::styled(
                format!(" {}", app.mem.load_text()),
                Style::default().fg(app.theme.graph_text()),
            ),
        ])),
        rows[1],
    );
    f.render_widget(
        gauge(
            "MEM",
            Some(app.mem.mem_used_pct()),
            Kind::Mem,
            format!(
                "{} / {}",
                fmt_gb(app.mem.mem_used_gb()),
                fmt_gb(app.mem.mem_total_gb())
            ),
        ),
        rows[2],
    );
    f.render_widget(
        gauge(
            "SWP",
            app.mem.has_swap_info.then(|| app.mem.swap_used_pct()),
            Kind::Mem,
            format!(
                "{} / {}",
                fmt_gb(app.mem.swap_used_gb()),
                fmt_gb(app.mem.swap_total_gb())
            ),
        ),
        rows[3],
    );
    // tmpfs mounts keep their totals distinct from the RAM gauge.
    let mount = |usage: Option<(u64, u64)>| {
        usage.map_or_else(
            || "-".to_owned(),
            |(used, total)| {
                format!(
                    "{}/{}",
                    processes::fmt_kib(Some(used)),
                    processes::fmt_kib(Some(total))
                )
            },
        )
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(
                " tmpfs /tmp {} · /dev/shm {}",
                mount(app.mem.activity.tmp),
                mount(app.mem.activity.shm),
            ),
            Style::default().fg(app.theme.inactive_fg()),
        ))),
        rows[4],
    );
    draw_classic_core_grid(f, rows[5], app);
}

/// Classic core grid geometry: column-major, at most eight rows per column,
/// which makes the reference 32-core look four columns by eight rows. A
/// braille graph needs at least 12 columns inside a cell, so when the
/// terminal is too narrow the grid trades columns for graph width; rows then
/// degrade further against the box budget, dropping trailing cores.
fn classic_grid_dimensions(n: usize, width: u16) -> (usize, usize) {
    if n == 0 {
        return (1, 1);
    }
    let mut cols = n.div_ceil(8).clamp(1, 8);
    while cols > 1 && cell_width(width, cols) < CLASSIC_CORE_CELL_MIN {
        cols -= 1;
    }
    let rows = n.div_ceil(cols).min(8);
    (cols, rows)
}

/// Usable width of one grid column, including the two-column gutters.
fn cell_width(width: u16, cols: usize) -> u16 {
    let gutters = CLASSIC_CORE_GUTTER * (cols.saturating_sub(1) as u16);
    width.saturating_sub(gutters) / cols.max(1) as u16
}

/// Draw the classic column-major core grid inside the CPU box, honoring the
/// row budget by dropping trailing cores when space is short.
fn draw_classic_core_grid(f: &mut Frame, area: Rect, app: &App) {
    let n = app.cpu.cores.len();
    if n == 0 || area.height == 0 {
        return;
    }
    let (cols, rows) = classic_grid_dimensions(n, area.width);
    let rows = rows.min(area.height as usize);
    let col_areas = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(CLASSIC_CORE_GUTTER)
        .constraints(
            (0..cols)
                .map(|_| Constraint::Ratio(1, cols as u32))
                .collect::<Vec<_>>(),
        )
        .split(area);
    for c in 0..cols {
        let row_areas = Layout::default()
            .direction(Direction::Vertical)
            .constraints((0..rows).map(|_| Constraint::Length(1)).collect::<Vec<_>>())
            .split(col_areas[c]);
        for r in 0..rows {
            let idx = c * rows + r; // column-major like the reference
            if idx >= n {
                continue;
            }
            let core = &app.cpu.cores[idx];
            let label = format!("C{}", core.id);
            let pct_s = core
                .percent
                .map_or_else(|| "   -".to_owned(), core_pct_text);
            let cell_w = col_areas[c].width as usize;
            // reserved: label field(4) + gutter(1) + percent(4)
            let graph_w = cell_w.saturating_sub(9).max(1);
            let mut spans: Vec<Span<'static>> = vec![Span::styled(
                format!("{label:<3} "),
                Style::default().fg(app.theme.graph_text()),
            )];
            if let Some(graph) = app
                .hist_cores
                .get(&core.id)
                .and_then(|history| history.braille_graph(graph_w, 1, app.theme.cpu()).pop())
            {
                spans.extend(graph.spans);
            }
            spans.push(Span::styled(
                format!(" {pct_s}"),
                Style::default().fg(app
                    .theme
                    .util_color(core.percent.unwrap_or_default(), UtilKind::Cpu)),
            ));
            if core.percent.is_none_or(|p| p == 0.0) {
                for span in &mut spans {
                    span.style = span.style.fg(app.theme.inactive_fg());
                }
            }
            f.render_widget(Paragraph::new(Line::from(spans)), row_areas[r]);
        }
    }
}

/// Percent text: one decimal below 10%, whole percent above, matching the
/// four-character field the core cells reserve.
fn core_pct_text(pct: f64) -> String {
    if pct < 9.95 {
        format!("{pct:>3.1}%")
    } else {
        format!("{pct:>3.0}%")
    }
}

/// Classic expanded GPU box: per device a ~36-column identity column (name,
/// PCI + APU, power/temp, clocks, DRAM bandwidth) beside a metrics column
/// (utilization bar, VRAM/GTT bar and both history graphs). Folding keeps
/// the shared compact row; sleeping or telemetry-less devices degrade to an
/// identity stub.
fn draw_gpu_classic(f: &mut Frame, area: Rect, app: &App) {
    let identity = match app.gpus.len() {
        0 => String::new(),
        1 => format!(
            " · {}",
            gpu_short_name(&app.gpus[0].device_path.device_name)
        ),
        count => format!(" · {count} devices"),
    };
    let title = format!("GPU{identity}");
    let block = section_block(app, Section::Gpu, &title, SectionBox::Gpu);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.gpus.is_empty() {
        if inner.height > 0 {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " No GPU detected",
                    Style::default().fg(app.theme.inactive_fg()),
                ))),
                inner,
            );
        }
        return;
    }
    let mut y = inner.y;
    for (index, device) in app.gpus.iter().enumerate() {
        let height = GPU_BLOCK_ROWS.min(inner.bottom().saturating_sub(y));
        if height == 0 {
            break;
        }
        let block_area = Rect::new(inner.x, y, inner.width, height);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(GPU_IDENTITY_WIDTH), Constraint::Min(0)])
            .split(block_area);
        let telemetry = device.app.as_ref().filter(|_| !device.is_sleeping());
        draw_gpu_identity(f, cols[0], &app.theme, index, device, telemetry);
        if let Some(a) = telemetry {
            draw_gpu_metrics(f, cols[1], app, device, a);
        }
        y += GPU_BLOCK_ROWS;
    }
}

/// Left identity column of one classic GPU block.
fn draw_gpu_identity(
    f: &mut Frame,
    area: Rect,
    theme: &crate::theme::Theme,
    index: usize,
    device: &GpuDevice,
    telemetry: Option<&AppAmdgpuTop>,
) {
    let name = gpu_short_name(&device.device_path.device_name);
    let pci = device.device_path.pci.to_string();
    let lines = match telemetry {
        None => {
            let sleeping = device.is_sleeping();
            vec![
                Line::from(vec![
                    Span::styled(format!(" GPU{index} "), Style::default().fg(theme.hi_fg())),
                    Span::styled(name, Style::default().fg(theme.main_fg())),
                ]),
                Line::from(Span::styled(
                    format!(" {pci} "),
                    Style::default().fg(theme.graph_text()),
                )),
                Line::from(Span::styled(
                    format!(" {} ", gpu_unavailable_status(sleeping)),
                    Style::default().fg(theme.inactive_fg()),
                )),
                Line::from(Span::styled(
                    format!(" {} ", gpu_unavailable_detail(sleeping)),
                    Style::default().fg(theme.inactive_fg()),
                )),
            ]
        }
        Some(a) => vec![
            Line::from(vec![
                Span::styled(
                    format!(" GPU{index} "),
                    Style::default()
                        .fg(theme.hi_fg())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(name, Style::default().fg(theme.main_fg())),
            ]),
            Line::from(vec![
                Span::styled(format!(" {pci} "), Style::default().fg(theme.graph_text())),
                if a.device_info.is_apu {
                    Span::styled("APU", Style::default().fg(theme.title()))
                } else {
                    Span::raw("")
                },
            ]),
            gpu_thermal_line(theme, a),
            gpu_clock_line(theme, a),
            gpu_bandwidth_line(theme, a),
        ],
    };
    f.render_widget(Paragraph::new(lines), area);
}

/// Right metrics column of one classic GPU block: utilization bar, memory
/// bar, then the utilization and memory history graphs.
fn draw_gpu_metrics(f: &mut Frame, area: Rect, app: &App, device: &GpuDevice, a: &AppAmdgpuTop) {
    let w = area.width as usize;
    if w == 0 {
        return;
    }
    let mut lines = Vec::new();
    let gfx = a.stat.activity.gfx.map(f64::from);
    lines.push(render_bar(app, Bar::new("GPU", gfx, w, Kind::Gpu)));
    let pools = &a.stat.vram_usage.0;
    let (used, total) = if a.device_info.is_apu {
        gpu_pool(&pools.gtt)
    } else {
        gpu_pool(&pools.vram)
    };
    let label = if a.device_info.is_apu { "MEM" } else { "VRAM" };
    let pct = (total > 0).then(|| 100.0 * used as f64 / total as f64);
    let value = format!("{} / {}", fmt_bytes(used), fmt_bytes(total));
    lines.push(render_bar(
        app,
        Bar::new(label, pct, w, Kind::Mem).with_value(&value, value.chars().count()),
    ));
    lines.extend(device.hist_gpu.braille_graph(w, 2, app.theme.gpu()));
    lines.extend(device.hist_mem.braille_graph(w, 2, app.theme.used()));
    let mid = (w / 2).max(9);
    lines.push(Line::from(vec![
        Span::styled(" GPU util", Style::default().fg(app.theme.graph_text())),
        Span::raw(" ".repeat(mid.saturating_sub(9))),
        Span::styled("MEM", Style::default().fg(app.theme.graph_text())),
    ]));
    lines.truncate(area.height as usize);
    f.render_widget(Paragraph::new(lines), area);
}

/// Power and edge temperature on one identity row.
fn gpu_thermal_line(theme: &crate::theme::Theme, a: &AppAmdgpuTop) -> Line<'static> {
    let mut spans = Vec::new();
    if let Some(sensors) = a.stat.sensors.as_ref() {
        if let Some(power) = sensors.any_hwmon_power() {
            let cap = sensors
                .power_cap
                .as_ref()
                .and_then(|cap| [cap.current, cap.default].into_iter().find(|w| *w > 0));
            let text = cap.map_or_else(
                || format!("{}W", power.value),
                |cap| format!("{}W/{cap}W", power.value),
            );
            spans.push(Span::styled(text, Style::default().fg(theme.power())));
        }
        if let Some(temp) = sensors.edge_temp.as_ref() {
            spans.push(Span::styled(
                format!(" GPU {}°C", temp.current),
                Style::default().fg(theme.temp().sample(0.5)),
            ));
        }
    }
    if spans.is_empty() {
        spans.push(Span::styled(" -", Style::default().fg(theme.inactive_fg())));
    }
    Line::from(spans)
}

/// sclk / mclk / fan on one identity row.
fn gpu_clock_line(theme: &crate::theme::Theme, a: &AppAmdgpuTop) -> Line<'static> {
    let (sclk, mclk, fan) = a.stat.sensors.as_ref().map_or(
        ("sclk -".to_owned(), "mclk -".to_owned(), "fan -".to_owned()),
        |sensors| {
            (
                sensors
                    .sclk
                    .map_or_else(|| "sclk -".to_owned(), |v| format!("sclk {v}M")),
                sensors
                    .mclk
                    .map_or_else(|| "mclk -".to_owned(), |v| format!("mclk {v}M")),
                sensors
                    .fan_rpm
                    .map_or_else(|| "fan -".to_owned(), |v| format!("fan {v}r")),
            )
        },
    );
    Line::from(vec![
        Span::styled(format!(" {sclk}  "), Style::default().fg(theme.clock())),
        Span::styled(format!("{mclk}  "), Style::default().fg(theme.clock())),
        Span::styled(fan, Style::default().fg(theme.fan())),
    ])
}

/// DRAM read/write bandwidth on one identity row.
fn gpu_bandwidth_line(theme: &crate::theme::Theme, a: &AppAmdgpuTop) -> Line<'static> {
    let (reads, writes) = a.stat.metrics.as_ref().map_or((None, None), |metrics| {
        (
            metrics.get_average_dram_reads(),
            metrics.get_average_dram_writes(),
        )
    });
    let fmt = |value: Option<u16>| match value.filter(|v| *v != u16::MAX) {
        Some(v) if v >= 1_000 => format!("{:.1}G/s", f64::from(v) / 1_000.0),
        Some(v) => format!("{v}M/s"),
        None => "-".to_owned(),
    };
    Line::from(Span::styled(
        format!("DRAM R{} W{}", fmt(reads), fmt(writes)),
        Style::default().fg(theme.bandwidth()),
    ))
}

fn gpu_unavailable_status(sleeping: bool) -> &'static str {
    if sleeping {
        "sleeping"
    } else {
        "telemetry unavailable"
    }
}

fn gpu_unavailable_detail(sleeping: bool) -> &'static str {
    if sleeping {
        "telemetry resumes when the device wakes"
    } else {
        "telemetry initialization failed; retrying"
    }
}

fn gpu_short_name(s: &str) -> String {
    s.replace("AMD Radeon Graphics", "Radeon")
        .replace("AMD Radeon", "Radeon")
        .chars()
        .take(26)
        .collect()
}

/// Binary-unit byte text for the GPU memory bar value field.
fn fmt_bytes(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    if bytes >= GIB {
        format!("{:.1}G", bytes as f64 / GIB as f64)
    } else {
        format!("{}M", bytes / MIB)
    }
}

/// Legacy header: title, device count and the UTC clock on one row.
fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let line = Line::from(vec![
        Span::styled(
            format!(" {} ", env!("CARGO_PKG_NAME")),
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                " {} device{} ",
                app.gpus.len(),
                if app.gpus.len() == 1 { "" } else { "s" }
            ),
            Style::default().fg(app.theme.graph_text()),
        ),
        Span::styled(
            format!(" {} ", clock_string()),
            Style::default().fg(app.theme.graph_text()),
        ),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// Legacy key hints: quit, section, collapse, theme and block style.
fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let bg = app.theme.selected_bg();
    let key = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD)
        .bg(bg);
    let lbl = Style::default().fg(app.theme.main_fg()).bg(bg);
    let val = Style::default()
        .fg(app.theme.selected_fg())
        .add_modifier(Modifier::BOLD)
        .bg(bg);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut hint = |hot: &str, label: &str, value: Option<&str>| {
        spans.push(Span::styled(format!(" {hot} "), key));
        spans.push(Span::styled(format!("{label}  "), lbl));
        if let Some(value) = value {
            spans.push(Span::styled(format!("{value} "), val));
        }
    };
    hint("q", "quit", None);
    hint("s/S", "skin", Some(app.skin_name()));
    hint("?", "help", None);
    hint("tab", "section", None);
    hint("space", "collapse", None);
    hint("t/T", "theme", Some(app.theme_name.as_str()));
    hint("b", "blocks", Some(app.block_style_name()));
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
        area,
    );
}

fn fmt_gb(gb: f64) -> String {
    format!("{gb:.1}G")
}

fn short_model(s: &str) -> String {
    s.split(" w/")
        .next()
        .unwrap_or(s)
        .replace("AMD ", "")
        .replace("Processor", "")
        .trim()
        .to_string()
}

fn clock_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let (m, d, hh, mm, ss) = civil(secs);
    format!("{m:02} {d:02} {hh:02}:{mm:02}:{ss:02} UTC")
}

/// Civil date from a UNIX timestamp, without pulling in a date crate.
fn civil(secs: u64) -> (u64, u64, u64, u64, u64) {
    let days = secs / 86400;
    let rem = secs % 86400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (m, d, hh, mm, ss)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(cores: usize, devices: usize, npu: NpuPlan) -> Plan {
        Plan {
            cores,
            devices,
            npu,
            cpu_folded: false,
            gpu_folded: false,
            proc_folded: false,
        }
    }

    /// Host-independent app fixture: no GPUs, no NPU, static memory counters.
    fn test_app() -> App {
        let mut app = App::init_without_hardware();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.collapse = crate::config::CollapseState::default();
        app.theme = crate::theme::Theme::load("__halotop_test_missing_theme__");
        app.cpu_model = "Test CPU".to_string();
        app.cpu.tick();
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
        app
    }

    fn npu_info() -> crate::app::NpuInfo {
        crate::app::NpuInfo {
            name: "NPU Strix Halo".to_string(),
            bdf: "0000:c4:00.1".to_string(),
            fw_version: Some("1.1.2.65".to_string()),
            fdinfo_supported: true,
        }
    }

    fn render(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                .expect("terminal");
        terminal
            .draw(|frame| draw(frame, frame.area(), app))
            .expect("draw");
        terminal.backend().buffer().clone()
    }

    fn row_at(buffer: &ratatui::buffer::Buffer, width: u16, y: u16) -> String {
        let start = y as usize * width as usize;
        buffer.content()[start..start + width as usize]
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    }

    fn heights(stack: &ClassicStack) -> u16 {
        stack.header.height
            + stack.cpu.height
            + stack.gpu.height
            + stack.npu.height
            + stack.processes.height
            + stack.footer.height
    }

    #[test]
    fn civil_converts_known_utc_timestamps() {
        assert_eq!(civil(0), (1, 1, 0, 0, 0));
        assert_eq!(civil(951_782_400), (2, 29, 0, 0, 0));
    }

    #[test]
    fn stack_covers_target_sizes_and_protects_eight_process_rows() {
        for (w, h) in [(80u16, 24u16), (120, 32), (206, 56)] {
            let stack = layout(Rect::new(0, 0, w, h), plan(32, 1, NpuPlan::Rows(8)));
            assert_eq!(heights(&stack), h, "{w}x{h}");
            assert_eq!(stack.header.height, 1, "{w}x{h}");
            assert_eq!(stack.footer.height, 1, "{w}x{h}");
            assert!(stack.processes.height >= 11, "{w}x{h}");
            assert!(stack.cpu.y <= stack.gpu.y, "{w}x{h}");
            assert!(stack.gpu.y <= stack.npu.y, "{w}x{h}");
            assert!(stack.npu.y <= stack.processes.y, "{w}x{h}");
            assert!(stack.processes.y <= stack.footer.y, "{w}x{h}");
            assert_eq!(stack.footer.y + stack.footer.height, h, "{w}x{h}");
        }
    }

    #[test]
    fn core_grid_is_the_first_chart_to_shrink() {
        let wide = layout(Rect::new(0, 0, 206, 56), plan(32, 1, NpuPlan::Absent));
        let narrow = layout(Rect::new(0, 0, 80, 24), plan(32, 1, NpuPlan::Absent));
        assert!(wide.grid_rows >= 4, "{wide:?}");
        assert!(narrow.grid_rows <= 2, "{narrow:?}");
        // Degrading the grid never steals table rows.
        assert!(narrow.processes.height >= 11, "{narrow:?}");
    }

    #[test]
    fn folding_cpu_reclaims_rows_for_the_table() {
        let open = layout(Rect::new(0, 0, 206, 56), plan(32, 1, NpuPlan::Absent));
        let folded = layout(
            Rect::new(0, 0, 206, 56),
            Plan {
                cpu_folded: true,
                ..plan(32, 1, NpuPlan::Absent)
            },
        );
        assert_eq!(folded.cpu.height, 3, "{folded:?}");
        assert_eq!(folded.grid_rows, 0, "{folded:?}");
        assert!(
            folded.processes.height > open.processes.height,
            "{folded:?}"
        );
    }

    #[test]
    fn tiny_terminals_degrade_without_overlap() {
        for h in 2..=23u16 {
            let stack = layout(Rect::new(0, 0, 80, h), plan(32, 2, NpuPlan::Rows(8)));
            assert_eq!(heights(&stack), h, "h={h}");
            assert!(stack.cpu.y <= stack.gpu.y, "h={h}");
            assert!(stack.gpu.y <= stack.npu.y, "h={h}");
            assert!(stack.npu.y <= stack.processes.y, "h={h}");
        }
    }

    #[test]
    fn npu_absent_or_collapsed_uses_only_its_share() {
        let absent = layout(Rect::new(0, 0, 80, 32), plan(8, 0, NpuPlan::Absent));
        let collapsed = layout(Rect::new(0, 0, 80, 32), plan(8, 0, NpuPlan::Collapsed));
        assert_eq!(absent.npu.height, 0, "{absent:?}");
        assert_eq!(collapsed.npu.height, 1, "{collapsed:?}");
        assert!(
            absent.processes.height > collapsed.processes.height,
            "{absent:?}"
        );
    }

    #[test]
    fn render_keeps_the_legacy_chrome_and_cpu_band() {
        let mut app = test_app();
        let buffer = render(&mut app, 80, 24);
        let row = |y: u16| row_at(&buffer, 80, y);
        assert!(row(0).contains(env!("CARGO_PKG_NAME")), "{}", row(0));
        assert!(row(0).contains("device"), "{}", row(0));
        assert!(row(0).contains("UTC"), "{}", row(0));
        assert!(row(2).contains("CPU"), "{}", row(2));
        assert!(row(4).contains("MEM"), "{}", row(4));
        assert!(row(5).contains("SWP"), "{}", row(5));
        assert!(row(23).contains("quit"), "{}", row(23));
        assert!(row(23).contains("skin"), "{}", row(23));
        assert!(row(23).contains("help"), "{}", row(23));
    }

    /// The classic CPU box must surface tmpfs mounts the way every other
    /// skin does: /tmp and /dev/shm with their usage totals.
    #[test]
    fn cpu_box_reports_tmpfs_mounts() {
        let mut app = test_app();
        app.mem.activity.tmp = Some((6 << 30, 64 << 30));
        app.mem.activity.shm = Some((256 << 20, 64 << 30));
        let buffer = render(&mut app, 206, 56);
        let text = (0..56u16)
            .map(|y| row_at(&buffer, 206, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("tmpfs /tmp"), "{text}");
        assert!(text.contains("/dev/shm"), "{text}");
    }

    #[test]
    fn render_covers_wide_terminals_with_the_classic_chrome() {
        for (width, height) in [(120u16, 32u16), (206, 56)] {
            let mut app = test_app();
            let buffer = render(&mut app, width, height);
            let row = |y: u16| row_at(&buffer, width, y);
            assert!(row(0).contains(env!("CARGO_PKG_NAME")), "{width}x{height}");
            assert!(row(1).contains("CPU"), "{width}x{height}");
            assert!(row(height - 1).contains("quit"), "{width}x{height}");
            assert!(row(height - 1).contains("skin"), "{width}x{height}");
            assert!(row(height - 1).contains("help"), "{width}x{height}");
        }
    }

    #[test]
    fn classic_grid_prefers_four_columns_for_the_reference_thirty_two_cores() {
        assert_eq!(classic_grid_dimensions(0, 200), (1, 1));
        // 32 cores: exactly four column-major tracks of eight rows.
        assert_eq!(classic_grid_dimensions(32, 204), (4, 8));
        // Fewer cores stay a single wide track.
        assert_eq!(classic_grid_dimensions(8, 200), (1, 8));
        // Beyond 32 cores the track count grows to keep eight rows.
        assert_eq!(classic_grid_dimensions(64, 200), (8, 8));
    }

    #[test]
    fn classic_grid_trades_columns_for_braille_width_when_narrow() {
        // A cell keeps label(4) + gutter(1) + graph(>=12) + gutter(1) +
        // percent(4); narrow terminals lose columns before graph width.
        assert_eq!(classic_grid_dimensions(32, 78), (3, 8));
        assert_eq!(classic_grid_dimensions(32, 30), (1, 8));
        assert!(cell_width(78, 3) >= CLASSIC_CORE_CELL_MIN);
        assert!(cell_width(78, 4) < CLASSIC_CORE_CELL_MIN);
    }

    #[test]
    fn npu_expands_when_idle_unless_explicitly_collapsed() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(npu_info());
        // Idle 0% telemetry still gets the full expanded budget.
        assert_eq!(npu_plan(&app), NpuPlan::Rows(8));
        app.collapse.npu = true;
        assert_eq!(npu_plan(&app), NpuPlan::Collapsed);
        app.has_npu = false;
        assert_eq!(npu_plan(&app), NpuPlan::Absent);
    }

    #[test]
    fn idle_npu_box_stays_expanded_with_the_table_intact() {
        let mut app = test_app();
        app.has_npu = true;
        app.npu_info = Some(npu_info());
        app.cpu.cores.clear();
        let buffer = render(&mut app, 120, 32);
        let row = |y: u16| row_at(&buffer, 120, y);
        // At 120x32 the NPU box occupies rows 11..18 with the full budget.
        assert!(row(11).contains("NPU"), "{}", row(11));
        assert!(row(12).contains("Strix"), "{}", row(12));
        assert!(row(19).contains("PROCESSES"), "{}", row(19));
        // The table header shows with live rows; an empty host shows its note.
        assert!(
            row(20).contains("PID") || row(20).contains("no processes"),
            "{}",
            row(20)
        );
        assert!(row(31).contains("skin"), "{}", row(31));
    }

    #[test]
    fn gpu_box_reports_a_missing_device() {
        let mut app = test_app();
        app.cpu.cores.clear();
        let buffer = render(&mut app, 120, 32);
        let row = |y: u16| row_at(&buffer, 120, y);
        assert!(row(8).contains("GPU"), "{}", row(8));
        assert!(row(9).contains("No GPU detected"), "{}", row(9));
    }

    #[test]
    fn gpu_byte_formatting_matches_the_classic_value_field() {
        assert_eq!(fmt_bytes(42 * (1 << 30) + 850_000_000), "42.8G");
        assert_eq!(fmt_bytes(117 * (1 << 30) + 110_000_000), "117.1G");
        assert_eq!(fmt_bytes(512 << 20), "512M");
    }
}
