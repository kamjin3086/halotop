//! Classic strategy: the original stacked full-width dashboard. One bordered
//! box per section between the legacy `amdtop N device(s) UTC` header and key
//! hints; GPU/NPU/PROCESSES delegate to the shared drawers.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Section};
use crate::gauge::{Bar, Kind};
use crate::theme::{SectionBox, UtilKind};
use crate::ui::{cpu, gpu, npu, processes, render_bar, section_block};

/// CPU box rows: two borders plus gauge, sensors, RAM and swap.
const CPU_ROWS: u16 = 6;
const CPU_FOLDED_ROWS: u16 = 3;
/// Detail rows the shared GPU drawer expands into, per device.
const GPU_EXTRA_ROWS: u16 = 6;
/// Table floor: two borders, the header and eight protected rows.
const PROC_ROWS: u16 = 11;
/// Value field after each CPU-band gauge so tracks align.
const VALUE_WIDTH: usize = 15;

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
        cpu::grid_dimensions(plan.cores, area.width.saturating_sub(2)).1 as u16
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

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let npu_plan = if !app.has_npu {
        NpuPlan::Absent
    } else if app.is_collapsed(Section::Npu) {
        NpuPlan::Collapsed
    } else {
        let contexts = npu::npu_ctx_count(app);
        NpuPlan::Rows(if contexts == 0 {
            4
        } else {
            7 + contexts.min(6) as u16
        })
    };
    let stack = layout(
        area,
        Plan {
            cores: app.cpu.cores.len(),
            devices: app.gpus.len(),
            npu: npu_plan,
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
        gpu::draw(f, stack.gpu, app);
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
    cpu::draw_core_grid(f, rows[4], app, inner.width);
}

/// Legacy header: title, device count and the UTC clock on one row.
fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let line = Line::from(vec![
        Span::styled(
            " amdtop ",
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
        let mut app = crate::app::App::init();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.collapse = crate::config::CollapseState::default();
        app.theme = crate::theme::Theme::load("__amdtop_test_missing_theme__");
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
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("terminal");
        terminal
            .draw(|frame| draw(frame, frame.area(), &mut app))
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let row = |y: u16| {
            let start = y as usize * 80;
            buffer.content()[start..start + 80]
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(row(0).contains("amdtop"), "{}", row(0));
        assert!(row(0).contains("device"), "{}", row(0));
        assert!(row(0).contains("UTC"), "{}", row(0));
        assert!(row(2).contains("CPU"), "{}", row(2));
        assert!(row(4).contains("MEM"), "{}", row(4));
        assert!(row(5).contains("SWP"), "{}", row(5));
        assert!(row(23).contains("quit"), "{}", row(23));
        assert!(row(23).contains("skin"), "{}", row(23));
        assert!(row(23).contains("help"), "{}", row(23));
    }
}
