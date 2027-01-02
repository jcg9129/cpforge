//! Stress is a public-command client; I/O and rendering live in sibling modules.
use super::actions::{Action, Context, KeyMap};
use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

use clap::{CommandFactory, Parser};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

use super::documents::{self as doc, Result};
use super::events::{Event, Reader};
use super::runner::{Request, RunnerEvent};
use super::state::{Effect, Screen, State};

#[path = "stress_io.rs"]
mod io;
#[path = "stress_view.rs"]
mod view;
pub use io::execute;
pub use view::render;

pub const CLASSES: [&str; 8] = [
    "passed",
    "generator_failure",
    "validator_failure",
    "oracle_failure",
    "judge_failure",
    "candidate_failure",
    "infrastructure",
    "cancelled",
];
const FIELDS: [(&str, &str); 7] = [
    ("iterations", "Iterations"),
    ("time", "Time"),
    ("seed", "Seed"),
    ("keep_going", "Keep going (true/false)"),
    ("shrink", "Shrink (true/false)"),
    ("shrink_attempts", "Shrink attempts"),
    ("shrink_time", "Shrink time"),
];

#[derive(Debug, Default)]
pub struct Failure {
    pub id: Option<String>,
    pub name: String,
    pub class: String,
    pub verdict: String,
    pub seed: Option<u64>,
    pub created: String,
    pub state: String,
    pub detail: String,
    pub binaries: String,
    pub size: Option<u64>,
    pub bytes: Option<u64>,
    pub promoted: Option<String>,
}
#[derive(Debug, Default)]
pub struct Listing {
    pub problem: String,
    pub failures: Vec<Failure>,
    pub dropped: u32,
}
#[derive(Debug)]
pub struct Form {
    pub(super) values: Vec<String>,
    pub(super) selected: usize,
}
impl Default for Form {
    fn default() -> Self {
        // Clap owns CLI defaults. Empty Option values deliberately stay unset so
        // configuration (including future default changes) remains authoritative.
        let command = crate::cli::Cli::command();
        let stress = command.find_subcommand("stress");
        let values = FIELDS
            .iter()
            .map(|(id, _)| {
                stress
                    .and_then(|command| {
                        command
                            .get_arguments()
                            .find(|arg| arg.get_id().as_str() == *id)
                    })
                    .and_then(|arg| arg.get_default_values().first())
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        Self {
            values,
            selected: 0,
        }
    }
}
impl Form {
    pub fn request(&self, problem: String) -> Result<Request> {
        let mut args = vec!["stress".into(), "--events".into()];
        for ((id, _), value) in FIELDS.iter().zip(&self.values) {
            let value = value.trim();
            if matches!(*id, "keep_going" | "shrink") {
                match value {
                    "true" => args.push(format!("--{}", id.replace('_', "-")).into()),
                    "" | "false" => {}
                    _ => return Err(format!("{id} must be true or false")),
                }
            } else if !value.is_empty() {
                args.extend([format!("--{}", id.replace('_', "-")).into(), value.into()]);
            }
        }
        // Use the same parsers and conflicts as the real command, without running it.
        let mut argv = vec!["cpf".into(), "--problem".into(), problem.clone().into()];
        argv.extend(args.iter().cloned());
        crate::cli::Cli::try_parse_from(argv).map_err(|e| e.to_string())?;
        Ok(Request {
            problem: Some(problem),
            args,
        })
    }
}

#[derive(Debug, Default)]
pub struct Shrink {
    pub attempts: u32,
    pub from: u64,
    pub final_size: u64,
    pub stop: String,
    pub saved: Option<String>,
    pub original: String,
    pub steps: Vec<(u32, u64)>,
    pub incomplete: bool,
}
impl Shrink {
    fn report(v: &Value) -> Result<Self> {
        let attempts = small(&v["attempts"])?;
        if attempts > 1000 {
            return Err("shrink attempts exceed contract cap".into());
        }
        Ok(Self {
            attempts,
            from: number(&v["from"]["size"])?,
            final_size: number(&v["to"]["size"])?,
            stop: doc::text(&v["stop"])?.into(),
            saved: doc::nullable_text(&v["saved"])?.map(str::to_owned),
            original: doc::text(&v["original"])?.into(),
            ..Self::default()
        })
    }
    /// Reconstruct improvements under the contract's (size, bytes, index) order.
    fn extract(&mut self, original_bytes: u64, summaries: &[Value]) -> Result<()> {
        self.steps.clear();
        let mut best = (self.from, original_bytes);
        for (index, summary) in summaries.iter().enumerate() {
            if small(&summary["schema"])? != 1 || small(&summary["attempt"])? as usize != index {
                return Err("invalid shrink summary identity".into());
            }
            if summary["predicate"]
                .as_bool()
                .ok_or("missing shrink predicate")?
            {
                let size = number(&summary["size"])?;
                let bytes = number(&summary["input_bytes"])?;
                if (size, bytes) < best {
                    best = (size, bytes);
                    self.steps.push((index as u32, size));
                }
            }
        }
        self.incomplete = summaries.len() != self.attempts as usize;
        Ok(())
    }
}
#[derive(Debug, Default)]
pub struct Live {
    pub reader: Reader,
    pub job: String,
    pub started: Option<Instant>,
    pub elapsed_us: Option<u64>,
    pub retired: u64,
    pub iteration: Option<u64>,
    pub classes: BTreeMap<String, u64>,
    pub budget: Option<(u64, u64)>,
    pub rates: VecDeque<(u64, u64)>,
    pub verdict: String,
    pub stop: String,
    pub replay: String,
    pub shrink: Option<Shrink>,
    pub attempt: Option<(u32, u64)>,
    pub final_seen: bool,
    pub judge_warnings: Vec<String>,
}
impl Live {
    fn second(&self) -> u64 {
        self.started.map_or(0, |start| start.elapsed().as_secs())
    }
    pub fn sample(&mut self, second: u64, retired: bool) {
        let previous = self.rates.back().map(|(time, _)| *time);
        while self
            .rates
            .front()
            .is_some_and(|(time, _)| second.saturating_sub(*time) >= 60)
        {
            self.rates.pop_front();
        }
        if self.rates.back().is_none_or(|(time, _)| *time != second) {
            // Insert bounded empty buckets so the sparkline represents seconds,
            // including idle time, rather than just event arrival positions.
            let start = previous
                .map_or(second, |time| time.saturating_add(1))
                .max(second.saturating_sub(59));
            for time in start..=second {
                self.rates.push_back((time, 0));
            }
        }
        if retired && let Some((_, count)) = self.rates.back_mut() {
            *count = count.saturating_add(1);
        }
    }
    fn apply_report(&mut self, v: &Value) -> Result<()> {
        let report = doc::Report::parse(v)?;
        self.verdict = if report.verdict == "refused" || report.summary.contains("[debug]") {
            report.summary
        } else {
            report.verdict
        };
        self.final_seen = true;
        if v["outcome"] == "refused" {
            return Ok(());
        }
        if v["command"] != "stress" {
            return Err("recovered report is not stress".into());
        }
        self.job.clone_from(&report.job);
        self.elapsed_us = Some(report.elapsed_us);
        let stress = &v["stress"];
        self.judge_warnings = report
            .judge
            .as_ref()
            .map_or_else(Vec::new, crate::judge_limits::notices);
        let count = stress["over_judge_runs"].as_str().unwrap_or("0");
        if count != "0" {
            self.judge_warnings
                .push(format!("{count} over judge limits"));
            if let Some(groups) = stress["over_judge"].as_array() {
                for group in groups {
                    let observations: Vec<crate::judge_limits::OverJudge> =
                        serde_json::from_value(group["over_judge"].clone())
                            .map_err(|e| e.to_string())?;
                    let id = format!(
                        "iteration {} {}",
                        group["iteration"].as_str().unwrap_or("?"),
                        group["role"].as_str().unwrap_or("candidate")
                    );
                    self.judge_warnings.extend(
                        observations
                            .iter()
                            .map(|over| crate::judge_limits::warning(&id, over)),
                    );
                }
            }
            let dropped = stress["over_judge_dropped"].as_str().unwrap_or("0");
            if dropped != "0" {
                self.judge_warnings
                    .push(format!("{dropped} further judge warning runs omitted"));
            }
        }
        self.retired = number(&stress["iterations"]["retired"])?;
        self.budget = if stress["budget"].is_null() {
            None
        } else {
            Some((
                number(&stress["budget"]["iterations"])?,
                number(&stress["budget"]["time_us"])?,
            ))
        };
        self.classes.clear();
        for class in doc::array(&stress["classes"])? {
            self.classes
                .insert(doc::text(&class["class"])?.into(), number(&class["count"])?);
        }
        self.stop = doc::text(&stress["stop"]["reason"])?.into();
        if let Some(reproduced) = stress["replay"]["reproduced"].as_bool() {
            self.replay = format!(
                "Replay {} | original {}",
                if reproduced {
                    "reproduced"
                } else {
                    "did not reproduce"
                },
                crate::human::human(doc::text(&stress["replay"]["original_class"])?)
            );
        }
        if !stress["shrink"].is_null() {
            let mut shrink = Shrink::report(&stress["shrink"])?;
            if let Some(previous) = self.shrink.take() {
                shrink.steps = previous.steps;
            }
            self.shrink = Some(shrink);
        }
        Ok(())
    }
    fn line(&mut self, bytes: &[u8]) -> Result<Option<String>> {
        // Reader validates framing, sequence/drop equations and the complete final
        // report before we inspect stress-specific payloads.
        let event = self.reader.line(bytes)?;
        match event {
            Event::JobStarted(job) => self.job = job,
            Event::NewerReport => {
                self.verdict = "This report uses a newer format; update cpf to view it".into()
            }
            Event::Header { newer: true } => {
                self.verdict = "Newer stream; waiting for final report".into()
            }
            Event::Report(_) => {
                let value =
                    crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
                self.apply_report(&value["report"])?;
            }
            Event::Ignored if !self.reader.newer => {
                let v = crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
                match v["event"].as_str() {
                    Some("iteration_started") => self.iteration = Some(number(&v["iteration"])?),
                    Some("iteration_finished") => {
                        self.retired = self.retired.saturating_add(1);
                        let count = self
                            .classes
                            .entry(doc::text(&v["class"])?.into())
                            .or_default();
                        *count = count.saturating_add(1);
                        self.sample(self.second(), true);
                        return Ok(doc::nullable_text(&v["saved"])?.map(str::to_owned));
                    }
                    Some("shrink_started") => {
                        self.shrink = Some(Shrink {
                            from: number(&v["from"]["size"])?,
                            ..Shrink::default()
                        });
                    }
                    Some("shrink_attempt_started") => {
                        self.attempt = Some((small(&v["attempt"])?, number(&v["size"])?))
                    }
                    Some("shrink_attempt_finished") => {
                        if let Some(shrink) = &mut self.shrink {
                            shrink.attempts = small(&v["attempt"])?.saturating_add(1);
                            if v["predicate"] == true
                                && let Some((attempt, size)) = self.attempt
                                && attempt == small(&v["attempt"])?
                                && size < shrink.steps.last().map_or(shrink.from, |(_, size)| *size)
                            {
                                shrink.steps.push((attempt, size));
                            }
                        }
                        self.attempt = None;
                    }
                    Some("shrink_finished") => {
                        let mut shrink = Shrink::report(&v["shrink"])?;
                        if let Some(previous) = self.shrink.take() {
                            shrink.steps = previous.steps;
                        }
                        self.shrink = Some(shrink);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(None)
    }
}
#[derive(Debug, Default)]
pub struct Model {
    pub problem: String,
    pub listing: Listing,
    pub selected: usize,
    pub form: Option<Form>,
    pub live: Box<Live>,
    pub running: bool,
    pub loading: bool,
    pub list_again: bool,
    // Superseded snapshots must not replace the list or finish its loading state.
    pub list_generation: u64,
    pub detail: Option<(String, Box<Input>)>,
    pub detail_pending: Option<String>,
    pub detail_scroll: usize,
    pub pane_scroll: usize,
    pub detail_focus: bool,
    pub promoted: BTreeMap<String, String>,
}
#[derive(Debug, Default)]
pub struct Input {
    pub input: super::details::Capture,
    pub answer: super::details::Capture,
}
#[derive(Debug)]
pub enum Work {
    Debug {
        problem: String,
        id: String,
    },
    List {
        problem: String,
        generation: u64,
    },
    Input {
        problem: String,
        id: String,
    },
    ShrinkInput {
        problem: String,
        job: String,
        id: String,
    },
    Final {
        problem: String,
        job: String,
    },
    Promote {
        problem: String,
        id: String,
    },
}
#[derive(Debug)]
pub enum Loaded {
    Debug {
        problem: String,
        result: Result<Request>,
    },
    List {
        problem: String,
        generation: u64,
        result: Result<Listing>,
    },
    Input {
        problem: String,
        id: String,
        result: Result<Box<Input>>,
    },
    Final {
        problem: String,
        job: String,
        result: Result<Box<Final>>,
    },
    Promoted {
        problem: String,
        id: String,
        result: Result<String>,
    },
}
#[derive(Debug)]
pub struct Final {
    pub report: Value,
    pub summaries: Vec<Value>,
    pub warning: String,
}
fn effect(work: Work) -> Effect {
    Effect::Stress(Box::new(work))
}
fn refresh(state: &mut State) -> Effect {
    state.stress.loading = true;
    state.stress.list_generation += 1;
    effect(Work::List {
        problem: state.stress.problem.clone(),
        generation: state.stress.list_generation,
    })
}
pub fn open(state: &mut State) -> Vec<Effect> {
    let Some(problem) = state.problem.clone() else {
        return Vec::new();
    };
    if state.stress.problem != problem {
        if state.stress.running {
            state.note = "A stress job is still running for another problem".into();
            return Vec::new();
        }
        *state.stress = Model {
            problem,
            // Keep generations unique when leaving and reopening a problem.
            list_generation: state.stress.list_generation,
            ..Model::default()
        };
    }
    state.screen = Screen::Stress;
    state.note = "Loading saved failures...".into();
    state.dirty = true;
    vec![refresh(state)]
}
fn start(state: &mut State, request: Request) -> Vec<Effect> {
    state.active = true;
    state.stress.running = true;
    state.live.cancels = 0;
    state.stress.form = None;
    state.stress.detail = None;
    state.stress.detail_pending = None;
    state.stress.detail_focus = false;
    *state.stress.live = Live {
        started: Some(Instant::now()),
        ..Live::default()
    };
    state.note.clear();
    vec![Effect::Start(request)]
}
pub fn replay(problem: String, id: String, binaries: bool) -> Request {
    Request {
        problem: Some(problem),
        args: vec![
            "stress".into(),
            "--events".into(),
            if binaries {
                "--replay-binaries"
            } else {
                "--replay"
            }
            .into(),
            id.into(),
        ],
    }
}
pub fn promote(problem: String, id: String) -> Request {
    Request {
        problem: Some(problem),
        args: vec![
            "test".into(),
            "add".into(),
            "--from-stress".into(),
            id.into(),
        ],
    }
}
/// Stress search keeps its legacy global q/?/L shortcuts; other characters
/// are field text, including j and /.
pub fn input(state: &mut State, key: KeyEvent) -> Option<Vec<Effect>> {
    if matches!(
        KeyMap::defaults().resolve(state.screen, key.into()),
        Some(Action::Help | Action::Quit | Action::LastStderr)
    ) || key.modifiers.contains(KeyModifiers::CONTROL)
    {
        return None;
    }
    let form = state.stress.form.as_mut()?;
    state.dirty = true;
    match key.code {
        KeyCode::Char(c) => {
            if form.values[form.selected].len() < 128 {
                form.values[form.selected].push(c);
            }
            return Some(Vec::new());
        }
        KeyCode::Backspace => {
            form.values[form.selected].pop();
            return Some(Vec::new());
        }
        KeyCode::Esc => return Some(super::state::apply(state, Action::Back)),
        KeyCode::Enter => return Some(super::state::apply(state, Action::Accept)),
        _ => {}
    }
    Some(
        KeyMap::defaults()
            .resolve_context(Context::StressForm, key.into())
            .map_or_else(Vec::new, |action| super::state::apply(state, action)),
    )
}

pub fn apply(state: &mut State, action: Action) -> Option<Vec<Effect>> {
    if matches!(
        action,
        Action::Help
            | Action::Quit
            | Action::LastStderr
            | Action::Interrupt
            | Action::Workspace
            | Action::Edit
            | Action::Refresh
            | Action::RunTests { .. }
            | Action::SelectTest { .. }
    ) {
        return None;
    }
    state.dirty = true;
    if let Some(form) = &mut state.stress.form {
        match action {
            Action::Back => state.stress.form = None,
            Action::Field { previous: false } => form.selected = (form.selected + 1) % FIELDS.len(),
            Action::Field { previous: true } => {
                form.selected = (form.selected + FIELDS.len() - 1) % FIELDS.len()
            }
            Action::Accept => match form.request(state.stress.problem.clone()) {
                Ok(request) => return Some(start(state, request)),
                Err(error) => state.note = error,
            },
            _ => {}
        }
        return Some(Vec::new());
    }
    match action {
        Action::Back => {
            state.stress.detail_pending = None;
            if state.stress.detail.take().is_some() {
                state.stress.detail_focus = false;
            } else {
                state.screen = Screen::Problem;
            }
        }
        Action::NewSearch if !state.active && !state.busy => {
            state.stress.form = Some(Form::default())
        }
        Action::Focus => state.stress.detail_focus = !state.stress.detail_focus,
        Action::Move { down } => {
            if state.stress.detail_focus && state.stress.detail.is_some() {
                scroll(&mut state.stress, down, 1);
            } else {
                let last = state.stress.listing.failures.len().saturating_sub(1);
                let selected = &mut state.stress.selected;
                *selected = if down {
                    selected.saturating_add(1).min(last)
                } else {
                    selected.saturating_sub(1)
                };
            }
        }
        Action::Page { down } => scroll(
            &mut state.stress,
            down,
            usize::from(state.size.1 / 3).max(1),
        ),
        Action::OpenInput => {
            let selected = state
                .stress
                .listing
                .failures
                .get(state.stress.selected)
                .and_then(|f| f.id.clone());
            let id = selected
                .as_ref()
                .and_then(|id| {
                    state
                        .stress
                        .live
                        .shrink
                        .as_ref()
                        .filter(|shrink| shrink.original == id.as_str())
                        .and_then(|shrink| shrink.saved.clone())
                })
                .or(selected);
            if let Some(id) = id {
                state.stress.detail_pending = Some(id.clone());
                state.stress.detail_scroll = 0;
                state.note = "Loading saved input...".into();
                let shrink_input = state
                    .stress
                    .live
                    .shrink
                    .as_ref()
                    .is_some_and(|shrink| shrink.original == id && shrink.saved.is_none());
                let work = if shrink_input {
                    Work::ShrinkInput {
                        problem: state.stress.problem.clone(),
                        job: state.stress.live.job.clone(),
                        id,
                    }
                } else {
                    Work::Input {
                        problem: state.stress.problem.clone(),
                        id,
                    }
                };
                return Some(vec![effect(work)]);
            }
        }
        Action::DebuggerFailure if !state.active && !state.busy => {
            if let Some(id) = state
                .stress
                .listing
                .failures
                .get(state.stress.selected)
                .and_then(|f| f.id.clone())
            {
                state.busy = true;
                state.note = "Loading debugger input...".into();
                return Some(vec![effect(Work::Debug {
                    problem: state.stress.problem.clone(),
                    id,
                })]);
            }
        }
        Action::Replay { .. } | Action::Promote if !state.active && !state.busy => {
            if let Some(failure) = state.stress.listing.failures.get(state.stress.selected)
                && let Some(id) = failure.id.clone()
            {
                if action == Action::Promote {
                    state.busy = true;
                    state.note = "Promoting failure to a new test...".into();
                    return Some(vec![effect(Work::Promote {
                        problem: state.stress.problem.clone(),
                        id,
                    })]);
                } else if action == (Action::Replay { preserved: true })
                    && failure.binaries != "all"
                {
                    state.note = "Retained replay requires all programs; this failure has partial or no binaries".into();
                } else {
                    let request = replay(
                        state.stress.problem.clone(),
                        id,
                        action == (Action::Replay { preserved: true }),
                    );
                    return Some(start(state, request));
                }
            }
        }
        _ => {}
    }
    Some(Vec::new())
}
pub(super) fn scroll(model: &mut Model, down: bool, amount: usize) {
    let len = model.detail.as_ref().map_or(0, |(_, detail)| {
        detail.input.lines.len().max(detail.answer.lines.len())
    });
    model.detail_scroll = if down {
        model
            .detail_scroll
            .saturating_add(amount)
            .min(len.saturating_sub(1))
    } else {
        model.detail_scroll.saturating_sub(amount)
    };
}
pub fn tick(state: &mut State) {
    if state.stress.running {
        let second = state.stress.live.second();
        state.stress.live.sample(second, false);
    }
}
pub fn runner(state: &mut State, event: RunnerEvent) -> Vec<Effect> {
    state.dirty = true;
    match event {
        RunnerEvent::Line(bytes) => match state.stress.live.line(&bytes) {
            Ok(Some(_)) => {
                if state.stress.loading {
                    state.stress.list_again = true;
                    Vec::new()
                } else {
                    vec![refresh(state)]
                }
            }
            Ok(_) => Vec::new(),
            Err(error) => {
                state.note = format!("Stream error: {error}");
                Vec::new()
            }
        },
        RunnerEvent::Error(error) => {
            state.note = error;
            Vec::new()
        }
        RunnerEvent::Exited { code, stderr } => {
            state.active = false;
            state.stress.running = false;
            if state.stress.live.elapsed_us.is_none() {
                state.stress.live.elapsed_us = state
                    .stress
                    .live
                    .started
                    .map(|start| start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
            }
            state.stderr = stderr;
            let live = &state.stress.live;
            if live.reader.cut() && !live.job.is_empty() {
                state.note = "Lost the live output; loading the final report...".into();
            } else if code != Some(0) && live.verdict.is_empty() {
                state.note = code.map_or_else(
                    || "stress stopped: cpf was terminated (l shows the log)".into(),
                    |code| format!("stress stopped: cpf exited with code {code} (l shows the log)"),
                );
                if let Some(last) = state.stderr.back() {
                    state.note.push_str(&format!(": {last}"));
                }
            }
            let job = live.job.clone();
            let mut effects = vec![refresh(state), Effect::LoadWorkspace];
            if !job.is_empty() {
                effects.push(effect(Work::Final {
                    problem: state.stress.problem.clone(),
                    job,
                }));
            }
            effects
        }
    }
}
pub fn loaded(state: &mut State, loaded: Loaded) -> Vec<Effect> {
    state.dirty = true;
    match loaded {
        Loaded::List {
            problem,
            generation,
            result,
        } if problem == state.stress.problem && generation == state.stress.list_generation => {
            state.stress.loading = false;
            match result {
                Ok(mut listing) => {
                    let selected = state
                        .stress
                        .listing
                        .failures
                        .get(state.stress.selected)
                        .and_then(|f| f.id.clone());
                    for failure in &mut listing.failures {
                        failure.promoted = failure
                            .id
                            .as_ref()
                            .and_then(|id| state.stress.promoted.get(id))
                            .cloned();
                    }
                    state.stress.selected = selected
                        .and_then(|id| {
                            listing
                                .failures
                                .iter()
                                .position(|f| f.id.as_ref() == Some(&id))
                        })
                        .unwrap_or(0);
                    state.stress.listing = listing;
                    if state.note == "Loading saved failures..." {
                        state.note.clear();
                    }
                }
                Err(error) => state.note = format!("Saved failures: {error}"),
            }
            if state.stress.list_again {
                state.stress.list_again = false;
                return vec![refresh(state)];
            }
        }
        Loaded::Debug { problem, result } => {
            state.busy = false;
            if problem == state.stress.problem && state.screen == Screen::Stress {
                match result {
                    Ok(request) => {
                        return vec![Effect::Suspend(super::runner::Foreground::Debugger(
                            request,
                        ))];
                    }
                    Err(error) => state.note = error,
                }
            }
        }
        Loaded::Input {
            problem,
            id,
            result,
        } if problem == state.stress.problem
            && state.stress.detail_pending.as_ref() == Some(&id) =>
        {
            state.stress.detail_pending = None;
            match result {
                Ok(input) => {
                    state.stress.detail = Some((id, input));
                    state.stress.detail_focus = true;
                    state.note.clear();
                }
                Err(error) => state.note = error,
            }
        }
        Loaded::Final {
            problem,
            job,
            result,
        } if problem == state.stress.problem && job == state.stress.live.job => match result {
            Ok(result) => {
                if let Err(error) = state.stress.live.apply_report(&result.report) {
                    state.note = error;
                } else {
                    if let Some(shrink) = &mut state.stress.live.shrink {
                        let bytes = number(&result.report["stress"]["shrink"]["from"]["bytes"])
                            .unwrap_or(0);
                        if let Err(error) = shrink.extract(bytes, &result.summaries) {
                            state.note = error;
                        }
                    }
                    if !result.warning.is_empty() {
                        state.note = result.warning;
                    } else if state.note.starts_with("Lost the live output") {
                        state.note = "Loaded the final report after losing live output".into();
                    }
                }
            }
            Err(error) => state.note = format!("Final report: {error}"),
        },
        Loaded::Promoted {
            problem,
            id,
            result,
        } => {
            state.busy = false;
            match result {
                Ok(test) => {
                    state.note = format!("Added test {test}; undo: cpf test disable {test}");
                    if problem == state.stress.problem {
                        state.stress.promoted.insert(id, test);
                    }
                    return vec![
                        refresh(state),
                        Effect::LoadReport { problem, job: None },
                        Effect::LoadWorkspace,
                    ];
                }
                Err(error) => state.note = format!("Promotion refused: {error}"),
            }
        }
        _ => {}
    }
    Vec::new()
}
fn number(v: &Value) -> Result<u64> {
    crate::report::wire::read::read_u64(v).map_err(|e| e.to_string())
}
fn small(v: &Value) -> Result<u32> {
    crate::report::wire::read::read_u32(v).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "stress_tests.rs"]
mod tests;
