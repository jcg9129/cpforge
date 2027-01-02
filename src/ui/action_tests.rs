//! Compatibility checks for the pre-configuration defaults and input precedence.
use super::{
    actions::{Action, Context, Key, KeyMap, Playback},
    default_keys::{self},
    forms::Kind,
    state::{self, Effect, Msg, Screen, State},
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
};

const SCREENS: &[Screen] = &[
    Screen::Workspace,
    Screen::Problem,
    Screen::Live,
    Screen::History,
    Screen::Comparison,
    Screen::PaletteResult,
    Screen::Stress,
    Screen::Transcript,
    Screen::Guided,
];

fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
    state::update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}
fn type_text(state: &mut State, text: &str) {
    for c in text.chars() {
        press(state, KeyCode::Char(c));
    }
}

#[test]
fn canonical_key_text_round_trips_and_rejects_invalid_strings() {
    for text in [
        "t",
        "T",
        "ctrl-p",
        "ctrl-c",
        "ctrl-f",
        "ctrl-up",
        "ctrl-down",
        "enter",
        "esc",
        "up",
        "down",
        "pgdn",
        "pgup",
        "f1",
        "f24",
        "space",
        "tab",
        "shift-tab",
        "backspace",
        "left",
        "right",
        "home",
        "end",
        "insert",
        "delete",
        "-",
        "ctrl--",
        "/",
        "?",
        "é",
        "alt-x",
        "ctrl-alt-shift-up",
        "shift-f1",
    ] {
        let key: Key = text.parse().unwrap();
        assert_eq!(key.to_string(), text);
        assert_eq!(key.to_string().parse::<Key>().unwrap(), key);
    }
    for row in default_keys::rows() {
        for (text, _) in row.bindings {
            for part in text.split_whitespace() {
                assert_eq!(part.parse::<Key>().unwrap().to_string(), part);
            }
        }
    }
    for text in [
        "",
        " ",
        "\n",
        "Ctrl-P",
        "ctrl-",
        "ctrl-ctrl-p",
        "alt-alt-enter",
        "shift-t",
        "shift-T",
        "shift-space",
        "f0",
        "f01",
        "f+1",
        "f25",
        "f256",
        "enter ",
        "escape",
        "page-down",
        "ctrl-unknown",
        "ctrl- enter",
    ] {
        assert!(text.parse::<Key>().is_err(), "{text:?}");
    }
    assert_eq!(
        "alt-ctrl-up".parse::<Key>().unwrap().to_string(),
        "ctrl-alt-up"
    );
    assert_eq!(
        Key::new(KeyCode::BackTab, KeyModifiers::NONE).to_string(),
        "shift-tab"
    );
    assert_eq!(
        Key::new(KeyCode::Char('T'), KeyModifiers::SHIFT).to_string(),
        "T"
    );
    assert_eq!(
        Key::from(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)).to_string(),
        "tab"
    );
    assert_eq!(
        Key::from(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)).to_string(),
        "shift-tab"
    );
    assert_eq!("ctrl-t".parse::<Key>().unwrap().label(), "Ctrl-T");
    assert_eq!("ctrl-T".parse::<Key>().unwrap().label(), "Ctrl-Shift-T");
}

#[test]
fn every_action_and_parameter_is_reachable_in_its_original_contexts() {
    use Action::*;
    use Context::{
        Form, FormReview, Palette as PaletteInput, PaletteConfirm, Picker, Screen as On,
        StressControl, StressForm,
    };
    // This manifest records the old handlers' domains independently of the
    // default binding groups. In particular forms and results differ.
    let expected: &[(Action, &[Context])] = &[
        (
            Actions,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                Context::Contests,
            ],
        ),
        (Unfold, &[On(Screen::Workspace)]),
        (
            Palette,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
            ],
        ),
        (GuidedForm, &[PaletteInput]),
        (
            Move { down: true },
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                PaletteInput,
                FormReview,
                Picker,
            ],
        ),
        (
            Move { down: false },
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                PaletteInput,
                FormReview,
                Picker,
            ],
        ),
        (SelectTest { down: true }, &[StressControl]),
        (SelectTest { down: false }, &[StressControl]),
        (Workspace, &[StressControl]),
        (
            LastStderr,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
            ],
        ),
        (
            Help,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                FormReview,
            ],
        ),
        (
            Quit,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                Picker,
            ],
        ),
        (
            Interrupt,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                Picker,
            ],
        ),
        (Complete, &[PaletteInput]),
        (Recall { previous: true }, &[PaletteInput]),
        (Recall { previous: false }, &[PaletteInput]),
        (
            Accept,
            &[PaletteInput, PaletteConfirm, Form, FormReview, StressForm],
        ),
        (
            Back,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                PaletteInput,
                PaletteConfirm,
                Form,
                FormReview,
                Picker,
            ],
        ),
        (Watch, &[On(Screen::Workspace), On(Screen::Problem)]),
        (
            CancelOnChange,
            &[On(Screen::Workspace), On(Screen::Problem), On(Screen::Live)],
        ),
        (Fetch, &[On(Screen::Workspace)]),
        (Archive, &[On(Screen::Workspace)]),
        (Doctor, &[On(Screen::Workspace)]),
        (History, &[On(Screen::Workspace), On(Screen::Problem)]),
        (
            Open,
            &[
                On(Screen::Workspace),
                On(Screen::History),
                On(Screen::Comparison),
                Picker,
            ],
        ),
        (Fold, &[On(Screen::Workspace)]),
        (
            RunTests { failed: false },
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                StressControl,
            ],
        ),
        (
            RunTests { failed: true },
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                StressControl,
            ],
        ),
        (DebugTests, &[On(Screen::Problem)]),
        (Filter, &[On(Screen::Workspace)]),
        (
            Edit,
            &[On(Screen::Workspace), On(Screen::Problem), StressControl],
        ),
        (
            Refresh,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                StressControl,
            ],
        ),
        (AddTest, &[On(Screen::Problem)]),
        (StageSubmit, &[On(Screen::Problem)]),
        (Stress, &[On(Screen::Problem)]),
        (Timeline, &[On(Screen::Problem)]),
        (RunSelectedTest, &[On(Screen::Problem)]),
        (Rerun, &[On(Screen::Problem)]),
        (CopySource, &[On(Screen::Problem)]),
        (Switch, &[On(Screen::Workspace), On(Screen::Problem)]),
        (Focus, &[On(Screen::Problem), On(Screen::Stress)]),
        (DetailTab { next: true }, &[On(Screen::Problem)]),
        (DetailTab { next: false }, &[On(Screen::Problem)]),
        (Horizontal { columns: -1 }, &[On(Screen::Problem)]),
        (Horizontal { columns: 1 }, &[On(Screen::Problem)]),
        (LeftEdge, &[On(Screen::Problem)]),
        (Diff, &[On(Screen::Problem)]),
        (Whitespace, &[On(Screen::Problem)]),
        (
            Page { down: true },
            &[
                On(Screen::Problem),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                Form,
                FormReview,
                PaletteConfirm,
            ],
        ),
        (
            Page { down: false },
            &[
                On(Screen::Problem),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
                Form,
                FormReview,
                PaletteConfirm,
            ],
        ),
        (
            CancelJob,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                On(Screen::Live),
                On(Screen::History),
                On(Screen::Comparison),
                On(Screen::PaletteResult),
                On(Screen::Stress),
                On(Screen::Transcript),
                On(Screen::Guided),
            ],
        ),
        (Mark, &[On(Screen::History)]),
        (Compare, &[On(Screen::History)]),
        (NewSearch, &[On(Screen::Stress)]),
        (Replay { preserved: false }, &[On(Screen::Stress)]),
        (Replay { preserved: true }, &[On(Screen::Stress)]),
        (Promote, &[On(Screen::Stress)]),
        (OpenInput, &[On(Screen::Stress)]),
        (Field { previous: true }, &[Form, StressForm]),
        (Field { previous: false }, &[Form, StressForm]),
        (ToggleValue, &[Form, Context::Tasks]),
        (SelectAll, &[Context::Tasks]),
        (SelectNone, &[Context::Tasks]),
        (ChooseValue { next: true }, &[Form]),
        (ChooseValue { next: false }, &[Form]),
        (Direction, &[On(Screen::Transcript)]),
        (Boundary { last: true }, &[On(Screen::Transcript)]),
        (Boundary { last: false }, &[On(Screen::Transcript)]),
        (Marker { previous: true }, &[On(Screen::Transcript)]),
        (Marker { previous: false }, &[On(Screen::Transcript)]),
        (
            Playback {
                mode: super::actions::Playback::Current,
            },
            &[On(Screen::Transcript)],
        ),
        (
            Playback {
                mode: super::actions::Playback::Preserved,
            },
            &[On(Screen::Transcript)],
        ),
        (
            Playback {
                mode: super::actions::Playback::Eager,
            },
            &[On(Screen::Transcript)],
        ),
        (
            OpenUrl,
            &[
                On(Screen::Workspace),
                On(Screen::Problem),
                Context::Submission,
                Context::Contests,
                Context::Tasks,
            ],
        ),
        (Divergence, &[On(Screen::Transcript)]),
        (TabNext, &[On(Screen::Workspace)]),
        (TabPrev, &[On(Screen::Workspace)]),
        (TabAdd, &[On(Screen::Workspace)]),
        (TabClose, &[On(Screen::Workspace)]),
        (TabMoveLeft, &[On(Screen::Workspace)]),
        (TabMoveRight, &[On(Screen::Workspace)]),
        (TabGo { n: 1 }, &[On(Screen::Workspace)]),
        (TabGo { n: 2 }, &[On(Screen::Workspace)]),
        (TabGo { n: 3 }, &[On(Screen::Workspace)]),
        (TabGo { n: 4 }, &[On(Screen::Workspace)]),
        (TabGo { n: 5 }, &[On(Screen::Workspace)]),
        (TabGo { n: 6 }, &[On(Screen::Workspace)]),
        (TabGo { n: 7 }, &[On(Screen::Workspace)]),
        (TabGo { n: 8 }, &[On(Screen::Workspace)]),
        (TabGo { n: 9 }, &[On(Screen::Workspace)]),
    ];
    for (action, contexts) in expected {
        assert!(!action.description().is_empty());
        for context in *contexts {
            assert!(
                default_keys::rows()
                    .iter()
                    .flat_map(|row| row.bindings)
                    .filter(|(key, _)| !key.contains(' '))
                    .any(|(key, _)| KeyMap::defaults()
                        .resolve_context(*context, key.parse().unwrap())
                        == Some(*action)),
                "{} is unreachable in {context:?}",
                action.name()
            );
        }
    }
    for row in default_keys::rows() {
        for (_, action) in row.bindings {
            assert!(
                expected.iter().any(|(expected, _)| expected == action),
                "{action:?}"
            );
        }
    }
}

#[test]
fn default_aliases_and_modifiers_keep_their_meanings() {
    for (screen, aliases, action) in [
        (Screen::Workspace, &["right"][..], Action::Unfold),
        (Screen::Workspace, &["space"][..], Action::Actions),
        (Screen::Workspace, &["enter", "l"][..], Action::Open),
        (Screen::Workspace, &["h", "left"][..], Action::Fold),
        (
            Screen::Workspace,
            &["t", "ctrl-t"][..],
            Action::RunTests { failed: false },
        ),
        (
            Screen::Workspace,
            &["T", "ctrl-T"][..],
            Action::RunTests { failed: true },
        ),
        (Screen::Problem, &["tab", "shift-tab"][..], Action::Focus),
        (
            Screen::Problem,
            &["h", "left", "ctrl-left"][..],
            Action::Horizontal { columns: -1 },
        ),
        (
            Screen::Problem,
            &["l", "right"][..],
            Action::Horizontal { columns: 1 },
        ),
        (
            Screen::Stress,
            &["ctrl-up", "ctrl-k"][..],
            Action::SelectTest { down: false },
        ),
        (
            Screen::Transcript,
            &["P"][..],
            Action::Playback {
                mode: Playback::Current,
            },
        ),
        (
            Screen::Transcript,
            &["B"][..],
            Action::Playback {
                mode: Playback::Preserved,
            },
        ),
        (
            Screen::Transcript,
            &["E"][..],
            Action::Playback {
                mode: Playback::Eager,
            },
        ),
    ] {
        for key in aliases {
            assert_eq!(
                KeyMap::defaults().resolve(screen, key.parse().unwrap()),
                Some(action)
            );
        }
    }
    for screen in SCREENS {
        for key in [":", "ctrl-p", "ctrl-alt-p"] {
            assert_eq!(
                KeyMap::defaults().resolve(*screen, key.parse().unwrap()),
                Some(Action::Palette)
            );
        }
        assert_eq!(
            KeyMap::defaults().resolve(*screen, "ctrl-c".parse().unwrap()),
            Some(Action::Interrupt)
        );
    }
    assert_eq!(
        KeyMap::defaults().resolve_context(Context::Palette, "ctrl-alt-shift-up".parse().unwrap()),
        Some(Action::Recall { previous: true })
    );
    assert_eq!(
        KeyMap::defaults().resolve_context(Context::Palette, "ctrl-tab".parse().unwrap()),
        Some(Action::Complete)
    );
    assert_eq!(
        KeyMap::defaults().resolve_context(Context::PaletteConfirm, "ctrl-pgdn".parse().unwrap()),
        Some(Action::Page { down: true })
    );
    assert_eq!(
        KeyMap::defaults().resolve_context(Context::Palette, "shift-tab".parse().unwrap()),
        None
    );
    assert_eq!(
        KeyMap::defaults().resolve_context(Context::Palette, "ctrl-q".parse().unwrap()),
        None
    );
    assert_eq!(
        KeyMap::defaults().resolve(Screen::Stress, "ctrl-L".parse().unwrap()),
        Some(Action::LastStderr)
    );
    assert_eq!(
        // Ctrl-N is the global tab_add; any other unbound Ctrl key falls through.
        KeyMap::defaults().resolve(Screen::Stress, "ctrl-y".parse().unwrap()),
        None
    );
    assert_eq!(
        KeyMap::defaults().resolve(Screen::Guided, "j".parse().unwrap()),
        None
    );
}

#[test]
fn help_overlay_lists_runnable_descriptors_on_every_screen() {
    for screen in SCREENS {
        let mut state = State::new(true);
        state.screen = *screen;
        super::menu::open(&mut state, true);
        let menu = state.menu.as_ref().unwrap();
        assert!(menu.help);
        assert!(
            menu.entries
                .iter()
                .any(|e| e.descriptor.action == Action::Help)
        );
        assert!(menu.entries.iter().all(|e| !e.descriptor.label.is_empty()));
        let mut terminal = Terminal::new(TestBackend::new(160, 100)).unwrap();
        terminal
            .draw(|frame| super::view::view(&mut state, frame))
            .unwrap();
        let rendered = super::test_support::buffer_text(terminal.backend().buffer());
        assert!(rendered.contains("Help —"));
        assert!(rendered.contains("Workspace"));
    }
    assert_eq!(
        super::keys::picker_footer(),
        "Type query (tag:dp, OR, -word) · Up/Down move · Enter select · Esc/q cancel"
    );
}

#[test]
fn filter_palette_and_guided_fields_receive_q_j_slash_as_text() {
    let mut filter = State::new(true);
    press(&mut filter, KeyCode::Char('/'));
    type_text(&mut filter, "qj/");
    assert_eq!(filter.filter, "qj/");
    assert!(filter.filtering && !filter.quit && !filter.palette.open);

    let mut palette = State::new(true);
    press(&mut palette, KeyCode::Char(':'));
    type_text(&mut palette, "qj/");
    assert_eq!(palette.palette.input, "qj/");
    assert!(palette.palette.open && !palette.quit);

    let mut guided = State::new(true);
    guided.palette.input = "test".into();
    super::flows::from_palette(&mut guided);
    let form = guided.flows.form.as_mut().unwrap();
    form.selected = form
        .fields
        .iter()
        .position(|field| field.kind == Kind::Text)
        .unwrap();
    form.fields[form.selected].value.clear();
    type_text(&mut guided, "qj/");
    let form = guided.flows.form.as_ref().unwrap();
    assert_eq!(form.fields[form.selected].value, "qj/");
    assert!(!guided.quit && !guided.palette.open);

    palette.palette.open = false;
    palette.flows.archive = Some(super::confirmation::Confirmation::new(
        &palette,
        "Delete history".into(),
        vec![],
        "Cannot be undone".into(),
        super::confirmation::Class::Unrecoverable,
        super::confirmation::Pending::Shell,
    ));
    type_text(&mut palette, "qj/");
    assert_eq!(palette.flows.archive.as_ref().unwrap().typed, "qj/");
    assert!(!palette.quit);
}

#[test]
fn cancellation_and_overlays_keep_input_precedence() {
    let mut state = State::new(true);
    state.active = true;
    state.filtering = true;
    type_text(&mut state, "xqj/");
    assert_eq!(state.filter, "xqj/");
    assert_eq!(state.live.cancels, 0);
    let effects = state::update(
        &mut state,
        Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(effects.as_slice(), [Effect::Cancel]));
    assert_eq!(state.live.cancels, 1);
    state.palette.open = true;
    let effects = state::update(
        &mut state,
        Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    );
    assert!(effects.is_empty());
    assert_eq!(state.live.cancels, 1);
    state.palette.open = false;
    state.filtering = false;
    state.help = true;
    press(&mut state, KeyCode::Esc);
    assert!(!state.help && !state.quit);
    assert!(press(&mut state, KeyCode::Char('x')).is_empty());
    assert!(state.flows.archive.is_some());
    assert!(matches!(
        press(&mut state, KeyCode::Enter).as_slice(),
        [Effect::Cancel]
    ));
}

#[test]
fn stress_control_navigation_keeps_its_fallthrough() {
    let mut state = State::new(true);
    state.screen = Screen::Stress;
    state.stress.selected = 3;
    state.test_selected = 2;
    state::update(
        &mut state,
        Msg::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL)),
    );
    assert_eq!(state.test_selected, 1);
    assert_eq!(state.stress.selected, 3);
    state::update(
        &mut state,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::CONTROL)),
    );
    assert_eq!(state.screen, Screen::Workspace);
}

#[test]
fn work_tab_defaults_are_distinct_and_sequences_resolve_in_every_screen() {
    use crate::config::keys::Target;
    for screen in SCREENS {
        let context = Context::Screen(*screen);
        let mut bindings = super::bindings::Bindings::default();
        bindings.screen = *screen;
        for (text, action) in [
            ("alt-left", Action::TabPrev),
            ("alt-right", Action::TabNext),
            ("ctrl-n", Action::TabAdd),
            ("ctrl-w", Action::TabClose),
            ("alt-shift-left", Action::TabMoveLeft),
            ("alt-shift-right", Action::TabMoveRight),
        ] {
            assert_eq!(
                bindings.press(context, text.parse().unwrap(), std::time::Instant::now()),
                [Target::Action(action)],
                "{screen:?}: {text}"
            );
        }
        for n in 1..=9 {
            let text = format!("alt-{n}");
            assert_eq!(
                bindings.press(context, text.parse().unwrap(), std::time::Instant::now()),
                [Target::Action(Action::TabGo { n })]
            );
        }
        for (suffix, action) in [("t", Action::TabNext), ("T", Action::TabPrev)] {
            assert!(
                bindings
                    .press(context, "z".parse().unwrap(), std::time::Instant::now())
                    .is_empty()
            );
            assert_eq!(
                bindings.press(context, suffix.parse().unwrap(), std::time::Instant::now()),
                [Target::Action(action)]
            );
        }
    }
}

#[test]
fn debug_report_renders_marker_and_sanitizer_reason() {
    let value = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/debug_report.json"
    ))
    .unwrap();
    let mut report = super::documents::Report::parse(&value).unwrap();
    report.tests[0].run.memory = "33554432 bytes (root, observed)".into();
    assert!(report.summary.contains("[debug]"));
    assert!(
        report.tests[0]
            .reason
            .contains("heap-buffer-overflow (AddressSanitizer) at main.cpp:5:2")
    );
    let mut state = State::new(true);
    state.problem = Some(report.problem.clone());
    state.screen = Screen::Problem;
    state
        .reports
        .insert(report.problem.clone(), Box::new(report));
    let mut terminal = Terminal::new(TestBackend::new(120, 45)).unwrap();
    terminal
        .draw(|frame| super::view::view(&mut state, frame))
        .unwrap();
    let text = super::test_support::buffer_text(terminal.backend().buffer());
    assert!(text.contains("[debug]"), "{text}");
    assert!(text.contains("heap-buffer-overflow"), "{text}");
    assert!(text.contains("32 MiB"), "{text}");
    assert!(!text.contains("33554432 bytes"), "{text}");
    state.screen = Screen::Transcript;
    terminal
        .draw(|frame| super::view::view(&mut state, frame))
        .unwrap();
    let transcript = super::test_support::buffer_text(terminal.backend().buffer());
    assert!(
        transcript.contains("[debug]") && transcript.contains("heap-buffer-overflow"),
        "{transcript}"
    );
}

#[test]
fn submission_panel_renders_clipboard_failure_without_wire_or_debug_words() {
    let mut value: serde_json::Value =
        serde_json::from_slice(include_bytes!("../../tests/fixtures/submit/submit.json")).unwrap();
    let mut state = State::new(true);
    state.screen = Screen::Problem;
    state.problem = Some("local:p".into());
    value["submission"]["clipboard"] =
        serde_json::json!({"kind":"failed", "reason":"exit", "message":"Exited { code: 1 }"});
    state.submission =
        Some(super::documents::submission(&serde_json::to_vec(&value).unwrap()).unwrap());
    let mut terminal = Terminal::new(TestBackend::new(120, 45)).unwrap();
    terminal
        .draw(|frame| super::view::view(&mut state, frame))
        .unwrap();
    let text = super::test_support::buffer_text(terminal.backend().buffer());
    assert!(
        text.contains("Clipboard: copy failed (tool exited with code 1)"),
        "{text}"
    );
    for token in ["not_requested", "Exited {", "Some(", "None"] {
        assert!(!text.contains(token), "{text}");
    }
}

#[test]
fn debugger_actions_are_in_menus_without_default_keys() {
    for (action, context) in [
        (Action::Debugger, Context::Screen(Screen::Problem)),
        (Action::DebuggerSubmission, Context::Screen(Screen::Problem)),
        (Action::DebuggerFailure, Context::StressControl),
    ] {
        assert!(
            super::actions::descriptors()
                .iter()
                .any(|d| d.action == action && d.bound_in(context))
        );
        assert!(
            default_keys::rows()
                .iter()
                .flat_map(|r| r.bindings)
                .all(|(_, bound)| *bound != action)
        );
    }
}
