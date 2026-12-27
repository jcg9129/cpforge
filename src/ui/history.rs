//! Lazy retained-job browser. Directory enumeration and report reads are effects.
use super::actions::Action;
use super::{
    compare::{self, Comparison},
    documents::{self as doc, Report},
    state::{Effect, Screen, State},
    theme::Theme,
};
use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Row, Table, TableState},
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub const LIMIT: usize = 500;
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub raw: Value,
    pub report: Box<Report>,
    pub started: String,
    pub command: String,
}
#[derive(Debug)]
pub struct Entry {
    pub job: String,
    pub loaded: Option<doc::Result<Box<Snapshot>>>,
    pub pending: bool,
}
#[derive(Debug)]
pub struct Compared {
    pub comparison: Comparison,
    pub a: Box<Snapshot>,
    pub b: Box<Snapshot>,
}
#[derive(Debug, Default)]
pub struct History {
    pub entries: Vec<Entry>,
    pub selected: usize,
    pub filter: Option<String>,
    pub previous: Screen,
    pub marked: BTreeSet<String>,
    pub epoch: u64,
    pub loading: bool,
    pub comparing: bool,
    pub compared: Option<Box<Compared>>,
    pub shown: Option<Box<Report>>,
    pub shown_from: Screen,
}
#[derive(Debug)]
pub enum Loaded {
    Index {
        epoch: u64,
        result: doc::Result<Vec<String>>,
    },
    Row {
        epoch: u64,
        job: String,
        result: doc::Result<Option<Box<Snapshot>>>,
    },
    Comparison {
        epoch: u64,
        result: doc::Result<Box<Compared>>,
    },
}
#[derive(Debug)]
pub enum Work {
    Index {
        epoch: u64,
    },
    Row {
        epoch: u64,
        job: String,
    },
    Compare {
        epoch: u64,
        selected: String,
        other: Option<String>,
        candidates: Vec<String>,
    },
}

/// Keep only the newest 500 job ids, without reading report contents. A report
/// absent at enumeration time (including a pruned job) is never a placeholder.
pub fn list(runs: &Path) -> doc::Result<Vec<String>> {
    let entries = match std::fs::read_dir(runs) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut newest = BTreeSet::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if crate::storage::job::JobId::parse(&name).is_err() {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        }
        match std::fs::symlink_metadata(entry.path().join("report.json")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            _ => {} // unreadable/non-regular reports become error rows lazily
        }
        newest.insert(name);
        if newest.len() > LIMIT {
            newest.pop_first();
        }
    }
    Ok(newest.into_iter().rev().collect())
}

pub fn read(runs: &Path, job: &str) -> doc::Result<Option<Box<Snapshot>>> {
    crate::storage::job::JobId::parse(job).map_err(|e| e.to_string())?;
    let path = runs.join(job).join("report.json");
    let file = match crate::tests_store::open_regular(&path) {
        Ok(file) => file,
        Err(crate::tests_store::Health::Missing) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(super::details::CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > super::details::CAP {
        return Err("report exceeds 1 MiB display cap".into());
    }
    let raw = crate::report::wire::read::read_json(&bytes).map_err(|e| e.to_string())?;
    let report = Box::new(Report::parse(&raw)?);
    if report.job != job {
        return Err("report job identity does not match directory".into());
    }
    let started = raw["timing"]["started_at"]
        .as_str()
        .and_then(|s| s.parse::<jiff::Timestamp>().ok())
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "-".into());
    let command = raw["command"].as_str().unwrap_or("unknown").into();
    Ok(Some(Box::new(Snapshot {
        raw,
        report,
        started,
        command,
    })))
}

pub fn load(runner: &super::runner::ProcessRunner, work: Work, stop: &AtomicBool) -> Loaded {
    match crate::workspace::find_root(&runner.cwd) {
        Ok(root) => self::work(&root.join(".cpforge").join("runs"), work, stop),
        Err(error) => match work {
            Work::Index { epoch } => Loaded::Index {
                epoch,
                result: Err(error.to_string()),
            },
            Work::Row { epoch, job } => Loaded::Row {
                epoch,
                job,
                result: Err(error.to_string()),
            },
            Work::Compare { epoch, .. } => Loaded::Comparison {
                epoch,
                result: Err(error.to_string()),
            },
        },
    }
}

pub fn work(runs: &Path, work: Work, stop: &AtomicBool) -> Loaded {
    match work {
        Work::Index { epoch } => Loaded::Index {
            epoch,
            result: list(runs),
        },
        Work::Row { epoch, job } => {
            let result = read(runs, &job);
            Loaded::Row { epoch, job, result }
        }
        Work::Compare {
            epoch,
            selected,
            other,
            candidates,
        } => {
            let result = (|| {
                let selected = read(runs, &selected)?.ok_or("Selected job was pruned")?;
                let other = if let Some(other) = other {
                    read(runs, &other)?.ok_or("Marked job was pruned")?
                } else {
                    let mut found = None;
                    for job in candidates {
                        if stop.load(Ordering::Acquire) {
                            return Err("comparison cancelled".into());
                        }
                        // A useful baseline ran the same command: a stress
                        // job shares no tests with a test job.
                        if let Ok(Some(snapshot)) = read(runs, &job)
                            && snapshot.report.problem == selected.report.problem
                            && snapshot.raw.get("command") == selected.raw.get("command")
                        {
                            found = Some(snapshot);
                            break;
                        }
                    }
                    found.ok_or("No previous readable job of this kind for this problem")?
                };
                let (a, b) = if selected.report.job < other.report.job {
                    (selected, other)
                } else {
                    (other, selected)
                };
                let comparison = compare::compare(runs, &a.raw, &b.raw)?;
                Ok(Box::new(Compared { comparison, a, b }))
            })();
            Loaded::Comparison { epoch, result }
        }
    }
}

impl History {
    pub fn visible(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| match (&self.filter, &entry.loaded) {
                (Some(filter), Some(Ok(snapshot))) => &snapshot.report.problem == filter,
                _ => true,
            })
            .map(|(i, _)| i)
            .collect()
    }
}
pub fn open(state: &mut State) -> Vec<Effect> {
    let epoch = state.history.epoch.wrapping_add(1);
    let shown = state.history.shown.take();
    let shown_from = state.history.shown_from;
    let compared = state.history.compared.take();
    *state.history = History {
        shown,
        shown_from,
        compared,
        epoch,
        previous: state.screen,
        filter: if state.screen == Screen::Problem {
            state.problem.clone()
        } else {
            None
        },
        loading: true,
        ..History::default()
    };
    state.screen = Screen::History;
    state.note = "Loading retained jobs...".into();
    state.dirty = true;
    vec![Effect::History(Work::Index { epoch })]
}
pub fn effects(state: &mut State) -> Vec<Effect> {
    if state.screen != Screen::History || state.quit {
        return Vec::new();
    }
    let visible = state.history.visible();
    state.history.selected = state.history.selected.min(visible.len().saturating_sub(1));
    let height = usize::from(state.size.1.saturating_sub(6)).max(1);
    let start = state.history.selected / height * height;
    let epoch = state.history.epoch;
    visible
        .into_iter()
        .skip(start)
        .take(height)
        .filter_map(|i| {
            let entry = &mut state.history.entries[i];
            if entry.loaded.is_some() || entry.pending {
                return None;
            }
            entry.pending = true;
            Some(Effect::History(Work::Row {
                epoch,
                job: entry.job.clone(),
            }))
        })
        .collect()
}
pub(super) fn selection_note(history: &History) -> Option<String> {
    let visible = history.visible();
    let entry = &history.entries[*visible.get(history.selected)?];
    Some(match &entry.loaded {
        Some(Ok(snapshot)) => format!(
            "{} | {} | {} | {}",
            snapshot.report.problem, snapshot.command, snapshot.started, snapshot.report.summary
        ),
        Some(Err(error)) => format!("Unreadable: {error}"),
        None => format!("Loading {}...", entry.job),
    })
}
pub fn loaded(state: &mut State, loaded: Loaded) -> Vec<Effect> {
    state.dirty = true;
    match loaded {
        Loaded::Index { epoch, result } if epoch == state.history.epoch => {
            state.history.loading = false;
            state.note.clear();
            match result {
                Ok(jobs) => {
                    state.history.entries = jobs
                        .into_iter()
                        .map(|job| Entry {
                            job,
                            loaded: None,
                            pending: false,
                        })
                        .collect()
                }
                Err(e) => state.note = e,
            }
        }
        Loaded::Row { epoch, job, result } if epoch == state.history.epoch => {
            if matches!(&result, Ok(None)) {
                state.history.entries.retain(|e| e.job != job);
                state.history.marked.remove(&job);
            } else if let Some(entry) = state.history.entries.iter_mut().find(|e| e.job == job) {
                entry.pending = false;
                entry.loaded = Some(result.and_then(|r| r.ok_or_else(|| "job missing".into())));
            }
            if state.screen == Screen::History
                && !state.history.comparing
                && let Some(note) = selection_note(&state.history)
            {
                state.note = note;
            }
        }
        Loaded::Comparison { epoch, result } if epoch == state.history.epoch => {
            state.history.comparing = false;
            match result {
                Ok(compared) => {
                    state.note = compared.comparison.summary();
                    state.history.compared = Some(compared);
                    if state.screen == Screen::History {
                        state.screen = Screen::Comparison;
                    }
                }
                Err(e) => state.note = e,
            }
        }
        _ => {}
    }
    Vec::new()
}
fn show(state: &mut State, report: Box<Report>, from: Screen, test: Option<&str>) {
    state.problem = Some(report.problem.clone());
    state.test_selected = test
        .and_then(|id| report.tests.iter().position(|t| t.id == id))
        .unwrap_or(0);
    state.history.shown = Some(report);
    state.history.shown_from = from;
    state.screen = Screen::Problem;
    state.detail = None;
    state.detail_pending = None;
    state.tab = 0;
    state.detail_scroll = 0;
    state.detail_horizontal = 0;
    state.detail_focused = true;
}
pub fn apply(state: &mut State, action: Action) -> Option<Vec<Effect>> {
    if state.screen == Screen::Problem && state.history.shown.is_some() && action == Action::Back {
        state.screen = state.history.shown_from;
        state.history.shown = None;
        state.dirty = true;
        return Some(Vec::new());
    }
    if !matches!(state.screen, Screen::History | Screen::Comparison) || action == Action::LastStderr
    {
        return None;
    }
    state.dirty = true;
    match action {
        Action::Help => state.help = true,
        Action::Quit => state.quit = true,
        Action::Back => {
            state.screen = if state.screen == Screen::Comparison {
                Screen::History
            } else {
                state.history.previous
            };
        }
        Action::Move { down } => {
            if state.screen == Screen::Comparison {
                if let Some(pair) = state.history.compared.as_mut() {
                    pair.comparison.selected = if down {
                        pair.comparison
                            .selected
                            .saturating_add(1)
                            .min(pair.comparison.rows.len().saturating_sub(1))
                    } else {
                        pair.comparison.selected.saturating_sub(1)
                    };
                }
            } else {
                state.history.selected = if down {
                    state
                        .history
                        .selected
                        .saturating_add(1)
                        .min(state.history.visible().len().saturating_sub(1))
                } else {
                    state.history.selected.saturating_sub(1)
                };
            }
        }
        Action::Open if state.screen == Screen::Comparison => {
            if let Some(pair) = &state.history.compared
                && let Some(row) = pair.comparison.rows.get(pair.comparison.selected)
            {
                let report = if row.class == compare::Class::Removed {
                    pair.a.report.clone()
                } else {
                    pair.b.report.clone()
                };
                let id = row.id.clone();
                show(state, report, Screen::Comparison, Some(&id));
            }
        }
        Action::Open => {
            if let Some(i) = state.history.visible().get(state.history.selected)
                && let Some(Ok(snapshot)) = &state.history.entries[*i].loaded
            {
                let report = snapshot.report.clone();
                show(state, report, Screen::History, None);
            }
        }
        Action::Mark if state.screen == Screen::History => {
            if let Some(i) = state.history.visible().get(state.history.selected) {
                let job = state.history.entries[*i].job.clone();
                if !state.history.marked.remove(&job) {
                    if state.history.marked.len() == 2 {
                        state.note = "Two jobs already marked; unmark one with c".into();
                    } else {
                        state.history.marked.insert(job);
                    }
                }
            }
        }
        Action::Compare if state.screen == Screen::History && !state.history.comparing => {
            if let Some(i) = state.history.visible().get(state.history.selected) {
                let (selected, other) = if state.history.marked.len() == 2 {
                    let mut marks = state.history.marked.iter();
                    (marks.next().unwrap().clone(), marks.next().cloned())
                } else {
                    (state.history.entries[*i].job.clone(), None)
                };
                let candidates = state
                    .history
                    .entries
                    .iter()
                    .filter(|e| e.job < selected)
                    .map(|e| e.job.clone())
                    .collect();
                state.history.comparing = true;
                state.note = "Loading comparison...".into();
                return Some(vec![Effect::History(Work::Compare {
                    epoch: state.history.epoch,
                    selected,
                    other,
                    candidates,
                })]);
            }
        }
        _ => {}
    }
    if state.screen == Screen::History
        && matches!(action, Action::Move { .. } | Action::Open)
        && let Some(note) = selection_note(&state.history)
    {
        state.note = note;
    }
    Some(Vec::new())
}

pub fn view(
    history: &History,
    problems: &[doc::Problem],
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    hits: &crate::ui::mouse::Hits,
) {
    use super::mouse::{Target, inner};
    hits.add(area, Target::History, None);
    let visible = history.visible();
    let height = usize::from(area.height.saturating_sub(3)).max(1);
    let start = history.selected / height * height;
    let rows = visible
        .iter()
        .skip(start)
        .take(height)
        .map(|i| {
            let entry = &history.entries[*i];
            let mark = if history.marked.contains(&entry.job) {
                "*"
            } else {
                " "
            };
            match &entry.loaded {
                Some(Ok(snapshot)) => {
                    let report = &snapshot.report;
                    Row::new(vec![
                        Line::from(format!("{mark}{}", entry.job)),
                        Line::from(if area.width < 100 {
                            snapshot
                                .started
                                .split_whitespace()
                                .next_back()
                                .unwrap_or("-")
                                .to_owned()
                        } else {
                            snapshot.started.clone()
                        }),
                        Line::from(doc::clean(&snapshot.command)),
                        Line::from(doc::clean(&report.problem)),
                        Line::from(Span::styled(
                            theme.chip(&report.verdict),
                            theme.verdict(&report.verdict),
                        )),
                        Line::from(format!(
                            "{}/{}",
                            report.tests.iter().filter(|t| !t.failed()).count(),
                            report.tests.len()
                        )),
                        Line::from(if area.width < 100 {
                            if report.elapsed_us < 1_000 {
                                format!("{}us", report.elapsed_us)
                            } else {
                                super::format::duration(Some(report.elapsed_us)).replace(' ', "")
                            }
                        } else {
                            super::format::duration(Some(report.elapsed_us))
                        }),
                    ])
                }
                Some(Err(error)) => Row::new(vec![
                    format!("{mark}{}", entry.job),
                    format!("unreadable: {}", doc::clean(error)),
                ])
                .style(theme.warning()),
                None => Row::new(vec![format!("{mark}{}", entry.job), "loading...".into()]),
            }
        })
        .collect::<Vec<_>>();
    let widths = if area.width < 100 {
        [
            Constraint::Length(35),
            Constraint::Length(8),
            Constraint::Length(5),
            Constraint::Min(6),
            Constraint::Length(5),
            Constraint::Length(5),
            Constraint::Length(6),
        ]
    } else {
        [
            Constraint::Length(35),
            Constraint::Length(14),
            Constraint::Length(10),
            Constraint::Min(10),
            Constraint::Length(7),
            Constraint::Length(9),
            Constraint::Length(10),
        ]
    };
    let prefix = " History | ";
    let suffix = format!(
        " | newest {} jobs{} ",
        LIMIT,
        if history.loading { " | loading" } else { "" }
    );
    let filter = history.filter.as_deref().map_or_else(
        || Line::from("all problems"),
        |identity| {
            super::format::problem_label(
                identity,
                problems,
                usize::from(area.width.saturating_sub(2))
                    .saturating_sub(prefix.len() + suffix.len()),
                theme,
            )
        },
    );
    let mut title = Line::from(prefix);
    title.spans.extend(filter.spans);
    title.spans.push(Span::raw(suffix));
    let mut selection =
        TableState::default().with_selected(Some(history.selected.saturating_sub(start)));
    frame.render_stateful_widget(
        Table::new(rows, widths)
            .column_spacing(1)
            .header(
                Row::new(["Job id", "Local", "Kind", "Problem", "Chip", "P/T", "Time"])
                    .style(theme.accent()),
            )
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_set(theme.borders()),
            )
            .row_highlight_style(theme.selection()),
        area,
        &mut selection,
    );
    let inner = inner(area);
    hits.rows(
        Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(1),
        ),
        Target::History,
        start..visible.len(),
    );
    for (offset, i) in visible.iter().skip(start).take(height).enumerate() {
        let entry = &history.entries[*i];
        if let Some(Err(error)) = &entry.loaded {
            let line = Line::from(vec![
                Span::raw(format!(
                    "{}{} ",
                    if history.marked.contains(&entry.job) {
                        "*"
                    } else {
                        " "
                    },
                    entry.job
                )),
                Span::styled(
                    format!("unreadable: {}", doc::clean(error)),
                    theme.warning(),
                ),
            ]);
            frame.render_widget(
                ratatui::widgets::Paragraph::new(line).style(
                    if start + offset == history.selected {
                        theme.selection()
                    } else {
                        theme.text()
                    },
                ),
                Rect::new(
                    area.x + 1,
                    area.y + 2 + offset as u16,
                    area.width.saturating_sub(2),
                    1,
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    fn key(state: &mut State, code: KeyCode) -> Option<Vec<Effect>> {
        let action = super::super::actions::KeyMap::defaults()
            .resolve(state.screen, KeyEvent::new(code, KeyModifiers::NONE).into())?;
        apply(state, action)
    }

    use super::*;
    #[test]
    fn listing_is_lazy_bounded_and_skips_missing_reports() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!(".ui-history-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct Remove(std::path::PathBuf);
        impl Drop for Remove {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _remove = Remove(root.clone());
        for n in 0..503 {
            let job = format!("20260101000000000-{n:016x}");
            let dir = root.join(job);
            std::fs::create_dir(&dir).unwrap();
            if n != 502 {
                std::fs::write(dir.join("report.json"), b"not json").unwrap();
            }
        }
        let jobs = list(&root).unwrap();
        assert_eq!(jobs.len(), LIMIT);
        assert!(jobs[0].ends_with("01f5"));
        assert!(jobs[499].ends_with("0002"));
        assert!(read(&root, &jobs[0]).is_err());
        std::fs::remove_file(root.join(&jobs[1]).join("report.json")).unwrap();
        assert!(read(&root, &jobs[1]).unwrap().is_none());
        assert_eq!(list(&root).unwrap().len(), LIMIT);
        let job = "20260101000000000-0123456789abcdef";
        let dir = root.join(job);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("report.json");
        std::fs::write(
            &path,
            include_bytes!("../report/wire/fixtures/passing.json"),
        )
        .unwrap();
        assert_eq!(read(&root, job).unwrap().unwrap().report.problem, "local:a");
        std::fs::write(&path, vec![b' '; super::super::details::CAP as usize + 1]).unwrap();
        assert!(read(&root, job).unwrap_err().contains("1 MiB"));
    }
    #[test]
    fn visible_rows_schedule_reads_and_missing_rows_disappear() {
        let mut state = State::new(true);
        open(&mut state);
        let epoch = state.history.epoch;
        loaded(
            &mut state,
            Loaded::Index {
                epoch,
                result: Ok((0..100)
                    .map(|n| format!("20260101000000000-{n:016x}"))
                    .collect()),
            },
        );
        let requests = effects(&mut state);
        assert_eq!(requests.len(), 18);
        assert!(effects(&mut state).is_empty());
        let job = state.history.entries[0].job.clone();
        loaded(
            &mut state,
            Loaded::Row {
                epoch,
                job,
                result: Ok(None),
            },
        );
        assert_eq!(state.history.entries.len(), 99);
        assert_eq!(effects(&mut state).len(), 1);
    }
    fn snapshot() -> Box<Snapshot> {
        let raw = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/passing.json"
        ))
        .unwrap();
        Box::new(Snapshot {
            report: Box::new(Report::parse(&raw).unwrap()),
            raw,
            started: "01-01 12:00:00".into(),
            command: "test".into(),
        })
    }
    #[test]
    fn historical_reports_do_not_replace_the_latest_cache_and_run_current_sources() {
        use super::super::state::{self, Msg};
        use ratatui::crossterm::event::{KeyEvent, KeyModifiers};
        let mut state = State::new(true);
        let snapshot = snapshot();
        let problem = snapshot.report.problem.clone();
        let mut latest = snapshot.report.clone();
        latest.job = "latest cache".into();
        state.reports.insert(problem.clone(), latest);
        state.problem = Some(problem.clone());
        state.screen = Screen::Problem;
        open(&mut state);
        assert_eq!(state.history.filter.as_deref(), Some(problem.as_str()));
        state.history.entries = vec![Entry {
            job: snapshot.report.job.clone(),
            loaded: Some(Ok(snapshot)),
            pending: false,
        }];
        key(&mut state, KeyCode::Enter);
        assert!(state.history.shown.is_some());
        assert_eq!(state.reports[&problem].job, "latest cache");
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| super::super::view::view(&mut state, frame))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(text.contains("historical job"));
        }
        key(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::History);
        key(&mut state, KeyCode::Enter);
        let effects = state::update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)),
        );
        assert!(effects.iter().any(|effect|matches!(effect,Effect::Start(request) if request.problem.as_deref()==Some(problem.as_str()) && request.args == ["test","--events"].map(std::ffi::OsString::from))));
        assert!(state.history.shown.is_none());
    }
    #[test]
    fn compare_marks_navigation_removed_test_and_stale_effects() {
        let mut state = State::new(true);
        open(&mut state);
        let epoch = state.history.epoch;
        state.history.entries = vec![Entry {
            job: snapshot().report.job.clone(),
            loaded: Some(Ok(snapshot())),
            pending: false,
        }];
        key(&mut state, KeyCode::Char('c'));
        assert_eq!(state.history.marked.len(), 1);
        key(&mut state, KeyCode::Char('c'));
        assert!(state.history.marked.is_empty());
        assert!(matches!(
            key(&mut state, KeyCode::Char('C')).unwrap().as_slice(),
            [Effect::History(Work::Compare { other: None, .. })]
        ));
        loaded(
            &mut state,
            Loaded::Index {
                epoch: epoch.wrapping_sub(1),
                result: Ok(Vec::new()),
            },
        );
        assert_eq!(state.history.entries.len(), 1);
        let a = snapshot();
        let mut b = snapshot();
        b.report.job = "newer job".into();
        let comparison = Comparison {
            rows: vec![compare::Row {
                id: "a".into(),
                class: compare::Class::Removed,
                reason: "Only in older job".into(),
            }],
            ..Comparison::default()
        };
        state.history.compared = Some(Box::new(Compared { comparison, a, b }));
        state.screen = Screen::Comparison;
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| super::super::view::view(&mut state, frame))
                .unwrap();
        }
        key(&mut state, KeyCode::Enter);
        assert_eq!(state.screen, Screen::Problem);
        assert_ne!(state.report().unwrap().job, "newer job");
        assert_eq!(state.tab, 0);
        key(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Comparison);
        key(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::History);
        key(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Workspace);
    }
    #[test]
    fn renders_at_supported_sizes() {
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            let history = History {
                entries: vec![Entry {
                    job: "20260101000000000-0123456789abcdef".into(),
                    loaded: Some(Err("bad report\x1b".into())),
                    pending: false,
                }],
                ..History::default()
            };
            terminal
                .draw(|frame| {
                    view(
                        &history,
                        &[],
                        frame,
                        frame.area(),
                        Theme::new(true),
                        &Default::default(),
                    )
                })
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("History"));
            assert!(text.contains("unreadable"));
            assert!(!text.contains('\x1b'));
        }
    }
}
