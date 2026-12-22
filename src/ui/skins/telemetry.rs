//! Telemetry skin: a green multi-history dashboard over the shared histories.
//!
//! Wide terminals get a focus strip of the real sections, a one-row summary
//! band and three equal-width braille panels (CPU load, first active GPU's
//! memory, GPU activity) above a full-width process table. Narrow terminals
//! drop the panels and keep the one-row summary. The skin collects nothing:
//! every reading comes from `App`'s existing samplers and histories.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, GpuDevice, Section, gpu_pool};
use crate::history::History;
use crate::theme::{Gradient, SectionBox, UtilKind};

use crate::ui::{chrome, processes};

/// Width at which the three history panels replace the plain summary layout.
const PANELS_MIN_WIDTH: u16 = 120;
/// Cap on the history band so the process table keeps its floor.
const PANELS_MAX_HEIGHT: u16 = 8;
/// A panel band needs borders plus at least one graph row to be worth drawing.
const PANELS_MIN_HEIGHT: u16 = 3;
/// Process table rows the layout protects whenever the terminal can spare them.
const TABLE_MIN_ROWS: u16 = 10;

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let plan = plan(area, area.width >= PANELS_MIN_WIDTH);
    chrome::draw_header(f, plan.header, app);
    draw_strip(f, plan.strip, app);
    draw_summary(f, plan.summary, app);
    let gpu = active_gpu(app);
    if plan.panels.height > 0 {
        draw_panels(f, plan.panels, app, gpu);
    }
    processes::draw(f, plan.processes, app);
    chrome::draw_footer(f, plan.footer, app);
}

struct Plan {
    header: Rect,
    strip: Rect,
    summary: Rect,
    panels: Rect,
    processes: Rect,
    footer: Rect,
}

/// Row budget: one chrome row each plus strip and summary, then the panel
/// band from whatever spares at least `PANELS_MIN_HEIGHT` rows beyond the
/// table floor, capped at `PANELS_MAX_HEIGHT`. The table keeps
/// `TABLE_MIN_ROWS` whenever the terminal can spare them.
fn plan(area: Rect, panels: bool) -> Plan {
    let mut rest = area;
    let header = take_rows(&mut rest, 1);
    let strip = take_rows(&mut rest, 1);
    let summary = take_rows(&mut rest, 1);
    let footer = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(1),
        area.width,
        area.height.min(1),
    );
    rest.height = rest.height.saturating_sub(1);
    let spare = rest.height.saturating_sub(TABLE_MIN_ROWS);
    let panel_height = if panels && spare >= PANELS_MIN_HEIGHT {
        spare.min(PANELS_MAX_HEIGHT)
    } else {
        0
    };
    let panels = take_rows(&mut rest, panel_height);
    Plan {
        header,
        strip,
        summary,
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

/// First awake device with live telemetry; the summary band and the GPU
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
    sections.push(("PROCS", Section::Processes));
    sections
}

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
            spans.push(Span::styled(" │ ", dim));
        }
        spans.push(Span::styled(
            format!(" {label} "),
            if app.section == section { focused } else { dim },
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

fn draw_panels(f: &mut Frame, area: Rect, app: &App, gpu: Option<&GpuDevice>) {
    struct Panel<'a> {
        label: &'a str,
        current: String,
        history: &'a History,
        gradient: &'a Gradient,
        box_kind: SectionBox,
    }
    let mut panels = vec![Panel {
        label: "CPU",
        current: pct_text(app.cpu.cpu_percent),
        history: &app.hist_cpu,
        gradient: app.theme.cpu(),
        box_kind: SectionBox::Cpu,
    }];
    if let Some(device) = gpu {
        panels.push(Panel {
            label: "GPU MEM",
            current: format!("{}%", device.hist_mem.latest()),
            history: &device.hist_mem,
            gradient: app.theme.used(),
            box_kind: SectionBox::Gpu,
        });
        let gfx = device.app.as_ref().and_then(|a| a.stat.activity.gfx);
        panels.push(Panel {
            label: "GPU",
            current: pct_text(gfx.map(f64::from)),
            history: &device.hist_gpu,
            gradient: app.theme.gpu(),
            box_kind: SectionBox::Gpu,
        });
    }
    let constraints = vec![Constraint::Ratio(1, panels.len() as u32); panels.len()];
    let areas = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(constraints)
        .split(area);
    for (panel, panel_area) in panels.into_iter().zip(areas.iter()) {
        let panel_area = *panel_area;
        let border_style = Style::default().fg(app.theme.box_color(panel.box_kind));
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(border::ROUNDED)
            .border_style(border_style)
            .title(Span::styled(
                chart_title(panel.label, &panel.current),
                Style::default()
                    .fg(app.theme.title())
                    .add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(panel_area);
        f.render_widget(block, panel_area);
        f.render_widget(
            Paragraph::new(panel.history.braille_graph(
                inner.width as usize,
                inner.height as usize,
                panel.gradient,
            )),
            inner,
        );
    }
}

/// Panel title text: label plus the current reading.
fn chart_title(label: &str, current: &str) -> String {
    format!(" {label}  {current} ")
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
        GpuReading, PANELS_MAX_HEIGHT, TABLE_MIN_ROWS, chart_title, pct_text, plan, pool_text,
        strip_sections, summary_parts,
    };
    use crate::app::Section;
    use crate::theme::UtilKind;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, backend::TestBackend};

    /// Deterministic app for render checks: no GPU or NPU, default theme,
    /// fixed memory sizes and a ramping CPU history so panels draw dots.
    fn fixture() -> crate::app::App {
        let mut app = crate::app::App::init();
        app.gpus.clear();
        app.has_npu = false;
        app.npu_info = None;
        app.collapse = crate::config::CollapseState::default();
        app.theme = crate::theme::Theme::load("__amdtop_test_missing_theme__");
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
        let wide = plan(Rect::new(0, 0, 206, 56), true);
        assert_eq!(wide.header.height, 1);
        assert_eq!(wide.strip.height, 1);
        assert_eq!(wide.summary.height, 1);
        assert_eq!(wide.panels.height, PANELS_MAX_HEIGHT);
        assert!(wide.processes.height >= TABLE_MIN_ROWS);
        assert_eq!(wide.processes.bottom(), 55);
        assert_eq!(wide.footer.y, 55);
        assert_eq!(wide.panels.y, wide.summary.bottom());
        assert_eq!(wide.processes.y, wide.panels.bottom());

        let mid = plan(Rect::new(0, 0, 120, 32), true);
        assert_eq!(mid.panels.height, PANELS_MAX_HEIGHT);
        assert!(mid.processes.height >= TABLE_MIN_ROWS);
        assert_eq!(mid.processes.bottom(), 31);

        // Narrow terminals never draw the panel band.
        let narrow = plan(Rect::new(0, 0, 80, 24), false);
        assert_eq!(narrow.panels.height, 0);
        assert!(narrow.processes.height >= TABLE_MIN_ROWS);
        assert_eq!(narrow.processes.bottom(), 23);
    }

    #[test]
    fn plan_degrades_without_panels_when_the_table_floor_would_break() {
        // Only the table floor is spare: a 3-row panel band still fits.
        let low = plan(Rect::new(0, 0, 120, 17), true);
        assert_eq!(low.panels.height, 3);
        assert_eq!(low.processes.height, TABLE_MIN_ROWS);
        // Below that the panels yield entirely.
        let tiny = plan(Rect::new(0, 0, 40, 10), true);
        assert_eq!(tiny.panels.height, 0);
        assert!(tiny.processes.height >= 4);
        assert_eq!(tiny.footer.y, 9);
    }

    #[test]
    fn chart_titles_carry_the_label_and_current_value() {
        assert_eq!(chart_title("CPU", "42%"), " CPU  42% ");
        assert_eq!(chart_title("GPU MEM", "-"), " GPU MEM  - ");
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
        assert_eq!(labels, ["CPU", "GPU", "PROCS"]);
        let labels: Vec<_> = strip_sections(true)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(labels, ["CPU", "GPU", "NPU", "PROCS"]);
    }

    #[test]
    fn wide_render_chrome_strip_summary_panels_and_table() {
        let mut app = fixture();
        app.section = Section::Cpu;
        let terminal = render(&mut app, 206, 56);
        let buf = terminal.backend().buffer();
        assert!(row_text(buf, 206, 0).contains("amdtop"));
        let strip = row_text(buf, 206, 1);
        assert!(
            strip.contains("CPU") && strip.contains("GPU") && strip.contains("PROCS"),
            "{strip}"
        );
        assert!(
            !strip.contains("Network") && !strip.contains("Disk"),
            "{strip}"
        );
        // The focused section tab is highlighted with the theme's hi_fg.
        let cpu_x = strip.find("CPU").unwrap() as u16;
        assert_eq!(buf.cell((cpu_x, 1)).unwrap().fg, app.theme.hi_fg());
        let summary = row_text(buf, 206, 2);
        assert!(
            summary.contains("MEM") && summary.contains("avail"),
            "{summary}"
        );
        // Panel band: titled CPU panel plus braille history rows.
        let band = (3..11).map(|y| row_text(buf, 206, y)).collect::<Vec<_>>();
        assert!(band.iter().any(|row| row.contains("CPU")), "{band:?}");
        assert!(band.iter().skip(1).any(|row| has_braille(row)), "{band:?}");
        // Shared process table below the band, chrome footer at the bottom.
        let table = row_text(buf, 206, 12);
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
    fn npu_appears_in_the_strip_and_summary_only_when_present() {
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
        assert!(row_text(buf, 206, 2).contains("NPU 12%"));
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
