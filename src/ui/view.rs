//! Render-only views. At narrow widths the preview/detail pane stacks below.
use super::{
    details::{self, Capture, Detail},
    documents::{self as doc, Run},
    state::{Screen, State, WorkspaceRow},
    theme::Theme,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    symbols::merge::MergeStrategy,
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, Gauge, List, ListItem, ListState, Paragraph, Wrap,
    },
};

fn block(title: &str, theme: Theme) -> Block<'_> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border())
        .title_style(theme.accent())
        .merge_borders(MergeStrategy::Exact)
}
fn panes(area: Rect) -> (Rect, Rect) {
    if area.width >= 100 {
        let left = area.width * 3 / 5;
        (
            Rect::new(area.x, area.y, left, area.height),
            Rect::new(
                area.x + left.saturating_sub(1),
                area.y,
                area.width.saturating_sub(left).saturating_add(1),
                area.height,
            ),
        )
    } else {
        let top = area.height / 2;
        (
            Rect::new(area.x, area.y, area.width, top),
            Rect::new(
                area.x,
                area.y + top.saturating_sub(1),
                area.width,
                area.height
                    .saturating_sub(top)
                    .saturating_add(u16::from(top > 0)),
            ),
        )
    }
}
fn paragraph(frame: &mut Frame<'_>, area: Rect, title: &str, lines: Vec<Line<'_>>, theme: Theme) {
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.text())
            .wrap(Wrap { trim: false })
            .block(block(title, theme)),
        area,
    );
}
fn safe_line(s: impl AsRef<str>) -> Line<'static> {
    Line::from(doc::clean(s.as_ref()))
}
fn time(run: &Run) -> String {
    match (run.wall_us, run.limit_us) {
        (Some(wall), Some(limit)) => format!(
            "{:.3}/{:.3} ms",
            wall as f64 / 1000.0,
            limit as f64 / 1000.0
        ),
        _ => "time unavailable".into(),
    }
}
fn bar(run: &Run) -> String {
    let used = match (run.wall_us, run.limit_us) {
        (Some(wall), Some(limit)) if limit > 0 => {
            ((wall as u128 * 10 / limit as u128).min(10)) as usize
        }
        _ => 0,
    };
    format!("[{}{}]", "#".repeat(used), ".".repeat(10 - used))
}

pub fn view(state: &mut State, frame: &mut Frame<'_>) {
    let area = frame.area();
    if state.screen != Screen::Problem || area.width < 20 || area.height < 8 {
        state.record_detail_viewport(0, 0);
    }
    let theme = Theme {
        no_color: state.no_color,
    };
    frame.render_widget(Block::default().style(theme.text()), area);
    if area.width < 20 || area.height < 8 {
        frame.render_widget(
            Paragraph::new("Resize terminal · q quit").style(theme.accent()),
            area,
        );
        return;
    }
    let title = match state.screen {
        Screen::Workspace => format!(
            " cpf · Workspace  /{}{}",
            doc::clean(&state.filter),
            if state.filtering { "▏" } else { "" }
        ),
        Screen::Problem => {
            let identity = state
                .report()
                .map(|report| report.problem.as_str())
                .or(state.problem.as_deref())
                .unwrap_or("");
            let edited = state
                .problems
                .iter()
                .any(|problem| problem.id == identity && problem.edited());
            format!(
                " cpf · Problem  {}{}",
                doc::clean(identity),
                if edited { " * edited since run" } else { "" }
            )
        }
        Screen::Live => format!(" cpf · Live job  {}", doc::clean(&state.live.job)),
    };
    frame.render_widget(
        Paragraph::new(title).style(theme.accent()),
        Rect::new(area.x, area.y, area.width, 1),
    );
    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(3),
    );
    match state.screen {
        Screen::Workspace => workspace(state, frame, body, theme),
        Screen::Problem => problem(state, frame, body, theme),
        Screen::Live => live(state, frame, body, theme),
    }
    let mut note = if state.editor_pending {
        "opening editor…".into()
    } else {
        doc::clean(&state.note)
    };
    if state.live.reader.newer && !note.contains("Newer") {
        note.push_str(" · newer stream");
    }
    if state.live.reader.gaps > 0 {
        note.push_str(&format!(" · {} sequence gaps", state.live.reader.gaps));
    }
    if state.live.reader.dropped > 0 {
        note.push_str(&format!(" · {} dropped", state.live.reader.dropped));
    }
    if !state.active && !state.live.job.is_empty() && state.live.reader.cut() {
        note.push_str(" · cut stream");
    }
    frame.render_widget(
        Paragraph::new(note).style(theme.dim()),
        Rect::new(area.x, area.bottom() - 2, area.width, 1),
    );
    frame.render_widget(
        Paragraph::new(hints(state.screen)).style(theme.faint().add_modifier(Modifier::UNDERLINED)),
        Rect::new(area.x, area.bottom() - 1, area.width, 1),
    );
    if state.logs {
        let height = body.height.min(12);
        let logs = Rect::new(
            body.x,
            body.bottom().saturating_sub(height),
            body.width,
            height,
        );
        frame.render_widget(Clear, logs);
        let lines = state
            .stderr
            .iter()
            .skip(
                state
                    .stderr
                    .len()
                    .saturating_sub(usize::from(height.saturating_sub(2))),
            )
            .map(safe_line)
            .collect();
        paragraph(frame, logs, " Last job stderr · L close ", lines, theme);
    }
    if let Some(submission) = &state.submission {
        frame.render_widget(Clear, body);
        paragraph(
            frame,
            body,
            " Source-copy submission · Esc close ",
            submission.lines().map(safe_line).collect(),
            theme,
        );
    }
    if state.help {
        let w = area.width.min(70).saturating_sub(4);
        let h = area.height.saturating_sub(2).min(25);
        let popup = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        frame.render_widget(Clear, popup);
        let mut lines = vec![
            safe_line(hints(state.screen)),
            safe_line(""),
            safe_line("j/k or ↑/↓  Move selection"),
            safe_line("? / Esc     Close help"),
            safe_line("L           Toggle last job stderr"),
            safe_line("q           Quit (children are killed and reaped)"),
        ];
        lines.extend(match state.screen {
            Screen::Workspace => vec![
                safe_line("Enter/l     Open problem or toggle contest"),
                safe_line("h/←/Space   Toggle contest"),
                safe_line("/           Filter name / tags; Enter accepts"),
                safe_line("Esc         Clear filter"),
                safe_line("t / e       Run all tests / edit solution"),
                safe_line("r           Refresh workspace"),
            ],
            Screen::Problem => vec![
                safe_line("t           Run all tests"),
                safe_line("T / Enter   Run non-passed tests / selected test"),
                safe_line("R           Rerun failed interactive sessions"),
                safe_line("e / s       Edit solution / prepare source copy"),
                safe_line("Tab         Switch focus: test list / detail"),
                safe_line("[ / ]       Diff / Input / Stderr / Checker"),
                safe_line("j/k ↑/↓     Scroll one line in detail"),
                safe_line("h/l ←/→, 0  Scroll horizontally / reset"),
                safe_line("d / w       Unified diff / visible whitespace"),
                safe_line("PgUp/PgDn   Scroll detail; L toggles job stderr"),
                safe_line("Esc         Back to workspace"),
            ],
            Screen::Live => vec![
                safe_line("x / Ctrl-C  SIGINT; second request kills"),
                safe_line("Esc         Workspace (job continues)"),
                safe_line("Decisions and verdicts arrive in the final report"),
            ],
        });
        paragraph(frame, popup, " Keys ", lines, theme);
    }
}
fn hints(screen: Screen) -> &'static str {
    match screen {
        Screen::Workspace => {
            " j/k ↑/↓ move · Enter open/fold · / filter · t test · e edit · r refresh · ? help · q quit"
        }
        Screen::Problem => " Enter test · t/T all/failed · e edit · Tab focus · [/] tabs · ? keys",
        Screen::Live => {
            " j/k ↑/↓ runs · x/Ctrl-C cancel (twice: kill) · Esc workspace · ? help · q quit"
        }
    }
}
fn workspace(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let (left, right) = panes(area);
    let rows = state.rows();
    let items = rows
        .iter()
        .map(|row| match row {
            WorkspaceRow::Contest(name) => ListItem::new(Line::from(Span::styled(
                format!(
                    "{} {}",
                    if state.collapsed.contains(name) {
                        "▸"
                    } else {
                        "▾"
                    },
                    doc::clean(name)
                ),
                theme.accent(),
            ))),
            WorkspaceRow::Problem(i) => {
                let p = &state.problems[*i];
                let name = doc::clean(&p.name);
                let name: String = name
                    .chars()
                    .take(if left.width >= 70 { 28 } else { 16 })
                    .collect();
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{:<10} ", doc::label(&p.verdict)),
                        theme.verdict(&p.verdict),
                    ),
                    Span::raw(format!("{name:<16} ")),
                    Span::styled(format!("{} ", doc::clean(&p.site)), theme.dim()),
                    Span::raw(format!("{} ", doc::clean(&p.workflow))),
                    Span::styled(doc::clean(&p.tags.join(",")), theme.dim()),
                    Span::styled(if p.edited() { " *" } else { "" }, theme.accent()),
                ]))
            }
        })
        .collect::<Vec<_>>();
    let mut selection = ListState::default().with_selected(Some(state.selected));
    frame.render_stateful_widget(
        List::new(items)
            .block(block(
                " Verdict · Name · Site · Status · Tags · * edited ",
                theme,
            ))
            .highlight_style(theme.selection())
            .highlight_symbol("› "),
        left,
        &mut selection,
    );
    let mut lines = Vec::new();
    if let Some(p) = state.selected_problem() {
        lines.push(safe_line(&p.name));
        lines.push(safe_line(format!("{} · {}", p.id, p.workflow)));
        lines.push(safe_line(format!(
            "Last: {} {}",
            doc::label(&p.verdict),
            p.finished
        )));
        lines.push(safe_line(format!(
            "Comparison: {}{}",
            p.comparison,
            if p.edited() {
                " * edited since run"
            } else {
                ""
            }
        )));
        if let Some(report) = state.reports.get(&p.id) {
            let limit = report
                .tests
                .iter()
                .find_map(|t| t.run.limit_us)
                .map(|n| format!("{:.3} ms", n as f64 / 1000.0))
                .unwrap_or_else(|| "unavailable".into());
            lines.push(safe_line(format!(
                "Tests: {} · effective time limit: {limit}",
                report.tests.len()
            )));
            if let Some(memory) = report.tests.iter().find_map(|t| t.run.memory_limit) {
                lines.push(safe_line(format!("Effective memory limit: {memory} bytes")));
            }
            lines.push(safe_line(&report.summary));
        } else {
            lines.push(safe_line("Limits / tests: no completed report"));
        }
        lines.push(Line::from(Span::styled("Notes", theme.accent())));
        for line in state
            .notes
            .get(&p.id)
            .map(String::as_str)
            .unwrap_or("Loading…")
            .lines()
            .take(3)
        {
            lines.push(safe_line(line));
        }
    } else {
        lines.push(safe_line("Select a problem; Enter folds a contest"));
    }
    paragraph(frame, right, " Preview ", lines, theme);
}
fn detail_areas(right: Rect) -> (Rect, Rect) {
    let inner = Rect::new(
        right.x + 1,
        right.y + 1,
        right.width.saturating_sub(2),
        right.height.saturating_sub(2),
    );
    let height = 3.min(inner.height);
    (
        Rect::new(inner.x, inner.y, inner.width, height),
        Rect::new(
            inner.x,
            inner.y + height,
            inner.width,
            inner.height.saturating_sub(height),
        ),
    )
}
fn problem(state: &mut State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let (left, right) = panes(area);
    let (header_area, content) = detail_areas(right);
    let width = if state.tab == 0 && !state.unified {
        content.width / 2
    } else {
        content.width
    };
    state.record_detail_viewport(
        usize::from(
            content
                .height
                .saturating_sub(if state.tab == 0 { 2 } else { 1 }),
        ),
        usize::from(width),
    );
    let Some(report) = state.report() else {
        paragraph(
            frame,
            left,
            " Tests ",
            vec![safe_line("No completed report. Press t to run tests.")],
            theme,
        );
        paragraph(
            frame,
            right,
            " Detail ",
            vec![safe_line("e edit solution · s prepare source copy")],
            theme,
        );
        return;
    };
    let mut items = Vec::new();
    for score in &report.scores {
        items.push(ListItem::new(safe_line(score)));
    }
    let mut group = "";
    let mut selected_row = 0;
    for (i, t) in report.tests.iter().enumerate() {
        if group != t.group {
            group = &t.group;
            items.push(ListItem::new(Line::from(Span::styled(
                doc::clean(group),
                theme.accent(),
            ))));
        }
        if i == state.test_selected {
            selected_row = items.len();
        }
        items.push(ListItem::new(Line::from(vec![
            Span::styled(format!("{:<10} ", t.display), theme.verdict(&t.verdict)),
            Span::raw(format!(
                "{} {} {} {}",
                doc::clean(&t.id),
                bar(&t.run),
                time(&t.run),
                doc::clean(&t.score)
            )),
        ])));
    }
    if report.tests.is_empty() {
        items.push(ListItem::new(safe_line(&report.summary)));
    }
    let mut selection = ListState::default().with_selected(Some(selected_row));
    frame.render_stateful_widget(
        List::new(items)
            .block(block(
                if state.detail_focused {
                    " Tests / subtasks "
                } else {
                    " Tests / subtasks · focus "
                },
                theme,
            ))
            .highlight_style(theme.selection())
            .highlight_symbol("› "),
        left,
        &mut selection,
    );
    let title = format!(
        " Selected test · [{}]{} ",
        details::TABS[state.tab],
        if state.detail_focused {
            " · focus"
        } else {
            ""
        }
    );
    let Some(test) = report.tests.get(state.test_selected) else {
        paragraph(
            frame,
            right,
            &title,
            vec![safe_line(&report.summary)],
            theme,
        );
        return;
    };
    let header = vec![
        safe_line(format!("{}: {} · {}", test.id, test.display, test.reason)),
        safe_line(format!(
            "Time: {} · Memory: {} · Exit: {}",
            time(&test.run),
            test.run.memory,
            test.run.exit
        )),
        safe_line(format!("First difference: {}", test.diag)),
    ];
    frame.render_widget(block(&title, theme), right);
    frame.render_widget(Paragraph::new(header).style(theme.text()), header_area);
    let Some((key, detail)) = &state.detail else {
        frame.render_widget(Paragraph::new("Loading retained files…"), content);
        return;
    };
    if state.detail_key().as_ref() != Some(key) {
        frame.render_widget(Paragraph::new("Loading retained files…"), content);
        return;
    }
    if state.tab == 0 {
        diff(state, detail, frame, content, theme);
    } else {
        capture(state, &detail.expected, frame, content, theme);
    }
}

fn capture(state: &State, capture: &Capture, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let mut lines = vec![safe_line(capture.notice())];
    lines.extend(
        capture
            .lines
            .iter()
            .enumerate()
            .skip(
                state
                    .detail_scroll
                    .min(capture.lines.len().saturating_sub(1)),
            )
            .take(usize::from(area.height.saturating_sub(1)))
            .map(|(i, bytes)| {
                clipped_line(
                    Line::from(format!(
                        "{:>4} {}",
                        i + 1,
                        details::escape(bytes, state.whitespace)
                    )),
                    state.detail_horizontal,
                    usize::from(area.width),
                    theme,
                )
            }),
    );
    frame.render_widget(Paragraph::new(lines).style(theme.text()), area);
}
/// Clip in terminal cells, preserving token styles and whole graphemes. Reserve
/// a cell at each cut edge so neither truncation nor horizontal position is hidden.
fn clipped_line(line: Line<'_>, offset: usize, width: usize, theme: Theme) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let left = usize::from(offset > 0);
    let right = usize::from(line.width() > offset.saturating_add(width - left));
    let capacity = width.saturating_sub(left + right);
    let end = offset.saturating_add(capacity);
    let mut spans = Vec::new();
    if left > 0 {
        spans.push(Span::styled("…", theme.dim()));
    }
    let mut column: usize = 0;
    let mut used = 0;
    'content: for span in &line.spans {
        for grapheme in span.styled_graphemes(theme.text()) {
            let size = Span::raw(grapheme.symbol).width();
            let next = column.saturating_add(size);
            if column >= end {
                break 'content;
            }
            if next > offset {
                if column < offset || next > end {
                    let count = next.min(end) - column.max(offset);
                    spans.push(Span::raw(" ".repeat(count)));
                    used += count;
                } else {
                    spans.push(Span::styled(grapheme.symbol.to_owned(), grapheme.style));
                    used += size;
                }
            }
            column = next;
        }
    }
    if right > 0 {
        spans.push(Span::raw(" ".repeat(capacity.saturating_sub(used))));
        if left < width {
            spans.push(Span::styled("…", theme.dim()));
        }
    }
    Line::from(spans)
}
fn diff_line(
    number: Option<usize>,
    bytes: &[u8],
    other: &[u8],
    focused: bool,
    state: &State,
    theme: Theme,
    prefix: &str,
) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!(
            "{prefix}{:>4} ",
            number.map(|n| (n + 1).to_string()).unwrap_or_default()
        ),
        if focused { theme.accent() } else { theme.dim() },
    )];
    if focused {
        spans.extend(
            details::tokens(bytes, other, state.whitespace)
                .into_iter()
                .map(|(text, changed)| {
                    Span::styled(
                        text,
                        if changed {
                            theme.selection().add_modifier(Modifier::UNDERLINED)
                        } else {
                            theme.text()
                        },
                    )
                }),
        );
    } else {
        spans.push(Span::raw(details::escape(bytes, state.whitespace)));
    }
    Line::from(spans)
}
fn diff(state: &State, detail: &Detail, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    if area.height == 0 {
        return;
    }
    let notice = format!(
        "Expected: {}  Received: {}",
        detail.expected.notice(),
        detail.received.notice()
    );
    frame.render_widget(
        Paragraph::new(notice).style(theme.dim()),
        Rect::new(area.x, area.y, area.width, 1),
    );
    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    let mut expected = vec![safe_line("Expected answer")];
    let mut received = vec![safe_line("Received stdout")];
    let mut unified = vec![safe_line("− expected / + received")];
    for (i, received_half) in detail
        .display_rows(state.unified)
        .skip(state.detail_scroll)
        .take(usize::from(body.height.saturating_sub(1)))
    {
        let row = &detail.rows[i];
        let a = row
            .expected
            .and_then(|n| detail.expected.lines.get(n))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let b = row
            .received
            .and_then(|n| detail.received.lines.get(n))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let focused = i == detail.focus;
        if state.unified {
            let line = if received_half {
                diff_line(row.received, b, a, focused, state, theme, "+")
            } else {
                diff_line(
                    row.expected,
                    a,
                    b,
                    focused,
                    state,
                    theme,
                    if a == b { " " } else { "−" },
                )
            };
            unified.push(clipped_line(
                line,
                state.detail_horizontal,
                usize::from(body.width),
                theme,
            ));
        } else {
            expected.push(clipped_line(
                diff_line(row.expected, a, b, focused, state, theme, ""),
                state.detail_horizontal,
                usize::from(body.width / 2),
                theme,
            ));
            received.push(clipped_line(
                diff_line(row.received, b, a, focused, state, theme, ""),
                state.detail_horizontal,
                usize::from(body.width - body.width / 2),
                theme,
            ));
        }
    }
    if state.unified {
        frame.render_widget(Paragraph::new(unified).style(theme.text()), body);
    } else {
        let width = body.width / 2;
        frame.render_widget(
            Paragraph::new(expected).style(theme.text()),
            Rect::new(body.x, body.y, width, body.height),
        );
        frame.render_widget(
            Paragraph::new(received).style(theme.text()),
            Rect::new(
                body.x + width,
                body.y,
                body.width.saturating_sub(width),
                body.height,
            ),
        );
    }
}

fn live(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let ratio = if state.live.total == 0 {
        0.0
    } else {
        f64::from(state.live.done) / f64::from(state.live.total)
    };
    frame.render_widget(
        Gauge::default()
            .block(block(" Progress ", theme))
            .gauge_style(theme.accent())
            .ratio(ratio.clamp(0.0, 1.0))
            .label(format!("{} / {}", state.live.done, state.live.total)),
        Rect::new(area.x, area.y, area.width, 3.min(area.height)),
    );
    let remaining = Rect::new(
        area.x,
        area.y + 2,
        area.width,
        area.height.saturating_sub(2),
    );
    let (left, right) = panes(remaining);
    let items = state
        .live
        .rows
        .iter()
        .map(|(id, row)| {
            let evidence = row
                .summary
                .as_ref()
                .map(|r| format!(" · {} {} {}", r.class, bar(r), time(r)))
                .unwrap_or_default();
            ListItem::new(safe_line(format!("{id} · {} {evidence}", row.phase)))
        })
        .collect::<Vec<_>>();
    let mut selection = ListState::default().with_selected(Some(state.test_selected));
    frame.render_stateful_widget(
        List::new(items)
            .block(block(" Runs · execution evidence ", theme))
            .highlight_style(theme.selection()),
        left,
        &mut selection,
    );
    let mut lines = vec![
        safe_line("Verdicts arrive in the final report."),
        safe_line("A successful solution run is checking until a decision arrives."),
        safe_line(
            "The stream has no test-plan event; queued rows are known for explicit --case selections.",
        ),
    ];
    if let Some((id, row)) = state.live.rows.iter().nth(state.test_selected) {
        lines.push(safe_line(format!("Selected: {id} · {}", row.role)));
        if let Some(run) = &row.summary {
            lines.push(safe_line(format!(
                "{} · {} · exit {}",
                run.class,
                time(run),
                run.exit
            )));
        }
    }
    lines.push(safe_line(
        "Retained file details become available with the final report.",
    ));
    paragraph(frame, right, " Live detail ", lines, theme);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        documents,
        state::{Loaded, Msg, update},
    };
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend, style::Color};

    fn press(state: &mut State, code: KeyCode) {
        update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn install_detail(state: &mut State, expected: &[u8], received: &[u8]) {
        let expected = Capture::bytes(expected, 0);
        let received = Capture::bytes(received, 0);
        let rows = details::align(&expected.lines, &received.lines);
        let key = state.detail_key().unwrap();
        update(
            state,
            Msg::DocumentLoaded(Box::new(Loaded::Detail {
                key,
                detail: Box::new(Detail {
                    expected,
                    received,
                    rows,
                    focus: 0,
                }),
            })),
        );
    }
    fn fixture(screen: Screen, no_color: bool) -> State {
        let mut s = State::new(no_color);
        let mut problems =
            documents::listing(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
        problems[0].verdict = "passed".into();
        problems[0].comparison = "source_changed".into();
        update(
            &mut s,
            Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems)))),
        );
        let value = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/batch_scored_report.json"
        ))
        .unwrap();
        let report = documents::Report::parse(&value).unwrap();
        s.problem = Some("local:p".into());
        s.reports.insert("local:p".into(), Box::new(report));
        s.notes
            .insert("local:p".into(), "Remember the invariant".into());
        s.screen = screen;
        if screen == Screen::Live {
            s.active = true;
            for b in [
                include_bytes!("../report/wire/fixtures/header.json").as_slice(),
                include_bytes!("../report/wire/fixtures/run_started.json").as_slice(),
                include_bytes!("../report/wire/fixtures/run_finished.json").as_slice(),
            ] {
                update(
                    &mut s,
                    Msg::Runner(crate::ui::runner::RunnerEvent::Line(b.to_vec())),
                );
            }
        }
        s
    }

    #[test]
    fn pages_use_the_rendered_height_and_cover_every_display_line() {
        for (width, height, visible) in [(80, 24, 5), (120, 40, 30), (80, 32, 9)] {
            for unified in [false, true] {
                let mut state = fixture(Screen::Problem, false);
                state.unified = unified;
                let mut expected = String::new();
                let mut received = String::new();
                let mut display = Vec::new();
                for i in 0..45 {
                    // Mix equal rows with substitutions; unified pages can end
                    // between the expected and received halves of a row.
                    expected.push_str(&format!("a{i:02}\n"));
                    received.push_str(&format!("{}{i:02}\n", if i % 3 == 0 { 'a' } else { 'b' }));
                    display.push((i, false));
                    if unified && i % 3 != 0 {
                        display.push((i, true));
                    }
                }
                install_detail(&mut state, expected.as_bytes(), received.as_bytes());
                assert_eq!(state.current_detail().unwrap().rows.len(), 45);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                let (_, right) = panes(Rect::new(0, 1, width, height - 3));
                let (_, content) = detail_areas(right);
                let mut covered = 0;
                loop {
                    terminal.draw(|f| view(&mut state, f)).unwrap();
                    assert_eq!(state.detail_height, visible);
                    let start = state.detail_scroll;
                    assert_eq!(start, covered);
                    let shown: Vec<_> = terminal
                        .backend()
                        .buffer()
                        .content
                        .chunks(usize::from(width))
                        .skip(usize::from(content.y + 2))
                        .take(visible)
                        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                        .collect();
                    for ((i, received_half), text) in display.iter().skip(start).zip(&shown) {
                        let a = format!("a{i:02}");
                        let b = format!("{}{i:02}", if i % 3 == 0 { 'a' } else { 'b' });
                        if unified {
                            assert!(
                                text.contains(if *received_half {
                                    b.as_str()
                                } else {
                                    a.as_str()
                                }),
                                "{text}"
                            );
                        } else {
                            assert!(text.contains(&a) && text.contains(&b), "{text}");
                        }
                    }
                    covered += visible.min(display.len() - start);
                    if covered == display.len() {
                        break;
                    }
                    press(&mut state, KeyCode::PageDown);
                    assert_eq!(state.detail_scroll - start, visible);
                }
                let last_start = state.detail_scroll;
                press(&mut state, KeyCode::PageUp);
                assert_eq!(state.detail_scroll, last_start.saturating_sub(visible));
                state.detail_scroll = 0;
                press(&mut state, KeyCode::PageUp);
                assert_eq!(state.detail_scroll, 0);
            }
        }
    }

    #[test]
    fn focus_controls_line_scrolling_and_capture_pages_use_their_height() {
        let mut state = fixture(Screen::Problem, false);
        let report = state.reports.get_mut("local:p").unwrap();
        let mut second = report.tests[0].clone();
        second.id = "second".into();
        report.tests.push(second);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for tab in 0..4 {
            state.tab = tab;
            state.test_selected = 0;
            install_detail(&mut state, &b"line\n".repeat(20), &b"line\n".repeat(20));
            terminal.draw(|f| view(&mut state, f)).unwrap();
            assert_eq!(state.detail_height, if tab == 0 { 5 } else { 6 });
            assert!(!state.detail_focused);
            press(&mut state, KeyCode::Tab);
            assert!(state.detail_focused);
            assert_eq!(state.tab, tab);
            for key in [KeyCode::Char('j'), KeyCode::Down] {
                press(&mut state, key);
            }
            assert_eq!(state.detail_scroll, 2);
            assert_eq!(state.test_selected, 0);
            for key in [KeyCode::Char('k'), KeyCode::Up] {
                press(&mut state, key);
            }
            assert_eq!(state.detail_scroll, 0);
            press(&mut state, KeyCode::PageDown);
            assert_eq!(state.detail_scroll, state.detail_height);
            press(&mut state, KeyCode::BackTab);
            assert!(!state.detail_focused);
            press(&mut state, KeyCode::Down);
            assert_eq!(state.test_selected, 1);
        }
    }

    #[test]
    fn diagnostic_beyond_the_width_reveals_the_changed_token_at_eighty_columns() {
        for unified in [false, true] {
            let mut state = fixture(Screen::Problem, false);
            state.unified = unified;
            let test = &mut state.reports.get_mut("local:p").unwrap().tests[0];
            test.first_difference = serde_json::json!({"kind":"token_mismatch", "index":"51", "a":{"line":"1", "offset":"100", "col":"101", "excerpt":"EXPECTED", "truncated":false}, "o":{"line":"1", "offset":"100", "col":"101", "excerpt":"RECEIVED", "truncated":false}});
            let expected = format!("{}EXPECTED {}", "x ".repeat(50), "tail ".repeat(30));
            let received = format!("{}RECEIVED {}", "x ".repeat(50), "tail ".repeat(30));
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|f| view(&mut state, f)).unwrap();
            install_detail(&mut state, expected.as_bytes(), received.as_bytes());
            terminal.draw(|f| view(&mut state, f)).unwrap();
            assert!(state.detail_horizontal > state.detail_width);
            let (_, right) = panes(Rect::new(0, 1, 80, 21));
            let (_, content) = detail_areas(right);
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .chunks(80)
                .skip(usize::from(content.y + 2))
                .take(state.detail_height)
                .flat_map(|row| row.iter().map(|cell| cell.symbol()))
                .collect();
            assert!(
                text.contains("EXPECTED") && text.contains("RECEIVED"),
                "{text}"
            );
            assert!(text.contains('…'));
            assert!(terminal.backend().buffer().content.iter().any(|cell| {
                cell.symbol() == "R" && cell.style().add_modifier.contains(Modifier::UNDERLINED)
            }));
            press(&mut state, KeyCode::Tab);
            let offset = state.detail_horizontal;
            for key in [KeyCode::Char('l'), KeyCode::Right] {
                press(&mut state, key);
            }
            assert_eq!(state.detail_horizontal, offset + 2);
            for key in [KeyCode::Char('h'), KeyCode::Left] {
                press(&mut state, key);
            }
            assert_eq!(state.detail_horizontal, offset);
            press(&mut state, KeyCode::Char('0'));
            assert_eq!(state.detail_horizontal, 0);
        }
    }

    #[test]
    fn clipping_marks_both_edges_and_preserves_wide_and_combining_graphemes() {
        let theme = Theme { no_color: false };
        let text = |line: Line<'_>| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        assert_eq!(
            text(clipped_line(Line::from("abcdefghijk"), 0, 7, theme)),
            "abcdef…"
        );
        assert_eq!(
            text(clipped_line(Line::from("abcdefghijk"), 2, 7, theme)),
            "…cdefg…"
        );
        assert_eq!(
            text(clipped_line(Line::from("abcdefghijk"), 8, 7, theme)),
            "…ijk"
        );
        assert_eq!(
            text(clipped_line(Line::from("a界e\u{301}z"), 2, 5, theme)),
            "… e\u{301}z"
        );
        assert_eq!(clipped_line(Line::from("abc"), 1, 1, theme).width(), 1);
        assert_eq!(clipped_line(Line::from("abc"), 0, 0, theme).width(), 0);
    }

    #[test]
    fn editor_preparation_is_visible_in_the_footer() {
        let mut state = fixture(Screen::Problem, false);
        press(&mut state, KeyCode::Char('e'));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| view(&mut state, f)).unwrap();
        let footer: String = terminal
            .backend()
            .buffer()
            .content
            .chunks(80)
            .nth(22)
            .unwrap()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(footer.contains("opening editor…"), "{footer}");
    }
    #[test]
    fn all_detail_panes_fit_both_sizes_and_render_escaped_content() {
        for (width, height) in [(80, 24), (120, 40)] {
            for tab in 0..4 {
                for unified in [false, true] {
                    let mut state = fixture(Screen::Problem, false);
                    state.tab = tab;
                    state.unified = unified;
                    state.whitespace = true;
                    let expected = Capture::bytes(b"equal\nanswer 123\x1b\xff\n", 19);
                    let received = Capture::bytes(b"equal\nanswer 124\n", 0);
                    let rows = details::align(&expected.lines, &received.lines);
                    let mut detail = Detail {
                        expected,
                        received,
                        rows,
                        focus: 1,
                    };
                    if tab != 0 {
                        detail.expected = Capture::bytes(
                            match tab {
                                1 => b"input\x00\xff",
                                2 => b"stderr\x1b",
                                _ => b"judge message\nstderr diagnostic",
                            },
                            0,
                        );
                    }
                    state.detail = Some((state.detail_key().unwrap(), Box::new(detail)));
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| view(&mut state, f)).unwrap();
                    let buffer = terminal.backend().buffer();
                    assert_eq!(
                        buffer.content.len(),
                        usize::from(width) * usize::from(height)
                    );
                    let mut text = String::new();
                    for row in buffer.content.chunks(usize::from(width)) {
                        let line: String = row.iter().map(|c| c.symbol()).collect();
                        assert!(line.chars().count() <= usize::from(width));
                        assert!(!line.chars().any(char::is_control));
                        text.push_str(&line);
                        text.push('\n');
                    }
                    assert!(
                        text.contains(&format!("[{}]", details::TABS[tab])),
                        "{text}"
                    );
                    for expected in match tab {
                        0 => vec!["Expected", "Received", "19 more bytes", "answer·123\\x1B"],
                        1 => vec!["input\\x00\\xFF"],
                        2 => vec!["stderr\\x1B"],
                        _ => vec!["judge·message", "stderr·diagnostic"],
                    } {
                        assert!(text.contains(expected), "missing {expected}: {text}");
                    }
                    if tab == 0 {
                        assert!(buffer.content.iter().any(|cell| {
                            cell.style().add_modifier.contains(Modifier::REVERSED)
                                && cell.style().add_modifier.contains(Modifier::UNDERLINED)
                        }));
                    }
                }
            }
        }
    }

    #[test]
    fn missing_files_and_last_stderr_and_submission_are_visible() {
        for (width, height) in [(80, 24), (120, 40)] {
            let mut state = fixture(Screen::Problem, true);
            state.tab = 2;
            state.detail = Some((state.detail_key().unwrap(), Box::default()));
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| view(&mut state, f)).unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("not retained"));
            state.logs = true;
            state.stderr.push_back("job stderr\x1b".into());
            terminal.draw(|f| view(&mut state, f)).unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("Last job stderr"));
            assert!(text.contains("job stderr\\u{1b}"));
            state.submission = Some("Version: v1\nmain.cpp\nClipboard: copied".into());
            terminal.draw(|f| view(&mut state, f)).unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("Version: v1"));
            assert!(text.contains("Clipboard: copied"));
        }
    }

    #[test]
    fn fixture_screens_fit_small_and_large_terminals_and_monochrome_has_no_colors() {
        for (width, height) in [(80, 24), (120, 40)] {
            for screen in [Screen::Workspace, Screen::Problem, Screen::Live] {
                for no_color in [false, true] {
                    let mut s = fixture(screen, no_color);
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| view(&mut s, f)).unwrap();
                    let buffer = terminal.backend().buffer();
                    assert_eq!(
                        buffer.content.len(),
                        usize::from(width) * usize::from(height)
                    );
                    let mut text = String::new();
                    for row in buffer.content.chunks(usize::from(width)) {
                        let line: String = row.iter().map(|c| c.symbol()).collect();
                        assert!(
                            line.chars().count() <= usize::from(width),
                            "line overflow: {line}"
                        );
                        text.push_str(&line);
                        text.push('\n');
                    }
                    for expected in match screen {
                        Screen::Workspace => {
                            ["Workspace", "Preview", "local:p", "Remember the invariant"]
                        }
                        Screen::Problem => ["Problem", "SCORE", "12.5/100", "Selected test"],
                        Screen::Live => ["Live job", "Progress", "checking", "exited_zero"],
                    } {
                        assert!(text.contains(expected), "missing {expected}: {text}");
                    }
                    if no_color {
                        for cell in &buffer.content {
                            assert_eq!(cell.fg, Color::Reset);
                            assert_eq!(cell.bg, Color::Reset);
                            assert_eq!(cell.style().underline_color, Some(Color::Reset));
                        }
                    }
                }
            }
        }
    }
}
