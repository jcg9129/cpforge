//! Configured dispatch, sequence timing and text editing without a terminal.
use super::{
    actions::{Action, Context},
    bindings::Bindings,
    state::{self, Effect, Msg, Screen, State},
};
use crate::config::{Platform, keys::Target};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
};
use std::time::{Duration, Instant};

fn bindings(text: &str) -> Bindings {
    let (keys, diagnostics) = crate::config::key_tests::configured(text, Platform::Linux);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Bindings::new(keys)
}
fn press(state: &mut State, text: &str) -> Vec<Effect> {
    let key: super::actions::Key = text.parse().unwrap();
    state::update(state, Msg::Key(KeyEvent::new(key.code, key.modifiers)))
}
fn resolve(bindings: &mut Bindings, context: Context, text: &str) -> Vec<Target> {
    bindings.press(context, text.parse().unwrap(), Instant::now())
}
#[test]
fn precedence_unbinding_and_scope_fallback() {
    let mut keys = bindings(
        r#"
[ui.keys.global]
t = "quit"
q = "none"
x = "filter"
[ui.keys.workspace]
t = "refresh"
x = "none"
"#,
    );
    assert_eq!(
        resolve(&mut keys, Context::Screen(Screen::Workspace), "t"),
        [Target::Action(Action::Refresh)]
    );
    assert_eq!(
        resolve(&mut keys, Context::Screen(Screen::Problem), "t"),
        [Target::Action(Action::Quit)]
    );
    assert!(resolve(&mut keys, Context::Screen(Screen::Workspace), "q").is_empty());
    assert_eq!(
        resolve(&mut keys, Context::Screen(Screen::Workspace), "x"),
        [Target::Action(Action::Filter)]
    );
    // Unbinding one default in its scope preserves the default global keys.
    let mut keys = bindings("[ui.keys.workspace]\nt='none'\nj='none'\n'ctrl-k'='none'");
    assert!(resolve(&mut keys, Context::Screen(Screen::Workspace), "j").is_empty());
    assert!(resolve(&mut keys, Context::Screen(Screen::Workspace), "ctrl-k").is_empty());
    assert_eq!(
        resolve(&mut keys, Context::Screen(Screen::Workspace), "k"),
        [Target::Action(Action::Move { down: false })]
    );
    assert!(resolve(&mut keys, Context::Screen(Screen::Workspace), "t").is_empty());
    assert_eq!(
        resolve(&mut keys, Context::Screen(Screen::Problem), "t"),
        [Target::Action(Action::RunTests { failed: false })]
    );
    assert_eq!(
        resolve(&mut keys, Context::Screen(Screen::Workspace), "q"),
        [Target::Action(Action::Quit)]
    );
}
#[test]
fn mode_enters_acts_and_esc_always_leaves() {
    let mut state = State::new(true);
    state.bindings = bindings(
        r#"
[ui.keys.workspace]
"ctrl-r" = { mode = "review" }
j = "quit"
[ui.keys.mode.review]
j = "filter"
"#,
    );
    press(&mut state, "ctrl-r");
    assert_eq!(state.bindings.mode.as_deref(), Some("review"));
    press(&mut state, "j");
    assert!(state.filtering && !state.quit);
    press(&mut state, "esc");
    assert!(state.bindings.mode.is_none());
    // The following Esc belongs to the filter editor.
    press(&mut state, "esc");
    assert!(!state.filtering);
    press(&mut state, "j");
    assert!(state.quit);
}
#[test]
fn sequence_completion_leader_popup_timeout_suspension_and_context_change() {
    let mut keys = bindings(
        r#"
[ui.keys]
leader = "ctrl-a"
[ui.keys.global]
"leader f" = "filter"
"t t" = "run_failed_tests"
"z z" = "quit"
"a b c d" = "refresh"
"#,
    );
    let context = Context::Screen(Screen::Workspace);
    let now = Instant::now();
    assert!(
        keys.press(context, "ctrl-a".parse().unwrap(), now)
            .is_empty()
    );
    assert_eq!(keys.hint().as_deref(), Some("leader …"));
    assert_eq!(
        keys.press(context, "f".parse().unwrap(), now),
        [Target::Action(Action::Filter)]
    );
    assert!(keys.hint().is_none());
    assert!(keys.press(context, "t".parse().unwrap(), now).is_empty());
    assert!(
        keys.timeout(context, now + Duration::from_millis(999))
            .is_empty()
    );
    assert!(keys.popup_visible());
    assert!(
        keys.timeout(context, now + Duration::from_secs(30))
            .is_empty()
    );
    keys.clear_pending();
    keys.press(context, "t".parse().unwrap(), now);
    assert_eq!(
        keys.press(context, "t".parse().unwrap(), now),
        [Target::Action(Action::RunTests { failed: true })]
    );
    keys.press(context, "z".parse().unwrap(), now);
    assert!(
        keys.timeout(context, now + Duration::from_secs(1))
            .is_empty()
    );
    keys.clear_pending();
    for key in ["a", "b", "c"] {
        assert!(keys.press(context, key.parse().unwrap(), now).is_empty());
    }
    assert_eq!(
        keys.press(context, "d".parse().unwrap(), now),
        [Target::Action(Action::Refresh)]
    );
    keys.press(context, "t".parse().unwrap(), now);
    assert!(
        keys.timeout(
            Context::Screen(Screen::Problem),
            now + Duration::from_secs(1)
        )
        .is_empty()
    );
    assert!(keys.hint().is_none());
}
#[test]
fn unmatched_suffix_is_reprocessed_without_losing_keys() {
    let mut keys = bindings("[ui.keys.global]\n'z z'='quit'\nx='filter'");
    let context = Context::Screen(Screen::Workspace);
    assert!(resolve(&mut keys, context, "z").is_empty());
    assert_eq!(
        resolve(&mut keys, context, "x"),
        [Target::Action(Action::Filter)]
    );
}
#[test]
fn custom_bindings_never_take_text_editor_keys() {
    let text = r#"
[ui.keys.global]
j = "quit"
backspace = "quit"
enter = "quit"
esc = "quit"
"#;
    for input in ["filter", "palette", "form", "stress"] {
        for editing_key in ["j", "backspace", "enter", "esc"] {
            let mut state = State::new(true);
            state.bindings = bindings(text);
            match input {
                "filter" => state.filtering = true,
                "palette" => super::palette::open(&mut state),
                "form" => {
                    state.palette.input = "fetch".into();
                    super::flows::from_palette(&mut state);
                }
                "stress" => {
                    state.screen = Screen::Stress;
                    state.stress.form = Some(super::stress::Form::default());
                }
                _ => unreachable!(),
            }
            press(&mut state, "j");
            assert!(!state.quit, "{input}");
            match input {
                "filter" => assert_eq!(state.filter, "j"),
                "palette" => assert_eq!(state.palette.input, "j"),
                "form" => assert!(
                    state
                        .flows
                        .form
                        .as_ref()
                        .unwrap()
                        .fields
                        .iter()
                        .any(|field| field.value.contains('j'))
                ),
                "stress" => assert!(
                    state
                        .stress
                        .form
                        .as_ref()
                        .unwrap()
                        .values
                        .iter()
                        .any(|value| value.contains('j'))
                ),
                _ => unreachable!(),
            }
            if editing_key != "j" {
                press(&mut state, editing_key);
            }
            assert!(!state.quit, "{input}: {editing_key}");
        }
    }
}
#[test]
fn named_command_uses_palette_execution_with_selected_problem() {
    let mut state = State::new(true);
    state.screen = Screen::Problem;
    state.problem = Some("local:sum".into());
    state.bindings =
        bindings("[commands.my-check]\nargv=['check']\n[ui.keys.problem]\nx={command='my-check'}");
    let effects = press(&mut state, "x");
    let work = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Palette(work) => Some(work),
            _ => None,
        })
        .unwrap();
    assert_eq!(work.argv, ["--problem", "local:sum", "cmd", "my-check"]);
    assert!(!work.plan);
    assert_eq!(state.screen, Screen::PaletteResult);
    assert!(state.palette.running && !state.palette.open);
}
#[test]
fn help_and_footer_render_user_keys_and_expanded_sequences() {
    let mut state = State::new(true);
    state.note.clear();
    state.bindings = bindings(
        "[ui.keys]\nleader='ctrl-a'\n[ui.keys.workspace]\n'leader f'='filter'\n'ctrl-r'='help'\n'/'='none'",
    );
    let entries = super::keys::entries_for(&state);
    assert!(
        entries
            .iter()
            .any(|(key, label, _)| key == "ctrl-a f" && label == "filter")
    );
    assert!(!entries.iter().any(|(key, _, _)| key == "/"));
    press(&mut state, "ctrl-r");
    assert!(state.help);
    let mut terminal = Terminal::new(TestBackend::new(120, 45)).unwrap();
    terminal
        .draw(|frame| super::view::view(&mut state, frame))
        .unwrap();
    let screen = super::test_support::buffer_text(terminal.backend().buffer());
    assert!(screen.contains("ctrl-a f"), "{screen}");
    assert!(screen.contains("ctrl-r"), "{screen}");
    press(&mut state, "esc");
    press(&mut state, "ctrl-a");
    terminal
        .draw(|frame| super::view::view(&mut state, frame))
        .unwrap();
    let screen = super::test_support::buffer_text(terminal.backend().buffer());
    assert!(screen.contains("leader …"), "{screen}");
}
#[test]
fn configured_key_grammar_matches_terminal_parser() {
    for text in [
        "q",
        "T",
        "ctrl-a",
        "alt-x",
        "ctrl-alt-shift-up",
        "shift-tab",
        "f24",
        "space",
        "-",
        "ctrl--",
        "é",
        "cmd-t",
        "alt-ctrl-q",
        "shift-t",
        "shift-space",
        "f0",
        "f25",
        "",
        "a b",
    ] {
        assert_eq!(
            crate::config::keys::valid_key(text),
            text.parse::<super::actions::Key>().is_ok(),
            "{text}"
        );
    }
    // Event adapters still preserve the printable character's case.
    let event = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::SHIFT);
    assert_eq!(super::actions::Key::from(event).to_string(), "T");
}

#[test]
fn tick_shows_popup_and_text_focus_clears_a_pending_prefix() {
    let mut state = State::new(true);
    state.bindings = bindings("[ui.keys.workspace]\n'q q'='filter'\n'ctrl-a f'='quit'");
    let context = Context::Screen(Screen::Workspace);
    let before = Instant::now() - Duration::from_secs(2);
    state.bindings.press(context, "q".parse().unwrap(), before);
    state::update(&mut state, Msg::Tick);
    assert!(!state.quit && state.bindings.popup_visible());
    press(&mut state, "esc");
    press(&mut state, "ctrl-a");
    state.filtering = true;
    press(&mut state, "f");
    assert_eq!(state.filter, "f");
    assert!(!state.quit && state.bindings.hint().is_none());
}

#[test]
fn browser_default_rebinding_help_and_palette() {
    for screen in [Screen::Workspace, Screen::Problem] {
        let context = Context::Screen(screen);
        let mut defaults = Bindings::default();
        assert_eq!(
            resolve(&mut defaults, context, "v"),
            [Target::Action(Action::OpenUrl)]
        );
        let mut configured =
            bindings("[ui.keys.global]\n'b'='open_url'\n[ui.keys.problem]\nv='none'");
        assert_eq!(
            resolve(&mut configured, context, "b"),
            [Target::Action(Action::OpenUrl)]
        );
        let mut state = State::new(true);
        state.screen = screen;
        state.bindings = configured;
        assert!(
            super::keys::entries_for(&state)
                .iter()
                .any(|(key, _, description)| key == "b" && description == "Open page in browser")
        );
    }
    assert!(
        super::palette::complete("open_")
            .iter()
            .any(|entry| entry.word == "open_url")
    );
    let mut state = State::new(true);
    super::palette::open(&mut state);
    state.palette.input = "open_url".into();
    press(&mut state, "enter");
    assert!(!state.palette.open);
    assert_eq!(state.note, "no URL for this problem");
    assert_eq!(
        super::actions::KeyMap::defaults().resolve(Screen::Problem, "w".parse().unwrap()),
        Some(Action::Whitespace)
    );
}

#[test]
fn switch_is_rebindable_and_copy_y_does_not_overlap() {
    let mut state = State::new(true);
    state.screen = Screen::Problem;
    state.problem = Some("local:viewed".into());
    state.workspace_selection = Some("local:selection".into());
    state.bindings = bindings("[ui.keys.problem]\ns='none'\ng='switch'\n");
    assert!(press(&mut state, "s").is_empty());
    assert!(
        matches!(press(&mut state, "g").as_slice(), [Effect::Switch(id)] if id == "local:viewed")
    );
    assert!(
        matches!(press(&mut state, "y").as_slice(), [Effect::Submit(id)] if id == "local:viewed")
    );
}

#[test]
fn sequence_popup_appears_at_300ms_suspends_timeout_consumes_escape_and_unbound_keys() {
    let context = Context::Screen(Screen::Workspace);
    let now = Instant::now();
    for cancel in ["esc", "x"] {
        let mut keys = bindings("[ui.keys.workspace]\n'g r'='refresh'\n'g q'='quit'\nx='quit'");
        keys.press(context, "g".parse().unwrap(), now);
        assert!(
            keys.timeout(context, now + Duration::from_millis(299))
                .is_empty()
        );
        assert!(!keys.popup_visible());
        assert!(
            keys.timeout(context, now + Duration::from_millis(300))
                .is_empty()
        );
        assert!(keys.popup_visible());
        let rows = keys.continuations();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .any(|(key, label, _)| key == "r" && label.contains("Refresh"))
        );
        assert!(
            keys.timeout(context, now + Duration::from_secs(60))
                .is_empty()
        );
        assert!(
            keys.press(
                context,
                cancel.parse().unwrap(),
                now + Duration::from_secs(61)
            )
            .is_empty()
        );
        assert!(!keys.popup_visible() && keys.hint().is_none());
    }
    let mut defaults = Bindings::default();
    defaults.press(context, "z".parse().unwrap(), now);
    defaults.timeout(context, now + Duration::from_millis(300));
    assert!(
        defaults
            .continuations()
            .iter()
            .any(|(key, _, _)| key == "t")
    );
    assert!(
        defaults
            .continuations()
            .iter()
            .any(|(key, _, _)| key == "T")
    );
}

#[test]
fn sequence_popup_click_uses_effective_binding_and_closes_without_prefix_fallback() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut state = State::new(true);
    state.bindings = bindings("[ui.keys.workspace]\n'g x'='filter'\n'g q'='quit'");
    let context = Context::Screen(Screen::Workspace);
    let now = Instant::now();
    state.bindings.press(context, "g".parse().unwrap(), now);
    state
        .bindings
        .timeout(context, now + Duration::from_millis(300));
    let index = state
        .bindings
        .continuations()
        .iter()
        .position(|(key, _, _)| key == "x")
        .unwrap();
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| super::view::view(&mut state, f)).unwrap();
    let text = super::test_support::buffer_text(terminal.backend().buffer());
    assert!(text.contains("choose continuation"));
    let hit = state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .find(|h| h.target == super::mouse::Target::Sequence && h.index == Some(index))
        .unwrap();
    assert!(
        state::update(
            &mut state,
            Msg::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: hit.area.x,
                row: hit.area.y,
                modifiers: KeyModifiers::NONE
            })
        )
        .is_empty()
    );
    assert!(state.filtering && !state.quit && !state.bindings.popup_visible());
}
