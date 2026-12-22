use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Section};
use crate::gauge::{self, Kind};
use crate::theme::{SectionBox, UtilKind};

use super::{render_bar, section_block};

use super::processes::fmt_kib;

fn rate(kib: u64) -> String {
    if kib < 1024 {
        format!("{kib}K/s")
    } else {
        format!("{:.1}M/s", kib as f64 / 1024.0)
    }
}

fn breakdown(app: &App) -> Vec<Line<'static>> {
    let m = &app.mem;
    let activity = &m.activity;
    let key = Style::default().fg(app.theme.proc_misc());
    let value = Style::default().fg(app.theme.main_fg());
    let metrics = |fields: Vec<(&'static str, String)>| {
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
    };
    let mut lines = vec![metrics(vec![
        ("avail", fmt_kib(m.available())),
        ("shared", fmt_kib(m.shared_kb)),
        ("cache", fmt_kib(m.cached_kb)),
        ("dirty", fmt_kib(m.dirty_kb)),
    ])];
    let mounts: Vec<_> = [("/tmp", activity.tmp), ("/dev/shm", activity.shm)]
        .into_iter()
        .filter_map(|(path, usage)| {
            let (used, total) = usage?;
            Some((
                path,
                format!("{}/{}", fmt_kib(Some(used)), fmt_kib(Some(total))),
            ))
        })
        .collect();
    if !mounts.is_empty() {
        let mut line = metrics(mounts);
        line.spans.push(Span::styled("tmpfs", key));
        lines.push(line);
    }
    let psi = activity
        .psi10
        .map_or_else(|| "-".into(), |p| format!("{p:.2}%"));
    let (incoming, outgoing) = activity
        .swap_kbps
        .map_or_else(|| ("-".into(), "-".into()), |(i, o)| (rate(i), rate(o)));
    lines.push(metrics(vec![
        ("PSI10", psi),
        ("swap in", incoming),
        ("out", outgoing),
    ]));
    lines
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
    let idle = pct.map_or_else(
        || app.cpu.status().to_owned(),
        |p| format!("idle {:.0}%", 100.0 - p),
    );
    if inner.height <= 1 {
        let usage = pct.map_or(String::new(), |p| format!("{p:.0}% "));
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
    let mut load = Line::from(Span::styled(
        format!("{}  ", m.load_text()),
        Style::default().fg(app.theme.graph_text()),
    ));
    if let Some(graph) = app
        .hist_cpu
        .braille_graph(w.saturating_sub(load.width()), 1, app.theme.cpu())
        .pop()
    {
        load.spans.extend(graph.spans);
    }
    lines.push(load);
    let ram = if m.available().is_some() {
        format!("{} / {}", fmt_gb(m.mem_used_gb()), fmt_gb(m.mem_total_gb()))
    } else {
        "-".into()
    };
    let swap = if !m.has_swap_info {
        "-".into()
    } else if m.swap_total_kb == 0 {
        "off".into()
    } else {
        format!(
            "{} / {}",
            fmt_gb(m.swap_used_gb()),
            fmt_gb(m.swap_total_gb())
        )
    };
    let compact = inner.height < 7;
    let width = if compact { w.saturating_sub(2) / 2 } else { w };
    let mut mem_line = render_bar(
        app,
        gauge::Bar::new(
            "RAM",
            m.available().map(|_| m.mem_used_pct()),
            width,
            Kind::Mem,
        )
        .with_value(&ram, 15),
    );
    let swp_line = render_bar(
        app,
        gauge::Bar::new(
            "SWP",
            m.has_swap_info.then(|| m.swap_used_pct()),
            width,
            Kind::Mem,
        )
        .with_value(&swap, 15),
    );
    if compact {
        mem_line.spans.push(Span::raw("  "));
        mem_line.spans.extend(swp_line.spans);
        lines.push(mem_line);
    } else {
        lines.extend([mem_line, swp_line]);
    }
    lines.extend(breakdown(app));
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
                .map_or_else(|| "   -".to_owned(), |pct| format!("{pct:>3.0}%"));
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
            f.render_widget(Paragraph::new(Line::from(spans)), row_areas[r]);
        }
    }
}

fn fmt_gb(gb: f64) -> String {
    format!("{gb:.1}G")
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
    use super::{fmt_gb, grid_dimensions, short_model};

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
}
