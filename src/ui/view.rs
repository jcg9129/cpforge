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

pub fn view(state: &State, frame: &mut Frame<'_>) {
    let area = frame.area();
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
    let mut note = doc::clean(&state.note);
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
        let h = area.height.min(23).saturating_sub(2);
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
                safe_line("Tab         Diff / Input / Stderr / Checker"),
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
        Screen::Problem => {
            " Enter test · t/T all/failed · R rerun · e edit · s submit · Tab panes · ? keys"
        }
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
fn problem(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let (left, right) = panes(area);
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
            .block(block(" Tests / subtasks ", theme))
            .highlight_style(theme.selection())
            .highlight_symbol("› "),
        left,
        &mut selection,
    );
    let title = format!(" Selected test · [{}] · Tab ", details::TABS[state.tab]);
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
    let inner = Rect::new(
        right.x + 1,
        right.y + 1,
        right.width.saturating_sub(2),
        right.height.saturating_sub(2),
    );
    let header_height = 3.min(inner.height);
    frame.render_widget(
        Paragraph::new(header).style(theme.text()),
        Rect::new(inner.x, inner.y, inner.width, header_height),
    );
    let content = Rect::new(
        inner.x,
        inner.y + header_height,
        inner.width,
        inner.height.saturating_sub(header_height),
    );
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
                Line::from(format!(
                    "{:>4} {}",
                    i + 1,
                    details::escape(bytes, state.whitespace)
                ))
            }),
    );
    frame.render_widget(Paragraph::new(lines).style(theme.text()), area);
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
    let scroll = state.detail_scroll.min(detail.rows.len().saturating_sub(1));
    for (i, row) in detail
        .rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(usize::from(body.height))
    {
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
        expected.push(diff_line(row.expected, a, b, focused, state, theme, ""));
        received.push(diff_line(row.received, b, a, focused, state, theme, ""));
        if row.expected.is_some() {
            unified.push(diff_line(
                row.expected,
                a,
                b,
                focused,
                state,
                theme,
                if a == b { " " } else { "−" },
            ));
        }
        if a != b && row.received.is_some() {
            unified.push(diff_line(row.received, b, a, focused, state, theme, "+"));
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
    use ratatui::{Terminal, backend::TestBackend, style::Color};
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
                    terminal.draw(|f| view(&state, f)).unwrap();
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
            terminal.draw(|f| view(&state, f)).unwrap();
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
            terminal.draw(|f| view(&state, f)).unwrap();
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
            terminal.draw(|f| view(&state, f)).unwrap();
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
                    let s = fixture(screen, no_color);
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| view(&s, f)).unwrap();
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
