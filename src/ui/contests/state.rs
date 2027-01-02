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
    pub confirmation: Option<Box<crate::ui::state::State>>,
    fetch_pending: Option<(Vec<OsString>, String)>,
    fetch_signature: String,
    pub menu: Option<Box<crate::ui::menu::Menu>>,
    pub hits: crate::ui::mouse::Hits,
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
            confirmation: None,
            fetch_pending: None,
            fetch_signature: String::new(),
            menu: None,
            hits: Default::default(),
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
    fn selected_signature(&self) -> String {
        self.tasks.as_ref().map_or(String::new(), |tasks| {
            format!(
                "{}:{:?}",
                tasks.contest.identity,
                tasks
                    .rows
                    .iter()
                    .map(|t| (&t.identity, &t.label, t.selected))
                    .collect::<Vec<_>>()
            )
        })
    }
    fn review_fetch(&mut self, args: Vec<OsString>, first: String) -> Effect {
        use crate::ui::confirmation::{Class, Confirmation, Pending};
        let mut state = crate::ui::state::State::with_theme(crate::ui::theme::Theme::resolve(
            &crate::config::theme::UserTheme::default(),
            false,
            false,
        ));
        let tasks = self.tasks.as_ref().unwrap();
        let mut lines = vec!["Create or update problem.toml, tests.toml and tests/sample-* for selected problems. Prior sample revisions and edited files are retained; update .cpforge/fetch/ history and rebuildable .cpforge/cache/ pages.".into()];
        lines.extend(
            tasks
                .rows
                .iter()
                .filter(|t| t.selected)
                .map(|t| format!("Fetch {} ({})", t.identity, t.label)),
        );
        state.flows.archive = Some(Confirmation::new(
            &state,
            format!("Fetch contest {}", tasks.contest.identity),
            lines,
            "Undo: register previous sample revisions from tests/".into(),
            Class::Recoverable,
            Pending::Shell,
        ));
        self.fetch_signature = self.selected_signature();
        self.fetch_pending = Some((args, first));
        self.confirmation = Some(Box::new(state));
        Effect::None
    }
    fn confirmation_current(&mut self) -> bool {
        if self.fetch_signature == self.selected_signature() {
            return true;
        }
        self.confirmation = None;
        self.fetch_pending = None;
        self.note = "Selected tasks changed; nothing changed. Fetch again to review".into();
        false
    }
    fn finish_confirmation(&mut self) -> Effect {
        let state = self.confirmation.as_ref().unwrap();
        if state.flows.archive.is_some() {
            return Effect::None;
        }
        let approved = state.confirmation_answered;
        self.note = state.note.clone();
        self.confirmation = None;
        let (args, first) = self.fetch_pending.take().unwrap();
        if approved {
            Effect::Fetch { args, first }
        } else {
            Effect::None
        }
    }
    pub fn key(&mut self, key: KeyEvent) -> Effect {
        if self.confirmation.is_some() {
            if !self.confirmation_current() {
                return Effect::None;
            }
            crate::ui::state::update(
                self.confirmation.as_mut().unwrap(),
                crate::ui::state::Msg::Key(key),
            );
            return self.finish_confirmation();
        }

        if key.kind == KeyEventKind::Release {
            return Effect::None;
        }
        if self.bindings.popup_visible() {
            let targets = self
                .bindings
                .press(self.context(), key.into(), Instant::now());
            return self.targets(targets);
        }
        if let Some(menu) = &mut self.menu {
            return match crate::ui::menu::input(menu, &mut self.bindings, key) {
                crate::ui::menu::Input::Run(index) => self.run_menu(index),
                crate::ui::menu::Input::Close => {
                    self.menu = None;
                    Effect::None
                }
                crate::ui::menu::Input::None => Effect::None,
            };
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
        if let Some(menu) = &self.menu {
            let index = targets.iter().find_map(|target| {
                if let crate::config::keys::Target::Action(action) = target {
                    menu.entries
                        .iter()
                        .position(|e| e.descriptor.action == *action)
                } else {
                    None
                }
            });
            return index.map_or(Effect::None, |index| self.run_menu(index));
        }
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
            Action::Actions | Action::Help => {
                self.open_menu(action == Action::Help);
            }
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
                            let first = first.identity.clone();
                            return self.review_fetch(args, first);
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
    pub fn open_menu(&mut self, help: bool) {
        use crate::ui::menu::{Captured, Menu};
        let contest = self
            .tasks
            .as_ref()
            .map(|t| &t.contest)
            .cloned()
            .or_else(|| self.visible().get(self.search.selected).cloned());
        let test = self.tasks.as_ref().and_then(|tasks| {
            tasks
                .visible()
                .get(tasks.search.selected)
                .map(|i| tasks.rows[*i].identity.clone())
        });
        let title = contest
            .as_ref()
            .map_or_else(|| "Contests".into(), |c| format!("Contest {}", c.identity));
        let target = Captured {
            context: self.context(),
            problem: None,
            contest: contest.map(|c| c.url),
            test,
            job: None,
            started: None,
            running: false,
            failure: None,
            title,
        };
        let entries = self.menu_entries();
        self.bindings.clear_pending();
        self.menu = Some(Box::new(Menu {
            target,
            entries,
            query: String::new(),
            selected: 0,
            help,
            filtering: false,
        }));
    }
    pub fn menu_entries(&self) -> Vec<crate::ui::menu::Entry> {
        let mut entries: Vec<crate::ui::menu::Entry> = Vec::new();
        let mut descriptors = crate::ui::actions::descriptors().to_vec();
        descriptors.sort_by_key(|d| d.context_rank(self.context()));
        for descriptor in descriptors
            .into_iter()
            .filter(|d| d.applies(self.context()))
        {
            if crate::ui::actions::pure_navigation(descriptor.action)
                || entries
                    .iter()
                    .any(|e| e.descriptor.action == descriptor.action)
            {
                continue;
            }
            let availability = self.menu_availability(descriptor.action);
            entries.push(crate::ui::menu::Entry {
                key: self
                    .bindings
                    .hint_for(self.context(), descriptor.action)
                    .unwrap_or_default(),
                availability,
                descriptor,
            });
        }
        entries.sort_by_key(|e| e.descriptor.section);
        entries
    }
    pub fn refresh_menu(&mut self) {
        let Some(menu) = &self.menu else { return };
        let availability: Vec<_> = menu
            .entries
            .iter()
            .map(|entry| self.menu_availability_for(entry.descriptor.action, Some(&menu.target)))
            .collect();
        for (entry, availability) in self
            .menu
            .as_mut()
            .unwrap()
            .entries
            .iter_mut()
            .zip(availability)
        {
            entry.availability = availability;
        }
    }
    fn menu_availability(&self, action: Action) -> Result<(), String> {
        self.menu_availability_for(action, None)
    }
    fn menu_availability_for(
        &self,
        action: Action,
        target: Option<&crate::ui::menu::Captured>,
    ) -> Result<(), String> {
        let contests = self.visible();
        let contest = self.tasks.as_ref().map(|tasks| &tasks.contest).or_else(|| {
            target
                .and_then(|target| target.contest.as_ref())
                .map_or_else(
                    || contests.get(self.search.selected),
                    |url| contests.iter().find(|contest| &contest.url == url),
                )
        });
        let needs_contest = matches!(
            action,
            Action::Open
                | Action::OpenUrl
                | Action::ToggleValue
                | Action::SelectAll
                | Action::SelectNone
        );
        if needs_contest && let Some(target) = target {
            if target.context != self.context()
                || target
                    .contest
                    .as_ref()
                    .is_some_and(|url| contest.is_none_or(|contest| &contest.url != url))
            {
                return Err("The captured contest is no longer available".into());
            }
            if action == Action::ToggleValue
                && let Some(tasks) = &self.tasks
                && !tasks
                    .rows
                    .iter()
                    .any(|row| Some(&row.identity) == target.test.as_ref())
            {
                return Err("The captured task is no longer available".into());
            }
        }
        let reason = match action {
            Action::Open | Action::Refresh if self.busy => Some("Contest data is loading"),
            Action::Open if self.tasks.is_some() && self.session.workspace.is_none() => {
                Some("Open a workspace to fetch tasks")
            }
            Action::Open
                if self
                    .tasks
                    .as_ref()
                    .is_some_and(|t| !t.rows.iter().any(|r| r.selected)) =>
            {
                Some("Select at least one task")
            }
            Action::Open if self.tasks.is_none() && contest.is_some_and(|c| !c.fetchable) => {
                Some("Contest has no fetchable tasks")
            }
            Action::OpenUrl if contest.is_none() => Some("No contest selected"),
            Action::ToggleValue
                if self
                    .tasks
                    .as_ref()
                    .is_none_or(|tasks| tasks.visible().get(tasks.search.selected).is_none()) =>
            {
                Some("No task selected")
            }
            Action::Open
            | Action::OpenUrl
            | Action::Refresh
            | Action::Back
            | Action::Quit
            | Action::Interrupt
            | Action::Focus
            | Action::ToggleValue
            | Action::SelectAll
            | Action::SelectNone
            | Action::Actions
            | Action::Help => None,
            _ => Some("Available in the workspace UI"),
        };
        reason.map_or(Ok(()), |reason| Err(reason.into()))
    }
    fn run_menu(&mut self, index: usize) -> Effect {
        let Some(menu) = &self.menu else {
            return Effect::None;
        };
        let Some(entry) = menu.entries.get(index) else {
            return Effect::None;
        };
        let action = entry.descriptor.action;
        let target = menu.target.clone();
        let needs_contest = matches!(
            action,
            Action::Open
                | Action::OpenUrl
                | Action::ToggleValue
                | Action::SelectAll
                | Action::SelectNone
        );
        if let Some(url) = &target.contest
            && needs_contest
        {
            if let Some(tasks) = &self.tasks {
                if &tasks.contest.url != url {
                    self.note = "The captured contest is no longer available".into();
                    return Effect::None;
                }
            } else if let Some(position) = self.visible().iter().position(|c| &c.url == url) {
                self.search.selected = position;
            } else {
                self.note = "The captured contest is no longer available".into();
                return Effect::None;
            }
        }
        if let Some(identity) = &target.test
            && action == Action::ToggleValue
            && let Some(tasks) = &mut self.tasks
        {
            if let Some(position) = tasks
                .visible()
                .iter()
                .position(|i| &tasks.rows[*i].identity == identity)
            {
                tasks.search.selected = position;
            } else {
                self.note = "The captured task is no longer available".into();
                return Effect::None;
            }
        }
        if let Err(reason) = self.menu_availability(action) {
            self.note = reason;
            return Effect::None;
        }
        self.menu = None;
        self.apply(action)
    }
    pub fn mouse(&mut self, event: ratatui::crossterm::event::MouseEvent) -> Effect {
        if self.confirmation.is_some() {
            if !self.confirmation_current() {
                return Effect::None;
            }
            crate::ui::confirmation::mouse(self.confirmation.as_mut().unwrap(), event);
            return self.finish_confirmation();
        }

        use crate::ui::mouse::Target;
        use ratatui::crossterm::event::{MouseButton, MouseEventKind};
        let Some(hit) = self.hits.at(event.column, event.row) else {
            return Effect::None;
        };
        if self.bindings.popup_visible() {
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                let row = hit
                    .index
                    .filter(|_| hit.target == Target::Sequence)
                    .and_then(|i| self.bindings.continuations().get(i).cloned());
                self.bindings.clear_pending();
                if let Some((_, _, target)) = row {
                    return self.targets(vec![target]);
                }
            }
            return Effect::None;
        }
        if let Some(menu) = &mut self.menu {
            if hit.target != Target::Menu {
                return Effect::None;
            }
            match event.kind {
                MouseEventKind::ScrollDown => menu.move_selection(true),
                MouseEventKind::ScrollUp => menu.move_selection(false),
                MouseEventKind::Moved | MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(index) = hit.index {
                        menu.selected = index;
                        if event.kind == MouseEventKind::Down(MouseButton::Left)
                            && let Some(entry) = menu.visible().get(index).copied()
                        {
                            return self.run_menu(entry);
                        }
                    }
                }
                _ => {}
            }
            return Effect::None;
        }
        if hit.target == Target::BoundFooter
            && event.kind == MouseEventKind::Down(MouseButton::Left)
            && let Some(binding) = hit
                .index
                .and_then(|index| self.bindings.effective(self.context()).get(index).cloned())
        {
            return self.targets(vec![binding.target]);
        }
        if let Target::Footer(action) = hit.target
            && event.kind == MouseEventKind::Down(MouseButton::Left)
        {
            if let Err(reason) = self.menu_availability(action) {
                self.note = reason;
                return Effect::None;
            }
            return self.apply(action);
        }
        if hit.target == Target::ContestRow
            && matches!(
                event.kind,
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
            )
        {
            let search = self
                .tasks
                .as_mut()
                .map_or(&mut self.search, |t| &mut t.search);
            search.selected = hit.index.unwrap_or(search.selected);
            search.list_focus = true;
            if event.kind == MouseEventKind::Down(MouseButton::Right) {
                self.open_menu(false);
            }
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
