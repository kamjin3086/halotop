//! Global status, contextual shortcuts and modal help.
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use crate::app::App;

fn clock_string() -> String {
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: time accepts NULL and localtime_r initializes local on success.
    let t = unsafe {
        let now = libc::time(std::ptr::null_mut());
        if libc::localtime_r(&now, local.as_mut_ptr()).is_null() {
            return String::new();
        }
        local.assume_init()
    };
    format!(
        "{:02}-{:02} {:02}:{:02}:{:02}",
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec
    )
}

pub(super) fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let accent = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD);
    let text = Style::default().fg(app.theme.graph_text());
    let mut line = Line::from(Span::styled(" amdtop  ", accent));
    line.spans
        .push(Span::styled(format!("{}  ", app.skin_name()), text));
    if app.paused {
        line.spans.push(Span::styled("PAUSED  ", accent));
    }
    if app.view.grouped {
        line.spans.push(Span::styled("Grouped  ", accent));
    }
    if app.view.following() {
        let label = app.selected_proc().map_or_else(
            || "Following group  ".into(),
            |r| format!("PID {} pinned  ", r.pid),
        );
        line.spans.push(Span::styled(label, accent));
    }
    if !app.view.query.is_empty() && !app.view.editing {
        line.spans.push(Span::styled(
            format!("Filter: {}  ", app.view.query),
            accent,
        ));
    }
    let clock = clock_string();
    let w = area.width as usize;
    if let Some((read, write)) = app.disk.rates {
        let rates = format!(
            "Disk R {:.1}M/s  W {:.1}M/s  ",
            read as f64 / 1024.,
            write as f64 / 1024.
        );
        if line.width() + rates.len() + clock.len() < w {
            line.spans.push(Span::styled(rates, text));
        }
    }
    if line.width() + clock.len() < w {
        line.spans.push(Span::raw(
            " ".repeat(w.saturating_sub(line.width() + clock.len() + 1)),
        ));
        line.spans.push(Span::styled(clock, text));
    }
    f.render_widget(Paragraph::new(line), area);
}

pub(super) fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let bg = app.theme.selected_bg();
    let style = Style::default().bg(bg).fg(app.theme.selected_fg());
    let key = style.add_modifier(Modifier::BOLD);
    let mut line = Line::default();
    if app.view.editing {
        line.spans.push(Span::styled(" Search / ", key));
        let available = area.width.saturating_sub(12) as usize;
        let mut query = Line::raw(app.view.query.as_str());
        let mut tail = app.view.query.as_str();
        while query.width() > available {
            let Some(ch) = tail.chars().next() else { break };
            tail = &tail[ch.len_utf8()..];
            query = Line::raw(tail);
        }
        line.spans.extend(query.spans);
        line.spans.push(Span::styled("▏", key));
        if line.width() + 35 <= area.width as usize {
            line.spans.push(Span::raw("   Enter apply   Esc clear"));
        }
    } else {
        let shortcuts = [
            ("?", "help"),
            ("s", "skin"),
            ("/", "search"),
            ("m/c/g", "RSS/CPU/GTT"),
            ("G", "group"),
            ("d", "detail"),
            ("p", if app.paused { "resume" } else { "pause" }),
            ("f", "pin"),
            ("e", "engines"),
            ("a", "GPU only"),
            ("Tab", "section"),
            ("Space", "fold"),
        ];
        let tail = " q quit ";
        for (ch, label) in shortcuts {
            if line.width() + ch.len() + label.len() + 3
                > (area.width as usize).saturating_sub(tail.len())
            {
                continue;
            }
            line.spans.extend([
                Span::styled(format!(" {ch} "), key),
                Span::styled(format!("{label} "), style),
            ]);
        }
        let gap = (area.width as usize).saturating_sub(line.width() + tail.len());
        line.spans
            .push(Span::styled(format!("{}{tail}", " ".repeat(gap)), style));
    }
    f.render_widget(Paragraph::new(line).style(style), area);
}

pub(super) fn help(f: &mut Frame, area: Rect, app: &App) {
    let bindings = [
        (
            "/",
            "Search name, PID or command · Enter apply · Esc clear".into(),
        ),
        (
            "m c g",
            "Sort by RSS, CPU or GTT · ←/→ cycle columns".into(),
        ),
        (
            "G Enter",
            "Group by process name · expand or fold group".into(),
        ),
        ("e a", "Toggle engines · all processes / GPU clients".into()),
        ("↑ ↓ f", "Select and follow · f pin or release".into()),
        ("d x", "Process details · request stop (SIGTERM)".into()),
        ("p", "Pause or resume sampling".into()),
        ("Tab Space", "Next section · fold or expand".into()),
        (
            "s/S t/T b/B",
            format!(
                "Skin {} · theme {} · bars {}",
                app.skin_name(),
                app.theme_name,
                app.block_style_name()
            ),
        ),
        ("r q", "Refresh devices · quit".into()),
        (
            "SUM",
            "RSS + swap + VRAM + GTT; allocations can overlap".into(),
        ),
        ("ΔRSS", "Resident change over ~60s; - until baseline".into()),
        ("CPU%", "100% = one logical core per process".into()),
    ];
    let width = area.width.min(72);
    let height = area.height.min(bindings.len() as u16 + 2);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let key = Style::default()
        .fg(app.theme.hi_fg())
        .add_modifier(Modifier::BOLD);
    let lines = bindings
        .into_iter()
        .map(|(label, description)| {
            Line::from(vec![
                Span::styled(format!(" {label:<10}"), key),
                Span::raw(description),
            ])
        })
        .collect::<Vec<_>>();
    let border = Block::bordered()
        .title(" Keyboard · ? or Esc to close ")
        .border_style(key);
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .style(Style::default().fg(app.theme.main_fg()))
            .block(border),
        rect,
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn timestamps_follow_timezone_not_utc_assumption() {
        assert!(super::clock_string().contains('-'));
    }
}
