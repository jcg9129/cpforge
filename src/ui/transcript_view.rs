//! Two-column timeline and selected-chunk pane, including monochrome playback marks.
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use super::{
    details::escape,
    documents::clean,
    format as fmt,
    state::State,
    theme::Theme,
    transcript::{Data, Kind, Row},
};

fn pane(title: &str, theme: Theme) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_set(theme.borders())
        .title(title)
        .border_style(theme.border())
}
fn label(data: &Data, row: &Row) -> String {
    match &row.kind {
        Kind::Read | Kind::Forward => {
            let bytes = data.chunk(row);
            let preview = escape(&bytes[..bytes.len().min(48)], false);
            format!(
                "{} {} @{} {}{}",
                if matches!(row.kind, Kind::Read) {
                    "read"
                } else {
                    "sent"
                },
                crate::human::size(row.bytes as u64),
                row.offset,
                preview,
                if bytes.len() > 48 { "..." } else { "" }
            )
        }
        Kind::Marker(text) => clean(text),
        Kind::Gap(us) => format!("gap {}", fmt::duration(Some(*us))),
        Kind::Error(text) => format!("ERROR: {}", clean(text)),
    }
}
fn debug_line(state: &State) -> Option<String> {
    let report = state.report().filter(|r| r.summary.contains("[debug]"))?;
    Some(report.tests.get(state.test_selected).map_or_else(
        || clean(&report.summary),
        |test| format!("[debug] {}", clean(&test.reason)),
    ))
}

pub fn summary(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let session = super::transcript_state::session(state);
    let mut lines = vec![Line::from("I | open transcript timeline")];
    if let Some(debug) = debug_line(state) {
        lines.push(Line::from(debug));
    }
    if let Some(session) = session {
        lines.extend([
            Line::from(clean(&session.header)),
            Line::from(clean(&session.counts)),
            Line::from(clean(&session.status)),
        ]);
    }
    if let Some(data) = state.timeline.data.as_ref().filter(|_| {
        state.report().is_some_and(|report| {
            state.timeline.key == format!("{}:{}", report.job, state.test_selected)
        })
    }) {
        let chunks = data
            .rows
            .iter()
            .filter(|r| matches!(r.kind, Kind::Read))
            .count();
        let duration = data.rows.last().map(|r| r.at);
        lines.push(Line::from(format!(
            "{chunks} chunks | {}{}",
            fmt::duration(duration),
            if data.truncated { " | truncated" } else { "" }
        )));
        lines.extend(
            data.rows
                .iter()
                .filter(|row| matches!(row.kind, Kind::Read | Kind::Error(_)))
                .take(3)
                .map(|row| {
                    Line::from(format!(
                        "{} {}",
                        match row.direction {
                            Some(0) => "S -> I",
                            Some(1) => "I -> S",
                            _ => "",
                        },
                        label(data, row)
                    ))
                }),
        );
    } else {
        lines.push(Line::from("Loading transcript..."));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.text())
            .block(pane(" Detail | [Transcript] ", theme)),
        area,
    );
}

pub fn view(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let timeline = &state.timeline;
    let hits = &state.mouse.hits;
    let debug = debug_line(state);
    let wanted_header = if debug.is_some() { 7 } else { 6 };
    let header_height = area.height.min(wanted_header);
    let header = Rect::new(area.x, area.y, area.width, header_height);
    let mut lines = vec![Line::from(format!(
        "{}Transcript | {} | {}",
        if timeline.data.as_ref().is_some_and(|d| d.truncated) {
            "TRUNCATED | "
        } else {
            ""
        },
        clean(&timeline.source_test),
        ["all", "S -> I", "I -> S"][timeline.filter]
    ))];
    if let Some(session) = &timeline.session {
        lines.extend([
            Line::from(clean(&session.header)),
            Line::from(format!(
                "{} | {}",
                clean(&session.counts),
                clean(&session.status)
            )),
        ]);
    }
    if let Some(debug) = debug {
        lines.push(Line::from(debug));
    }
    let message = if timeline.message.is_empty() {
        "Playback | diagnostic heuristic | P current / B preserved / E eager"
    } else {
        &timeline.message
    };
    let (outcome, termination) = message
        .split_once(" | termination")
        .unwrap_or((message, ""));
    lines.push(Line::from(clean(outcome)));
    lines.push(Line::from(if termination.is_empty() {
        String::new()
    } else {
        clean(&format!("termination{termination}"))
    }));
    frame.render_widget(Paragraph::new(lines).style(theme.text()), header);
    if header_height == wanted_header {
        let time_width = 14.min(area.width);
        let width = area.width.saturating_sub(time_width);
        let half = width / 2;
        for (x, w, text) in [
            (area.x, time_width, "relative time"),
            (area.x + time_width, half, "SOLUTION -> INTERACTOR"),
            (
                area.x + time_width + half,
                width - half,
                "INTERACTOR -> SOLUTION",
            ),
        ] {
            frame.render_widget(
                Paragraph::new(text).style(theme.accent()),
                Rect::new(x, header.bottom() - 1, w, 1),
            );
        }
    }
    let remaining = area.height.saturating_sub(header_height);
    let bottom_height = (remaining / 3).max(3).min(remaining);
    let rows_area = Rect::new(
        area.x,
        area.y + header_height,
        area.width,
        remaining.saturating_sub(bottom_height),
    );
    let bottom = Rect::new(area.x, rows_area.bottom(), area.width, bottom_height);
    hits.add(rows_area, super::mouse::Target::Timeline, None);
    hits.add(bottom, super::mouse::Target::Chunk, None);
    let Some(data) = &timeline.data else {
        frame.render_widget(
            Paragraph::new("Loading transcript...").style(theme.dim()),
            rows_area,
        );
        return;
    };
    let visible = timeline.visible();
    let selected = visible
        .iter()
        .position(|i| *i == timeline.selected)
        .unwrap_or(0);
    let height = usize::from(rows_area.height);
    let start = selected
        .saturating_sub(height.saturating_sub(1) / 2)
        .min(visible.len().saturating_sub(height));
    hits.rows(
        rows_area,
        super::mouse::Target::Timeline,
        visible.iter().skip(start).copied(),
    );
    let divergent = timeline.divergence();
    let matched = timeline
        .playback
        .as_ref()
        .is_some_and(|p| p.outcome == "matched");
    for (y, index) in visible.iter().skip(start).take(height).enumerate() {
        let row = &data.rows[*index];
        let style = if divergent == Some(*index) {
            theme.difference(true).add_modifier(Modifier::BOLD)
        } else if matched || divergent.is_some_and(|d| *index < d) {
            theme.dim()
        } else {
            theme.text()
        };
        let style = if *index == timeline.selected {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style
        };
        let rect = Rect::new(rows_area.x, rows_area.y + y as u16, rows_area.width, 1);
        let time_width = 14.min(rect.width);
        frame.render_widget(
            Paragraph::new(format!(
                "{}+{:>11}",
                if divergent == Some(*index) { "!" } else { " " },
                fmt::duration(Some(row.at))
            ))
            .style(style),
            Rect::new(rect.x, rect.y, time_width, 1),
        );
        let width = rect.width.saturating_sub(time_width);
        let text = label(data, row);
        if let Some(d) = row.direction {
            let half = width / 2;
            let x = rect.x + time_width + if d == 0 { 0 } else { half };
            let w = if d == 0 { half } else { width - half };
            frame.render_widget(
                Paragraph::new(text).style(style),
                Rect::new(x, rect.y, w, 1),
            );
        } else {
            frame.render_widget(
                Paragraph::new(text).style(style),
                Rect::new(rect.x + time_width, rect.y, width, 1),
            );
        }
    }
    let Some(row) = data.rows.get(timeline.selected) else {
        return;
    };
    let chunk = data.chunk(row);
    let chunks = chunk.chunks(16);
    let page_height = usize::from(bottom.height.saturating_sub(2));
    hits.scroll(
        bottom,
        super::mouse::Target::Chunk,
        chunks.len().saturating_sub(page_height),
    );
    let scroll = timeline
        .chunk_scroll
        .min(chunks.len().saturating_sub(page_height));
    let lines = if chunk.is_empty() {
        vec![Line::from(label(data, row))]
    } else {
        chunks
            .enumerate()
            .skip(scroll)
            .take(page_height)
            .map(|(i, bytes)| {
                Line::from(format!(
                    "{:08}  {}",
                    row.offset + (i * 16) as u64,
                    escape(bytes, false)
                ))
            })
            .collect()
    };
    frame.render_widget(
        Paragraph::new(lines).style(theme.text()).block(
            pane(" Full chunk | PgUp/PgDn scroll ", theme).border_style(
                if state.mouse.focus == Some(super::mouse::Target::Chunk) {
                    theme.accent()
                } else {
                    theme.border()
                },
            ),
        ),
        bottom,
    );
}
