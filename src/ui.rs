//! Modern TUI rendering: rounded borders, theme-defined gradients, braille
//! history graphs, collapsible CPU/GPU/NPU/Processes sections.
//!
//! Dashboard rows are budgeted before drawing, so charts never crowd out the table.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, Section};
use crate::gauge;
use crate::theme::SectionBox;

mod cpu;
mod detail;
mod gpu;
mod kill;
mod npu;
mod processes;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    if let Some(bg) = app.theme.main_bg() {
        f.render_widget(Block::default().style(Style::default().bg(bg)), area);
    }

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
    draw_header(f, panels.header, app);
    cpu::draw(f, panels.cpu, app);
    gpu::draw(f, panels.gpu, app);
    cpu::draw_core_grid(f, panels.cores, app, panels.cores.width);
    if app.has_npu {
        npu::draw(f, panels.npu, app);
    }
    processes::draw(f, panels.processes, app);
    draw_footer(f, panels.footer, app);

    // Modal last so it covers everything. Cloned because `draw` also reads
    // `&App` while the prompt lives in it.
    if let Some(target) = app.kill_prompt.clone() {
        kill::draw(f, area, app, &target);
    }
}

struct Dashboard {
    header: Rect,
    cpu: Rect,
    gpu: Rect,
    cores: Rect,
    npu: Rect,
    processes: Rect,
    footer: Rect,
}

impl Dashboard {
    fn new(
        area: Rect,
        cores: usize,
        devices: usize,
        npu_rows: u16,
        cpu_folded: bool,
        gpu_folded: bool,
    ) -> Self {
        let mut rest = area;
        let header = take_rows(&mut rest, 1);
        let footer = Rect::new(
            area.x,
            rest.bottom().saturating_sub(1),
            area.width,
            rest.height.min(1),
        );
        rest.height = rest.height.saturating_sub(1);
        let summary = u16::from(npu_rows > 0);
        // Prefer the process table to partial charts or a cut-off device list.
        let budget = rest.height.saturating_sub(10 + summary);
        let devices = devices.clamp(1, u16::MAX as usize / 8) as u16;
        let compact_gpu = 2 + devices;
        let pair = area.width >= 120
            && !cpu_folded
            && !gpu_folded
            && devices == 1
            && rest.height >= 15 + summary;
        let (cpu, gpu) = if pair {
            let band = take_rows(&mut rest, 9);
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Fill(1)]).areas(band);
            (left, right)
        } else {
            let cpu_rows = if cpu_folded || rest.height < 8 + compact_gpu + summary + 6 {
                3
            } else if budget < 9 + compact_gpu {
                8
            } else {
                9
            };
            let cpu = take_rows(&mut rest, cpu_rows);
            let expanded_gpu = 2 + 7 * devices;
            let rows = if !gpu_folded && cpu_rows + expanded_gpu <= budget {
                expanded_gpu
            } else {
                compact_gpu.min(rest.height.saturating_sub(6 + summary).max(3))
            };
            (cpu, take_rows(&mut rest, rows))
        };
        let npu_height = if npu_rows + 7 <= rest.height {
            npu_rows
        } else {
            summary
        };
        let grid = cpu::grid_dimensions(cores, area.width.saturating_sub(2)).1 as u16;
        let show_grid = cores > 0 && !cpu_folded && grid + npu_height + 10 <= rest.height;
        let mut cores = take_rows(&mut rest, if show_grid { grid } else { 0 });
        cores.x = cores.x.saturating_add(1);
        cores.width = cores.width.saturating_sub(2);
        let npu = take_rows(&mut rest, npu_height);
        Self {
            header,
            cpu,
            gpu,
            cores,
            npu,
            processes: rest,
            footer,
        }
    }
}

fn take_rows(rest: &mut Rect, wanted: u16) -> Rect {
    let height = wanted.min(rest.height);
    let rows = Rect { height, ..*rest };
    rest.y = rows.bottom();
    rest.height -= height;
    rows
}

fn section_block(app: &App, s: Section, title: &str, box_kind: SectionBox) -> Block<'static> {
    let focused = app.section == s;
    let indicator = collapse_indicator(app.is_collapsed(s));
    let title_span = Span::styled(
        format!(" {indicator} {title} "),
        Style::default()
            .fg(if focused {
                app.theme.hi_fg()
            } else {
                app.theme.title()
            })
            .add_modifier(Modifier::BOLD),
    );
    let border_color = if focused {
        app.theme.hi_fg()
    } else {
        app.theme.box_color(box_kind)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(border_color))
        .title(title_span)
}

fn collapse_indicator(collapsed: bool) -> &'static str {
    if collapsed { "▸" } else { "▾" }
}

fn render_bar(app: &App, bar: gauge::Bar<'_>) -> Line<'static> {
    gauge::bar(bar, &app.theme, gauge::block_style(app.block_style))
}

// ---------- header ----------

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let now = clock_string();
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
            format!(" {now} "),
            Style::default().fg(app.theme.graph_text()),
        ),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn clock_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let (m, d, hh, mm, ss) = civil(secs);
    format!("{m:02} {d:02} {hh:02}:{mm:02}:{ss:02} UTC")
}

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

// ---------- footer ----------

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let bg = app.theme.selected_bg();
    let key = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD)
        .bg(bg);
    let lbl = Style::default().fg(app.theme.main_fg()).bg(bg);
    let mut spans = vec![
        Span::styled(" q/ctrl-c ", key),
        Span::styled("quit  ", lbl),
        Span::styled("tab ", key),
        Span::styled("section  ", lbl),
        Span::styled("space ", key),
        Span::styled("collapse  ", lbl),
    ];

    if app.section == Section::Processes {
        // While the process table is focused its keys matter more than the
        // theme/block shortcuts, and the narrower footer never gets clipped.
        spans.extend([
            Span::styled(" d ", key),
            Span::styled("detail  ", lbl),
            Span::styled(" x ", key),
            Span::styled("stop  ", lbl),
            Span::styled("←/→ ", key),
            Span::styled("sort  ", lbl),
        ]);
        // Only offer the escape hatch while a column sort is actually active.
        if app.proc_sort.is_some() {
            spans.extend([Span::styled(" Esc ", key), Span::styled("clear  ", lbl)]);
        }
        spans.extend([Span::styled("a ", key), Span::styled("all/gpu", lbl)]);
    } else {
        spans.extend([
            Span::styled("t/T ", key),
            Span::styled("theme ", lbl),
            Span::styled(
                format!("{} ", app.theme_name),
                Style::default()
                    .fg(app.theme.selected_fg())
                    .add_modifier(Modifier::BOLD)
                    .bg(bg),
            ),
            Span::styled(" b ", key),
            Span::styled("blocks ", lbl),
            Span::styled(
                format!("{} ", app.block_style_name()),
                Style::default()
                    .fg(app.theme.selected_fg())
                    .add_modifier(Modifier::BOLD)
                    .bg(bg),
            ),
        ]);
    }

    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::{civil, collapse_indicator};

    #[test]
    fn dashboard_reserves_process_rows_and_only_shows_complete_core_grids() {
        use super::{Dashboard, Rect};
        for (w, h) in [(80, 24), (100, 30), (120, 32), (206, 56)] {
            let panels = Dashboard::new(Rect::new(0, 0, w, h), 32, 1, 1, false, false);
            assert!(panels.processes.height >= 10);
            assert_eq!(panels.cpu.y == panels.gpu.y, w >= 120);
            assert!(panels.cpu.height >= 8);
            assert!(panels.gpu.height >= 3);
            assert_eq!(panels.npu.height, 1);
            assert_eq!(panels.processes.bottom(), h - 1);
            if w == 206 {
                assert_eq!(panels.cores.height, 4);
            }
            if w == 80 {
                assert_eq!(panels.cores.height, 0);
            }
        }
    }

    #[test]
    fn short_terminals_keep_process_rows_and_each_gpu_summary() {
        use super::{Dashboard, Rect};
        for height in 16..=32 {
            let p = Dashboard::new(Rect::new(0, 0, 80, height), 32, 2, 1, false, false);
            assert!(p.processes.height >= 6, "{height}");
            assert!(p.gpu.height >= 4, "{height}");
        }
    }

    #[test]
    fn civil_converts_known_utc_timestamps() {
        assert_eq!(civil(0), (1, 1, 0, 0, 0));
        assert_eq!(civil(951_782_400), (2, 29, 0, 0, 0));
    }

    #[test]
    fn collapse_indicator_matches_disclosure_conventions() {
        assert_eq!(collapse_indicator(true), "▸");
        assert_eq!(collapse_indicator(false), "▾");
    }
}
