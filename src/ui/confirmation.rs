//! One modal answer surface for guided plans, palette commands and job actions.
use super::{
    actions::Action,
    documents as doc, flows, palette,
    state::{Effect, Screen, State},
    theme::Theme,
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Instant,
    Recoverable,
    Unrecoverable,
    WhenRunning,
    FetchOverwrite,
}
#[derive(Debug)]
pub enum Pending {
    Archive,
    Palette(palette::Prepared),
    Action(Action),
    Shell,
}
#[derive(Debug)]
pub struct Confirmation {
    pub epoch: u64,
    pub argv: Vec<String>,
    pub hash: String,
    pub typed: String,
    pub title: String,
    pub lines: Vec<String>,
    pub undo: String,
    pub class: Class,
    pub cancel: bool,
    pub scroll: usize,
    pub screen: Screen,
    pub workspace: String,
    pub job: String,
    pub started: Option<std::time::Instant>,
    pub stress_job: bool,
    pub pending: Pending,
}
pub fn workspace(state: &State) -> String {
    let layout = state.palette.cwd.as_deref().and_then(|cwd| {
        let root = crate::workspace::find_root(cwd).ok()?;
        crate::workspace::layout::Layout::read(&root).ok()
    });
    format!("{:?}:{:?}:{layout:?}", state.palette.cwd, state.problems)
}
fn job(state: &State) -> (&str, Option<std::time::Instant>) {
    if state.stress.running {
        (&state.stress.live.job, state.stress.live.started)
    } else {
        (&state.live.job, state.live.started)
    }
}
/// Resolve presentation paths using the workspace's recorded layout, rather
/// than treating a durable identity/key as a relative directory.
pub fn problem_path(state: &State, identity: &str) -> Option<String> {
    let cwd = state.palette.cwd.as_deref()?;
    let root = crate::workspace::find_root(cwd).ok()?;
    let layout = crate::workspace::layout::Layout::read(&root).ok()?;
    let identity = crate::names::ProblemIdentity::parse(identity).ok()?;
    let path = crate::workspace::layout::problem_dir(&root, layout, &identity);
    Some(crate::workspace::layout::display_relative(
        path.strip_prefix(&root).ok()?,
    ))
}
impl Confirmation {
    pub fn new(
        state: &State,
        title: String,
        lines: Vec<String>,
        undo: String,
        class: Class,
        pending: Pending,
    ) -> Self {
        Self {
            epoch: state.flows.epoch,
            argv: Vec::new(),
            hash: String::new(),
            typed: String::new(),
            title,
            lines,
            undo,
            class,
            cancel: class == Class::Unrecoverable,
            scroll: 0,
            screen: state.screen,
            workspace: workspace(state),
            job: job(state).0.into(),
            started: job(state).1,
            stress_job: state.stress.running,
            pending,
        }
    }
    pub fn enabled(&self) -> bool {
        self.class != Class::Unrecoverable || self.typed == "yes"
    }
}
pub fn shown(state: &State) -> bool {
    state.flows.archive.is_some()
}
pub fn cancel(state: &mut State) -> Vec<Effect> {
    if state
        .flows
        .archive
        .as_ref()
        .is_some_and(|c| matches!(c.pending, Pending::Archive))
    {
        state.screen = state.flows.previous;
    }
    state.flows.archive = None;
    state.confirmation_answered = false;
    state.note = "Cancelled; nothing changed".into();
    state.dirty = true;
    Vec::new()
}
pub fn answer(state: &mut State, apply: bool) -> Vec<Effect> {
    if !apply {
        return cancel(state);
    }
    let Some(confirm) = state.flows.archive.as_ref() else {
        return Vec::new();
    };
    if !confirm.enabled() {
        state.note = "Type exactly yes to enable Apply".into();
        state.dirty = true;
        return Vec::new();
    }
    let stale = (matches!(confirm.pending, Pending::Archive) && state.flows.stage)
        || confirm.screen != state.screen
        || confirm.epoch != state.flows.epoch
        || confirm.workspace != workspace(state)
        || (matches!(confirm.pending, Pending::Action(_))
            && (!state.active
                || confirm.job != job(state).0
                || confirm.started != job(state).1
                || confirm.stress_job != state.stress.running));
    if stale {
        cancel(state);
        state.note =
            "Target or workspace changed; nothing changed. Open the action to plan again".into();
        return Vec::new();
    }
    let confirm = state.flows.archive.take().unwrap();
    state.dirty = true;
    match confirm.pending {
        Pending::Archive => {
            let mut argv = confirm.argv;
            argv.extend(["--apply".into(), "--plan".into(), confirm.hash]);
            if let Err(error) = palette::prepare(&super::forms::command_line(&argv)) {
                state.note = error;
                return Vec::new();
            }
            flows::capture(state, argv, false)
        }
        Pending::Palette(prepared) => palette::apply_reviewed(state, prepared),
        Pending::Shell => {
            state.confirmation_answered = true;
            Vec::new()
        }
        Pending::Action(Action::Quit) => {
            state.quit = true;
            Vec::new()
        }
        Pending::Action(_) => {
            state.live.cancels += 1;
            state.note = "Force termination requested".into();
            vec![Effect::Cancel]
        }
    }
}
pub fn action(state: &mut State, action: Action) -> Vec<Effect> {
    let title = if action == Action::Quit {
        "Quit while job runs"
    } else {
        "Force-kill job"
    };
    state.flows.archive = Some(Confirmation::new(
        state,
        format!("{title} {}", job(state).0),
        vec!["Terminate the running job; partial output may be retained in .cpforge/runs/".into()],
        "Undo: run the job again".into(),
        Class::Recoverable,
        Pending::Action(action),
    ));
    state.dirty = true;
    Vec::new()
}
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Effect> {
    state.dirty = true;
    let confirm = state.flows.archive.as_mut().unwrap();
    match key.code {
        KeyCode::Esc => return cancel(state),
        KeyCode::Enter => {
            let apply = !confirm.cancel;
            return answer(state, apply);
        }
        KeyCode::Left => confirm.cancel = false,
        KeyCode::Right => confirm.cancel = true,
        KeyCode::Tab | KeyCode::BackTab => confirm.cancel = !confirm.cancel,
        KeyCode::PageDown | KeyCode::Down => confirm.scroll = confirm.scroll.saturating_add(1),
        KeyCode::PageUp | KeyCode::Up => confirm.scroll = confirm.scroll.saturating_sub(1),
        KeyCode::Char('a')
            if confirm.class != Class::Unrecoverable
                || key.modifiers.contains(KeyModifiers::ALT) =>
        {
            return answer(state, true);
        }
        KeyCode::Char('c')
            if confirm.class != Class::Unrecoverable
                || key.modifiers.contains(KeyModifiers::ALT) =>
        {
            return cancel(state);
        }
        KeyCode::Backspace => {
            confirm.typed.pop();
        }
        KeyCode::Char(c)
            if confirm.class == Class::Unrecoverable
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && confirm.typed.len() < 64 =>
        {
            confirm.typed.push(c);
            if confirm.typed == "yes" {
                confirm.cancel = false;
            }
        }
        _ => {}
    }
    Vec::new()
}
pub fn mouse(state: &mut State, event: MouseEvent) -> Vec<Effect> {
    let Some(hit) = state.mouse.hits.at(event.column, event.row) else {
        return Vec::new();
    };
    if hit.target != super::mouse::Target::Confirmation {
        return Vec::new();
    }
    match event.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(index) = hit.index {
                return answer(state, index == 0);
            }
        }
        MouseEventKind::ScrollDown => state.flows.archive.as_mut().unwrap().scroll += 1,
        MouseEventKind::ScrollUp => {
            let c = state.flows.archive.as_mut().unwrap();
            c.scroll = c.scroll.saturating_sub(1);
        }
        _ => {}
    }
    state.dirty = true;
    Vec::new()
}
pub fn view(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let Some(c) = &state.flows.archive else {
        return;
    };
    let width = area.width.min(96);
    let height = area.height.min(24);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let inner = super::mouse::inner(popup);
    frame.render_widget(Clear, popup);
    state
        .mouse
        .hits
        .add(popup, super::mouse::Target::Confirmation, None);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_set(theme.borders())
            .border_style(theme.accent())
            .title(doc::clean(&c.title)),
        popup,
    );
    let lines: Vec<_> = c
        .lines
        .iter()
        .flat_map(|s| super::forms::lines(&doc::clean(s), inner.width))
        .collect();
    let visible = usize::from(inner.height.saturating_sub(5));
    let offset = c.scroll.min(lines.len().saturating_sub(visible));
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(offset)
                .take(visible)
                .map(Line::from)
                .collect::<Vec<_>>(),
        )
        .style(theme.text()),
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(5),
        ),
    );
    let y = inner.bottom().saturating_sub(4);
    frame.render_widget(
        Paragraph::new(doc::clean(&c.undo)).style(if c.class == Class::Unrecoverable {
            theme.warning()
        } else {
            theme.text()
        }),
        Rect::new(inner.x, y, inner.width, 1),
    );
    if c.class == Class::Unrecoverable {
        frame.render_widget(
            Paragraph::new(format!("Type exactly yes: {}", doc::clean(&c.typed)))
                .style(theme.warning()),
            Rect::new(inner.x, y + 1, inner.width, 1),
        );
    }
    for (index, label, x) in [
        (0, "[ Apply ]", inner.x),
        (1, "[ Cancel ]", inner.x.saturating_add(12)),
    ] {
        let rect = Rect::new(
            x,
            y + 2,
            (label.len() as u16).min(inner.right().saturating_sub(x)),
            1,
        );
        let style = if index == 0 && !c.enabled() {
            theme.dim()
        } else if c.cancel == (index == 1) {
            theme.selection()
        } else {
            theme.text()
        };
        frame.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        state
            .mouse
            .hits
            .add(rect, super::mouse::Target::Confirmation, Some(index));
    }
    let hint = if c.class == Class::Unrecoverable {
        "Tab / arrows focus | Enter | Alt-a Apply | Alt-c / Esc Cancel"
    } else {
        "Tab / arrows focus | Enter | a Apply | c / Esc Cancel"
    };
    frame.render_widget(
        Paragraph::new(hint).style(theme.dim()),
        Rect::new(inner.x, y + 3, inner.width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::super::{
        actions,
        documents::Problem,
        mouse::Target,
        state::{self, Msg},
    };
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn popup(class: Class) -> State {
        let mut state = State::new(true);
        state.problems.push(Problem {
            id: "local:1-c".into(),
            name: "1-c".into(),
            ..Problem::default()
        });
        state.flows.archive = Some(Confirmation::new(
            &state,
            "Archive problem 1-c".into(),
            vec![
                "Create archive snapshot from problems/local/1-c/".into(),
                "Move originals to .cpforge/quarantine/".into(),
            ],
            if class == Class::Unrecoverable {
                "Cannot be undone"
            } else {
                "Undo: cpf restore <snapshot>"
            }
            .into(),
            class,
            Pending::Shell,
        ));
        state
    }
    fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
        state::update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }
    fn draw(state: &mut State) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| super::super::view::view(state, frame))
            .unwrap();
        super::super::test_support::buffer_text(terminal.backend().buffer())
    }
    fn click(state: &mut State, button: usize) -> Vec<Effect> {
        draw(state);
        let hit = state
            .mouse
            .hits
            .snapshot()
            .into_iter()
            .find(|h| h.target == Target::Confirmation && h.index == Some(button))
            .unwrap();
        state::update(
            state,
            Msg::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: hit.area.x,
                row: hit.area.y,
                modifiers: KeyModifiers::NONE,
            }),
        )
    }
    #[test]
    fn content_focus_and_mouse_answers_are_shared() {
        for apply in [true, false] {
            let mut state = popup(Class::Recoverable);
            let text = draw(&mut state);
            for expected in [
                "Archive problem 1-c",
                "problems/local/1-c/",
                ".cpforge/quarantine/",
                "Undo: cpf restore <snapshot>",
                "[ Apply ]",
                "[ Cancel ]",
            ] {
                assert!(text.contains(expected), "{expected}: {text}");
            }
            assert!(!state.flows.archive.as_ref().unwrap().cancel);
            let before = workspace(&state);
            assert!(click(&mut state, usize::from(!apply)).is_empty());
            assert_eq!(state.confirmation_answered, apply);
            assert_eq!(workspace(&state), before);
            assert!(!state.quit && !state.busy && !state.active);
            if !apply {
                assert_eq!(state.note, "Cancelled; nothing changed");
            }
        }
    }
    #[test]
    fn arrows_tab_enter_shortcuts_and_escape_answer_without_side_effects() {
        for keys in [
            vec![KeyCode::Right, KeyCode::Enter],
            vec![KeyCode::Tab, KeyCode::Enter],
            vec![KeyCode::Esc],
            vec![KeyCode::Char('c')],
        ] {
            let mut state = popup(Class::Recoverable);
            for code in keys {
                assert!(press(&mut state, code).is_empty());
            }
            assert!(state.flows.archive.is_none());
            assert!(!state.confirmation_answered && !state.quit && !state.busy);
            assert_eq!(state.note, "Cancelled; nothing changed");
        }
        for keys in [
            vec![KeyCode::Enter],
            vec![KeyCode::Char('a')],
            vec![KeyCode::Right, KeyCode::Left, KeyCode::Enter],
            vec![KeyCode::Tab, KeyCode::BackTab, KeyCode::Enter],
        ] {
            let mut state = popup(Class::Recoverable);
            for code in keys {
                press(&mut state, code);
            }
            assert!(state.confirmation_answered);
        }
    }
    #[test]
    fn exact_yes_gates_keyboard_and_mouse_apply() {
        for text in ["", "y", "YES", "Yes", "yes ", " yes", "yes"] {
            let mut state = popup(Class::Unrecoverable);
            assert!(state.flows.archive.as_ref().unwrap().cancel);
            assert!(draw(&mut state).contains("Cannot be undone"));
            for c in text.chars() {
                press(&mut state, KeyCode::Char(c));
            }
            assert_eq!(
                state.flows.archive.as_ref().unwrap().enabled(),
                text == "yes"
            );
            click(&mut state, 0);
            assert_eq!(state.confirmation_answered, text == "yes");
            if text != "yes" {
                assert!(state.flows.archive.is_some());
                click(&mut state, 1);
                assert_eq!(state.note, "Cancelled; nothing changed");
            }
        }
    }
    #[test]
    fn changed_workspace_or_job_refuses_but_navigation_never_retargets() {
        let mut state = popup(Class::Recoverable);
        state.selected = 99;
        press(&mut state, KeyCode::Enter);
        assert!(state.confirmation_answered);
        let mut state = popup(Class::Recoverable);
        state.problems[0].id = "local:replacement".into();
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(!state.confirmation_answered);
        assert!(state.note.contains("plan again"));
        let mut state = State::new(true);
        state.active = true;
        state.live.job = "original".into();
        action(&mut state, Action::CancelJob);
        state.live.job = "replacement".into();
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert_eq!(state.live.cancels, 0);
        assert!(state.note.contains("nothing changed"));
    }
    #[test]
    fn force_kill_captures_the_stress_job_instead_of_the_previous_test_job() {
        for replaced in [false, true] {
            let mut state = State::new(true);
            state.active = true;
            state.live.job = "previous-test".into();
            state.stress.running = true;
            state.stress.live.job = "current-stress".into();
            state.stress.live.started = Some(std::time::Instant::now());
            action(&mut state, Action::CancelJob);
            let confirm = state.flows.archive.as_ref().unwrap();
            assert!(confirm.title.contains("current-stress"));
            assert_eq!(confirm.started, state.stress.live.started);
            if replaced {
                state.stress.live.job = "replacement-stress".into();
            }
            let effects = press(&mut state, KeyCode::Enter);
            assert_eq!(matches!(effects.as_slice(), [Effect::Cancel]), !replaced);
            assert_eq!(state.live.cancels, u32::from(!replaced));
            if replaced {
                assert!(state.note.contains("plan again"));
            }
        }
    }
    #[test]
    fn registry_has_an_explicit_class_for_every_action() {
        for descriptor in actions::descriptors() {
            let expected = match descriptor.action {
                Action::Archive => Class::Recoverable,
                Action::Fetch => Class::FetchOverwrite,
                Action::Open
                    if descriptor.scope
                        == super::super::default_keys::Scope::Context(actions::Context::Tasks) =>
                {
                    Class::FetchOverwrite
                }
                Action::Quit | Action::CancelJob | Action::Interrupt | Action::TabClose => {
                    Class::WhenRunning
                }
                _ => Class::Instant,
            };
            assert_eq!(descriptor.confirm, expected, "{}", descriptor.id);
        }
        for spec in crate::config::key_actions::ACTIONS {
            assert!(
                actions::descriptors()
                    .iter()
                    .any(|d| d.id == spec.action.name()),
                "{}",
                spec.action.name()
            );
        }
    }
}
