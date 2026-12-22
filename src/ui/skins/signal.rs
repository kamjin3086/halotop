//! Signal: warm alert-oriented dashboard. The banner reports only facts that
//! can be derived from shared readings, never invented incidents.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, Section, gpu_mem_info};
use crate::ui::processes::fmt_kib;
use crate::ui::{chrome, cpu, gpu, npu, processes};

const WIDE_MIN: u16 = 140;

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

impl Alert {
    fn severity_tag(&self) -> &'static str {
        match self.severity {
            Severity::Nominal => "NOMINAL",
            Severity::Watch => "WATCH",
            Severity::Pressure => "PRESSURE",
        }
    }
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

fn severity_color(app: &App, severity: Severity) -> ratatui::style::Color {
    match severity {
        Severity::Nominal => app.theme.hi_fg(),
        Severity::Watch => app.theme.temp().sample(0.45),
        Severity::Pressure => app.theme.temp().sample(0.9),
    }
}

fn draw_alert(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let alert = alert_for(app);
    let color = severity_color(app, alert.severity);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border::ROUNDED)
        .border_style(Style::default().fg(color))
        .title(Span::styled(
            format!(" ALERT · {} ", alert.severity_tag()),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height > 0 {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {} · ", alert.headline),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(alert.detail, Style::default().fg(app.theme.main_fg())),
            ])),
            inner,
        );
    }
}

fn npu_height(app: &App) -> u16 {
    if !app.has_npu {
        return 0;
    }
    if app.is_collapsed(Section::Npu) {
        return 1;
    }
    let contexts = npu::npu_ctx_count(app);
    if contexts == 0 {
        4
    } else {
        7 + contexts.min(6) as u16
    }
}

struct SignalPlan {
    header: Rect,
    alert: Rect,
    left: Rect,
    right: Rect,
    footer: Rect,
}

fn plan_wide(area: Rect) -> SignalPlan {
    let mut rest = area;
    let header = Rect { height: 1, ..rest };
    rest.y += 1;
    rest.height = rest.height.saturating_sub(1);
    let footer = Rect {
        y: rest.bottom().saturating_sub(1),
        height: rest.height.min(1),
        ..rest
    };
    rest.height = rest.height.saturating_sub(1);
    let alert = Rect {
        height: rest.height.min(3),
        ..rest
    };
    rest.y += alert.height;
    rest.height -= alert.height;
    let left_width = (u32::from(rest.width) * 46 / 100) as u16;
    let left = Rect {
        width: left_width,
        ..rest
    };
    let right = Rect {
        x: rest.x + left_width,
        width: rest.width.saturating_sub(left_width),
        ..rest
    };
    SignalPlan {
        header,
        alert,
        left,
        right,
        footer,
    }
}

fn draw_left(f: &mut Frame, area: Rect, app: &mut App) {
    if area.height < 5 {
        return;
    }
    let cores = app.cpu.cores.len();
    let grid_wanted = if cores > 0 && !app.is_collapsed(Section::Cpu) {
        cpu::grid_dimensions(cores, area.width.saturating_sub(2)).1 as u16
    } else {
        0
    };
    let npu = npu_height(app);
    let gpu_base = if app.is_collapsed(Section::Gpu) || app.gpus.len() != 1 {
        3
    } else {
        9
    };
    let mut grid = grid_wanted;
    let mut mem = 7u16;
    let mut gpu_h = gpu_base;
    let mut npu_h = npu;
    while 5 + grid + mem + gpu_h + npu_h > area.height {
        if grid > 0 {
            grid = 0;
        } else if gpu_h > 3 {
            gpu_h = 3;
        } else if mem > 3 {
            mem = 3;
        } else if npu_h > 1 {
            npu_h = 1;
        } else {
            break;
        }
    }
    let mut constraints = vec![Constraint::Length(5.min(area.height))];
    if grid > 0 {
        constraints.push(Constraint::Length(grid));
    }
    constraints.push(Constraint::Length(mem));
    constraints.push(Constraint::Length(gpu_h));
    if npu_h > 0 {
        constraints.push(Constraint::Length(npu_h));
    }
    let rects = Layout::vertical(constraints).split(area);
    let mut i = 0;
    let cpu_area = rects[i];
    i += 1;
    cpu::draw(f, cpu_area, app);
    if grid > 0 {
        cpu::draw_core_grid(f, rects[i], app, rects[i].width);
        i += 1;
    }
    cpu::draw_memory(f, rects[i], app);
    i += 1;
    gpu::draw(f, rects[i], app);
    i += 1;
    if npu_h > 0 {
        npu::draw(f, rects[i], app);
    }
}

fn draw_stacked(f: &mut Frame, area: Rect, app: &mut App) {
    if area.height == 0 {
        return;
    }
    let cores = app.cpu.cores.len();
    let npu = npu_height(app);
    let grid_wanted = if cores > 0 && !app.is_collapsed(Section::Cpu) {
        cpu::grid_dimensions(cores, area.width.saturating_sub(2)).1 as u16
    } else {
        0
    };
    let table_floor = area.height.min(8);
    let mut grid = grid_wanted;
    let mut mem = 7u16;
    let mut gpu_h = 3u16;
    let mut npu_h = npu.min(1);
    while 5 + grid + mem + gpu_h + npu_h + table_floor > area.height {
        if grid > 0 {
            grid = 0;
        } else if gpu_h > 3 {
            gpu_h = 3;
        } else if npu_h > 0 {
            npu_h = 0;
        } else if mem > 3 {
            mem = 3;
        } else {
            break;
        }
    }
    let mut constraints = vec![Constraint::Length(5.min(area.height))];
    if grid > 0 {
        constraints.push(Constraint::Length(grid));
    }
    constraints.push(Constraint::Length(mem));
    constraints.push(Constraint::Length(gpu_h));
    if npu_h > 0 {
        constraints.push(Constraint::Length(npu_h));
    }
    constraints.push(Constraint::Min(table_floor));
    let rects = Layout::vertical(constraints).split(area);
    let mut i = 0;
    cpu::draw(f, rects[i], app);
    i += 1;
    if grid > 0 {
        cpu::draw_core_grid(f, rects[i], app, rects[i].width);
        i += 1;
    }
    cpu::draw_memory(f, rects[i], app);
    i += 1;
    gpu::draw(f, rects[i], app);
    i += 1;
    if npu_h > 0 {
        npu::draw(f, rects[i], app);
        i += 1;
    }
    processes::draw(f, rects[i], app);
}

pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    if area.width < 100 {
        // Small terminals keep the dense shared dashboard; theme and skin stay Signal.
        return crate::ui::skins::compact::draw(f, area, app);
    }
    let plan = plan_wide(area);
    chrome::draw_header(f, plan.header, app);
    draw_alert(f, plan.alert, app);
    if area.width >= WIDE_MIN {
        draw_left(f, plan.left, app);
        processes::draw(f, plan.right, app);
    } else {
        let body = Rect {
            x: plan.left.x,
            y: plan.left.y,
            width: area.width,
            height: plan.left.height,
        };
        draw_stacked(f, body, app);
    }
    chrome::draw_footer(f, plan.footer, app);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn wide_banner_leaves_the_table_full_height_and_narrow_keeps_rows() {
        let plan = plan_wide(Rect::new(0, 0, 206, 56));
        assert_eq!(plan.alert.height, 3);
        assert!(plan.left.width + plan.right.width == 206);
        assert_eq!(plan.left.y, plan.right.y);
        assert_eq!(plan.right.height, 51);
        assert!(plan.footer.y == 55);
    }
}
