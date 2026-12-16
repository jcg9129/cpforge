//! Bounded stress list, live counters and retained shrink history.
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{
        Axis, Bar, BarChart, BarGroup, Block, Borders, Chart, Dataset, GraphType, List, ListItem,
        ListState, Paragraph, Sparkline, Wrap,
    },
};

use super::{CLASSES, FIELDS, Model, Shrink, doc};
use crate::ui::{format as fmt, theme::Theme};

fn block(title: impl Into<Line<'static>>, theme: Theme) -> Block<'static> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(theme.border())
        .title_style(theme.accent())
}
fn safe(text: impl AsRef<str>) -> Line<'static> {
    Line::from(doc::clean(text.as_ref()))
}
fn text(
    frame: &mut Frame<'_>,
    area: Rect,
    title: impl Into<Line<'static>>,
    lines: Vec<Line<'static>>,
    theme: Theme,
) {
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.text())
            .wrap(Wrap { trim: false })
            .block(block(title, theme)),
        area,
    );
}
fn region(area: Rect, offset: u16, height: u16) -> Rect {
    let offset = offset.min(area.height);
    Rect::new(
        area.x,
        area.y + offset,
        area.width,
        height.min(area.height - offset),
    )
}
pub fn render(model: &Model, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    if let Some(form) = &model.form {
        let mut lines = vec![
            safe("Blank options use configuration. Tab/Up/Down: field; Enter: search."),
            safe("Sizes come from [stress.size]; cpf stress has no size override flag."),
        ];
        for (index, ((_, label), value)) in FIELDS.iter().zip(&form.values).enumerate() {
            let line = safe(format!(
                "{label}: {}",
                if value.is_empty() {
                    "(configuration)"
                } else {
                    value
                }
            ));
            lines.push(if index == form.selected {
                line.style(theme.selection())
            } else {
                line
            });
        }
        lines.push(safe(
            "Shrink budgets enable shrinking; keep-going conflicts with shrinking.",
        ));
        text(frame, area, "New stress search · Esc closes", lines, theme);
        return;
    }
    let (list_area, detail_area) = if area.width >= 100 {
        let width = (u32::from(area.width) * 2 / 5) as u16;
        (
            Rect::new(area.x, area.y, width, area.height),
            Rect::new(area.x + width, area.y, area.width - width, area.height),
        )
    } else {
        let height = (area.height / 3).max(3).min(area.height);
        (
            region(area, 0, height),
            region(area, height, area.height - height),
        )
    };
    list(model, frame, list_area, theme);
    if let Some(id) = &model.confirm {
        text(
            frame,
            detail_area,
            "Promote to test",
            vec![
                safe(format!("Failure: {id}")),
                safe("The command cannot report the target test id before mutation."),
                safe("Enter confirms · Esc cancels"),
            ],
            theme,
        );
    } else if let Some((id, input)) = &model.detail {
        let left_width = detail_area.width / 2;
        let left = Rect::new(detail_area.x, detail_area.y, left_width, detail_area.height);
        let right = Rect::new(
            detail_area.x + left_width,
            detail_area.y,
            detail_area.width - left_width,
            detail_area.height,
        );
        let capture_lines = |capture: &crate::ui::details::Capture| {
            let mut lines: Vec<_> = capture
                .lines
                .iter()
                .skip(model.detail_scroll)
                .take(usize::from(detail_area.height.saturating_sub(3)))
                .map(|line| Line::from(fmt::output_line(line, false)))
                .collect();
            let notice = capture.notice();
            if !notice.is_empty() {
                lines.push(safe(notice));
            }
            lines
        };
        text(
            frame,
            left,
            format!("Input · {}", fmt::short_id(id)),
            capture_lines(&input.input),
            theme,
        );
        text(
            frame,
            right,
            "Expected / brute answer",
            capture_lines(&input.answer),
            theme,
        );
    } else if model.live.shrink.is_some() {
        shrinking(model, frame, detail_area, theme);
    } else if model.live.started.is_some() || model.live.final_seen {
        live(model, frame, detail_area, theme);
    } else {
        let mut lines = vec![
            safe("n: new search · Enter: replay · b: retained programs"),
            safe("p: promote selected failure · o: open input"),
        ];
        if let Some(failure) = model.listing.failures.get(model.selected) {
            lines.extend([
                safe(format!(
                    "Id: {}",
                    failure.id.as_deref().unwrap_or(&failure.name)
                )),
                safe(format!("Class: {}", failure.class)),
                safe(format!(
                    "Size: {} · input: {} bytes",
                    value(failure.size),
                    value(failure.bytes)
                )),
                safe(format!("Seed: {}", value(failure.seed))),
                safe(format!("Created: {}", failure.created)),
                safe(format!(
                    "Programs: {} · promoted test: {}",
                    failure.binaries,
                    failure.promoted.as_deref().unwrap_or("unknown")
                )),
                safe(&failure.detail),
            ]);
        }
        lines.push(safe(
            "Hashes are verified by replay/promotion, not by this viewer.",
        ));
        text(frame, detail_area, "Failure details", lines, theme);
    }
}
fn value(number: Option<u64>) -> String {
    number.map_or_else(|| "—".into(), |n| n.to_string())
}
fn list(model: &Model, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let count = usize::from(area.height.saturating_sub(2) / 4).max(1);
    let start = model.selected / count * count;
    let rows: Vec<_> = model
        .listing
        .failures
        .iter()
        .skip(start)
        .take(count)
        .map(|failure| {
            let marker = failure
                .promoted
                .as_ref()
                .map(|id| format!(" · test {id}"))
                .unwrap_or_else(|| " · test ?".into());
            let lines = if let Some(id) = &failure.id {
                vec![
                    safe(format!("{id}{marker}")),
                    safe(format!("{} · size {}", failure.class, value(failure.size),)),
                    safe(format!("seed {}", value(failure.seed))),
                    safe(format!("{} · {}", failure.created, failure.binaries)),
                ]
            } else {
                vec![
                    safe(&failure.name),
                    safe(format!("{}: {}", failure.state, failure.detail)),
                ]
            };
            ListItem::new(lines)
        })
        .collect();
    let title = format!(
        "Saved failures {}{}{}",
        model.listing.failures.len(),
        if model.loading { " · loading" } else { "" },
        if model.listing.dropped > 0 {
            format!(" · {} omitted", model.listing.dropped)
        } else {
            String::new()
        }
    );
    let mut selection = ListState::default()
        .with_selected((!rows.is_empty()).then_some(model.selected.saturating_sub(start)));
    frame.render_stateful_widget(
        List::new(rows)
            .style(theme.text())
            .block(block(title, theme))
            .highlight_style(theme.selection())
            .highlight_symbol("> "),
        area,
        &mut selection,
    );
}
fn live(model: &Model, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let live = &model.live;
    let budget = live.budget.map_or_else(
        || "effective budget in final report".into(),
        |(count, _)| count.to_string(),
    );
    let elapsed = live.elapsed_us.or_else(|| {
        live.started
            .map(|start| start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64)
    });
    let time = live.budget.map_or_else(
        || "budget in final report".into(),
        |(_, time)| fmt::duration(Some(time)),
    );
    let mut lines = vec![
        safe(format!(
            "{} iterations / {budget}{}",
            live.retired,
            if live.final_seen { "" } else { " (observed)" }
        )),
        safe(format!("Elapsed {} / {time}", fmt::duration(elapsed))),
        safe(format!("Iteration: {}", value(live.iteration))),
        safe(if model.running && !live.reader.newer {
            "running"
        } else if !live.verdict.is_empty() {
            &live.verdict
        } else {
            "ended; awaiting final report"
        }),
    ];
    for pair in CLASSES.chunks(2) {
        lines.push(safe(
            pair.iter()
                .map(|class| {
                    format!(
                        "{class}: {}",
                        live.classes.get(*class).copied().unwrap_or(0)
                    )
                })
                .collect::<Vec<_>>()
                .join(" · "),
        ));
    }
    if !live.replay.is_empty() {
        lines.push(safe(&live.replay));
    }
    if !live.stop.is_empty() {
        lines.push(safe(format!("Stop: {}", live.stop)));
    }
    if live.reader.gaps > 0 || live.reader.dropped > 0 {
        lines.push(safe(format!(
            "{} gaps · {} dropped; live counts/rate are observed",
            live.reader.gaps, live.reader.dropped
        )));
    }
    let chart_height = area.height.saturating_sub(lines.len() as u16 + 2).min(5);
    let info_height = area.height - chart_height;
    text(
        frame,
        region(area, 0, info_height),
        "Stress search / replay",
        lines,
        theme,
    );
    if chart_height > 0 {
        frame.render_widget(
            Sparkline::default()
                .data(live.rates.iter().map(|(_, count)| *count))
                .style(theme.accent())
                .block(block("Observed iterations/s · last 60 s", theme)),
            region(area, info_height, chart_height),
        );
    }
}
fn shrinking(model: &Model, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let shrink = model.live.shrink.as_ref().expect("shrink view");
    let lines = vec![
        safe(format!(
            "Verdict: {}",
            if model.live.verdict.is_empty() {
                "running"
            } else {
                &model.live.verdict
            }
        )),
        safe(&model.live.replay),
        safe(format!(
            "Attempts: {} · accepted steps: {}{}",
            shrink.attempts,
            shrink.steps.len(),
            if shrink.incomplete || model.live.reader.gaps > 0 {
                " (partial history)"
            } else {
                ""
            }
        )),
        safe(format!(
            "Size: {} → {} · stop: {}",
            shrink.from,
            if shrink.stop.is_empty() {
                "pending".into()
            } else {
                shrink.final_size.to_string()
            },
            if shrink.stop.is_empty() {
                "running"
            } else {
                &shrink.stop
            }
        )),
        safe("o: open minimized saved input · bounded size-guided search"),
    ];
    let info_height = 7.min(area.height);
    text(frame, region(area, 0, info_height), "Shrink", lines, theme);
    let chart = region(area, info_height, area.height.saturating_sub(info_height));
    if chart.height < 2 {
        return;
    }
    if area.width < 90 {
        let mut bars = vec![Bar::default().label("orig").value(shrink.from)];
        bars.extend(
            shrink
                .steps
                .iter()
                .map(|(attempt, size)| Bar::default().label(attempt.to_string()).value(*size)),
        );
        frame.render_widget(
            BarChart::default()
                .data(BarGroup::default().bars(&bars))
                .bar_width(5)
                .bar_gap(1)
                .bar_style(theme.accent())
                .value_style(theme.text())
                .block(block("Size per accepted step", theme)),
            chart,
        );
    } else {
        let points = step_points(shrink);
        let dataset = Dataset::default()
            .data(&points)
            .graph_type(GraphType::Line)
            .style(theme.accent());
        frame.render_widget(
            Chart::new(vec![dataset])
                .x_axis(Axis::default().bounds([0.0, (shrink.steps.len() as f64).max(1.0)]))
                .y_axis(Axis::default().bounds([0.0, (shrink.from as f64).max(1.0)]))
                .block(block("Size per accepted step", theme)),
            chart,
        );
    }
}
pub(super) fn step_points(shrink: &Shrink) -> Vec<(f64, f64)> {
    let mut points = vec![(0.0, shrink.from as f64)];
    let mut previous = shrink.from;
    for (index, (_, size)) in shrink.steps.iter().enumerate() {
        let x = (index + 1) as f64;
        points.extend([(x, previous as f64), (x, *size as f64)]);
        previous = *size;
    }
    points
}
