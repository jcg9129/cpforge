//! Shared choice widgets and the standalone switch picker.
#[path = "picker_choices.rs"]
pub(super) mod choices;

use std::path::Path;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout},
    widgets::{Block, Borders, Paragraph},
};

use super::actions::{Action as UiAction, Context, KeyMap};
use super::{documents::clean, theme::Theme};
use crate::{
    error::Error,
    names::Identifier,
    storage::{self, Record},
};

#[derive(Debug)]
struct Row {
    identity: String,
    title: String,
    status: String,
    item: crate::query::Item,
    activity: String,
    name: String,
}
#[derive(Debug, Default)]
struct Picker {
    bindings: super::bindings::Bindings,
    note: String,
    command_running: bool,
    rows: Vec<Row>,
    filter: String,
    accepted_filter: String,
    selected: usize,
    menu: Option<Box<super::menu::Menu>>,
    hits: super::mouse::Hits,
}
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Continue,
    Select(String),
    Cancel,
    Command { name: String, problem: String },
}
impl Picker {
    fn load(root: &Path) -> Result<Self, Error> {
        let (problems, _) = crate::organisation_read::problems(root)?;
        let (contests, _) = crate::organisation_read::contests(root)?;
        let mut rows = Vec::new();
        for problem in problems {
            let identity = &problem.selected.identity;
            let fields = problem.fields();
            let title = fields
                .and_then(|f| f.get("title"))
                .and_then(toml_edit::Item::as_str)
                .unwrap_or("");
            let mut item = crate::query::problem_item(&problem, &contests);
            item.set("archived", std::iter::empty::<String>());
            let fact = storage::facts::fact_path(
                identity.name(),
                &Identifier::new(storage::facts::SOLUTION_TARGET).expect("target"),
            );
            let mut activity =
                match storage::checked_path(root, &fact, false).map(storage::facts::read_fact) {
                    Ok(Record::Valid(fact)) => fact.finished_at,
                    _ => String::new(),
                };
            let fetch = storage::fetch::directory(root, identity.name()).join("status.toml");
            if let Ok(path) = storage::checked_path(root, &fetch, false) {
                if let Record::Valid(status) = storage::fetch::read_status(&path) {
                    let time = format!("{}.000Z", &status.attempted_at[..19]);
                    activity = activity.max(time);
                }
            }
            rows.push(Row {
                identity: identity.to_string(),
                title: title.into(),
                item,
                status: problem.status().unwrap_or("unknown").into(),
                activity,
                name: identity.name().to_string(),
            });
        }
        rows.sort_by(|a, b| {
            b.activity
                .cmp(&a.activity)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Self {
            rows,
            ..Self::default()
        })
    }
    fn visible(&self) -> Vec<&Row> {
        let query = crate::query::Query::problems(&self.filter).unwrap_or_else(|_| {
            crate::query::Query::problems(&self.accepted_filter).expect("accepted query")
        });
        let zone = crate::organisation_dates::zone_for_dates(query.has_dates);
        let mut rows = self
            .rows
            .iter()
            .filter_map(|row| query.score(&row.item, &zone).map(|score| (row, score)))
            .collect::<Vec<_>>();
        if query.has_words {
            rows.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
        }
        rows.into_iter().map(|(row, _)| row).collect()
    }
    fn key(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::Continue;
        }
        if let Some(menu) = &mut self.menu {
            return match super::menu::input(menu, &mut self.bindings, key) {
                super::menu::Input::Run(index) => self.run_menu(index),
                super::menu::Input::Close => {
                    self.menu = None;
                    Action::Continue
                }
                super::menu::Input::None => Action::Continue,
            };
        }
        let action = KeyMap::defaults().resolve_context(Context::Picker, key.into());
        let configured = !self.bindings.user.bindings.is_empty();
        if key.code == KeyCode::Esc && self.bindings.mode.is_some() {
            self.bindings.leave_mode();
            return Action::Continue;
        }
        // Preserve the historical q shortcut when no user bindings are set.
        if !configured && matches!(action, Some(UiAction::Quit | UiAction::Interrupt)) {
            return self.apply(action.expect("cancellation action"));
        }
        match key.code {
            KeyCode::Esc => return self.apply(UiAction::Back),
            KeyCode::Enter => return self.apply(UiAction::Open),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(10),
            KeyCode::PageDown => {
                self.selected = self
                    .selected
                    .saturating_add(10)
                    .min(self.visible().len().saturating_sub(1))
            }
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.visible().len().saturating_sub(1),
            KeyCode::Backspace => {
                self.filter.pop();
                self.selected = 0;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && self.filter.len() < 8192 =>
            {
                self.filter.push(c);
                self.selected = 0;
            }
            _ => {
                if configured {
                    let targets =
                        self.bindings
                            .press(Context::Picker, key.into(), std::time::Instant::now());
                    return self.targets(targets);
                }
                if let Some(action) = action {
                    return self.apply(action);
                }
            }
        }
        self.bindings.clear_pending();
        if crate::query::Query::problems(&self.filter).is_ok() {
            self.accepted_filter.clone_from(&self.filter);
        }
        Action::Continue
    }
    fn targets(&mut self, targets: Vec<crate::config::keys::Target>) -> Action {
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
            return index.map_or(Action::Continue, |index| self.run_menu(index));
        }
        for target in targets {
            match target {
                crate::config::keys::Target::Action(action) => {
                    let result = self.apply(action);
                    if result != Action::Continue {
                        return result;
                    }
                }
                crate::config::keys::Target::Mode(name) => self.bindings.enter_mode(name),
                crate::config::keys::Target::Command(name) => {
                    if let Some(row) = self.visible().get(self.selected) {
                        return Action::Command {
                            name,
                            problem: row.identity.clone(),
                        };
                    }
                }
                crate::config::keys::Target::None => {}
            }
        }
        Action::Continue
    }
    fn footer(&self) -> String {
        if let Some(hint) = self.bindings.hint() {
            return hint;
        }
        if !self.note.is_empty() {
            return self.note.clone();
        }
        if self.bindings.user.bindings.is_empty() {
            return super::keys::picker_footer();
        }
        let mut hints = vec!["Type query · Enter select · Esc cancel".to_owned()];
        if let Some(mode) = &self.bindings.mode {
            hints.push(format!("mode {mode} (Esc leaves)"));
        }
        hints.extend(self.bindings.effective(Context::Picker).iter()
            .filter(|binding| !binding.keys.iter().any(|key| matches!(key.code, KeyCode::Char(_) if !key.modifiers.contains(KeyModifiers::CONTROL))))
            .map(|binding| format!("{} {}", binding.text(), binding.target.label())));
        hints.join(" · ")
    }
    fn apply(&mut self, action: UiAction) -> Action {
        let count = self.visible().len();
        match action {
            UiAction::Actions | UiAction::Help => self.open_menu(action == UiAction::Help),
            UiAction::Back | UiAction::Quit | UiAction::Interrupt => return Action::Cancel,
            UiAction::Open => {
                if let Some(row) = self.visible().get(self.selected) {
                    return Action::Select(row.identity.clone());
                }
            }
            UiAction::Move { down: true } => {
                self.selected = (self.selected + 1).min(count.saturating_sub(1))
            }
            UiAction::Move { down: false } => self.selected = self.selected.saturating_sub(1),
            _ => {}
        }
        Action::Continue
    }
    fn menu_entries(&self) -> Vec<super::menu::Entry> {
        let mut descriptors = super::actions::descriptors().to_vec();
        descriptors.sort_by_key(|d| d.context_rank(Context::Picker));
        let mut entries: Vec<super::menu::Entry> = Vec::new();
        for descriptor in descriptors
            .into_iter()
            .filter(|d| d.applies(Context::Picker))
        {
            if super::actions::pure_navigation(descriptor.action)
                || entries
                    .iter()
                    .any(|e| e.descriptor.action == descriptor.action)
            {
                continue;
            }
            let availability = self.menu_availability(descriptor.action);
            entries.push(super::menu::Entry {
                descriptor,
                key: self
                    .bindings
                    .hint_for(Context::Picker, descriptor.action)
                    .unwrap_or_default(),
                availability,
            });
        }
        entries.sort_by_key(|e| e.descriptor.section);
        entries
    }
    fn menu_availability(&self, action: UiAction) -> Result<(), String> {
        match action {
            UiAction::Open if self.visible().get(self.selected).is_none() => {
                Err("No problem selected".into())
            }
            UiAction::Open
            | UiAction::Back
            | UiAction::Quit
            | UiAction::Interrupt
            | UiAction::Actions
            | UiAction::Help => Ok(()),
            _ => Err("Available in the workspace UI".into()),
        }
    }
    fn open_menu(&mut self, help: bool) {
        let problem = self
            .visible()
            .get(self.selected)
            .map(|r| r.identity.clone());
        let title = problem.as_ref().map_or_else(
            || "Problems".into(),
            |p| format!("Problem {}", super::format::name(p)),
        );
        self.bindings.clear_pending();
        self.menu = Some(Box::new(super::menu::Menu {
            target: super::menu::Captured {
                context: Context::Picker,
                problem,
                contest: None,
                test: None,
                job: None,
                started: None,
                running: false,
                failure: None,
                title,
            },
            entries: self.menu_entries(),
            query: String::new(),
            selected: 0,
            help,
            filtering: false,
        }));
    }
    fn run_menu(&mut self, index: usize) -> Action {
        let Some(menu) = &self.menu else {
            return Action::Continue;
        };
        let Some(entry) = menu.entries.get(index) else {
            return Action::Continue;
        };
        let action = entry.descriptor.action;
        if action == UiAction::Open {
            if menu.target.problem.is_none() {
                self.note = "No problem selected".into();
                return Action::Continue;
            }
            let Some(position) = self
                .visible()
                .iter()
                .position(|r| Some(&r.identity) == menu.target.problem.as_ref())
            else {
                self.note = "The captured problem is no longer available".into();
                return Action::Continue;
            };
            self.selected = position;
        }
        if let Err(reason) = self.menu_availability(action) {
            self.note = reason;
            return Action::Continue;
        }
        self.menu = None;
        self.apply(action)
    }
    fn mouse(&mut self, event: ratatui::crossterm::event::MouseEvent) -> Action {
        use super::mouse::Target;
        use ratatui::crossterm::event::{MouseButton, MouseEventKind};
        let Some(hit) = self.hits.at(event.column, event.row) else {
            return Action::Continue;
        };
        if let Some(menu) = &mut self.menu {
            if hit.target != Target::Menu {
                return Action::Continue;
            }
            match event.kind {
                MouseEventKind::ScrollDown => menu.move_selection(true),
                MouseEventKind::ScrollUp => menu.move_selection(false),
                MouseEventKind::Moved | MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(index) = hit.index {
                        menu.selected = index;
                        if event.kind == MouseEventKind::Down(MouseButton::Left)
                            && let Some(index) = menu.visible().get(index).copied()
                        {
                            return self.run_menu(index);
                        }
                    }
                }
                _ => {}
            }
            return Action::Continue;
        }
        if hit.target == Target::BoundFooter
            && event.kind == MouseEventKind::Down(MouseButton::Left)
            && let Some(binding) = hit
                .index
                .and_then(|index| self.bindings.effective(Context::Picker).get(index).cloned())
        {
            return self.targets(vec![binding.target]);
        }
        if let Target::Footer(action) = hit.target
            && event.kind == MouseEventKind::Down(MouseButton::Left)
        {
            if let Err(reason) = self.menu_availability(action) {
                self.note = reason;
                return Action::Continue;
            }
            return self.apply(action);
        }
        if hit.target == Target::Workspace {
            match event.kind {
                MouseEventKind::ScrollDown => return self.apply(UiAction::Move { down: true }),
                MouseEventKind::ScrollUp => return self.apply(UiAction::Move { down: false }),
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right) => {
                    if let Some(index) = hit.index {
                        self.selected = index;
                    }
                    if event.kind == MouseEventKind::Down(MouseButton::Right) {
                        self.open_menu(false);
                    } else {
                        return self.apply(UiAction::Open);
                    }
                }
                _ => {}
            }
        }
        Action::Continue
    }
    fn draw(&self, frame: &mut Frame<'_>, theme: Theme) {
        self.hits.clear();
        frame.render_widget(Block::default().style(theme.text()), frame.area());
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(frame.area());
        frame.render_widget(
            Paragraph::new(match crate::query::Query::problems(&self.filter) {
                Ok(_) => format!("Filter: {}", clean(&self.filter)),
                Err(error) => format!("Filter: {}  {error}", clean(&self.filter)),
            })
            .block(
                Block::default()
                    .title("Select problem")
                    .borders(Borders::ALL)
                    .border_style(theme.border()),
            ),
            areas[0],
        );
        let rows = self
            .visible()
            .iter()
            .map(|row| choices::Choice {
                id: row.identity.clone(),
                label: format!("{}  {}", row.identity, row.title),
                detail: row.status.clone(),
                checked: false,
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Block::default()
                .title("Problems · recent activity")
                .borders(Borders::ALL)
                .border_style(theme.border()),
            areas[1],
        );
        let row_area = super::mouse::inner(areas[1]);
        if rows.is_empty() {
            frame.render_widget(
                Paragraph::new(format!("No problems match \"{}\"", clean(&self.filter)))
                    .style(theme.dim()),
                row_area,
            );
        } else {
            choices::draw_rows(
                frame,
                row_area,
                choices::Rows {
                    rows: &rows,
                    selected: self.selected,
                    query: &self.filter,
                    multi: false,
                    target: super::mouse::Target::Workspace,
                },
                &self.hits,
                theme,
            );
        }
        frame.render_widget(Paragraph::new(self.footer()).style(theme.dim()), areas[2]);
        super::menu::footer_entries(
            &self.menu_entries(),
            &self.bindings,
            (
                Context::Picker,
                Context::Screen(super::state::Screen::Workspace),
            ),
            &self.hits,
            frame,
            ratatui::layout::Rect::new(areas[2].x, areas[2].y + 1, areas[2].width, 1),
            theme,
        );
        if let Some(menu) = &self.menu {
            super::menu::draw_menu(menu, &self.hits, frame, frame.area(), theme);
        }
    }
}

pub(super) fn run(
    root: &Path,
    config: Option<std::path::PathBuf>,
) -> Result<Option<String>, Error> {
    use super::*;
    let mut picker = Picker::load(root)?;
    let cwd = std::env::current_dir().map_err(|error| Error::Config(error.to_string()))?;
    let settings = super::bindings::load_settings(&cwd, config.clone())?;
    let theme = settings.theme;
    picker.bindings = super::bindings::Bindings::new(settings.keys);
    let runner = super::runner::ProcessRunner {
        cwd,
        config,
        judge: Default::default(),
    };
    let mut workers = super::Workers::new();
    let (completed, results) = std::sync::mpsc::channel::<(String, super::palette::Loaded)>();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    #[cfg(unix)]
    let _signals = SignalHandlers::install().map_err(ui_error)?;
    let _restore = Restore;
    enable_raw_mode().map_err(ui_error)?;
    crossterm::execute!(io::stderr(), EnterAlternateScreen, EnableMouseCapture, Hide)
        .map_err(ui_error)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stderr())).map_err(ui_error)?;
    // Draw only after an event: an idle picker writes nothing to the terminal.
    let mut dirty = true;
    loop {
        #[cfg(unix)]
        if SIGNALS.exit_code().is_some() {
            return Ok(None);
        }
        while let Ok((name, loaded)) = results.try_recv() {
            command_loaded(&mut picker, &name, loaded);
            dirty = true;
        }
        let was_pending = picker.bindings.hint().is_some();
        let targets = picker
            .bindings
            .timeout(Context::Picker, std::time::Instant::now());
        let timed = picker.targets(targets);
        dirty |= was_pending && picker.bindings.hint().is_none();
        match handle_action(&mut picker, &runner, &mut workers, &completed, timed) {
            Action::Select(identity) => return Ok(Some(identity)),
            Action::Cancel => return Ok(None),
            _ => {}
        }
        if dirty {
            terminal
                .draw(|frame| picker.draw(frame, theme))
                .map_err(ui_error)?;
            dirty = false;
        }
        let ready = match event::poll(std::time::Duration::from_millis(100)) {
            Ok(ready) => ready,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ui_error(error)),
        };
        if ready {
            let event = match event::read() {
                Ok(event) => event,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(ui_error(error)),
            };
            dirty = true;
            let action = match event {
                Event::Key(key) => picker.key(key),
                Event::Mouse(mouse) => picker.mouse(mouse),
                _ => Action::Continue,
            };
            {
                match handle_action(&mut picker, &runner, &mut workers, &completed, action) {
                    Action::Select(identity) => return Ok(Some(identity)),
                    Action::Cancel => return Ok(None),
                    Action::Continue | Action::Command { .. } => {}
                }
            }
        }
    }
}

fn handle_action(
    picker: &mut Picker,
    runner: &super::runner::ProcessRunner,
    workers: &mut super::Workers,
    completed: &std::sync::mpsc::Sender<(String, super::palette::Loaded)>,
    action: Action,
) -> Action {
    let Action::Command { name, problem } = action else {
        return action;
    };
    if picker.command_running {
        picker.note = "Command is still running".into();
        return Action::Continue;
    }
    let input = format!("--problem {problem} cmd {name}");
    match super::palette::prepare(&input) {
        Ok(prepared) => {
            picker.note = format!("Running {name}…");
            picker.command_running = true;
            let runner = runner.clone();
            let completed = completed.clone();
            workers.start(move |stop| {
                let loaded = super::palette::work(
                    &runner,
                    super::palette::Work {
                        epoch: 0,
                        argv: prepared.argv,
                        plan: false,
                    },
                    &stop,
                );
                let _ = completed.send((name, loaded));
            });
        }
        Err(error) => picker.note = error,
    }
    Action::Continue
}
fn command_loaded(picker: &mut Picker, name: &str, loaded: super::palette::Loaded) {
    picker.command_running = false;
    picker.note = match loaded.result {
        Ok(captured) => captured.error.clone().unwrap_or_else(|| {
            format!(
                "{name}: cpf {} · {}",
                crate::human::process_exit(captured.code),
                clean(&String::from_utf8_lossy(&captured.stdout))
            )
        }),
        Err(error) => error,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn actions_footer_and_row_menu_capture_identity_and_keep_query_text() {
        use super::super::mouse::Target;
        use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut picker = picker();
        assert_eq!(picker.key(key(KeyCode::Char(' '))), Action::Continue);
        assert_eq!(picker.filter, " ");
        assert!(picker.menu.is_none());
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| picker.draw(f, Theme::new(true))).unwrap();
        for action in [UiAction::Actions, UiAction::Palette, UiAction::Help] {
            assert!(
                picker
                    .hits
                    .snapshot()
                    .iter()
                    .any(|h| h.target == Target::Footer(action))
            );
        }
        let row = picker
            .hits
            .snapshot()
            .into_iter()
            .find(|h| h.target == Target::Workspace && h.index == Some(1))
            .unwrap();
        picker.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: row.area.x,
            row: row.area.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            picker.menu.as_ref().unwrap().target.problem.as_deref(),
            Some("cses:1068")
        );
        picker.rows.swap(0, 1);
        picker.selected = 1;
        let index = picker
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| e.descriptor.action == UiAction::Open)
            .unwrap();
        assert_eq!(picker.run_menu(index), Action::Select("cses:1068".into()));

        terminal.draw(|f| picker.draw(f, Theme::new(true))).unwrap();
        let button = picker
            .hits
            .snapshot()
            .into_iter()
            .find(|h| h.target == Target::Footer(UiAction::Help))
            .unwrap();
        picker.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.area.x,
            row: button.area.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(picker.menu.as_ref().unwrap().help);
        picker.rows.clear();
        assert_eq!(picker.run_menu(index), Action::Continue);
        assert!(picker.note.contains("captured problem"));
        assert!(picker.menu.is_some());
        let cancel = picker
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| e.descriptor.action == UiAction::Back)
            .unwrap();
        assert_eq!(picker.run_menu(cancel), Action::Cancel);
        picker.open_menu(false);
        let open = picker
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| e.descriptor.action == UiAction::Open)
            .unwrap();
        assert_eq!(picker.run_menu(open), Action::Continue);
        assert_eq!(picker.note, "No problem selected");
    }

    #[test]
    fn completed_command_note_renders_a_plain_exit_status() {
        for (code, expected) in [
            (Some(3), "cpf exited with code 3"),
            (None, "cpf was terminated"),
        ] {
            let mut picker = picker();
            command_loaded(
                &mut picker,
                "hello",
                super::super::palette::Loaded {
                    epoch: 0,
                    plan: false,
                    result: Ok(Box::new(super::super::runner::Captured {
                        code,
                        ..Default::default()
                    })),
                },
            );
            let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
            terminal
                .draw(|frame| picker.draw(frame, Theme::new(true)))
                .unwrap();
            let text = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(text.contains(expected), "{text}");
            assert!(!text.contains("Some("), "{text}");
            assert!(!text.contains("None"), "{text}");
        }
    }

    #[test]
    fn configured_selection_reaches_problem_picker_cells() {
        use ratatui::style::{Color, Modifier};
        let picker = picker();
        let theme = super::super::test_support::configured_theme(
            "[ui.theme.styles]\nselection='black italic bg:#abcdef'",
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal.draw(|frame| picker.draw(frame, theme)).unwrap();
        let cell = &terminal.backend().buffer()[(1, 4)];
        assert_eq!(cell.fg, Color::Black);
        assert_eq!(cell.bg, Color::Rgb(171, 205, 239));
        assert_eq!(cell.modifier, Modifier::ITALIC);
    }

    pub(super) fn picker() -> Picker {
        Picker {
            rows: vec![
                Row {
                    identity: "local:sum".into(),
                    title: "Sum".into(),
                    status: "new".into(),
                    item: {
                        let mut item = crate::query::Item::new("local:sum Sum math");
                        item.title("Sum");
                        item.set("tag", ["math".into()]);
                        item.set("status", ["new".into()]);
                        item
                    },
                    activity: String::new(),
                    name: "sum".into(),
                },
                Row {
                    identity: "cses:1068".into(),
                    title: "Weird Algorithm".into(),
                    status: "solved".into(),
                    item: {
                        let mut item = crate::query::Item::new("cses:1068 Weird Algorithm intro");
                        item.title("Weird Algorithm");
                        item.set("tag", ["intro".into()]);
                        item.set("status", ["solved".into()]);
                        item
                    },
                    activity: String::new(),
                    name: "1068".into(),
                },
            ],
            ..Picker::default()
        }
    }
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn filter_render_and_enter_select_the_visible_identity() {
        for filter in ["1068", "WEIRD", "intro"] {
            let mut picker = picker();
            for c in filter.chars() {
                assert_eq!(picker.key(key(KeyCode::Char(c))), Action::Continue);
            }
            let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
            terminal
                .draw(|frame| picker.draw(frame, Theme::new(false)))
                .unwrap();
            let screen = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(
                screen.contains("cses:1068  Weird Algorithm") && screen.contains("solved"),
                "{screen}"
            );
            assert!(!screen.contains("local:sum"), "{screen}");
            assert_eq!(
                picker.key(key(KeyCode::Enter)),
                Action::Select("cses:1068".into())
            );
        }
    }
    #[test]
    fn loading_orders_latest_run_or_fetch_then_problem_name() {
        use std::fs;
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let fixture = Fixture(
            std::env::temp_dir().join(format!("cpf-picker-{:032x}", u128::from_le_bytes(bits))),
        );
        let root = &fixture.0;
        for name in ["a", "b", "c", "d"] {
            let dir = root.join("problems").join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("problem.toml"),
                format!("schema=1\n[problem]\nid='local:{name}'\ntitle='{name}'\n"),
            )
            .unwrap();
        }
        let canonical = storage::paths::plain(&fs::canonicalize(root).unwrap());
        let root = &canonical;
        let fetch = root.join(".cpforge/fetch/b");
        fs::create_dir_all(&fetch).unwrap();
        fs::write(fetch.join("status.toml"), "schema=1\nattempted_at='2026-12-23T01:00:00Z'\noutcome='unchanged'\nrecovered=false\nreason=''\n").unwrap();
        let fact = storage::facts::FactRecord {
            epoch: storage::job::Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
            n: 0,
            job: storage::job::JobId::parse("20261223020000000-0123456789abcdef").unwrap(),
            finished_at: "2026-12-23T02:00:00.000Z".into(),
            verdict: crate::report::JobVerdict::Scored,
            source: [0; 32],
            tests: [0; 32],
            judge: None,
            capture_check: crate::jobs::CaptureCheck::Checked,
        };
        let path = root.join(storage::facts::fact_path(
            &Identifier::new("c").unwrap(),
            &Identifier::new("solution").unwrap(),
        ));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, fact.encode()).unwrap();
        let picker = Picker::load(root).unwrap();
        assert_eq!(
            picker
                .rows
                .iter()
                .map(|row| row.identity.as_str())
                .collect::<Vec<_>>(),
            ["local:c", "local:b", "local:a", "local:d"]
        );
    }

    #[test]
    fn query_fields_ranking_and_invalid_input_preserve_previous_results() {
        let mut picker = picker();
        picker.rows[0].item = crate::query::Item::new("deep");
        picker.rows[1].item = crate::query::Item::new("dp");
        for ch in "dp".chars() {
            picker.key(key(KeyCode::Char(ch)));
        }
        let visible = picker.visible();
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].identity, "cses:1068");
        for ch in " |".chars() {
            picker.key(key(KeyCode::Char(ch)));
        }
        assert_eq!(picker.visible()[0].identity, "cses:1068");
        let mut field_picker = self::picker();
        for ch in "tag:intro -status:new".chars() {
            field_picker.key(key(KeyCode::Char(ch)));
        }
        assert_eq!(field_picker.visible().len(), 1);
        assert_eq!(field_picker.visible()[0].identity, "cses:1068");
    }

    #[test]
    fn cancellation_has_no_selection_effect() {
        for code in [KeyCode::Esc, KeyCode::Char('q')] {
            let mut picker = picker();
            picker.key(key(KeyCode::Char('s')));
            assert_eq!(picker.key(key(code)), Action::Cancel);
        }
    }
    #[test]
    fn filter_keeps_j_and_slash_while_q_keeps_its_cancel_meaning() {
        let mut picker = picker();
        for c in "j/".chars() {
            assert_eq!(picker.key(key(KeyCode::Char(c))), Action::Continue);
        }
        assert_eq!(picker.filter, "j/");
        assert_eq!(picker.key(key(KeyCode::Char('q'))), Action::Cancel);
        assert_eq!(picker.filter, "j/");
    }
}

#[cfg(test)]
mod configured_tests {
    use super::*;
    #[test]
    fn picker_text_modes_and_command_bindings_use_the_shared_map() {
        let mut picker = super::tests::picker();
        let (keys, diagnostics) = crate::config::key_tests::configured(
            r#"
[commands.check]
argv = ["checker"]
[ui.keys.picker]
q = "quit"
"ctrl-r" = { mode = "review" }
"ctrl-x" = { command = "check" }
[ui.keys.mode.review]
"ctrl-j" = "move_down"
"#,
            crate::config::Platform::Linux,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        picker.bindings = super::super::bindings::Bindings::new(keys);
        assert_eq!(
            picker.key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            Action::Continue
        );
        assert_eq!(picker.filter, "q");
        picker.filter.clear();
        picker.accepted_filter.clear();
        assert_eq!(
            picker.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)),
            Action::Continue
        );
        assert_eq!(picker.bindings.mode.as_deref(), Some("review"));
        picker.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        assert_eq!(picker.selected, 1);
        assert_eq!(
            picker.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Action::Continue
        );
        assert!(picker.bindings.mode.is_none());
        assert_eq!(
            picker.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            Action::Command {
                name: "check".into(),
                problem: "cses:1068".into()
            }
        );
    }
}
