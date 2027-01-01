//! Render-only views. At narrow widths the preview/detail pane stacks below.
use super::{
    details::{self, Capture, Detail},
    documents as doc, format as fmt,
    mouse::{self, Target},
    state::{Screen, State, WorkspaceRow},
    theme::Theme,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    symbols::merge::MergeStrategy,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};

fn block(title: &str, theme: Theme) -> Block<'_> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_set(theme.rounded_borders())
        .border_style(theme.border())
        .title_style(theme.accent())
        .merge_borders(MergeStrategy::Fuzzy)
}
fn panes(area: Rect) -> (Rect, Rect) {
    if area.width >= 100 {
        let left = (u32::from(area.width) * 2 / 5) as u16;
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
// Repaint the shared edge in the focused pane's accent. Rounded corner
// merges also need explicit junctions when the two panes share a row.
fn join_panes(frame: &mut Frame<'_>, left: Rect, right: Rect, theme: Theme) {
    if left.y == right.y && left.height >= 2 {
        let mut lines = vec![Line::from(theme.glyphs().top)];
        lines.extend(
            (0..left.height.saturating_sub(2)).map(|_| Line::from(theme.glyphs().vertical)),
        );
        lines.push(Line::from(theme.glyphs().bottom));
        frame.render_widget(
            Paragraph::new(lines).style(theme.accent()),
            Rect::new(right.x, right.y, 1, left.height),
        );
    } else if right.width >= 2 {
        frame.render_widget(
            Block::default().style(theme.accent()),
            Rect::new(right.x, right.y, right.width, 1),
        );
        frame.render_widget(
            Paragraph::new(theme.glyphs().left).style(theme.accent()),
            Rect::new(right.x, right.y, 1, 1),
        );
        frame.render_widget(
            Paragraph::new(theme.glyphs().right).style(theme.accent()),
            Rect::new(right.right() - 1, right.y, 1, 1),
        );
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
fn chip(verdict: &str, theme: Theme) -> Span<'static> {
    Span::styled(theme.chip(verdict), theme.verdict(verdict))
}
fn time_bar(wall: Option<u64>, limit: Option<u64>, theme: Theme) -> Span<'static> {
    Span::styled(fmt::bar(wall, limit, !theme.ascii), theme.bar(wall, limit))
}
fn wide_panes(area: Rect) -> (Rect, Rect) {
    if area.width < 100 {
        return panes(area);
    }
    let width = (u32::from(area.width) * 3 / 5) as u16;
    (
        Rect::new(area.x, area.y, width, area.height),
        Rect::new(
            area.x + width - 1,
            area.y,
            area.width - width + 1,
            area.height,
        ),
    )
}
pub(super) fn themed_panes(area: Rect, theme: Theme, wide: bool) -> (Rect, Rect) {
    if area.width >= 100
        && let Some(percent) = theme.split
    {
        let width = (u32::from(area.width) * u32::from(percent.clamp(25, 75)) / 100) as u16;
        (
            Rect::new(area.x, area.y, width, area.height),
            Rect::new(
                area.x + width - 1,
                area.y,
                area.width - width + 1,
                area.height,
            ),
        )
    } else if wide {
        wide_panes(area)
    } else {
        panes(area)
    }
}
fn header(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let problem = match state.screen {
        Screen::Workspace => None,
        Screen::History | Screen::Comparison | Screen::PaletteResult => None,
        Screen::Guided => None,
        Screen::Problem | Screen::Stress | Screen::Transcript => state
            .problems
            .iter()
            .find(|p| Some(&p.id) == state.problem.as_ref()),
        Screen::Live => state.problems.iter().find(|p| p.id == state.live.problem),
    };
    let subject = if state.screen == Screen::Workspace {
        std::env::current_dir()
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "workspace".into())
    } else {
        problem
            .map(|p| fmt::name(&p.name))
            .unwrap_or_else(|| fmt::name(state.problem.as_deref().unwrap_or(&state.live.problem)))
    };
    let separator = if state.ascii { " | " } else { " · " };
    let selection = state.workspace_selection.as_deref().map(fmt::name);
    let subject = if state.screen == Screen::Problem {
        if state.workspace_selection == state.problem && selection.is_some() {
            format!("{subject} {}", if state.ascii { "[*]" } else { "◆" })
        } else {
            format!(
                "Viewing {subject}{separator}Selection {}",
                selection.as_deref().unwrap_or("none")
            )
        }
    } else if state.screen == Screen::Workspace {
        format!(
            "{subject}{separator}Selection {}",
            selection.as_deref().unwrap_or("none")
        )
    } else {
        subject
    };
    let context = if state.screen == Screen::Workspace {
        "workspace"
    } else if state.screen == Screen::Live {
        "cpf test"
    } else {
        problem.map(|p| p.site.as_str()).unwrap_or("")
    };
    let (status, style) = if let Some(status) = super::watch::status(state) {
        (status, theme.warning())
    } else if state.screen == Screen::Problem && state.history.shown.is_some() {
        ("historical job | read-only".into(), theme.warning())
    } else if state.filtering || !state.filter.is_empty() {
        let line = match state.filter_error() {
            Some(error) => format!("/ {}  {error}", doc::clean(&state.filter)),
            None => format!("/ {}", doc::clean(&state.filter)),
        };
        (line, theme.accent())
    } else if state.active {
        ("running".into(), theme.running())
    } else if problem.is_some_and(|p| p.edited()) {
        (
            format!("{} edited since last run", theme.glyphs().edited),
            theme.warning(),
        )
    } else if state.screen == Screen::Workspace {
        (
            format!(
                "{} shown",
                state
                    .rows()
                    .iter()
                    .filter(|r| matches!(r, WorkspaceRow::Problem(_)))
                    .count()
            ),
            theme.dim(),
        )
    } else {
        (String::new(), theme.dim())
    };
    let job = if state.screen == Screen::Live {
        state.live.job.as_str()
    } else {
        state.report().map(|r| r.job.as_str()).unwrap_or("")
    };
    let mut right = vec![Span::styled(status, style)];
    if matches!(
        state.screen,
        Screen::Problem | Screen::Stress | Screen::Transcript
    ) && state
        .report()
        .is_some_and(|r| r.summary.contains("[debug]"))
    {
        right.push(Span::styled(" [debug]", theme.accent()));
    }
    if !job.is_empty() && area.width >= 100 {
        right.push(Span::styled(
            format!("  job {}", fmt::short_id(job)),
            theme.dim(),
        ));
    }
    let right = Line::from(right);
    let right_width = (right.width() as u16).min(area.width / 2);
    let left_width = area.width.saturating_sub(right_width + 1);
    let left = Line::from(vec![
        Span::styled(" cpf ", theme.brand()),
        Span::raw(" "),
        Span::styled(
            doc::clean(&subject),
            theme.text().add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {context}"), theme.dim()),
    ]);
    frame.render_widget(
        Paragraph::new(clipped_line(left, 0, usize::from(left_width), theme)),
        Rect::new(area.x, area.y, left_width, 1),
    );
    frame.render_widget(
        Paragraph::new(right),
        Rect::new(area.right() - right_width, area.y, right_width, 1),
    );
}
fn keys(screen: Screen) -> Vec<(String, &'static str)> {
    super::keys::entries(screen)
        .into_iter()
        .map(|(key, label, _)| (key, label))
        .collect()
}
fn footer_binding(spans: &mut Vec<Span<'static>>, key: &str, label: &str, theme: Theme) {
    spans.push(Span::styled(
        format!(" {key} "),
        theme.text().add_modifier(Modifier::REVERSED),
    ));
    spans.push(Span::styled(format!(" {label}  "), theme.dim()));
}
fn footer(screen: Screen, width: u16, theme: Theme) -> Line<'static> {
    let entries = keys(screen);
    let hint = entries.iter().find(|(_, label)| *label == "keys").cloned();
    let reserved = hint.as_ref().map_or(0, |(key, label)| {
        Span::raw(key.as_str()).width() + label.len() + 5
    });
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    // Several rows can bind one key on a screen (the problem page and its
    // submission page both use `v web`); the footer names each pair once.
    let mut shown = std::collections::HashSet::new();
    for (key, label) in entries.into_iter().filter(|(_, label)| *label != "keys") {
        if !shown.insert((key.clone(), label)) {
            continue;
        }
        let size = Span::raw(key.as_str()).width() + label.len() + 5;
        if used + size + reserved > usize::from(width) {
            break;
        }
        footer_binding(&mut spans, &key, label, theme);
        used += size;
    }
    if used + reserved <= usize::from(width)
        && let Some((key, label)) = hint
    {
        footer_binding(&mut spans, &key, label, theme);
    }
    Line::from(spans)
}
fn effective_footer(state: &State, width: u16, theme: Theme) -> Line<'static> {
    if let Some(hint) = state.bindings.hint() {
        return Line::styled(hint, theme.dim());
    }
    if state.bindings.user.bindings.is_empty() && state.bindings.mode.is_none() {
        return footer(state.screen, width, theme);
    }
    let mut spans = Vec::new();
    let mut used = 0;
    if let Some(mode) = &state.bindings.mode {
        let text = format!(" mode {mode} (esc leaves) ");
        used += text.len();
        spans.push(Span::styled(text, theme.dim()));
    }
    let mut shown = std::collections::HashSet::new();
    for (key, label, _) in super::keys::entries_for(state) {
        if !shown.insert((key.clone(), label.clone())) {
            continue;
        }
        let size = Span::raw(key.as_str()).width() + label.len() + 5;
        if used + size > usize::from(width) {
            break;
        }
        footer_binding(&mut spans, &key, &label, theme);
        used += size;
    }
    Line::from(spans)
}
fn help(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let entries: Vec<_> = super::keys::entries_for(state)
        .into_iter()
        .map(|(key, _, description)| (key, description))
        .collect();
    let key_width = entries
        .iter()
        .map(|(k, _)| Span::raw(k.as_str()).width())
        .max()
        .unwrap_or(0);
    let content_width = entries.iter().map(|(_, v)| v.len()).max().unwrap_or(0) + key_width + 5;
    let w = area.width.min(content_width as u16 + 2);
    let h = area.height.min(entries.len() as u16 + 2);
    let popup = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);
    state.mouse.hits.scroll(
        popup,
        Target::Help,
        entries
            .len()
            .saturating_sub(usize::from(h.saturating_sub(2))),
    );
    let start = state.mouse.help_scroll.min(
        entries
            .len()
            .saturating_sub(usize::from(h.saturating_sub(2))),
    );
    let lines = entries
        .into_iter()
        .skip(start)
        .map(|(k, v)| {
            Line::from(vec![
                Span::styled(
                    format!(
                        " {k}{}  ",
                        " ".repeat(key_width.saturating_sub(Span::raw(k.as_str()).width()))
                    ),
                    theme.accent(),
                ),
                Span::styled(v, theme.dim()),
            ])
        })
        .collect();
    paragraph(
        frame,
        popup,
        &super::keys::help_title_for(state),
        lines,
        theme,
    );
}

pub fn view(state: &mut State, frame: &mut Frame<'_>) {
    let area = frame.area();
    view_in(state, frame, area);
}

pub(super) fn view_in(state: &mut State, frame: &mut Frame<'_>, area: Rect) {
    state.size = (area.width, area.height);
    if state.screen != Screen::Problem || area.width < 20 || area.height < 8 {
        state.record_detail_viewport(0, 0);
    }
    state.mouse.begin(state.screen);
    state.links.detect(frame.buffer_mut(), std::iter::empty());
    let theme = Theme {
        ascii: state.ascii,
        truecolor: state.truecolor,
        split: state.mouse.percent,
        no_color: state.no_color,
        ..state.theme
    };
    frame.render_widget(Block::default().style(theme.text()), area);
    if area.width < 20 || area.height < 8 {
        frame.render_widget(
            Paragraph::new("Resize terminal | q quit").style(theme.accent()),
            area,
        );
        return;
    }
    header(
        state,
        frame,
        Rect::new(area.x, area.y, area.width, 1),
        theme,
    );
    let url = (state.screen == Screen::Problem && state.submission.is_none())
        .then(|| super::browser::problem(state).and_then(|p| p.url.as_deref()))
        .flatten();
    let url_height = u16::from(url.is_some());
    if let Some(url) = url {
        frame.render_widget(
            Paragraph::new(safe_line(url)).style(theme.dim()),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }
    let body = Rect::new(
        area.x,
        area.y + 1 + url_height,
        area.width,
        area.height.saturating_sub(3 + url_height),
    );
    let body = super::watch::view(state, frame, body, theme);
    match state.screen {
        Screen::Guided => super::flows::view(state, frame, body, theme),
        Screen::History => super::history::view(
            &state.history,
            &state.problems,
            frame,
            body,
            theme,
            &state.mouse.hits,
        ),
        Screen::Comparison => {
            if let Some(pair) = &state.history.compared {
                super::compare::view(
                    &pair.comparison,
                    &state.problems,
                    frame,
                    body,
                    theme,
                    &state.mouse.hits,
                );
            }
        }
        Screen::PaletteResult => {
            super::palette::result_view(&state.palette, frame, body, theme, &state.mouse.hits)
        }
        Screen::Workspace => workspace(state, frame, body, theme),
        Screen::Problem => problem(state, frame, body, theme),
        Screen::Live => live(state, frame, body, theme),
        Screen::Stress => {
            super::stress::render(&state.stress, frame, body, theme, &state.mouse.hits)
        }
        Screen::Transcript => super::transcript_view::view(state, frame, body, theme),
    }
    let pane_area = if state.screen == Screen::Live {
        Rect::new(
            body.x,
            body.y + 1,
            body.width,
            body.height.saturating_sub(1),
        )
    } else {
        body
    };
    let (left, right) = if state.screen == Screen::Problem {
        themed_panes(pane_area, theme, false)
    } else {
        themed_panes(pane_area, theme, true)
    };
    if matches!(
        state.screen,
        Screen::Workspace | Screen::Problem | Screen::Live
    ) && !(state.screen == Screen::Workspace && body.width < 100)
    {
        state.mouse.panes(pane_area, left, right);
        join_panes(frame, left, right, theme);
    }
    if state.screen == Screen::Problem && state.report().is_some() {
        let mut x = right.x + 9;
        for index in 0..super::transcript_state::tab_count(state) {
            let name = if index == 4 {
                "Transcript"
            } else {
                details::TABS[index]
            };
            let label = if index == state.tab {
                format!("[{name}]")
            } else {
                format!(" {name} ")
            };
            let width = (label.len() as u16).min(right.right().saturating_sub(1).saturating_sub(x));
            frame.render_widget(
                Paragraph::new(label).style(if index == state.tab {
                    theme.accent()
                } else {
                    theme.dim()
                }),
                Rect::new(x, right.y, width, 1),
            );
            x += width;
        }
    }
    if state.screen == Screen::Stress && state.stress.form.is_none() {
        let (left, right) = themed_panes(body, theme, false);
        state.mouse.panes(body, left, right);
    }
    let mut note = if let Some(error) = super::watch::error(state) {
        error.into()
    } else if state.editor_pending {
        "opening editor...".into()
    } else {
        let mut note = state.note.clone();
        for report in state.reports.values() {
            if !report.job.is_empty() {
                note = note.replace(&report.job, &fmt::short_id(&report.job));
            }
        }
        if !state.live.job.is_empty() {
            note = note.replace(&state.live.job, &fmt::short_id(&state.live.job));
        }
        doc::clean(&note)
    };
    if state.live.reader.newer && !note.contains("newer") {
        note.push_str(" | update cpf to view this run");
    }
    if state.live.reader.gaps > 0 {
        note.push_str(&format!(" | {} updates missed", state.live.reader.gaps));
    }
    if state.live.reader.dropped > 0 {
        note.push_str(&format!(" | {} updates dropped", state.live.reader.dropped));
    }
    if !state.active && !state.live.job.is_empty() && state.live.reader.cut() {
        note.push_str(" | connection ended");
    }
    frame.render_widget(
        Paragraph::new(note).style(theme.dim()),
        Rect::new(area.x, area.bottom() - 2, area.width, 1),
    );
    frame.render_widget(
        Paragraph::new(effective_footer(state, area.width, theme)),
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
        let visible = usize::from(height.saturating_sub(2));
        let limit = state.stderr.len().saturating_sub(visible);
        state.mouse.hits.scroll(logs, Target::Logs, limit);
        let start = limit.saturating_sub(state.mouse.logs_scroll.min(limit));
        let lines = state
            .stderr
            .iter()
            .skip(start)
            .take(visible)
            .map(safe_line)
            .collect();
        paragraph(frame, logs, " Last job stderr | L close ", lines, theme);
    }
    if let Some(submission) = &state.submission {
        frame.render_widget(Clear, body);
        let lines = submission
            .lines()
            .flat_map(|line| {
                let line = doc::clean(line);
                if submission
                    .url
                    .as_deref()
                    .is_some_and(|url| doc::clean(url) == line)
                {
                    vec![line]
                } else {
                    super::forms::lines(&line, body.width.saturating_sub(2))
                }
            })
            .collect::<Vec<_>>();
        let limit = lines
            .len()
            .saturating_sub(usize::from(body.height.saturating_sub(2)));
        state.mouse.hits.scroll(body, Target::Submission, limit);
        paragraph(
            frame,
            body,
            " Source-copy submission | Esc close ",
            lines
                .into_iter()
                .skip(state.mouse.submission_scroll.min(limit))
                .map(Line::from)
                .collect(),
            theme,
        );
    }
    if state.help {
        help(state, frame, area, theme);
    }
    super::palette::overlay(
        state,
        frame,
        area,
        theme,
        &state.mouse.hits,
        Some(&state.bindings),
    );
    let url = if let Some(submission) = &state.submission {
        submission.url.as_deref()
    } else if super::browser::stage_result(state) {
        state.flows.submit_url.as_deref()
    } else {
        super::browser::problem(state).and_then(|p| p.url.as_deref())
    };
    state.links.detect(frame.buffer_mut(), url);
}
fn workspace(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let (mut left, mut right) = themed_panes(area, theme, true);
    let compact = area.width < 100;
    if compact {
        let tabs = [("Problems", 0), ("Preview", 1)];
        let mut x = area.x;
        for (label, index) in tabs {
            let rect = Rect::new(x, area.y, label.len() as u16 + 4, 1);
            frame.render_widget(
                Paragraph::new(format!("[{label}] ")).style(
                    if state.mouse.preview == (index == 1) {
                        theme.accent()
                    } else {
                        theme.dim()
                    },
                ),
                rect,
            );
            state.mouse.hits.add(rect, Target::PreviewTab, Some(index));
            x += rect.width;
        }
        let content = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );
        left = content;
        right = content;
    }
    let rows = state.rows();
    let name_width = usize::from(left.width.saturating_sub(39)).clamp(12, 28);
    let items = rows
        .iter()
        .map(|row| match row {
            WorkspaceRow::Contest(name) => {
                let members: Vec<_> = state
                    .problems
                    .iter()
                    .filter(|p| {
                        state
                            .contest_members
                            .as_ref()
                            .is_none_or(|members| members.contains(&p.id))
                    })
                    .filter(|p| {
                        if name == super::state::UNGROUPED {
                            p.contests.is_empty()
                        } else {
                            p.contests.contains(name)
                        }
                    })
                    .collect();
                let solved = members.iter().filter(|p| p.workflow == "solved").count();
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!(
                            "{} {}",
                            if state.collapsed.contains(name) {
                                theme.glyphs().folded
                            } else {
                                theme.glyphs().expanded
                            },
                            doc::clean(name)
                        ),
                        theme.accent(),
                    ),
                    Span::styled(
                        format!("  {} problems | {solved} solved", members.len()),
                        theme.dim(),
                    ),
                ]))
            }
            WorkspaceRow::Problem(i) => {
                let p = &state.problems[*i];
                let label = if p.fetch.as_deref() == Some("not_fetched") {
                    format!("{} (not fetched)", p.name)
                } else {
                    p.name.clone()
                };
                let label = if state.workspace_selection.as_deref() == Some(&p.id) {
                    format!(
                        "{} {}",
                        if state.ascii { "*" } else { "◆" },
                        fmt::name(&label)
                    )
                } else {
                    format!("  {}", fmt::name(&label))
                };
                let name = clipped_line(Line::from(label), 0, name_width, theme);
                let padding = name_width.saturating_sub(name.width());
                let mut spans = vec![chip(&p.verdict, theme), Span::raw(" ")];
                spans.extend(name.spans);
                spans.extend([
                    Span::raw(" ".repeat(padding + 1)),
                    Span::styled(format!("{:<8} ", doc::clean(&p.site)), theme.dim()),
                    Span::styled(
                        format!("{:<7} ", fmt::human(&p.workflow)),
                        theme.workflow(&p.workflow),
                    ),
                    Span::styled(doc::clean(&p.tags.join(" ")), theme.dim()),
                    Span::styled(
                        if p.edited() {
                            format!("  {}", theme.glyphs().edited)
                        } else {
                            String::new()
                        },
                        theme.warning(),
                    ),
                ]);
                ListItem::new(Line::from(spans))
            }
        })
        .enumerate()
        .map(|(i, item)| {
            if i == state.selected {
                item.style(theme.selection())
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    let mut selection = ListState::default().with_selected(Some(state.selected));
    if !compact || !state.mouse.preview {
        state.mouse.hits.add(left, Target::Workspace, None);
        frame.render_stateful_widget(
            List::new(items)
                .block(block(" Problems ", theme).border_style(
                    if state.mouse.focus == Some(Target::Preview) {
                        theme.border()
                    } else {
                        theme.accent()
                    },
                ))
                .highlight_symbol(""),
            left,
            &mut selection,
        );
        state.mouse.hits.rows(
            mouse::inner(left),
            Target::Workspace,
            selection.offset()..rows.len(),
        );
    }
    if compact && !state.mouse.preview {
        return;
    }
    let mut lines = Vec::new();
    if let Some(p) = state.selected_problem() {
        lines.push(Line::from(Span::styled(
            fmt::name(&p.name),
            theme.text().add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(doc::clean(&p.id), theme.dim())));
        if let Some(url) = &p.url {
            lines.push(safe_line(url));
        }
        if let Some(report) = state.reports.get(&p.id) {
            let limit = report.tests.iter().find_map(|t| t.run.limit_us);
            let memory = report.tests.iter().find_map(|t| t.run.memory_limit);
            lines.push(safe_line(format!(
                "limits {} | {}",
                fmt::time_limit(limit),
                fmt::memory_limit(memory)
            )));
            let samples = report
                .tests
                .iter()
                .filter(|t| t.id.starts_with("sample"))
                .count();
            lines.push(safe_line(format!(
                "tests {} | {samples} samples",
                report.tests.len()
            )));
        } else {
            lines.push(Line::from(Span::styled("limits -", theme.dim())));
            lines.push(Line::from(Span::styled("tests -", theme.dim())));
        }
        if !p.verdict.is_empty() {
            lines.push(Line::from(vec![
                Span::raw("last run "),
                chip(&p.verdict, theme),
                Span::styled(
                    format!(
                        " | {}",
                        fmt::relative(&p.finished, jiff::Timestamp::now().as_second())
                    ),
                    theme.dim(),
                ),
            ]));
            if let Some(report) = state.reports.get(&p.id) {
                let mut counts = std::collections::BTreeMap::new();
                for test in &report.tests {
                    *counts
                        .entry(theme.chip(&test.verdict).trim().to_lowercase())
                        .or_insert(0) += 1;
                }
                lines.push(Line::from(Span::styled(
                    counts
                        .into_iter()
                        .map(|(v, n)| format!("{n} {v}"))
                        .collect::<Vec<_>>()
                        .join(" | "),
                    theme.dim(),
                )));
            }
        }
        if p.edited() {
            lines.push(Line::from(Span::styled(
                format!("{} edited since last run", theme.glyphs().edited),
                theme.warning(),
            )));
        }
        if let Some(notes) = state
            .notes
            .get(&p.id)
            .filter(|s| !matches!(s.as_str(), "No notes" | ""))
        {
            lines.push(Line::default());
            lines.extend(
                notes
                    .lines()
                    .take(3)
                    .map(|s| Line::from(Span::styled(doc::clean(s), theme.dim()))),
            );
        }
    }
    state.mouse.hits.scroll(
        right,
        Target::Preview,
        lines
            .len()
            .saturating_sub(usize::from(right.height.saturating_sub(2))),
    );
    let start = state.mouse.preview_scroll.min(
        lines
            .len()
            .saturating_sub(usize::from(right.height.saturating_sub(2))),
    );
    // Keep the preview bounded to its last rendered viewport.
    let lines: Vec<Line> = lines
        .into_iter()
        .skip(start)
        .take(usize::from(right.height.saturating_sub(2)))
        .map(|line| clipped_line(line, 0, usize::from(right.width.saturating_sub(2)), theme))
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.text())
            .block(block(" Preview ", theme).border_style(
                if state.mouse.focus == Some(Target::Preview) {
                    theme.accent()
                } else {
                    theme.border()
                },
            )),
        right,
    );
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
    let (left, right) = themed_panes(area, theme, false);
    state.mouse.hits.add(left, Target::Tests, None);
    state.mouse.hits.add(right, Target::Detail, None);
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
            vec![safe_line("e edit solution | y prepare source copy")],
            theme,
        );
        return;
    };
    let mut items = Vec::new();
    let mut row_indices = Vec::new();
    let mut group = "";
    let mut selected_row = 0;
    // Ungrouped tests all carry the placeholder group "Tests", which the
    // pane title already says; headings appear only for real groups.
    let grouped = report.tests.iter().any(|t| t.group != "Tests");
    for (i, t) in report.tests.iter().enumerate() {
        if grouped && group != t.group {
            group = &t.group;
            let score = report
                .scores
                .iter()
                .find(|s| s.starts_with(&format!("{group}:")));
            let title = score.cloned().unwrap_or_else(|| doc::clean(group));
            row_indices.push(None);
            items.push(ListItem::new(Line::from(Span::styled(
                title,
                theme.dim().add_modifier(Modifier::BOLD),
            ))));
        }
        row_indices.push(Some(i));
        if i == state.test_selected {
            selected_row = items.len();
        }
        let numeric = format!("{:>7}", fmt::duration(t.run.wall_us));
        let inner_width = usize::from(left.width.saturating_sub(2));
        let gauge_width = inner_width
            .saturating_sub(5 + numeric.len() + 3 + 8)
            .clamp(1, 8);
        let name_width = inner_width.saturating_sub(5 + numeric.len() + 3 + gauge_width);
        let name = t
            .position
            .as_ref()
            .map_or_else(|| t.id.clone(), |position| format!("{} {position}", t.id));
        let id = clipped_line(safe_line(&name), 0, name_width, theme);
        let mut spans = vec![
            chip(if t.display == "WA" { "WA" } else { &t.verdict }, theme),
            Span::raw(format!(" {numeric} ")),
            Span::styled(
                fmt::bar_width(t.run.wall_us, t.run.limit_us, !theme.ascii, gauge_width),
                theme.bar(t.run.wall_us, t.run.limit_us),
            ),
            Span::raw(" "),
        ];
        spans.extend(id.spans);
        if !t.score.is_empty() {
            spans.push(Span::styled(
                format!(" {}", doc::clean(&t.score)),
                theme.dim(),
            ));
        }
        items.push(
            ListItem::new(Line::from(spans)).style(if i == state.test_selected {
                theme.selection()
            } else {
                ratatui::style::Style::default()
            }),
        );
    }
    for score in report.scores.iter().take(1) {
        items.push(ListItem::new(Line::from(Span::styled(
            doc::clean(score),
            theme.dim(),
        ))));
    }
    let failed = report
        .tests
        .iter()
        .filter(|t| {
            t.failed() && !matches!(t.verdict.as_str(), "not_run" | "cancelled" | "skipped")
        })
        .count();
    let title = format!(" Tests {} ", report.tests.len());
    let unfinished = report
        .tests
        .iter()
        .filter(|t| matches!(t.verdict.as_str(), "not_run" | "cancelled" | "skipped"))
        .count();
    // "all passed" only when every test ran and none failed.
    let summary = if failed > 0 {
        format!(" {failed} failed ")
    } else if report.tests.is_empty() {
        " no tests ".into()
    } else if unfinished > 0 {
        format!(" {unfinished} not run ")
    } else {
        " all passed ".into()
    };
    let tests_block = block(&title, theme)
        .border_style(if state.detail_focused {
            theme.border()
        } else {
            theme.accent()
        })
        .title(
            Line::from(Span::styled(
                summary,
                if failed > 0 {
                    theme.warning()
                } else {
                    theme.dim()
                },
            ))
            .right_aligned(),
        );
    let mut selection = ListState::default().with_selected(Some(selected_row));
    frame.render_stateful_widget(
        List::new(items).block(tests_block).highlight_symbol(""),
        left,
        &mut selection,
    );
    for (y, index) in row_indices
        .iter()
        .skip(selection.offset())
        .take(usize::from(left.height.saturating_sub(2)))
        .enumerate()
    {
        if let Some(index) = index {
            state.mouse.hits.add(
                Rect::new(
                    left.x + 1,
                    left.y + 1 + y as u16,
                    left.width.saturating_sub(2),
                    1,
                ),
                Target::Tests,
                Some(*index),
            );
        }
    }
    // The detail border is a real tab strip, including the transcript tab when present.
    let mut tab_x = right.x + 9;
    for index in 0..super::transcript_state::tab_count(state) {
        let label = if index == 4 {
            "Transcript"
        } else {
            details::TABS[index]
        };
        let label = if index == state.tab {
            format!("[{label}]")
        } else {
            format!(" {label} ")
        };
        let width = (label.len() as u16).min(right.right().saturating_sub(1).saturating_sub(tab_x));
        let rect = Rect::new(tab_x, right.y, width, 1);
        state.mouse.hits.add(rect, Target::Tab, Some(index));
        tab_x += width;
    }
    let Some(test) = report.tests.get(state.test_selected) else {
        paragraph(
            frame,
            right,
            " Detail ",
            vec![safe_line(fmt::human(&report.verdict))],
            theme,
        );
        return;
    };
    if state.tab == 4 {
        super::transcript_view::summary(state, frame, right, theme);
        return;
    }
    let title = format!(
        " Detail | {} | [{}] ",
        doc::clean(
            &test
                .position
                .as_ref()
                .map_or_else(|| test.id.clone(), |p| format!("{} {p}", test.id))
        ),
        super::transcript_state::tab_name(state)
    );
    let reason = if test.reason.is_empty() {
        fmt::human(&test.verdict)
    } else {
        fmt::human(&test.reason)
    };
    let mut timing = format!(
        "time {} / {} | memory {}",
        fmt::duration(test.run.wall_us),
        fmt::time_limit(test.run.limit_us),
        fmt::memory(&test.run.memory)
    );
    if test.run.memory_limit.is_some() {
        timing.push_str(&format!(" / {}", fmt::memory_limit(test.run.memory_limit)));
    }
    timing.push_str(&format!(
        " | {}",
        fmt::exit(&test.run.class, &test.run.exit)
    ));
    let fallback = serde_json::from_str(&test.diag).unwrap_or_default();
    let diag = if test.first_difference.is_null() {
        &fallback
    } else {
        &test.first_difference
    };
    let diagnostic_input = state
        .current_detail()
        .filter(|_| state.tab == 0)
        .and_then(|detail| {
            let line = diag["a"]["line"]
                .as_str()?
                .parse::<usize>()
                .ok()?
                .checked_sub(1)?;
            detail.expected.lines.get(line).map(Vec::as_slice)
        });
    let difference = fmt::diagnostic(diag, diagnostic_input);
    let header = vec![
        Line::from(vec![
            chip(
                if test.display == "WA" {
                    "WA"
                } else {
                    &test.verdict
                },
                theme,
            ),
            Span::raw(format!(" {reason}")),
        ]),
        safe_line(timing),
        diagnostic_line(&difference, theme),
    ];
    frame.render_widget(
        block(&title, theme).border_style(if state.detail_focused {
            theme.accent()
        } else {
            theme.border()
        }),
        right,
    );
    frame.render_widget(Paragraph::new(header).style(theme.text()), header_area);
    let Some((key, detail)) = &state.detail else {
        frame.render_widget(Paragraph::new("Loading...").style(theme.dim()), content);
        return;
    };
    if state.detail_key().as_ref() != Some(key) {
        frame.render_widget(Paragraph::new("Loading...").style(theme.dim()), content);
        return;
    }
    if state.tab == 0 {
        diff(state, detail, frame, content, theme);
    } else {
        capture(state, &detail.expected, frame, content, theme);
    }
}

fn diagnostic_line(text: &str, theme: Theme) -> Line<'static> {
    if text.is_empty() {
        return Line::default();
    }
    let mut spans = vec![Span::styled(
        format!("{} first difference: ", theme.glyphs().folded),
        theme.dim(),
    )];
    if let Some((position, values)) = text.split_once("expected ") {
        spans.push(Span::raw(position.to_owned()));
        spans.push(Span::styled("expected ", theme.dim()));
        if let Some((expected, received)) = values.split_once(", got ") {
            spans.push(Span::styled(expected.to_owned(), theme.difference(false)));
            spans.push(Span::styled(", got ", theme.dim()));
            spans.push(Span::styled(received.to_owned(), theme.difference(true)));
        } else {
            spans.push(Span::raw(values.to_owned()));
        }
    } else {
        spans.push(Span::raw(text.to_owned()));
    }
    Line::from(spans)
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
                        fmt::output_line_with_glyphs(bytes, state.whitespace, theme.glyphs())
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
pub(super) fn clipped_line(
    line: Line<'_>,
    offset: usize,
    width: usize,
    theme: Theme,
) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let left = usize::from(offset > 0);
    let right = usize::from(line.width() > offset.saturating_add(width - left));
    let capacity = width.saturating_sub(left + right);
    let end = offset.saturating_add(capacity);
    let mut spans = Vec::new();
    if left > 0 {
        spans.push(Span::styled(theme.glyphs().ellipsis, theme.dim()));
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
            spans.push(Span::styled(theme.glyphs().ellipsis, theme.dim()));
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
    let missing_newline = number.is_some() && !bytes.is_empty() && !bytes.ends_with(b"\n");
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let other = other.strip_suffix(b"\n").unwrap_or(other);
    let mut spans = vec![Span::styled(
        format!(
            "{}{:>4} ",
            if prefix == "received" { "" } else { prefix },
            number.map(|n| (n + 1).to_string()).unwrap_or_default()
        ),
        theme.dim(),
    )];
    if focused {
        spans.extend(
            details::tokens(bytes, other, state.whitespace, theme.glyphs())
                .into_iter()
                .map(|(text, changed)| {
                    Span::styled(
                        text,
                        if changed {
                            theme.difference(prefix == "+" || prefix == "received")
                        } else {
                            theme.text()
                        },
                    )
                }),
        );
    } else {
        spans.push(Span::raw(details::escape_with_glyphs(
            bytes,
            state.whitespace,
            theme.glyphs(),
        )));
    }
    if missing_newline {
        spans.push(Span::styled(
            format!(" {} missing", theme.glyphs().missing),
            theme.dim(),
        ));
    }
    Line::from(spans)
}
fn diff(state: &State, detail: &Detail, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    if area.height == 0 {
        return;
    }
    let notices: Vec<_> = [
        ("expected", detail.expected.notice()),
        ("received", detail.received.notice()),
    ]
    .into_iter()
    .filter(|(_, notice)| !notice.is_empty())
    .map(|(side, notice)| format!("{side}: {notice}"))
    .collect();
    let notice = notices.join(" | ");
    frame.render_widget(
        Paragraph::new(notice).style(theme.dim()),
        Rect::new(area.x, area.bottom() - 1, area.width, 1),
    );
    let body = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    let mut expected = vec![Line::from(Span::styled("expected", theme.dim()))];
    let mut received = vec![Line::from(Span::styled("received", theme.dim()))];
    let mut unified = vec![safe_line(format!(
        "{} expected / + received",
        theme.glyphs().minus
    ))];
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
                    if a == b { " " } else { theme.glyphs().minus },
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
                diff_line(row.received, b, a, focused, state, theme, "received"),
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
    let elapsed = state.live.started.map(|start| state.live_elapsed(start));
    let elapsed_us = elapsed.map(|elapsed| elapsed.as_micros().min(u128::from(u64::MAX)) as u64);
    let label = format!(
        " {} / {} tests | {}",
        state.live.done,
        state.live.total,
        fmt::duration(elapsed_us)
    );
    let label_width = (label.len() as u16).min(area.width.saturating_sub(8));
    let gauge_width = area.width.saturating_sub(label_width + 2);
    let ratio = if state.live.total == 0 {
        0.0
    } else {
        f64::from(state.live.done) / f64::from(state.live.total)
    };
    // A thin line gauge: filled cells in the accent colour, the rest dim.
    let filled = (f64::from(gauge_width) * ratio.clamp(0.0, 1.0)).round() as usize;
    let empty = usize::from(gauge_width).saturating_sub(filled);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(theme.glyphs().full.repeat(filled), theme.accent()),
            Span::styled(theme.glyphs().empty.repeat(empty), theme.dim()),
        ])),
        Rect::new(area.x, area.y, gauge_width, 1),
    );
    frame.render_widget(
        Paragraph::new(label).style(theme.dim()),
        Rect::new(area.x + gauge_width + 1, area.y, label_width, 1),
    );
    let remaining = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    let (left, right) = themed_panes(remaining, theme, true);
    state.mouse.hits.add(left, Target::Live, None);
    state.mouse.hits.add(right, Target::Output, None);
    let spinner = theme.glyphs().spinner;
    let tick = elapsed.map_or(0, |elapsed| (elapsed.as_millis() / 100 % 10) as usize);
    let items = state
        .live
        .rows
        .iter()
        .map(|(id, row)| {
            let limit = state
                .reports
                .get(&state.live.problem)
                .and_then(|r| r.tests.iter().find(|t| &t.id == id))
                .and_then(|t| t.run.limit_us);
            let role = if row.role.is_empty() || row.role == "test" {
                String::new()
            } else {
                format!(" | {}", fmt::human(&row.role))
            };
            let label = row.position.as_ref().map_or_else(
                || doc::clean(id),
                |position| format!("{} {position}", doc::clean(id)),
            );
            let mut spans = Vec::new();
            if let Some(run) = &row.summary {
                spans.push(Span::styled(
                    format!(" {:<3} ", theme.glyphs().check),
                    theme.accent(),
                ));
                spans.push(Span::raw(format!(
                    "{}  {}  {} | {}{role}",
                    fmt::duration(run.wall_us),
                    label,
                    fmt::exit(&run.class, &run.exit),
                    fmt::human(&row.phase)
                )));
            } else if row.phase == "running" || row.phase == "checking" {
                let wall = row.started.map(|start| {
                    state
                        .live_elapsed(start)
                        .as_micros()
                        .min(u128::from(u64::MAX)) as u64
                });
                spans.push(Span::styled(
                    format!("  {}  ", spinner[tick]),
                    theme.verdict("running"),
                ));
                spans.push(Span::raw(format!("{} ", fmt::duration(wall))));
                spans.push(time_bar(wall, limit, theme));
                spans.push(Span::raw(format!(" {label}")));
                spans.push(Span::styled(
                    format!(" / {}", fmt::time_limit(limit)),
                    theme.dim(),
                ));
            } else {
                spans.push(Span::styled(format!("     {label}  queued"), theme.dim()));
            }
            ListItem::new(Line::from(spans))
        })
        .enumerate()
        .map(|(i, item)| {
            if i == state.test_selected {
                item.style(theme.selection())
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    let mut selection = ListState::default().with_selected(Some(state.test_selected));
    frame.render_stateful_widget(
        List::new(items).block(block(" Runs ", theme).border_style(
            if state.mouse.focus == Some(Target::Output) {
                theme.border()
            } else {
                theme.accent()
            },
        )),
        left,
        &mut selection,
    );
    state.mouse.hits.rows(
        mouse::inner(left),
        Target::Live,
        selection.offset()..state.live.rows.len(),
    );
    frame.render_widget(
        Paragraph::new("waiting for output")
            .style(theme.dim())
            .block(block(" Output ", theme).border_style(
                if state.mouse.focus == Some(Target::Output) {
                    theme.accent()
                } else {
                    theme.border()
                },
            )),
        right,
    );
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

    #[test]
    fn pane_proportions_fit_the_widest_terminal() {
        let area = Rect::new(0, 0, u16::MAX, 3);
        let (left, right) = panes(area);
        assert_eq!(left.width, 26_214);
        assert_eq!(right.x, 26_213);
        assert_eq!(right.right(), u16::MAX);
        let (left, right) = wide_panes(area);
        assert_eq!(left.width, 39_321);
        assert_eq!(right.x, 39_320);
        assert_eq!(right.right(), u16::MAX);
    }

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
        problems[0].finished = "2026-12-16T12:00:00Z".into();
        update(
            &mut s,
            Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems.into())))),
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
            s.live.started = Some(std::time::Instant::now());
            s.live.problem = "local:p".into();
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
                        .skip(usize::from(content.y + 1))
                        .take(visible)
                        .map(crate::ui::test_support::row_text)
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
                .skip(usize::from(content.y + 1))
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
        let theme = Theme::new(false);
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
        assert!(footer.contains("opening editor..."), "{footer}");
    }
    #[test]
    fn all_detail_panes_fit_both_sizes_and_render_escaped_content() {
        for (width, height) in [(80, 24), (100, 30), (160, 48)] {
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
                    assert_eq!(
                        terminal.backend().buffer().content.len(),
                        usize::from(width) * usize::from(height)
                    );
                    let buffer = terminal.backend().buffer();
                    let mut text = String::new();
                    for row in buffer.content.chunks(usize::from(width)) {
                        let line: String = crate::ui::test_support::row_text(row);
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
                        0 => vec!["expected", "received", "19 bytes more", "answer·123\\x1B"],
                        1 => vec!["input\\x00\\xFF"],
                        2 => vec!["stderr\\x1B"],
                        _ => vec!["judge·message", "stderr·diagnostic"],
                    } {
                        assert!(text.contains(expected), "missing {expected}: {text}");
                    }
                    if tab == 0 {
                        assert!(buffer.content.iter().any(|cell| {
                            cell.style().add_modifier.contains(Modifier::UNDERLINED)
                                && cell.bg != Color::Reset
                        }));
                    }
                }
            }
        }
    }

    #[test]
    fn missing_files_and_last_stderr_and_submission_are_visible() {
        for (width, height) in [(80, 24), (100, 30), (160, 48)] {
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

    fn rendered_text(terminal: &Terminal<TestBackend>, width: u16) -> String {
        assert_eq!(terminal.backend().buffer().area.width, width);
        super::super::test_support::buffer_text(terminal.backend().buffer())
    }

    fn assert_presentation(
        terminal: &Terminal<TestBackend>,
        width: u16,
        height: u16,
        screen: Screen,
        no_color: bool,
    ) -> String {
        let text = rendered_text(terminal, width);
        for denied in [
            r"\x0A",
            "{\"",
            "exited_zero",
            "token_mismatch",
            "not_run",
            "Verdicts arrive",
            "test-plan",
            "Expected:   Received:",
            "─╭",
            "╰╰",
        ] {
            assert!(!text.contains(denied), "unexpected {denied}: {text}");
        }
        let iso = regex::Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}").unwrap();
        assert!(!iso.is_match(&text), "{text}");
        let job = regex::Regex::new(r"\d{17}-[0-9a-f]{16}").unwrap();
        assert!(!job.is_match(&text), "{text}");
        let area = if screen == Screen::Live {
            Rect::new(0, 2, width, height - 4)
        } else {
            Rect::new(0, 1, width, height - 3)
        };
        let (left, right) = if screen == Screen::Problem {
            panes(area)
        } else {
            wide_panes(area)
        };
        let junctions = if width >= 100 {
            [(right.x, right.y, "┬"), (right.x, right.bottom() - 1, "┴")]
        } else {
            [(left.x, right.y, "├"), (right.right() - 1, right.y, "┤")]
        };
        let buffer = terminal.backend().buffer();
        for (x, y, glyph) in junctions
            .into_iter()
            .filter(|_| screen != Screen::Workspace || width >= 100)
        {
            assert_eq!(
                buffer.content[usize::from(y) * usize::from(width) + usize::from(x)].symbol(),
                glyph,
                "{text}"
            );
        }
        if no_color {
            for cell in &buffer.content {
                assert_eq!(cell.fg, Color::Reset);
                assert_eq!(cell.bg, Color::Reset);
                assert_eq!(cell.style().underline_color, Some(Color::Reset));
            }
        }
        text
    }

    #[test]
    fn workspace_selection_marker_and_viewing_header_are_independent() {
        for ascii in [false, true] {
            let mut state = fixture(Screen::Workspace, false);
            state.ascii = ascii;
            state.problems = vec![
                documents::Problem {
                    id: "local:1-c".into(),
                    name: "1-c".into(),
                    ..Default::default()
                },
                documents::Problem {
                    id: "local:2-a".into(),
                    name: "2-a".into(),
                    ..Default::default()
                },
            ];
            state.selected = 1;
            state.problem = Some("local:2-a".into());
            state.workspace_selection = Some("local:1-c".into());
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal.draw(|frame| view(&mut state, frame)).unwrap();
            let text = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(
                text.contains(if ascii { "* 1-c" } else { "◆ 1-c" }),
                "{text}"
            );
            state.screen = Screen::Problem;
            terminal.draw(|frame| view(&mut state, frame)).unwrap();
            let text = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(
                text.contains(if ascii {
                    "Viewing 2-a | Selection 1-c"
                } else {
                    "Viewing 2-a · Selection 1-c"
                }),
                "{text}"
            );
            state.workspace_selection = state.problem.clone();
            terminal.draw(|frame| view(&mut state, frame)).unwrap();
            let text = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(
                text.contains(if ascii { "2-a [*]" } else { "2-a ◆" }),
                "{text}"
            );
            state.workspace_selection = None;
            terminal.draw(|frame| view(&mut state, frame)).unwrap();
            let text = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(text.contains("Selection none"), "{text}");
        }
    }

    /// R-P03: the workspace marker comes from an ls schema-2 result.
    #[test]
    fn workspace_marks_not_fetched_problems() {
        let mut state = fixture(Screen::Workspace, false);
        state.problems = documents::listing(include_bytes!(
            "../report/wire/fixtures/ls_placeholder.json"
        ))
        .unwrap();
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| view(&mut state, f)).unwrap();
        assert!(rendered_text(&terminal, 120).contains("not fetched"));
    }

    #[test]
    fn passed_and_wrong_answer_details_keep_chips_diff_context_and_selection() {
        for (width, height) in [(80, 24), (100, 30), (160, 48)] {
            for no_color in [false, true] {
                for selected in [0, 1] {
                    let mut s = fixture(Screen::Problem, no_color);
                    let value = crate::report::wire::read::read_json(include_bytes!(
                        "../report/wire/fixtures/passing.json"
                    ))
                    .unwrap();
                    let mut report = documents::Report::parse(&value).unwrap();
                    let mut passed = report.tests[0].clone();
                    passed.id = "custom-1".into();
                    passed.run.wall_us = Some(6_370);
                    passed.run.limit_us = Some(10_000_000);
                    let mut wrong = passed.clone();
                    wrong.id = "custom-2".into();
                    wrong.verdict = "wrong_answer".into();
                    wrong.display = "WA".into();
                    wrong.reason = "token_mismatch".into();
                    wrong.first_difference = serde_json::json!({"kind":"token_mismatch","index":"6","a":{"offset":"16","line":"3","col":"1","excerpt":"12","truncated":false},"o":{"offset":"16","line":"3","col":"1","excerpt":"13","truncated":false}});
                    let mut queued = passed.clone();
                    queued.id = "custom-3".into();
                    queued.verdict = "not_run".into();
                    queued.run = doc::Run::default();
                    report.tests = vec![passed, wrong, queued];
                    s.reports.insert("local:p".into(), Box::new(report));
                    s.test_selected = selected;
                    install_detail(
                        &mut s,
                        b"first\n5 6 10 12\n12\n",
                        if selected == 0 {
                            b"first\n5 6 10 12\n12\n"
                        } else {
                            b"first\n5 6 10 12\n13"
                        },
                    );
                    if selected == 1 {
                        s.detail.as_mut().unwrap().1.focus = 2;
                    }
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| view(&mut s, f)).unwrap();
                    let text =
                        assert_presentation(&terminal, width, height, Screen::Problem, no_color);
                    for expected in [
                        " OK  ",
                        " WA  ",
                        " ··  ",
                        "6 ms",
                        "10 s",
                        "exit 0",
                        "expected",
                        "received",
                        "first",
                        "5 6 10 12",
                    ] {
                        assert!(text.contains(expected), "missing {expected}: {text}");
                    }
                    if selected == 1 {
                        assert!(
                            text.contains("line 3, token 1: expected 12, got 13"),
                            "{text}"
                        );
                        assert!(text.contains("⏎ missing"), "{text}");
                        let buffer = terminal.backend().buffer();
                        for style in [
                            Theme::new(no_color).difference(false),
                            Theme::new(no_color).difference(true),
                        ] {
                            assert!(buffer.content.iter().any(|cell| {
                                cell.style().add_modifier.contains(Modifier::UNDERLINED)
                                    && (no_color || Some(cell.bg) == style.bg)
                            }));
                        }
                    }
                    // Header line and pane border; ungrouped tests have no heading row.
                    let selected_row = 2 + selected;
                    let buffer = terminal.backend().buffer();
                    let row_start = selected_row * usize::from(width) + 1;
                    let first = &buffer.content[row_start];
                    let chip_style = Theme::new(no_color).verdict(if selected == 0 {
                        "passed"
                    } else {
                        "wrong_answer"
                    });
                    if no_color {
                        assert!(
                            first
                                .style()
                                .add_modifier
                                .contains(Modifier::BOLD | Modifier::REVERSED)
                        );
                    } else {
                        assert_eq!(Some(first.bg), chip_style.bg);
                        let (left, _) = panes(Rect::new(0, 1, width, height - 3));
                        let end = &buffer.content
                            [selected_row * usize::from(width) + usize::from(left.width) - 2];
                        assert_eq!(Some(end.bg), Theme::new(no_color).selection().bg);
                    }
                }
            }
        }
    }

    #[test]
    fn persistent_start_event_shows_case_position_in_live_view() {
        use crate::jobs::engine as e;
        use crate::report::wire;
        use crate::ui::{events, state};
        let event = e::Event {
            seq: 0,
            payload: e::EventPayload::RunStarted {
                persistent: Some((1, 3)),
                run: e::wire_fixture_run(1),
                execution: 1,
                stage: e::Stage::Interactor,
                role: e::Role::Interactor {
                    test: "custom-2".into(),
                },
                digest: Some([0; 32]),
            },
        };
        let header =
            wire::encode_event_header("unix", crate::report::JobKind::Test, "0.2.0", false)
                .unwrap();
        let mut reader = events::Reader::default();
        reader.line(&header).unwrap();
        let bytes = wire::encode_event(&event).unwrap();
        let mut s = fixture(Screen::Live, true);
        state::apply_event(&mut s, reader.line(&bytes).unwrap());
        assert_eq!(s.live.rows["custom-2"].position.as_deref(), Some("2/3"));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| view(&mut s, f)).unwrap();
        let text = assert_presentation(&terminal, 100, 30, Screen::Live, true);
        assert!(text.contains("custom-2 2/3"), "{text}");
        let original = wire::read::read_json(&bytes).unwrap();
        for bad in [
            serde_json::json!({"position":3,"total":3}),
            serde_json::json!({"position":0,"total":0}),
            serde_json::json!({"position":"1","total":3}),
        ] {
            let mut invalid = original.clone();
            invalid["persistent"] = bad;
            let mut reader = events::Reader::default();
            reader.line(&header).unwrap();
            assert!(reader.line(&serde_json::to_vec(&invalid).unwrap()).is_err());
        }
    }

    #[test]
    fn guide_live_capture_keeps_geometry_and_styles_independent_of_elapsed_time() {
        use std::time::{Duration, Instant};

        for (width, height) in [(80, 24), (100, 32), (160, 48)] {
            for (no_color, ascii) in [(false, false), (false, true), (true, false)] {
                let mut state = fixture(Screen::Live, no_color);
                state.ascii = ascii;
                state.capture_live = true;
                state.live.rows.clear();
                state.live.total = 1;
                state.live.done = 0;
                let id = state.reports["local:p"].tests[0].id.clone();
                let mut expected = None;
                // Exercise different spinner frames, elapsed-field widths,
                // gauge lengths, and the time bar's warning/limit thresholds.
                for elapsed in [
                    Duration::from_micros(10),
                    Duration::from_millis(225),
                    Duration::from_secs(90),
                ] {
                    let start = Instant::now() - elapsed;
                    state.live.started = Some(start);
                    state.live.rows.insert(
                        id.clone(),
                        crate::ui::state::LiveRow {
                            phase: "running".into(),
                            started: Some(start),
                            ..Default::default()
                        },
                    );
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| view(&mut state, f)).unwrap();
                    let buffer = terminal.backend().buffer().clone();
                    if let Some(expected) = &expected {
                        assert_eq!(&buffer, expected);
                    } else {
                        expected = Some(buffer);
                    }
                }
            }
        }
    }

    #[test]
    fn live_rows_and_progress_keep_the_label_beside_the_gauge() {
        for (width, height) in [(80, 24), (100, 30), (160, 48)] {
            for no_color in [false, true] {
                let mut s = fixture(Screen::Live, no_color);
                s.live.total = 3;
                s.live.done = 1;
                s.live.rows.insert(
                    "custom-2".into(),
                    crate::ui::state::LiveRow {
                        phase: "running".into(),
                        started: Some(std::time::Instant::now()),
                        ..Default::default()
                    },
                );
                s.live.rows.insert(
                    "custom-3".into(),
                    crate::ui::state::LiveRow {
                        phase: "queued".into(),
                        ..Default::default()
                    },
                );
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| view(&mut s, f)).unwrap();
                let text = assert_presentation(&terminal, width, height, Screen::Live, no_color);
                for expected in [
                    "1 / 3 tests",
                    "checking",
                    "exit 0",
                    "queued",
                    "waiting for output",
                ] {
                    assert!(text.contains(expected), "{text}");
                }
                let progress = text.lines().nth(1).unwrap();
                let label = progress.find("1 / 3 tests").unwrap();
                assert!(!progress[label..].contains('█'), "{progress}");
                assert!(terminal.backend().buffer().content.iter().any(|cell| {
                    cell.style()
                        .add_modifier
                        .contains(Modifier::BOLD | Modifier::REVERSED)
                        || (!no_color && cell.bg == Color::Blue)
                }));
            }
        }
    }

    #[test]
    fn footer_names_each_key_and_label_once() {
        // Two rows bind `v web` on the problem screen: problem and submission page.
        let rows = keys(Screen::Problem);
        assert!(rows.iter().filter(|(k, l)| k == "v" && *l == "web").count() > 1);
        let line = footer(Screen::Problem, 400, Theme::new(true));
        let pairs: Vec<_> = line.spans[1..]
            .chunks(2)
            .map(|pair| {
                (
                    pair[0].content.trim().to_owned(),
                    pair[1].content.trim().to_owned(),
                )
            })
            .collect();
        let mut unique = pairs.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(pairs.len(), unique.len(), "{pairs:?}");
        assert!(pairs.contains(&("v".into(), "web".into())), "{pairs:?}");
    }
    #[test]
    fn footer_keeps_whole_key_labels_and_help_uses_aligned_columns() {
        for screen in [Screen::Workspace, Screen::Problem, Screen::Live] {
            for width in [20, 40, 80, 120] {
                let line = footer(screen, width, Theme::new(true));
                assert!(line.width() <= usize::from(width));
                assert!(line.spans.len() % 2 == 1);
                for pair in line.spans[1..].chunks(2) {
                    assert!(pair[0].style.add_modifier.contains(Modifier::REVERSED));
                    assert!(
                        keys(screen)
                            .iter()
                            .any(|(_, label)| pair[1].content.trim() == *label)
                    );
                }
            }
            let mut state = fixture(screen, false);
            state.help = true;
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|f| view(&mut state, f)).unwrap();
            let text = rendered_text(&terminal, 80);
            assert_eq!(text.matches(" Keys ").count(), 1);
            assert!(text.contains("Close help"));
            let labels = match screen {
                Screen::History | Screen::Comparison | Screen::PaletteResult => {
                    unreachable!("covered in the corresponding module")
                }
                Screen::Guided => ["Choose form field", "Back to previous screen"],
                Screen::Workspace => ["Open problem / fold contest", "Fold contest"],
                Screen::Problem => ["Run all / failed / debug tests", "Run selected test"],
                Screen::Live => ["Cancel; repeat to kill", "Back to workspace"],
                Screen::Stress => ["New stress search", "Confirm promotion to test"],
                Screen::Transcript => ["First / last event", "Next / previous gap or marker"],
            };
            let columns = labels.map(|label| {
                let line = text.lines().find(|line| line.contains(label)).unwrap();
                Line::from(&line[..line.find(label).unwrap()]).width()
            });
            assert_eq!(columns[0], columns[1]);
            assert!(!text.contains("children are killed"));
        }
    }

    #[test]
    fn fixture_screens_fit_small_and_large_terminals_and_monochrome_has_no_colors() {
        for (width, height) in [(80, 24), (100, 30), (160, 48)] {
            for screen in [Screen::Workspace, Screen::Problem, Screen::Live] {
                for no_color in [false, true] {
                    let mut s = fixture(screen, no_color);
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| view(&mut s, f)).unwrap();
                    assert_eq!(
                        terminal.backend().buffer().content.len(),
                        usize::from(width) * usize::from(height)
                    );
                    let mut text = assert_presentation(&terminal, width, height, screen, no_color);
                    if screen == Screen::Workspace && width < 100 {
                        s.mouse.preview = true;
                        terminal.draw(|f| view(&mut s, f)).unwrap();
                        text.push_str(&rendered_text(&terminal, width));
                    }
                    let buffer = terminal.backend().buffer();
                    if screen != Screen::Workspace {
                        assert!(!text.lines().next().unwrap().contains("local:p"));
                    }
                    for expected in match screen {
                        Screen::History | Screen::Comparison | Screen::PaletteResult => {
                            unreachable!("covered in the corresponding module")
                        }
                        Screen::Guided => ["Guided form", "Final argv", "--color never", "Enter"],
                        Screen::Workspace => {
                            ["Problems", "Preview", "local:p", "Remember the invariant"]
                        }
                        Screen::Problem => ["Tests 1", " SC  ", "12.5/100", "Detail"],
                        Screen::Live => ["running", "Runs", "checking", "exit 0"],
                        Screen::Stress => {
                            ["Saved failures", "Failure details", "new search", "replay"]
                        }
                        Screen::Transcript => ["Transcript", "SOLUTION", "INTERACTOR", "Playback"],
                    } {
                        assert!(text.contains(expected), "missing {expected}: {text}");
                    }
                    if no_color {
                        assert!(buffer.content.iter().any(|cell| {
                            cell.style()
                                .add_modifier
                                .contains(Modifier::BOLD | Modifier::REVERSED)
                        }));
                    }
                }
            }
        }
    }
}
