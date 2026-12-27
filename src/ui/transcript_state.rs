//! Transcript navigation and playback effects, kept separate from common UI state.
use super::actions::{Action, Playback as PlaybackMode};

use super::{
    documents::Report,
    runner::Request,
    state::{Effect, Live, Screen, State},
    transcript::{Data, Playback, Session},
};

#[derive(Debug, Default)]
pub struct Timeline {
    pub key: String,
    pub pending: Option<String>,
    pub source_job: String,
    pub source_problem: String,
    pub source_test: String,
    pub source_index: usize,
    pub session: Option<Box<Session>>,
    pub data: Option<Box<Data>>,
    pub filter: usize,
    pub selected: usize,
    pub chunk_scroll: usize,
    pub playback: Option<Box<Playback>>,
    pub awaiting_playback: bool,
    pub saved_report: Option<Box<Report>>,
    pub message: String,
}
impl Timeline {
    pub fn visible(&self) -> Vec<usize> {
        self.data
            .as_ref()
            .map(|data| {
                data.rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| {
                        self.filter == 0
                            || row.direction.is_none()
                            || row.direction == Some(self.filter - 1)
                    })
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn divergence(&self) -> Option<usize> {
        self.data
            .as_ref()?
            .divergence(self.playback.as_ref()?.offset?)
    }
    pub fn accept(&mut self, key: String, data: Box<Data>) {
        if self.pending.as_ref() == Some(&key) && self.key == key {
            self.data = Some(data);
            self.pending = None;
        }
    }
    pub(super) fn scroll_chunk(&mut self, down: bool, page: usize) {
        let lines = self
            .data
            .as_ref()
            .and_then(|data| data.rows.get(self.selected))
            .map_or(0, |row| row.bytes.div_ceil(16));
        let last = lines.saturating_sub(page);
        let current = self.chunk_scroll.min(last);
        self.chunk_scroll = if down {
            current.saturating_add(page).min(last)
        } else {
            current.saturating_sub(page)
        };
    }
}

pub fn session(state: &State) -> Option<&Session> {
    state
        .report()?
        .tests
        .get(state.test_selected)?
        .session
        .as_deref()
}
pub fn tab_count(state: &State) -> usize {
    if session(state).is_some() { 5 } else { 4 }
}
pub fn tab_name(state: &State) -> &'static str {
    if state.tab == 4 {
        "Transcript"
    } else {
        super::details::TABS[state.tab.min(3)]
    }
}

pub fn after_update(state: &mut State) -> Option<Effect> {
    if state.quit {
        return None;
    }
    // Playback reports deliberately have no tests. Restore the source report so
    // Esc still returns to the exact session that launched the diagnostic job.
    let report = state.reports.get(&state.live.problem).filter(|report| {
        !state.live.job.is_empty()
            && report.problem == state.live.problem
            && report.job == state.live.job
            || state.live.refusal_seen && report.verdict == "refused"
    });
    if state.timeline.awaiting_playback && report.is_some() {
        let playback = report.and_then(|r| r.playback.clone());
        let verdict = report
            .map(|r| super::format::human(&r.verdict))
            .unwrap_or_default();
        if let Some(playback) = &playback {
            if playback.source_job != state.timeline.source_job
                || playback.source_test != state.timeline.source_test
            {
                state.timeline.message = "Playback report names a different source session".into();
            } else {
                state.timeline.message = format!("{verdict} | {}", playback.summary);
                state.timeline.playback = Some(playback.clone());
            }
        } else {
            state.timeline.message = report
                .map(|r| {
                    if r.summary.is_empty() {
                        super::format::human(&r.verdict)
                    } else {
                        r.summary.clone()
                    }
                })
                .unwrap_or_else(|| state.note.clone());
        }
        restore_source(state);
    } else if state.timeline.awaiting_playback
        && !state.active
        && (state.live.job.is_empty() || !state.pending.contains(&state.live.problem))
    {
        state.timeline.message = state.note.clone();
        restore_source(state);
    }
    if !state.active
        && !state.pending.contains(&state.live.problem)
        && let Some(report) = state.timeline.saved_report.take()
    {
        if state.problem.as_deref() == Some(report.problem.as_str()) {
            state.test_selected = state
                .timeline
                .source_index
                .min(report.tests.len().saturating_sub(1));
        }
        state.reports.insert(report.problem.clone(), report);
    }
    if state.screen == Screen::Problem {
        if state.tab >= tab_count(state) {
            state.tab = 0;
        }
        if state.tab == 4 {
            return load_selected(state);
        }
    }
    None
}
fn restore_source(state: &mut State) {
    state.timeline.awaiting_playback = false;
    if let Some(report) = state.timeline.saved_report.clone() {
        state.problem = Some(report.problem.clone());
        state.test_selected = state
            .timeline
            .source_index
            .min(report.tests.len().saturating_sub(1));
        state.reports.insert(report.problem.clone(), report);
    }
    state.screen = Screen::Transcript;
    state.dirty = true;
}

fn load_selected(state: &mut State) -> Option<Effect> {
    let report = state.report()?;
    let test = report.tests.get(state.test_selected)?;
    let session = test.session.clone()?;
    let key = format!("{}:{}", report.job, state.test_selected);
    if state.timeline.awaiting_playback && state.timeline.key != key {
        return None;
    }
    if state.timeline.key != key {
        *state.timeline = Timeline {
            key: key.clone(),
            source_job: report.job.clone(),
            source_problem: report.problem.clone(),
            source_test: test.id.clone(),
            source_index: state.test_selected,
            session: Some(session.clone()),
            ..Timeline::default()
        };
    }
    if state.timeline.pending.is_some() || state.timeline.data.is_some() {
        return None;
    }
    state.timeline.pending = Some(key.clone());
    Some(Effect::LoadTranscript {
        key,
        job: state.timeline.source_job.clone(),
        session,
    })
}

pub fn open(state: &mut State) -> Vec<Effect> {
    if state.timeline.awaiting_playback {
        state.problem = Some(state.timeline.source_problem.clone());
        state.screen = Screen::Transcript;
        state.dirty = true;
        return Vec::new();
    }
    if session(state).is_none_or(|s| s.dir.is_none()) {
        state.note = "No retained transcript for the selected test".into();
        state.dirty = true;
        return Vec::new();
    }
    let effect = load_selected(state);
    state.screen = Screen::Transcript;
    state.dirty = true;
    effect.into_iter().collect()
}

pub fn playback_request(problem: String, job: &str, test: &str, mode: char) -> Request {
    let mut args = vec![
        "test".into(),
        "--events".into(),
        "--replay-transcript".into(),
        format!("{job}/{test}").into(),
    ];
    match mode {
        'B' => args.push("--replay-binaries".into()),
        'E' => args.push("--eager".into()),
        _ => {}
    }
    Request {
        problem: Some(problem),
        args,
    }
}

pub fn apply(state: &mut State, action: Action) -> Option<Vec<Effect>> {
    let chunk_page = usize::from(
        (state.size.1.saturating_sub(9) / 3)
            .saturating_sub(2)
            .max(1),
    );
    let visible = state.timeline.visible();
    let position = visible
        .iter()
        .position(|i| *i == state.timeline.selected)
        .unwrap_or(0);
    let timeline = &mut state.timeline;
    match action {
        Action::Back => {
            state.problem = Some(timeline.source_problem.clone());
            state.screen = Screen::Problem;
        }
        Action::Direction => {
            timeline.filter = (timeline.filter + 1) % 3;
            if !timeline.visible().contains(&timeline.selected) {
                timeline.selected = timeline.visible().first().copied().unwrap_or(0);
            }
        }
        Action::Boundary { last: false } => {
            timeline.selected = visible.first().copied().unwrap_or(0)
        }
        Action::Boundary { last: true } => timeline.selected = visible.last().copied().unwrap_or(0),
        Action::Move { down: true } => {
            timeline.selected = visible
                .get(position.saturating_add(1))
                .copied()
                .unwrap_or(timeline.selected);
        }
        Action::Move { down: false } => {
            timeline.selected = visible
                .get(position.saturating_sub(1))
                .copied()
                .unwrap_or(timeline.selected);
        }
        Action::Marker { previous } => {
            let forward = !previous;
            let candidates = visible
                .into_iter()
                .filter(|i| {
                    if forward {
                        *i > timeline.selected
                    } else {
                        *i < timeline.selected
                    }
                })
                .filter(|i| timeline.data.as_ref().is_some_and(|d| d.rows[*i].marker()));
            let next = if forward {
                candidates.min()
            } else {
                candidates.max()
            };
            if let Some(next) = next {
                timeline.selected = next;
            }
        }
        Action::Divergence => {
            if let Some(row) = timeline.divergence() {
                timeline.filter = 0;
                timeline.selected = row;
                timeline.chunk_scroll = timeline
                    .playback
                    .as_ref()
                    .and_then(|p| p.offset)
                    .and_then(|offset| {
                        timeline
                            .data
                            .as_ref()
                            .map(|d| offset.saturating_sub(d.rows[row].offset) / 16)
                    })
                    .unwrap_or(0) as usize;
            } else {
                state.note = "No divergence offset in the shown report, or it is outside the retained prefix".into();
            }
            state.dirty = true;
            return Some(Vec::new());
        }
        Action::Page { down } => {
            timeline.scroll_chunk(down, chunk_page);
            state.dirty = true;
            return Some(Vec::new());
        }
        Action::Playback { mode }
            if !state.active && !state.busy && timeline.saved_report.is_none() =>
        {
            let mode = match mode {
                PlaybackMode::Current => 'P',
                PlaybackMode::Preserved => 'B',
                PlaybackMode::Eager => 'E',
            };
            let problem = timeline.source_problem.clone();
            let persistent = timeline.session.as_ref().is_some_and(|s| s.persistent);
            if persistent && mode == 'B' {
                state.note = "Persistent cases support current-interactor playback (P or E)".into();
                state.dirty = true;
                return Some(Vec::new());
            }
            let mut request = playback_request(
                problem.clone(),
                &timeline.source_job,
                &timeline.source_test,
                mode,
            );
            if persistent {
                request.args[0] = "interactor-test".into();
            }
            timeline.saved_report = state.reports.get(&problem).cloned();
            state.keep_test = Some(timeline.source_test.clone());
            timeline.awaiting_playback = true;
            timeline.playback = None;
            timeline.message.clear();
            state.active = true;
            state.screen = Screen::Live;
            *state.live = Live {
                problem,
                started: Some(std::time::Instant::now()),
                ..Live::default()
            };
            state.note = "Transcript playback | diagnostic heuristic".into();
            state.dirty = true;
            return Some(vec![Effect::Start(request)]);
        }
        Action::Help | Action::Quit | Action::LastStderr | Action::Interrupt => return None,
        _ => return Some(Vec::new()),
    }
    timeline.chunk_scroll = 0;
    state.dirty = true;
    Some(Vec::new())
}
