use super::super::{
    actions::{Action, Context},
    bindings::Bindings,
};
use crate::{
    contests::{
        ContestEntry, Phase,
        interactive::{Request, Response, Session},
    },
    query::{CONTEST_FIELDS, Field, FieldKind, Item, Query},
    sites::Member,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::{ffi::OsString, time::Instant};

const TASK_FIELDS: &[Field] = &[
    Field {
        name: "label",
        kind: FieldKind::Exact,
    },
    Field {
        name: "title",
        kind: FieldKind::Fuzzy,
    },
];
#[derive(Debug, Default)]
pub(super) struct Search {
    pub text: String,
    accepted: String,
    pub selected: usize,
    pub list_focus: bool,
}
impl Search {
    fn edit(&mut self, key: KeyCode, fields: &[Field]) {
        match key {
            KeyCode::Backspace => {
                self.text.pop();
            }
            KeyCode::Char(c) if self.text.len() < 8192 => self.text.push(c),
            _ => {}
        }
        if Query::parse(&self.text, fields).is_ok() {
            self.accepted.clone_from(&self.text);
            self.selected = 0;
        }
    }
    fn query(&self, fields: &[Field]) -> Query {
        Query::parse(&self.accepted, fields).expect("accepted query")
    }
    pub fn line(&self, fields: &[Field]) -> String {
        let error = Query::parse(&self.text, fields)
            .err()
            .map(|error| format!("  {error}"))
            .unwrap_or_default();
        format!(
            "Query{}: {}{error}",
            if self.list_focus {
                " (Tab to edit)"
            } else {
                " (typing)"
            },
            self.text
        )
    }
    fn navigate(&mut self, action: Action, count: usize, page: usize) {
        let last = count.saturating_sub(1);
        self.selected = match action {
            Action::Move { down: true } => self.selected.saturating_add(1).min(last),
            Action::Move { down: false } => self.selected.saturating_sub(1),
            Action::Page { down: true } => self.selected.saturating_add(page).min(last),
            Action::Page { down: false } => self.selected.saturating_sub(page),
            Action::Boundary { last: true } => last,
            Action::Boundary { last: false } => 0,
            _ => self.selected,
        };
    }
}
#[derive(Debug)]
pub(super) struct Task {
    pub label: String,
    pub title: String,
    pub identity: String,
    pub selected: bool,
}
#[derive(Debug)]
pub(super) struct Tasks {
    pub contest: ContestEntry,
    pub rows: Vec<Task>,
    pub search: Search,
    pub loaded: bool,
}
impl Tasks {
    fn load(&mut self, members: Vec<Member>) {
        self.rows = members
            .into_iter()
            .map(|member| Task {
                label: member.label,
                title: member.title.unwrap_or_default(),
                identity: member.problem.identity.to_string(),
                selected: true,
            })
            .collect();
        self.loaded = true;
    }
    pub fn visible(&self) -> Vec<usize> {
        let query = self.search.query(TASK_FIELDS);
        let zone = crate::organisation_dates::zone_for_dates(false);
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let mut item = Item::new(&format!("{} {}", row.label, row.title));
                item.set("label", [row.label.clone()]);
                item.title(&row.title);
                query.score(&item, &zone).map(|_| i)
            })
            .collect()
    }
    pub fn query_line(&self) -> String {
        self.search.line(TASK_FIELDS)
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Effect {
    None,
    Quit,
    Refresh,
    OpenUrl(String),
    Older,
    Enumerate,
    Fetch { args: Vec<OsString>, first: String },
}
#[derive(Debug)]
pub(super) struct Picker {
    pub session: Session,
    pub links: crate::ui::hyperlinks::Links,
    pub search: Search,
    pub tasks: Option<Tasks>,
    pub bindings: Bindings,
    pub note: String,
    pub busy: bool,
    pub loading_older: bool,
    pub searching_older: bool,
    pub auto_older: bool,
    pub page: usize,
}
impl Picker {
    pub fn new(session: Session, bindings: Bindings) -> Self {
        let text = session.args.query.clone().unwrap_or_default();
        let accepted = if Query::parse(&text, CONTEST_FIELDS).is_ok() {
            text.clone()
        } else {
            String::new()
        };
        Self {
            session,
            links: Default::default(),
            search: Search {
                text,
                accepted,
                ..Search::default()
            },
            tasks: None,
            bindings,
            note: String::new(),
            busy: false,
            loading_older: false,
            searching_older: false,
            auto_older: false,
            page: 10,
        }
    }
    pub fn context(&self) -> Context {
        if self.tasks.is_some() {
            Context::Tasks
        } else {
            Context::Contests
        }
    }
    pub fn kind(&self) -> &'static str {
        if self.session.args.gym {
            "gym"
        } else {
            "contest"
        }
    }
    pub fn visible(&self) -> Vec<ContestEntry> {
        let query = self.search.query(CONTEST_FIELDS);
        let zone = crate::organisation_dates::zone_for_dates(true);
        crate::contests::select(
            self.session.index.entries.clone(),
            &self.session.args,
            self.kind(),
            Some(&query),
            &zone,
        )
    }
    pub fn can_load(&self) -> bool {
        self.session.args.site == "atcoder"
            && !self.session.offline
            && !self.session.index.archive_complete
    }
    pub fn background(&self) -> bool {
        if self.busy
            || self.tasks.is_some()
            || !self.can_load()
            || Query::parse(&self.search.text, CONTEST_FIELDS).is_err()
        {
            return false;
        }
        let rows = self.visible();
        (self.searching_older && rows.is_empty())
            || (self.auto_older
                && !rows.is_empty()
                && self.search.selected == rows.len() - 1
                && rows.last().is_some_and(|row| row.phase == Phase::Ended))
    }
    pub fn key(&mut self, key: KeyEvent) -> Effect {
        if key.kind == KeyEventKind::Release {
            return Effect::None;
        }
        let fields = if self.tasks.is_some() {
            TASK_FIELDS
        } else {
            CONTEST_FIELDS
        };
        let search = self
            .tasks
            .as_mut()
            .map_or(&mut self.search, |tasks| &mut tasks.search);
        let printable = matches!(key.code, KeyCode::Char(_))
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if key.code == KeyCode::Backspace || (printable && !search.list_focus) {
            search.edit(key.code, fields);
            self.bindings.clear_pending();
            self.searching_older = false;
            self.auto_older = false;
            self.note.clear();
            return Effect::None;
        }
        let context = self.context();
        let targets = self.bindings.press(context, key.into(), Instant::now());
        if targets.is_empty() && printable && self.bindings.hint().is_none() {
            let search = self
                .tasks
                .as_mut()
                .map_or(&mut self.search, |tasks| &mut tasks.search);
            search.list_focus = false;
            search.edit(key.code, fields);
            self.auto_older = false;
        }
        self.targets(targets)
    }
    pub fn targets(&mut self, targets: Vec<crate::config::keys::Target>) -> Effect {
        for target in targets {
            match target {
                crate::config::keys::Target::Action(action) => {
                    let effect = self.apply(action);
                    if effect != Effect::None {
                        return effect;
                    }
                }
                crate::config::keys::Target::Mode(mode) => self.bindings.enter_mode(mode),
                crate::config::keys::Target::Command(_) => {
                    self.note = "command bindings are unavailable in this picker".into()
                }
                crate::config::keys::Target::None => {}
            }
        }
        Effect::None
    }
    pub fn apply(&mut self, action: Action) -> Effect {
        self.note.clear();
        match action {
            Action::Back => {
                if self.tasks.take().is_none() {
                    return Effect::Quit;
                }
                self.bindings.clear_pending();
                self.searching_older = false;
            }
            Action::Quit | Action::Interrupt => return Effect::Quit,
            Action::Focus => {
                let search = self
                    .tasks
                    .as_mut()
                    .map_or(&mut self.search, |tasks| &mut tasks.search);
                search.list_focus = !search.list_focus;
            }
            Action::OpenUrl => {
                let url = self
                    .tasks
                    .as_ref()
                    .map(|tasks| tasks.contest.url.clone())
                    .or_else(|| {
                        self.visible()
                            .get(self.search.selected)
                            .map(|entry| entry.url.clone())
                    });
                match url {
                    Some(url) => match crate::ui::browser::validate(&url) {
                        Ok(()) => return Effect::OpenUrl(url),
                        Err(reason) => self.note = format!("could not open browser: {reason}"),
                    },
                    None => self.note = "no URL for this problem".into(),
                }
            }
            Action::Refresh if self.tasks.is_none() && !self.busy => return Effect::Refresh,
            Action::Open if !self.busy => {
                if let Some(tasks) = &self.tasks {
                    if self.session.workspace.is_none() {
                        self.note = "open a workspace to fetch (cpf init)".into();
                    } else if tasks.loaded {
                        let selected: Vec<_> =
                            tasks.rows.iter().filter(|row| row.selected).collect();
                        if let Some(first) = selected.first() {
                            let mut args = vec![
                                "fetch".into(),
                                tasks.contest.url.clone().into(),
                                "--no-switch".into(),
                            ];
                            if self.session.offline {
                                args.push("--offline".into());
                            }
                            if selected.len() != tasks.rows.len() {
                                for row in &selected {
                                    args.extend(["--only".into(), row.label.clone().into()]);
                                }
                            }
                            return Effect::Fetch {
                                args,
                                first: first.identity.clone(),
                            };
                        }
                        self.note = "select at least one task".into();
                    }
                } else {
                    let rows = self.visible();
                    if let Some(entry) = rows.get(self.search.selected) {
                        if !entry.fetchable {
                            self.note = if entry.phase == Phase::Upcoming {
                                "upcoming contest has no tasks yet"
                            } else {
                                "contest is not fetchable"
                            }
                            .into();
                        } else {
                            self.tasks = Some(Tasks {
                                contest: entry.clone(),
                                rows: Vec::new(),
                                search: Search::default(),
                                loaded: false,
                            });
                            return Effect::Enumerate;
                        }
                    } else if self.can_load() {
                        self.searching_older = true;
                        return Effect::Older;
                    }
                }
            }
            Action::ToggleValue => {
                if let Some(tasks) = &mut self.tasks
                    && let Some(&i) = tasks.visible().get(tasks.search.selected)
                {
                    tasks.rows[i].selected = !tasks.rows[i].selected;
                }
            }
            Action::SelectAll | Action::SelectNone => {
                if let Some(tasks) = &mut self.tasks {
                    for row in &mut tasks.rows {
                        row.selected = action == Action::SelectAll;
                    }
                }
            }
            Action::Move { .. } | Action::Page { .. } | Action::Boundary { .. } => {
                if let Some(tasks) = &mut self.tasks {
                    let count = tasks.visible().len();
                    tasks.search.navigate(action, count, self.page);
                } else {
                    let count = self.visible().len();
                    self.search.navigate(action, count, self.page);
                    self.auto_older = true;
                }
            }
            _ => {}
        }
        Effect::None
    }
    pub fn request(&mut self, effect: Effect) -> Option<Request> {
        if self.busy {
            return None;
        }
        let request = match effect {
            Effect::Refresh => {
                self.note = "Refreshing contests…".into();
                Request::Refresh
            }
            Effect::Older => {
                self.loading_older = true;
                Request::Older
            }
            Effect::Enumerate => Request::Tasks(self.tasks.as_ref()?.contest.clone()),
            _ => return None,
        };
        self.busy = true;
        Some(request)
    }
    pub fn response(&mut self, response: Response) {
        self.busy = false;
        self.loading_older = false;
        match response {
            Response::Index(index) => {
                self.note.clear();
                self.session.index = index;
                if !self.visible().is_empty() {
                    self.searching_older = false;
                }
                self.search.selected = self
                    .search
                    .selected
                    .min(self.visible().len().saturating_sub(1));
            }
            Response::Tasks { identity, result } => {
                if let Some(tasks) = &mut self.tasks
                    && tasks.contest.identity == identity
                {
                    match result {
                        Ok(members) if members.is_empty() => {
                            self.tasks = None;
                            self.note = "contest has no tasks yet".into();
                        }
                        Ok(members) => tasks.load(members),
                        Err(error) => {
                            self.tasks = None;
                            self.note = error.to_string();
                        }
                    }
                }
            }
            Response::Error(error) => {
                self.note = error;
                self.searching_older = false;
                self.auto_older = false;
            }
        }
    }
    pub fn age(&self) -> String {
        if self.session.offline {
            return "offline".into();
        }
        self.session
            .index
            .refreshed_at
            .as_ref()
            .and_then(|value| value.parse::<jiff::Timestamp>().ok())
            .map(|last| {
                let seconds = (jiff::Timestamp::now().as_second() - last.as_second()).max(0);
                if seconds < 60 {
                    "updated just now".into()
                } else if seconds < 3600 {
                    format!("updated {} min ago", seconds / 60)
                } else {
                    format!("updated {} h ago", seconds / 3600)
                }
            })
            .unwrap_or_else(|| "not updated".into())
    }
}
