//! Task-oriented controls. Widgets only construct argv; the palette admits work.
use super::picker::choices::{Choice, Rows, draw_rows, matching};
use super::{
    documents as doc,
    file_browser::Browser,
    forms,
    mouse::{Hits, Target},
    state::State,
    theme::Theme,
};
use clap::Parser;
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    widgets::{Block, Borders, Clear, Paragraph},
};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    AddTest,
    AddProblem,
    Fetch,
    Run,
    Prepare,
}
#[derive(Clone, Debug)]
pub enum Kind {
    Text,
    Multiline,
    File,
    Check,
    Choice(Vec<String>),
    Multi(Vec<String>),
}
#[derive(Clone, Debug)]
pub struct Field {
    pub id: &'static str,
    pub label: &'static str,
    pub value: String,
    pub kind: Kind,
    pub advanced: bool,
    pub file: Option<PathBuf>,
    pub chosen: Vec<String>,
}
impl Field {
    fn new(id: &'static str, label: &'static str, kind: Kind, value: &str) -> Self {
        Self {
            id,
            label,
            kind,
            value: value.into(),
            advanced: false,
            file: None,
            chosen: Vec::new(),
        }
    }
    fn advanced(mut self) -> Self {
        self.advanced = true;
        self
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Field(usize),
    Browse(usize),
    Advanced,
    Details,
    Submit,
    Cancel,
    NewId,
    Replace,
}
#[derive(Clone, Debug)]
pub struct Choices {
    pub field: usize,
    pub query: String,
    pub selected: usize,
    pub values: Vec<String>,
    pub chosen: Vec<String>,
    pub multi: bool,
}
impl Choices {
    fn visible(&self) -> Vec<usize> {
        matching(
            self.values.iter().enumerate().map(|(i, value)| {
                (
                    i,
                    if value.is_empty() {
                        "Default / none".into()
                    } else {
                        value.clone()
                    },
                )
            }),
            &self.query,
        )
    }
}
#[derive(Clone, Debug)]
pub struct Form {
    pub task: Task,
    pub fields: Vec<Field>,
    pub focus: usize,
    pub scroll: usize,
    pub advanced: bool,
    pub details: bool,
    pub error: String,
    pub root: PathBuf,
    pub directory: PathBuf,
    pub problem: Option<String>,
    pub browser: Option<(usize, Browser)>,
    pub choices: Option<Choices>,
    pub collision: bool,
    pub replace: bool,
}
#[derive(Clone, Debug)]
pub enum Intent {
    None,
    Cancel,
    Run(Vec<String>),
}
impl Form {
    pub fn new(state: &State, task: Task) -> Self {
        let cwd = state
            .palette
            .cwd
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        let root = crate::workspace::find_root(&cwd).unwrap_or_else(|_| cwd.clone());
        let problem = if state.screen == super::state::Screen::Workspace {
            state.selected_problem().map(|p| p.id.clone())
        } else {
            state.problem.clone()
        };
        let directory = problem
            .as_deref()
            .filter(|_| !matches!(task, Task::AddProblem | Task::Fetch))
            .and_then(|id| crate::selection::resolve(&root, &cwd, Some(id)).ok())
            .map_or_else(|| root.clone(), |p| p.dir);
        let values = |kind| {
            crate::completion_values::candidates(Some(&directory), false, kind)
                .into_iter()
                .map(|v| v.value)
                .collect::<Vec<_>>()
        };
        let mut request =
            crate::workspace_files::request(&root, &cwd, &directory, state.palette.config.clone());
        if matches!(task, Task::AddProblem | Task::Fetch) {
            request.problem_file = None;
        }
        let loaded = crate::config::load_config(&request);
        let mut judge_policy = loaded.target().ok().and_then(|t| t.judge_limits);
        if let Some(policy) = &mut judge_policy {
            policy.override_modes(state.judge_limits);
        }
        let mut profiles = vec![String::new()];
        if let Ok(target) = loaded.target() {
            if let Some(configured) = loaded
                .merged()
                .language(&target.language.value)
                .and_then(|l| l.profiles())
            {
                profiles.extend(configured.keys().cloned());
            }
        }
        let language_values = loaded
            .merged()
            .languages()
            .map(|l| l.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let fields = match task {
            Task::AddTest => vec![
                Field::new("id", "Test ID", Kind::Text, ""),
                Field::new(
                    "input",
                    "Input (exact text; Enter adds a newline)",
                    Kind::Multiline,
                    "",
                ),
                Field::new(
                    "answer",
                    "Expected output (exact text; Enter adds a newline)",
                    Kind::Multiline,
                    "",
                ),
                Field::new("enabled", "Enabled", Kind::Check, "true"),
                Field::new("group", "Scoring group (optional)", Kind::Text, "").advanced(),
            ],
            Task::AddProblem => {
                let mut contests = vec![String::new()];
                contests.extend(values(crate::completion_values::Kind::Contests));
                let mut languages = vec![String::new()];
                languages.extend(language_values);
                vec![
                    Field::new("name", "Name", Kind::Text, ""),
                    Field::new("title", "Title", Kind::Text, ""),
                    Field::new(
                        "contest",
                        "Contest (none allowed)",
                        Kind::Choice(contests),
                        "",
                    ),
                    Field::new(
                        "language",
                        "Language (configured default)",
                        Kind::Choice(languages),
                        "",
                    ),
                    Field::new(
                        "template",
                        "Template",
                        Kind::Choice(vec![
                            "Configured template".into(),
                            "No template".into(),
                            "Choose file…".into(),
                        ]),
                        "Configured template",
                    ),
                    Field::new("label", "Contest label (optional)", Kind::Text, "").advanced(),
                ]
            }
            Task::Fetch => vec![
                Field::new("url", "Problem or contest URL", Kind::Text, ""),
                Field::new(
                    "html",
                    "Saved HTML file (optional; URL identifies the page)",
                    Kind::File,
                    "",
                ),
                Field::new(
                    "empty",
                    "Create an empty problem if fetching fails",
                    Kind::Check,
                    "",
                ),
                Field::new("offline", "Use cached pages only", Kind::Check, "").advanced(),
            ],
            Task::Run => vec![
                Field::new(
                    "tests",
                    "Tests (default: all enabled)",
                    Kind::Multi(values(crate::completion_values::Kind::Cases)),
                    "",
                ),
                Field::new(
                    "deadline",
                    "Local deadline (default: configured)",
                    Kind::Text,
                    "",
                ),
                Field::new(
                    "judge_time",
                    "Judge time",
                    Kind::Choice(vec!["off".into(), "warn".into(), "enforce".into()]),
                    judge_policy
                        .as_ref()
                        .map_or("warn", |p| p.time.mode.as_str()),
                ),
                Field::new(
                    "judge_memory",
                    "Judge memory",
                    Kind::Choice(vec!["off".into(), "warn".into(), "enforce".into()]),
                    judge_policy
                        .as_ref()
                        .map_or("warn", |p| p.memory.mode.as_str()),
                ),
                Field::new(
                    "jobs",
                    "Parallel jobs",
                    Kind::Choice((1..=4).map(|n| n.to_string()).collect()),
                    "1",
                ),
                Field::new(
                    "profile",
                    "Profile (configured default)",
                    Kind::Choice(profiles),
                    "",
                ),
                Field::new("debug", "Debug", Kind::Check, "").advanced(),
                Field::new("no_cache", "No cache", Kind::Check, "").advanced(),
            ],
            Task::Prepare => vec![
                Field::new(
                    "profile",
                    "Profile (configured default)",
                    Kind::Choice(profiles),
                    "",
                ),
                Field::new("test", "Test the prepared file first", Kind::Check, "true"),
                Field::new(
                    "copy",
                    "Copy to clipboard (otherwise only write file)",
                    Kind::Check,
                    "",
                ),
                Field::new("debug", "Debug", Kind::Check, "").advanced(),
            ],
        };
        let mut form = Self {
            task,
            fields,
            focus: 0,
            scroll: 0,
            advanced: false,
            details: false,
            error: String::new(),
            root,
            directory,
            problem,
            browser: None,
            choices: None,
            collision: false,
            replace: false,
        };
        if task == Task::AddTest {
            let id = form.next_id();
            form.field_mut("id").value = id;
        }
        form
    }
    pub fn title(&self) -> &'static str {
        match self.task {
            Task::AddTest => "Add test",
            Task::AddProblem => "Add local problem",
            Task::Fetch => "Fetch",
            Task::Run => "Run tests with options",
            Task::Prepare => "Prepare submission",
        }
    }
    fn button(&self) -> &'static str {
        match self.task {
            Task::AddTest => "Add test",
            Task::AddProblem => "Create",
            Task::Fetch => "Fetch",
            Task::Run => "Run",
            Task::Prepare => "Prepare",
        }
    }
    fn field(&self, id: &str) -> &Field {
        self.fields.iter().find(|f| f.id == id).expect("task field")
    }
    fn field_mut(&mut self, id: &str) -> &mut Field {
        self.fields
            .iter_mut()
            .find(|f| f.id == id)
            .expect("task field")
    }
    fn value(&self, id: &str) -> &str {
        &self.field(id).value
    }
    fn checked(&self, id: &str) -> bool {
        self.value(id) == "true"
    }
    fn next_id(&self) -> String {
        crate::tests_store::TestStore::new(self.directory.clone())
            .next_custom_id()
            .unwrap_or_else(|_| "custom-1".into())
    }
    pub fn controls(&self) -> Vec<Control> {
        let mut controls = Vec::new();
        for (i, f) in self.fields.iter().enumerate().filter(|(_, f)| !f.advanced) {
            controls.push(Control::Field(i));
            if self.browsable(f) {
                controls.push(Control::Browse(i));
            }
        }
        if self.collision {
            controls.extend([Control::NewId, Control::Replace]);
        }
        controls.push(Control::Advanced);
        if self.advanced {
            for (i, _) in self.fields.iter().enumerate().filter(|(_, f)| f.advanced) {
                controls.push(Control::Field(i));
            }
        }
        controls.extend([Control::Details, Control::Submit, Control::Cancel]);
        controls
    }
    fn browsable(&self, f: &Field) -> bool {
        matches!(
            (self.task, f.id),
            (Task::AddTest, "input" | "answer")
                | (Task::Fetch, "html")
                | (Task::AddProblem, "template")
        )
    }
    pub fn argv(&mut self) -> doc::Result<Vec<String>> {
        self.error.clear();
        if self.task == Task::Fetch
            && self.value("url").is_empty()
            && let Some(path) = self.field("html").file.clone()
        {
            match saved_url(&path) {
                Ok(url) => self.field_mut("url").value = url,
                Err(error) => {
                    self.error = error.clone();
                    return Err(error);
                }
            }
        }
        let result = self.build(true);
        if let Err(error) = &result {
            self.error.clone_from(error);
        }
        result
    }
    fn build(&mut self, validate: bool) -> doc::Result<Vec<String>> {
        if validate {
            for field in &self.fields {
                if let Some(path) = &field.file {
                    if !path.is_file() {
                        return Err(format!("{}: choose an existing regular file", field.label));
                    }
                }
            }
        }
        let mut argv = Vec::new();
        if matches!(self.task, Task::AddTest | Task::Run | Task::Prepare) {
            argv.extend([
                "--problem".into(),
                if validate {
                    self.problem.clone().ok_or("No problem selected")?
                } else {
                    self.problem.clone().unwrap_or_default()
                },
            ]);
        }
        match self.task {
            Task::AddTest => {
                if validate {
                    crate::names::Identifier::new(self.value("id"))
                        .map_err(|e| format!("Test ID: {e}"))?;
                }
                if validate && self.value("input").is_empty() && self.field("input").file.is_none()
                {
                    return Err("Input is required; type exact text or import a file".into());
                }
                if validate {
                    let catalog =
                        crate::tests_store::TestStore::new(self.directory.clone()).catalog()?;
                    self.collision = catalog.entries.iter().any(|e| {
                        crate::names::collision_key(e.id.as_str())
                            == crate::names::collision_key(self.value("id"))
                    });
                    if self.collision && !self.replace {
                        return Err(
                        "Test ID already exists. Choose Pick a new ID or Replace, then Add test"
                            .into(),
                    );
                    }
                }
                argv.extend([
                    "test".into(),
                    "add".into(),
                    "--id".into(),
                    self.value("id").into(),
                ]);
                for id in ["input", "answer"] {
                    let field = self.field(id);
                    if let Some(path) = &field.file {
                        argv.extend([
                            format!("--{id}"),
                            path.to_str()
                                .ok_or("Path cannot be represented as a CLI argument")?
                                .into(),
                        ]);
                    } else {
                        argv.push(format!("--{id}-text={}", field.value));
                    }
                }
                if !self.checked("enabled") {
                    argv.push("--disabled".into());
                }
                if self.replace {
                    argv.push("--replace".into());
                }
                if !self.value("group").is_empty() {
                    argv.extend(["--group".into(), self.value("group").into()]);
                }
            }
            Task::AddProblem => {
                if validate {
                    let name = crate::names::Identifier::new(self.value("name"))
                        .map_err(|e| format!("Name: {e}"))?;
                    let identity = crate::names::ProblemIdentity::local(name);
                    let destination = crate::workspace::layout::problem(&self.root, &identity)
                        .map_err(|e| e.to_string())?;
                    crate::workspace::layout::check_creation_key(&self.root, "problems", &identity)
                        .map_err(|e| e.to_string())?;
                    if std::fs::symlink_metadata(&destination).is_ok() {
                        return Err(format!(
                            "Destination already exists: {}",
                            self.relative(&destination)
                        ));
                    }
                }
                argv.extend(["add".into(), self.value("name").into()]);
                for id in ["title", "contest", "language", "label"] {
                    if !self.value(id).is_empty() {
                        argv.push(format!("--{id}={}", self.value(id)));
                    }
                }
                if let Some(path) = &self.field("template").file {
                    argv.extend([
                        "--template".into(),
                        path.to_str().ok_or("Template path is not Unicode")?.into(),
                    ]);
                } else if self.value("template") == "No template" {
                    argv.push("--no-template".into());
                } else if validate && self.value("template") == "Choose file…" {
                    return Err("Choose a template file".into());
                }
            }
            Task::Fetch => {
                if validate && self.value("url").is_empty() {
                    return Err("A problem or contest URL is required (also for saved HTML)".into());
                }
                if validate {
                    crate::sites::resolve(self.value("url")).map_err(|e| format!("URL: {e}"))?;
                }
                argv.extend([
                    "fetch".into(),
                    self.value("url").into(),
                    "--json".into(),
                    "--no-switch".into(),
                ]);
                if let Some(path) = &self.field("html").file {
                    argv.extend([
                        "--from-html".into(),
                        path.to_str().ok_or("HTML path is not Unicode")?.into(),
                    ]);
                }
                if self.checked("empty") {
                    argv.push("--create-on-failure".into());
                }
                if self.checked("offline") {
                    argv.push("--offline".into());
                }
            }
            Task::Run => {
                argv.push("test".into());
                for id in &self.field("tests").chosen {
                    argv.extend(["--case".into(), id.clone()]);
                }
                argv.push(format!("--jobs={}", self.value("jobs")));
                argv.push(format!("--judge-time={}", self.value("judge_time")));
                argv.push(format!("--judge-memory={}", self.value("judge_memory")));
                if !self.value("deadline").is_empty() {
                    if validate {
                        crate::config::parse_deadline(self.value("deadline"))
                            .map_err(str::to_owned)?;
                    }
                    argv.push(format!("--deadline={}", self.value("deadline")));
                }
                self.profile_args(&mut argv);
                if self.checked("no_cache") {
                    argv.push("--no-cache".into());
                }
                argv.push("--events".into());
            }
            Task::Prepare => {
                argv.push("submit-prep".into());
                self.profile_args(&mut argv);
                argv.push(
                    if self.checked("test") {
                        "--test"
                    } else {
                        "--no-test"
                    }
                    .into(),
                );
                argv.push(
                    if self.checked("copy") {
                        "--copy"
                    } else {
                        "--no-copy"
                    }
                    .into(),
                );
                argv.push("--events".into());
            }
        }
        if validate {
            let cli = crate::cli::Cli::try_parse_from(
                std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
            )
            .map_err(|e| e.to_string())?;
            cli.validate_surfaces().map_err(|e| e.to_string())?;
        }
        Ok(argv)
    }
    fn profile_args(&self, argv: &mut Vec<String>) {
        if !self.value("profile").is_empty() {
            argv.push(format!("--profile={}", self.value("profile")));
        }
        if self.checked("debug") {
            argv.push("--debug".into());
        }
    }
    fn relative(&self, path: &std::path::Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }
    pub fn activate(&mut self, control: Control) -> Intent {
        match control {
            Control::Cancel => return Intent::Cancel,
            Control::Submit => {
                if let Ok(argv) = self.argv() {
                    return Intent::Run(argv);
                }
            }
            Control::Advanced => {
                self.advanced = !self.advanced;
            }
            Control::Details => {
                self.details = !self.details;
            }
            Control::NewId => {
                let id = self.next_id();
                self.field_mut("id").value = id;
                self.replace = false;
                self.collision = false;
                self.error.clear();
            }
            Control::Replace => {
                self.replace = !self.replace;
                self.error =
                    "Replacement will require Apply / Cancel; previous data files are retained"
                        .into();
            }
            Control::Browse(i) => {
                self.browser = Some((i, Browser::new(self.root.clone(), self.directory.clone())))
            }
            Control::Field(i) => match &self.fields[i].kind {
                Kind::Check => {
                    self.fields[i].value = if self.fields[i].value.is_empty() {
                        "true".into()
                    } else {
                        String::new()
                    }
                }
                Kind::Choice(values) | Kind::Multi(values) => {
                    self.choices = Some(Choices {
                        field: i,
                        query: String::new(),
                        selected: 0,
                        values: values.clone(),
                        chosen: if matches!(self.fields[i].kind, Kind::Multi(_))
                            && self.fields[i].chosen.is_empty()
                        {
                            crate::tests_store::TestStore::new(self.directory.clone())
                                .catalog()
                                .map(|catalog| {
                                    catalog
                                        .entries
                                        .into_iter()
                                        .filter(|entry| entry.enabled)
                                        .map(|entry| entry.id.to_string())
                                        .collect()
                                })
                                .unwrap_or_default()
                        } else {
                            self.fields[i].chosen.clone()
                        },
                        multi: matches!(self.fields[i].kind, Kind::Multi(_)),
                    })
                }
                Kind::Multiline => {
                    self.fields[i].file = None;
                    self.fields[i].value.push('\n');
                }
                Kind::File => {
                    self.browser =
                        Some((i, Browser::new(self.root.clone(), self.directory.clone())));
                }
                Kind::Text => {}
            },
        }
        self.focus = self.focus.min(self.controls().len() - 1);
        Intent::None
    }
    pub fn paste(&mut self, text: &str) {
        if let Some((_, browser)) = self.browser.as_mut() {
            browser.query.push_str(text);
            browser.selected = 0;
            return;
        }
        if let Some(choices) = self.choices.as_mut() {
            choices.query.push_str(text);
            choices.selected = 0;
            return;
        }
        if let Some(Control::Field(i)) = self.controls().get(self.focus).copied() {
            if matches!(self.fields[i].kind, Kind::Text | Kind::Multiline) {
                self.fields[i].file = None;
                self.fields[i].value.push_str(text);
                self.changed(i);
            }
        }
    }
    pub fn key(&mut self, key: KeyEvent) -> Intent {
        if self.browser.is_some() {
            return self.browser_key(key);
        }
        if self.choices.is_some() {
            return self.choice_key(key);
        }
        let controls = self.controls();
        let control = controls[self.focus.min(controls.len() - 1)];
        match key.code {
            KeyCode::Esc => return Intent::Cancel,
            KeyCode::Tab | KeyCode::Down => {
                self.focus = (self.focus + 1) % controls.len();
                self.scroll = 0;
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = (self.focus + controls.len() - 1) % controls.len();
                self.scroll = 0;
            }
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::Enter => return self.activate(control),
            KeyCode::Char(' ') if matches!(control, Control::Field(i) if matches!(self.fields[i].kind, Kind::Check | Kind::Choice(_) | Kind::Multi(_))) =>
            {
                return self.activate(control);
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Control::Field(i) = control {
                    if matches!(self.fields[i].kind, Kind::Text | Kind::Multiline) {
                        self.fields[i].file = None;
                        self.fields[i].value.push(c);
                        self.changed(i);
                    }
                }
            }
            KeyCode::Backspace => {
                if let Control::Field(i) = control {
                    self.fields[i].file = None;
                    self.fields[i].value.pop();
                    self.changed(i);
                }
            }
            _ => {}
        }
        Intent::None
    }
    fn changed(&mut self, i: usize) {
        self.error.clear();
        if self.fields[i].id == "id" {
            self.replace = false;
            self.collision = false;
        }
    }
    fn browser_key(&mut self, key: KeyEvent) -> Intent {
        let (field, browser) = self.browser.as_mut().expect("browser");
        match key.code {
            KeyCode::Esc => {
                self.browser = None;
            }
            KeyCode::Enter => {
                if let Some(path) = browser.choose() {
                    let field = *field;
                    self.fields[field].file = Some(path.clone());
                    self.browser = None;
                    self.error.clear();
                    if self.task == Task::Fetch
                        && self.fields[field].id == "html"
                        && self.value("url").is_empty()
                    {
                        match saved_url(&path) {
                            Ok(url) => self.field_mut("url").value = url,
                            Err(error) => self.error = error,
                        }
                    }
                }
            }
            KeyCode::Down => {
                browser.selected =
                    (browser.selected + 1).min(browser.visible().len().saturating_sub(1))
            }
            KeyCode::Up => browser.selected = browser.selected.saturating_sub(1),
            KeyCode::Backspace => {
                browser.query.pop();
                browser.selected = 0;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                browser.query.push(c);
                browser.selected = 0;
            }
            _ => {}
        }
        Intent::None
    }
    fn choice_key(&mut self, key: KeyEvent) -> Intent {
        let choices = self.choices.as_mut().expect("choices");
        match key.code {
            KeyCode::Esc => self.choices = None,
            KeyCode::Down => {
                choices.selected =
                    (choices.selected + 1).min(choices.visible().len().saturating_sub(1))
            }
            KeyCode::Up => choices.selected = choices.selected.saturating_sub(1),
            KeyCode::Char(' ') if choices.multi => {
                if let Some(i) = choices.visible().get(choices.selected) {
                    let value = &choices.values[*i];
                    if choices.chosen.contains(value) {
                        choices.chosen.retain(|v| v != value);
                    } else {
                        choices.chosen.push(value.clone());
                    }
                }
            }
            KeyCode::Enter => {
                let field = choices.field;
                if choices.multi {
                    if choices.chosen.is_empty() {
                        self.error =
                            "Choose at least one test, or Cancel to keep the default".into();
                        return Intent::None;
                    }
                    self.fields[field].chosen.clone_from(&choices.chosen);
                } else if let Some(i) = choices.visible().get(choices.selected) {
                    self.fields[field].value.clone_from(&choices.values[*i]);
                    self.fields[field].file = None;
                }
                let browse = self.fields[field].id == "template"
                    && self.fields[field].value == "Choose file…";
                self.choices = None;
                if browse {
                    self.activate(Control::Browse(field));
                }
            }
            KeyCode::Backspace => {
                choices.query.pop();
                choices.selected = 0;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                choices.query.push(c);
                choices.selected = 0;
            }
            _ => {}
        }
        Intent::None
    }
    fn note(&self) -> String {
        match self.task {
            Task::AddProblem => crate::names::Identifier::new(self.value("name")).ok().and_then(|id| crate::workspace::layout::problem(&self.root, &crate::names::ProblemIdentity::local(id)).ok()).map_or_else(|| "Destination: enter a name".into(), |path| format!("Destination: {}{}", self.relative(&path), if std::fs::symlink_metadata(path).is_ok() { " — already exists; choose another name" } else { "" })),
            Task::Fetch => match crate::sites::resolve(self.value("url")) { Ok(crate::sites::Resolved::Problem(value)) => format!("Detected problem: {}", value.identity),
                Ok(crate::sites::Resolved::Contest(value)) => format!("Detected contest: {}", value.identity),
                Ok(crate::sites::Resolved::Section(value)) => format!("Detected section: {}", value.task.as_ref().map_or("CSES problem set", |p| p.url.as_str())), Err(_) => "Detection: enter a supported problem or contest URL".into() },
            Task::Prepare => "Prepared means a local file; preparation, testing and copying are reported separately.".into(),
            Task::AddTest => "Text is kept exactly, including whitespace and trailing newlines. Tab moves to buttons.".into(),
            Task::Run => "Choose tests to override all enabled tests; disabled tests may be selected explicitly.".into(),
        }
    }
}

pub fn draw(
    form: &Form,
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    config: Option<&std::path::Path>,
    hits: &Hits,
) {
    frame.render_widget(
        Block::default()
            .title(format!(
                " {} | Tab move · Enter activates focused control ",
                form.title()
            ))
            .borders(Borders::ALL)
            .border_set(theme.borders())
            .style(theme.text()),
        area,
    );
    let inner = super::mouse::inner(area);
    let mut rows: Vec<(Option<usize>, String)> = Vec::new();
    rows.extend(
        forms::lines(&form.note(), inner.width)
            .into_iter()
            .map(|line| (None, line)),
    );
    if !form.error.is_empty() {
        rows.extend(
            forms::lines(&format!("ERROR: {}", doc::clean(&form.error)), inner.width)
                .into_iter()
                .map(|line| (None, line)),
        );
    }
    let controls = form.controls();
    let mut focused_line = 0;
    for (index, control) in controls.iter().enumerate() {
        if index == form.focus {
            focused_line = rows.len();
        }
        let prefix = if index == form.focus { "> " } else { "  " };
        let text = match control {
            Control::Field(i) => {
                let f = &form.fields[*i];
                let value = if let Some(path) = &f.file {
                    format!("File: {}", form.relative(path))
                } else {
                    match &f.kind {
                        Kind::Check => {
                            if f.value.is_empty() {
                                "[ ]".into()
                            } else {
                                "[x]".into()
                            }
                        }
                        Kind::Multi(_) => {
                            if f.chosen.is_empty() {
                                "All enabled".into()
                            } else {
                                f.chosen.join(", ")
                            }
                        }
                        Kind::Choice(_) => format!(
                            "[ {} v ]",
                            if f.value.is_empty() {
                                "Default / none"
                            } else {
                                &f.value
                            }
                        ),
                        Kind::File => "[ Choose file ]".into(),
                        Kind::Multiline => f
                            .value
                            .split('\n')
                            .map(doc::clean)
                            .collect::<Vec<_>>()
                            .join("\n    "),
                        _ => doc::clean(&f.value),
                    }
                };
                format!("{prefix}{}: {value}", f.label)
            }
            Control::Browse(i) => {
                format!("{prefix}[ Browse / import {} file ]", form.fields[*i].id)
            }
            Control::Advanced => format!(
                "{prefix}[ {} Advanced ]",
                if form.advanced { "-" } else { "+" }
            ),
            Control::Details => format!(
                "{prefix}[ {} Command details ]",
                if form.details { "-" } else { "+" }
            ),
            Control::Submit => format!("{prefix}[ {} ]", form.button()),
            Control::Cancel => format!("{prefix}[ Cancel ]"),
            Control::NewId => format!("{prefix}[ Pick a new ID ]"),
            Control::Replace => format!(
                "{prefix}[ {} Replace existing ID ]",
                if form.replace { "x" } else { " " }
            ),
        };
        // Keep arbitrary multiline data escaped for display, without changing its stored text.
        rows.extend(
            forms::lines(&text, inner.width)
                .into_iter()
                .map(|line| (Some(index), line)),
        );
        if *control == Control::Details && form.details {
            // Preview does not validate or mutate the live form.
            let argv = preview_argv(form);
            rows.extend(
                forms::lines(&forms::preview(&argv, config), inner.width)
                    .into_iter()
                    .map(|line| (None, line)),
            );
        }
    }
    let capacity = usize::from(inner.height);
    let start = focused_line
        .saturating_sub(capacity.saturating_sub(3))
        .saturating_add(form.scroll)
        .min(rows.len().saturating_sub(capacity));
    for (offset, (index, text)) in rows.into_iter().skip(start).take(capacity).enumerate() {
        let rect = Rect::new(inner.x, inner.y + offset as u16, inner.width, 1);
        frame.render_widget(
            Paragraph::new(text).style(if index == Some(form.focus) {
                theme.accent()
            } else {
                theme.text()
            }),
            rect,
        );
        if let Some(index) = index {
            hits.add(rect, Target::TaskControl, Some(index));
        }
    }
    if let Some((_, browser)) = &form.browser {
        let values = browser
            .visible()
            .iter()
            .map(|i| {
                let entry = &browser.entries[*i];
                Choice {
                    id: entry.label.clone(),
                    label: format!(
                        "{}{}",
                        entry.label,
                        if entry.directory {
                            std::path::MAIN_SEPARATOR_STR
                        } else {
                            ""
                        }
                    ),
                    detail: browser.relative(&entry.path),
                    checked: false,
                }
            })
            .collect::<Vec<_>>();
        draw_picker(
            frame,
            area,
            theme,
            hits,
            &format!(
                "File browser · {} · {}",
                browser.relative(&browser.directory),
                browser.error
            ),
            &browser.query,
            &values,
            browser.selected,
            false,
        );
    }
    if let Some(choices) = &form.choices {
        let values = choices
            .visible()
            .iter()
            .map(|i| {
                let value = &choices.values[*i];
                Choice {
                    id: value.clone(),
                    label: if value.is_empty() {
                        "Default / none".into()
                    } else {
                        value.clone()
                    },
                    detail: String::new(),
                    checked: choices.chosen.contains(value),
                }
            })
            .collect::<Vec<_>>();
        draw_picker(
            frame,
            area,
            theme,
            hits,
            &format!(
                "{}{}",
                form.fields[choices.field].label,
                if form.error.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", form.error)
                }
            ),
            &choices.query,
            &values,
            choices.selected,
            choices.multi,
        );
    }
}
fn preview_argv(form: &Form) -> Vec<String> {
    let mut copy = form.clone();
    copy.build(false)
        .unwrap_or_else(|error| vec![format!("Incomplete: {error}")])
}
#[allow(clippy::too_many_arguments)]
fn draw_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    hits: &Hits,
    title: &str,
    query: &str,
    values: &[Choice],
    selected: usize,
    multi: bool,
) {
    let width = area.width.saturating_sub(4).min(88);
    let height = area.height.saturating_sub(4).min(20);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Block::default()
            .title(doc::clean(title))
            .borders(Borders::ALL)
            .style(theme.text()),
        popup,
    );
    hits.add(area, Target::TaskOverlay, None);
    let inner = super::mouse::inner(popup);
    frame.render_widget(
        Paragraph::new(format!("Filter: {}", doc::clean(query))).style(theme.accent()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let body = Rect::new(
        inner.x,
        inner.y.saturating_add(1),
        inner.width,
        inner.height.saturating_sub(3),
    );
    draw_rows(
        frame,
        body,
        Rows {
            rows: values,
            selected,
            query,
            multi,
            target: Target::TaskOverlay,
        },
        hits,
        theme,
    );
    let rect = Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1);
    frame.render_widget(
        Paragraph::new(if multi {
            "[ Apply ]  [ Cancel ] · Space / click toggles"
        } else {
            "[ Choose ] [ Cancel ] · Enter opens directory / chooses file"
        })
        .style(theme.accent()),
        rect,
    );
    hits.add(
        Rect::new(rect.x, rect.y, 10.min(rect.width), 1),
        Target::TaskOverlayAccept,
        None,
    );
    hits.add(
        Rect::new(
            rect.x + 11,
            rect.y,
            10.min(rect.width.saturating_sub(11)),
            1,
        ),
        Target::TaskOverlayCancel,
        None,
    );
}

/// Saved pages commonly retain a canonical URL or Open Graph URL. This is
/// read-only identity detection; the CLI remains responsible for importing it.
fn saved_url(path: &std::path::Path) -> doc::Result<String> {
    use std::io::Read;
    const CAP: u64 = 16 * 1024 * 1024;
    let file = crate::tests_store::open_regular(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > CAP {
        return Err("Enter the original URL to identify this large saved HTML page".into());
    }
    let document = crate::sites::Document::parse(&bytes, None)
        .map_err(|_| "Enter the original URL to identify this saved HTML page".to_owned())?;
    let canonical = document.elements().find_map(|element| {
        (element.is_tag("link")
            && element.attr("rel").is_some_and(|rel| {
                rel.split_ascii_whitespace()
                    .any(|part| part.eq_ignore_ascii_case("canonical"))
            }))
        .then(|| element.attr("href"))
        .flatten()
    });
    let url = canonical
        .or_else(|| {
            document.elements().find_map(|element| {
                (element.is_tag("meta")
                    && element
                        .attr("property")
                        .is_some_and(|value| value.eq_ignore_ascii_case("og:url")))
                .then(|| element.attr("content"))
                .flatten()
            })
        })
        .ok_or("No page URL in saved HTML; enter its original URL")?
        .trim()
        .to_owned();
    let crate::sites::Resolved::Problem(reference) = crate::sites::resolve(&url)
        .map_err(|_| "Enter a supported original problem URL".to_owned())?
    else {
        return Err("Saved HTML requires a problem URL".into());
    };
    crate::sites::supports_from_html(&reference).map_err(|e| e.to_string())?;
    Ok(url)
}

pub fn open_kind(name: &str) -> Option<Task> {
    Some(match name {
        "test-add" => Task::AddTest,
        "add" => Task::AddProblem,
        "fetch" => Task::Fetch,
        "test" => Task::Run,
        "submit-prep" => Task::Prepare,
        _ => return None,
    })
}
pub fn key(state: &mut State, key: KeyEvent) -> Vec<super::state::Effect> {
    state.dirty = true;
    let intent = state
        .flows
        .task
        .as_mut()
        .map_or(Intent::None, |form| form.key(key));
    dispatch(state, intent)
}
pub fn activate(state: &mut State, control: Control) -> Vec<super::state::Effect> {
    state.dirty = true;
    let intent = state
        .flows
        .task
        .as_mut()
        .map_or(Intent::None, |form| form.activate(control));
    dispatch(state, intent)
}
fn dispatch(state: &mut State, intent: Intent) -> Vec<super::state::Effect> {
    match intent {
        Intent::None => Vec::new(),
        Intent::Cancel => {
            state.flows.task = None;
            state.screen = state.flows.previous;
            Vec::new()
        }
        Intent::Run(argv) => match super::palette::prepare_argv(argv) {
            Ok(prepared) => {
                state.flows.task = None;
                state.screen = state.flows.previous;
                super::palette::execute(state, prepared)
            }
            Err(error) => {
                state.flows.task.as_mut().expect("task").error = error;
                Vec::new()
            }
        },
    }
}
pub fn mouse(
    state: &mut State,
    event: ratatui::crossterm::event::MouseEvent,
) -> Vec<super::state::Effect> {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};
    if matches!(
        event.kind,
        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
    ) {
        let form = state.flows.task.as_mut().expect("task");
        if form.browser.is_none() && form.choices.is_none() {
            form.scroll = if event.kind == MouseEventKind::ScrollDown {
                form.scroll.saturating_add(3)
            } else {
                form.scroll.saturating_sub(3)
            };
            state.dirty = true;
        }
        return Vec::new();
    }
    if event.kind != MouseEventKind::Down(MouseButton::Left) {
        return Vec::new();
    }
    let Some(hit) = state.mouse.hits.at(event.column, event.row) else {
        return Vec::new();
    };
    let form = state.flows.task.as_mut().expect("task");
    match hit.target {
        Target::TaskControl => {
            if let Some(index) = hit.index {
                form.focus = index;
                if let Some(control) = form.controls().get(index).copied() {
                    if !matches!(control, Control::Field(i) if matches!(form.fields[i].kind, Kind::Text | Kind::Multiline))
                    {
                        return activate(state, control);
                    }
                }
            }
        }
        Target::TaskOverlay => {
            if let Some(index) = hit.index {
                let multi = if let Some((_, browser)) = form.browser.as_mut() {
                    browser.selected = index;
                    false
                } else if let Some(choices) = form.choices.as_mut() {
                    choices.selected = index;
                    choices.multi
                } else {
                    return Vec::new();
                };
                return key(
                    state,
                    KeyEvent::new(
                        if multi {
                            KeyCode::Char(' ')
                        } else {
                            KeyCode::Enter
                        },
                        KeyModifiers::NONE,
                    ),
                );
            }
        }
        Target::TaskOverlayAccept => {
            return key(state, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        Target::TaskOverlayCancel => {
            return key(state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
        Target::Footer(action) => return super::menu::dispatch(state, action),
        _ => {}
    }
    state.dirty = true;
    Vec::new()
}

#[cfg(test)]
#[path = "task_forms_tests.rs"]
mod tests;
