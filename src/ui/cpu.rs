use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Section};
use crate::gauge::{self, Kind};
use crate::theme::{SectionBox, UtilKind};

use super::{mem_block, render_bar, section_block};

use super::processes::fmt_kib;

fn rate(kib: u64) -> String {
    if kib < 1024 {
        format!("{kib}K/s")
    } else {
        format!("{:.1}M/s", kib as f64 / 1024.0)
    }
}

/// The MEM panel: RAM available is the headline, then tmpfs and pressure,
/// then short RAM/swap gauges and the remaining counters. Rows drop from
/// the end first, so the headline survives down to a single content row.
pub(super) fn draw_memory(f: &mut Frame, area: Rect, app: &App) {
    if area.height < 3 {
        return;
    }
    let block = mem_block(app);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let m = &app.mem;
    let gauge_width = (inner.width as usize).saturating_sub(2) / 2;
    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("avail ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!("{} / {}", fmt_kib(m.available()), fmt_gb(m.mem_total_gb())),
            Style::default()
                .fg(app.theme.hi_fg())
                .add_modifier(Modifier::BOLD),
        ),
    ]));
    // tmpfs is kept distinct from RAM so the totals are not confused.
    let mut tmpfs = vec![Span::styled(
        "tmpfs ",
        Style::default().fg(app.theme.proc_misc()),
    )];
    for (path, usage) in [("/tmp", m.activity.tmp), ("/dev/shm", m.activity.shm)] {
        let text = usage.map_or_else(
            || "-".to_owned(),
            |(used, total)| format!("{}/{}", fmt_kib(Some(used)), fmt_kib(Some(total))),
        );
        tmpfs.push(Span::styled(
            format!("{path} {text}  "),
            Style::default().fg(app.theme.main_fg()),
        ));
    }
    lines.push(Line::from(tmpfs));
    // Pressure: PSI10 plus swap capacity and live traffic.
    let psi = m
        .activity
        .psi10
        .map_or_else(|| "-".into(), |p| format!("{p:.2}%"));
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
        Span::styled("swap ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!("{swap}  "),
            Style::default().fg(app.theme.main_fg()),
        ),
        Span::styled("in ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(
            format!("{incoming}  "),
            Style::default().fg(app.theme.main_fg()),
        ),
        Span::styled("out ", Style::default().fg(app.theme.proc_misc())),
        Span::styled(outgoing, Style::default().fg(app.theme.main_fg())),
    ]));
    // Short RAM and swap gauges; swap stays quiet without traffic or pressure.
    let mut ram_swap = render_bar(
        app,
        gauge::Bar::new(
            "RAM",
            m.available().map(|_| m.mem_used_pct()),
            gauge_width,
            Kind::Mem,
        ),
    );
    ram_swap.spans.push(Span::raw("  "));
    let mut swap_line = render_bar(
        app,
        gauge::Bar::new(
            "SWP",
            m.has_swap_info.then(|| m.swap_used_pct()),
            gauge_width,
            Kind::Mem,
        ),
    );
    if swap_quiet(m.activity.swap_kbps, m.activity.psi10) {
        for span in &mut swap_line.spans {
            span.style = span.style.fg(app.theme.inactive_fg());
        }
    }
    ram_swap.spans.extend(swap_line.spans);
    lines.push(ram_swap);
    let used = if m.available().is_some() {
        fmt_gb(m.mem_used_gb())
    } else {
        "-".into()
    };
    lines.push(metrics_line(
        app,
        [
            ("used", used),
            ("shared", fmt_kib(m.shared_kb)),
            ("cache", fmt_kib(m.cached_kb)),
            ("dirty", fmt_kib(m.dirty_kb)),
        ],
    ));
    lines.truncate(inner.height as usize);
    f.render_widget(Paragraph::new(lines), inner);
}

fn metrics_line(app: &App, fields: [(&'static str, String); 4]) -> Line<'static> {
    let key = Style::default().fg(app.theme.proc_misc());
    let value = Style::default().fg(app.theme.main_fg());
    Line::from(
        fields
            .into_iter()
            .flat_map(|(label, text)| {
                [
                    Span::styled(label, key),
                    Span::styled(format!(" {text}  "), value),
                ]
            })
            .collect::<Vec<_>>(),
    )
}

/// Swap stays visually quiet while there is no live traffic and no memory
/// pressure; any of the three wakes it up.
fn swap_quiet(kbps: Option<(u64, u64)>, psi10: Option<f64>) -> bool {
    kbps.is_none_or(|(i, o)| i + o == 0) && psi10.is_none_or(|p| p <= 0.0)
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &App) {
    let title = format!("CPU  {}", short_model(&app.cpu_model));

    // Keep load in the body: long CPU names must not push it off screen.
    let cpu_sensors = app
        .active_apps()
        .find(|app| app.device_info.is_apu)
        .and_then(|app| app.stat.sensors.as_ref());
    let tctl = cpu_sensors.and_then(|sensors| sensors.tctl);
    let freq = cpu_sensors
        .and_then(|sensors| {
            sensors
                .all_cpu_core_freq_info
                .iter()
                .map(|core| core.cur)
                .max()
        })
        .unwrap_or(0);
    let package_power = cpu_sensors
        .and_then(|sensors| sensors.average_power.as_ref())
        .map(|power| power.value);
    let mut stats = Vec::new();
    if freq > 0 {
        stats.push(Span::styled(
            format!(" {:.2} GHz ", f64::from(freq) / 1000.0),
            Style::default().fg(app.theme.clock()),
        ));
    }
    if let Some(temp) = tctl {
        stats.push(Span::styled(
            format!(" {}°C ", temp / 1000),
            Style::default().fg(app.theme.temp().sample(0.6)),
        ));
    }
    if let Some(watts) = package_power {
        stats.push(Span::styled(
            format!(" {watts}W "),
            Style::default().fg(app.theme.power()),
        ));
    }
    let block =
        section_block(app, Section::Cpu, &title, SectionBox::Cpu).title_top(Line::from(stats));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let m = &app.mem;
    let pct = app.cpu.cpu_percent;
    let idle = pct.map_or_else(|| app.cpu.status().to_owned(), idle_text);
    if inner.height <= 1 {
        let usage = pct.map_or(String::new(), |p| {
            if p < 9.95 {
                format!("{p:.1}% ")
            } else {
                format!("{p:.0}% ")
            }
        });
        f.render_widget(
            Paragraph::new(format!(
                "{usage}{idle}  {}  avail {}  SWP {}",
                m.load_text(),
                fmt_kib(m.available()),
                if m.has_swap_info {
                    format!("{:.0}%", m.swap_used_pct())
                } else {
                    "-".into()
                }
            ))
            .style(Style::default().fg(app.theme.graph_text())),
            inner,
        );
        return;
    }
    let w = inner.width as usize;
    let mut lines = vec![render_bar(
        app,
        gauge::Bar::new("CPU", pct, w, Kind::Cpu).with_value(&idle, 15),
    )];
    lines.push(Line::from(Span::styled(
        format!("{}  ", m.load_text()),
        Style::default().fg(app.theme.graph_text()),
    )));
    // Extra box height becomes a taller load history instead of blank rows.
    let history_rows = inner.height.saturating_sub(2) as usize;
    lines.extend(app.hist_cpu.braille_graph(w, history_rows, app.theme.cpu()));
    f.render_widget(Paragraph::new(lines), inner);
}

/// Grid dimensions. A core cell needs about 24 columns before the bar gets
/// too short, so wide terminals use more columns and fewer rows instead of
/// always spending eight rows on the core list.
pub(super) fn grid_dimensions(n: usize, width: u16) -> (usize, usize) {
    if n == 0 {
        return (1, 1);
    }
    // ~21 columns per core cell (label + bar + percent) before the bar gets
    // too short to read.
    let max_cols = ((width as usize) / 21).max(1);
    let cols = n.div_ceil(4).clamp(1, max_cols);
    let rows = n.div_ceil(cols);
    (cols, rows)
}

pub(super) fn draw_core_grid(f: &mut Frame, area: Rect, app: &App, width: u16) {
    let n = app.cpu.cores.len();
    if n == 0 || area.height == 0 {
        return;
    }
    let (cols, rows) = grid_dimensions(n, width);
    let col_areas = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(2) // gutter between core columns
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
            let idx = c * rows + r; // column-major like btop
            if idx >= n {
                continue;
            }
            let core = &app.cpu.cores[idx];
            let label = format!("C{}", core.id);
            let pct_s = core
                .percent
                .map_or_else(|| "   -".to_owned(), core_pct_text);
            let cell_w = col_areas[c].width as usize;
            // reserved: label field(4) + space + pct(4)
            let graph_w = cell_w.saturating_sub(9).max(1);
            let mut spans: Vec<Span<'static>> = vec![Span::styled(
                format!("{label:<3} "),
                Style::default().fg(app.theme.graph_text()),
            )];
            if let Some(g) = app.hist_cores[&core.id]
                .braille_graph(graph_w, 1, app.theme.cpu())
                .into_iter()
                .next()
            {
                spans.extend(g.spans);
            }
            spans.push(Span::styled(
                format!(" {pct_s}"),
                Style::default().fg(app
                    .theme
                    .util_color(core.percent.unwrap_or_default(), UtilKind::Cpu)),
            ));
            if core_dimmed(core.percent) {
                for span in &mut spans {
                    span.style = span.style.fg(app.theme.inactive_fg());
                }
            }
            f.render_widget(Paragraph::new(Line::from(spans)), row_areas[r]);
        }
    }
}

fn fmt_gb(gb: f64) -> String {
    format!("{gb:.1}G")
}

/// Percent text: one decimal below 10%, whole percent above, so low load
/// keeps its resolution. The field stays four characters — the core cell
/// reserves label(4) + gutter(1) + pct(4) before the graph.
fn core_pct_text(pct: f64) -> String {
    if pct < 9.95 {
        format!("{pct:>3.1}%")
    } else {
        format!("{pct:>3.0}%")
    }
}

/// Idle and unavailable cores are deemphasized; only measured load is colored.
fn core_dimmed(pct: Option<f64>) -> bool {
    pct.is_none_or(|p| p == 0.0)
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

fn short_model(s: &str) -> String {
    let s = s.split(" w/").next().unwrap_or(s);
    s.replace("AMD ", "")
        .replace("Processor", "")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        core_dimmed, core_pct_text, fmt_gb, grid_dimensions, idle_text, short_model, swap_quiet,
    };

    #[test]
    fn core_grid_uses_more_columns_when_the_terminal_is_wide() {
        assert_eq!(grid_dimensions(0, 200), (1, 1));
        // narrow: never more than ~8 rows
        assert_eq!(grid_dimensions(8, 80), (2, 4));
        assert_eq!(grid_dimensions(32, 100), (4, 8));
        // wide: 8 columns for 32 cores, four rows
        assert_eq!(grid_dimensions(32, 200), (8, 4));
        // very wide: more columns, still at most eight rows
        let (cols, rows) = grid_dimensions(64, 200);
        assert!(cols >= 8, "expected >= 8 columns, got {cols}");
        assert!(rows <= 8, "expected <= 8 rows, got {rows}");
    }

    #[test]
    fn gigabyte_formatting_uses_one_decimal_place() {
        assert_eq!(fmt_gb(1.25), "1.2G");
    }

    #[test]
    fn cpu_names_are_shortened_for_the_layout() {
        assert_eq!(
            short_model("AMD Ryzen AI MAX+ 395 w/ Radeon Graphics"),
            "Ryzen AI MAX+ 395"
        );
    }

    #[test]
    fn low_load_shows_one_decimal_and_high_load_stays_round() {
        // Core load: one decimal below 10%, whole percent above.
        assert_eq!(core_pct_text(0.0), "0.0%");
        assert_eq!(core_pct_text(9.9), "9.9%");
        assert_eq!(core_pct_text(42.0), " 42%");
        assert_eq!(core_pct_text(100.0), "100%");
        // Idle text: one decimal while either the load or the idle stays low.
        assert_eq!(idle_text(75.0), "idle 25%");
        assert_eq!(idle_text(4.2), "idle 95.8%");
        assert_eq!(idle_text(99.0), "idle 1.0%");
    }

    #[test]
    fn idle_cores_are_dimmed_and_busy_cores_are_not() {
        assert!(core_dimmed(Some(0.0)));
        assert!(core_dimmed(None));
        assert!(!core_dimmed(Some(0.1)));
    }

    #[test]
    fn swap_is_quiet_only_without_traffic_or_pressure() {
        assert!(swap_quiet(None, None));
        assert!(swap_quiet(Some((0, 0)), Some(0.0)));
        assert!(!swap_quiet(Some((1, 0)), Some(0.0)));
        assert!(!swap_quiet(Some((0, 0)), Some(0.5)));
    }
}
