//! Menus are an input route, not another executor. Assert effects and identities.
use super::{
    actions::{self, Action, Context, Section},
    documents::{Problem, Report},
    forms::Kind,
    menu,
    mouse::Target,
    state::{self, Effect, Msg, Screen, State},
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
};

fn fixture(screen: Screen) -> State {
    let mut state = State::new(true);
    state.problems = ["local:a", "local:b"]
        .into_iter()
        .map(|id| Problem {
            id: id.into(),
            name: id.trim_start_matches("local:").into(),
            contests: vec!["1".into()],
            ..Default::default()
        })
        .collect();
    state.problem = Some("local:a".into());
    state.workspace_selection = Some("local:b".into());
    state.selected = 1;
    state.screen = screen;
    let raw = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/passing.json"
    ))
    .unwrap();
    let mut report = Report::parse(&raw).unwrap();
    report.problem = "local:a".into();
    report.tests[0].id = "sample-1".into();
    let mut second = report.tests[0].clone();
    second.id = "sample-2".into();
    report.tests.push(second);
    state.reports.insert("local:a".into(), Box::new(report));
    state
}
fn press(state: &mut State, key: &str) -> Vec<Effect> {
    let key: actions::Key = key.parse().unwrap();
    state::update(state, Msg::Key(KeyEvent::new(key.code, key.modifiers)))
}
fn draw(state: &mut State, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| super::view::view(state, f)).unwrap();
    super::test_support::buffer_text(terminal.backend().buffer())
}
fn entry(state: &State, action: Action) -> usize {
    state
        .menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.descriptor.action == action)
        .unwrap()
}
fn click(
    state: &mut State,
    target: Target,
    index: Option<usize>,
    button: MouseButton,
) -> Vec<Effect> {
    let hit = state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .find(|h| h.target == target && h.index == index)
        .unwrap();
    state::update(
        state,
        Msg::Mouse(MouseEvent {
            kind: MouseEventKind::Down(button),
            column: hit.area.x,
            row: hit.area.y,
            modifiers: KeyModifiers::NONE,
        }),
    )
}

#[test]
fn submission_actions_are_instant_and_only_prepare_has_a_default_key() {
    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    for action in [
        Action::StageSubmit,
        Action::SubmitForm,
        Action::DebugSubmission,
        Action::OpenSubmission,
        Action::Debugger,
        Action::DebuggerSubmission,
    ] {
        let entry = &state.menu.as_ref().unwrap().entries[entry(&state, action)];
        assert_eq!(
            entry.descriptor.confirm,
            super::confirmation::Class::Instant
        );
        assert_eq!(
            entry.key,
            if action == Action::StageSubmit {
                "u"
            } else {
                ""
            }
        );
    }
    state.menu = None;
    let effects = press(&mut state, "u");
    assert!(
        matches!(effects.as_slice(), [Effect::Start(request)] if request.args ==
        ["--problem", "local:a", "submit-prep", "--events"].map(std::ffi::OsString::from))
    );
    assert_eq!(state.screen, Screen::Live);
    assert!(state.flows.stage && state.active);
    assert!(state.flows.task.is_none() && state.flows.form.is_none());
}

#[test]
fn submit_form_menu_action_opens_the_existing_options_form() {
    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    let index = entry(&state, Action::SubmitForm);
    assert!(menu::run(&mut state, index).is_empty());
    assert_eq!(state.screen, Screen::Guided);
    assert!(state.flows.task.is_some());
    assert_eq!(state.flows.title, "Prepare submission");
    assert!(!state.active);
}

#[test]
fn debug_submission_uses_viewed_problem_debug_events_and_disables_copying() {
    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    let index = entry(&state, Action::DebugSubmission);
    let effects = menu::run(&mut state, index);
    let [Effect::Start(request)] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    use clap::Parser;
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once(std::ffi::OsStr::new("cpf"))
            .chain(request.args.iter().map(|a| a.as_os_str())),
    )
    .unwrap();
    assert_eq!(cli.problem.as_deref(), Some("local:a"));
    let Some(crate::cli::Command::SubmitPrep(args)) = cli.command else {
        panic!("expected submit-prep");
    };
    assert!(args.debug && args.events && args.no_copy);
    assert!(!args.copy && !args.source_copy);
    assert_eq!(state.screen, Screen::Live);
    assert!(state.flows.debug_submission);
    assert!(state.flows.task.is_none());
}

#[test]
fn open_submission_is_dimmed_until_prepared_and_uses_the_editor_effect() {
    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    let index = entry(&state, Action::OpenSubmission);
    assert_eq!(
        state.menu.as_ref().unwrap().entries[index].availability,
        Err("no submission yet; prepare one first".into())
    );
    assert!(menu::run(&mut state, index).is_empty());
    assert!(!state.busy && !state.editor_pending);
    // A prepared submission for another problem cannot enable this action.
    state.problems[1].prepared = true;
    menu::refresh(&mut state);
    assert!(
        state.menu.as_ref().unwrap().entries[index]
            .availability
            .is_err()
    );
    state.problems[0].prepared = true;
    menu::refresh(&mut state);
    assert!(
        state.menu.as_ref().unwrap().entries[index]
            .availability
            .is_ok()
    );
    let effects = menu::run(&mut state, index);
    assert!(matches!(effects.as_slice(), [Effect::LoadSubmissionPath(id)] if id == "local:a"));
    assert!(state.busy && state.editor_pending);
    let path = std::path::PathBuf::from("prepared").join("main.cpp");
    let effects = state::update(
        &mut state,
        Msg::DocumentLoaded(Box::new(state::Loaded::EditorPath(Ok(path.clone())))),
    );
    assert!(
        effects.iter().any(|effect| matches!(effect, Effect::Suspend(super::runner::Foreground::Editor(p)) if p == &path))
    );
}

#[test]
fn contexts_sections_and_disabled_reasons_come_from_descriptors() {
    for screen in [
        Screen::Workspace,
        Screen::Problem,
        Screen::Live,
        Screen::History,
        Screen::Comparison,
        Screen::Stress,
        Screen::Transcript,
        Screen::PaletteResult,
        Screen::Guided,
    ] {
        let mut state = fixture(screen);
        menu::open(&mut state, false);
        let entries = &state.menu.as_ref().unwrap().entries;
        for action in [
            Action::Fetch,
            Action::Add,
            Action::Contests,
            Action::History,
            Action::Doctor,
            Action::Help,
            Action::Quit,
            Action::Palette,
        ] {
            assert!(
                entries.iter().any(|e| e.descriptor.action == action),
                "{screen:?}: {action:?}"
            );
        }
        assert!(
            entries
                .windows(2)
                .all(|e| e[0].descriptor.section <= e[1].descriptor.section)
        );
        if matches!(screen, Screen::Workspace | Screen::Problem) {
            let failed = entries
                .iter()
                .find(|e| e.descriptor.action == Action::RunTests { failed: true })
                .unwrap();
            assert_eq!(
                failed.availability,
                Err("No failed tests in the latest report".into())
            );
            let text = draw(&mut state, 160, 100);
            assert!(text.contains("No failed tests in the latest report"));
        }
    }
    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    assert_eq!(
        state.menu.as_ref().unwrap().target.title,
        "Test sample-1 of a"
    );
    assert_eq!(
        state.menu.as_ref().unwrap().entries[entry(&state, Action::RunSelectedTest)]
            .descriptor
            .section,
        Section::Item
    );
    assert_eq!(
        state.menu.as_ref().unwrap().entries[entry(&state, Action::Switch)]
            .descriptor
            .section,
        Section::Screen
    );
    let index = entry(&state, Action::RunTests { failed: true });
    let effects = menu::run(&mut state, index);
    assert!(effects.is_empty());
    assert!(state.menu.is_some());
    assert_eq!(state.note, "No failed tests in the latest report");
}

#[test]
fn captures_problem_and_test_by_identity_across_refresh_and_selection_changes() {
    let mut state = fixture(Screen::Workspace);
    press(&mut state, "space");
    assert_eq!(state.menu.as_ref().unwrap().target.title, "Problem a");
    state.problems.swap(0, 1);
    state.selected = 1; // now points at b
    let index = entry(&state, Action::Switch);
    assert!(
        matches!(menu::run(&mut state, index).as_slice(), [Effect::Switch(id)] if id == "local:a")
    );
    assert_eq!(state.workspace_selection.as_deref(), Some("local:b"));

    let mut state = fixture(Screen::Problem);
    press(&mut state, "space");
    state.reports.get_mut("local:a").unwrap().tests.swap(0, 1);
    let index = entry(&state, Action::RunSelectedTest);
    let effects = menu::run(&mut state, index);
    let request = effects
        .iter()
        .find_map(|e| {
            if let Effect::Start(r) = e {
                Some(r)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(request.problem.as_deref(), Some("local:a"));
    assert!(
        request
            .args
            .windows(2)
            .any(|pair| pair == ["--case", "sample-1"])
    );
}

#[test]
fn vanished_targets_never_fall_back_to_a_neighbour_or_workspace_selection() {
    let mut state = fixture(Screen::Workspace);
    press(&mut state, "space");
    state.problems.remove(0);
    let index = entry(&state, Action::Switch);
    assert!(menu::run(&mut state, index).is_empty());
    assert!(state.menu.is_some());
    assert_eq!(state.workspace_selection.as_deref(), Some("local:b"));
}

#[test]
fn filtering_reuses_unicode_fuzzy_matching_and_keeps_disabled_entries() {
    let mut state = fixture(Screen::Problem);
    press(&mut state, "space");
    press(&mut state, "/");
    for c in "rn fl".chars() {
        let key = if c == ' ' {
            "space".into()
        } else {
            c.to_string()
        };
        press(&mut state, &key);
    }
    let menu = state.menu.as_ref().unwrap();
    let visible: Vec<_> = menu
        .visible()
        .into_iter()
        .map(|i| menu.entries[i].descriptor.action)
        .collect();
    assert!(visible.contains(&Action::RunTests { failed: true }));
    assert!(!visible.contains(&Action::Quit));
    press(&mut state, "esc");
    assert!(state.menu.is_none());
}

#[test]
fn effective_rebindings_drive_display_and_menu_shortcut_execution() {
    let mut state = fixture(Screen::Workspace);
    let (keys, diagnostics) = crate::config::key_tests::configured(
        "[ui.keys.workspace]\ns='none'\n'ctrl-g'='switch'",
        crate::config::Platform::Linux,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    state.bindings = super::bindings::Bindings::new(keys);
    press(&mut state, "space");
    let index = entry(&state, Action::Switch);
    assert_eq!(state.menu.as_ref().unwrap().entries[index].key, "ctrl-g");
    assert!(
        matches!(press(&mut state, "ctrl-g").as_slice(), [Effect::Switch(id)] if id == "local:a")
    );
}

#[test]
fn right_click_selects_the_row_and_footer_buttons_run_actions() {
    let mut state = fixture(Screen::Workspace);
    draw(&mut state, 160, 48);
    click(&mut state, Target::Workspace, Some(2), MouseButton::Right);
    assert_eq!(
        state.menu.as_ref().unwrap().target.problem.as_deref(),
        Some("local:b")
    );
    press(&mut state, "esc");
    draw(&mut state, 160, 48);
    click(
        &mut state,
        Target::Footer(Action::Actions),
        None,
        MouseButton::Left,
    );
    assert!(state.menu.is_some());
    press(&mut state, "esc");
    draw(&mut state, 160, 48);
    click(
        &mut state,
        Target::Footer(Action::Palette),
        None,
        MouseButton::Left,
    );
    assert!(state.palette.open);
    press(&mut state, "esc");
    assert!(state.palette.open);
    press(&mut state, "esc");
    draw(&mut state, 160, 48);
    click(
        &mut state,
        Target::Footer(Action::Help),
        None,
        MouseButton::Left,
    );
    assert!(state.menu.as_ref().unwrap().help);
}

#[test]
fn fold_keys_and_header_click_do_not_open_or_switch_problems() {
    let mut state = fixture(Screen::Workspace);
    state.selected = 0;
    press(&mut state, "h");
    assert!(state.collapsed.contains("1"));
    press(&mut state, "right");
    assert!(!state.collapsed.contains("1"));
    press(&mut state, "left");
    assert!(state.collapsed.contains("1"));
    draw(&mut state, 120, 40);
    click(&mut state, Target::Workspace, Some(0), MouseButton::Left);
    assert!(!state.collapsed.contains("1"));
    draw(&mut state, 120, 40);
    click(&mut state, Target::Workspace, Some(0), MouseButton::Left);
    assert!(state.collapsed.contains("1"));
    press(&mut state, "space");
    assert_eq!(state.menu.as_ref().unwrap().target.title, "Contest 1");
    assert_eq!(state.workspace_selection.as_deref(), Some("local:b"));
}

#[test]
fn space_toggles_flags_and_inserts_text_in_forms_and_menu_is_clickable() {
    let mut state = fixture(Screen::Workspace);
    state.palette.input = "test".into();
    super::flows::from_palette(&mut state);
    let form = state.flows.form.as_mut().unwrap();
    form.selected = form
        .fields
        .iter()
        .position(|f| f.kind == Kind::Flag)
        .unwrap();
    let before = form.fields[form.selected].value.clone();
    press(&mut state, "space");
    let form = state.flows.form.as_ref().unwrap();
    assert_ne!(form.fields[form.selected].value, before);
    assert!(state.menu.is_none());
    draw(&mut state, 160, 48);
    click(
        &mut state,
        Target::Footer(Action::Actions),
        None,
        MouseButton::Left,
    );
    assert_eq!(state.menu.as_ref().unwrap().target.context, Context::Form);
    press(&mut state, "esc");
    let form = state.flows.form.as_mut().unwrap();
    form.selected = form
        .fields
        .iter()
        .position(|f| f.kind == Kind::Text)
        .unwrap();
    let before = form.fields[form.selected].value.clone();
    press(&mut state, "space");
    assert_eq!(
        state.flows.form.as_ref().unwrap().fields[state.flows.form.as_ref().unwrap().selected]
            .value,
        before + " "
    );
}

#[test]
fn help_enter_runs_the_same_action_and_mouse_runs_selected_rows() {
    let mut state = fixture(Screen::Workspace);
    press(&mut state, "?");
    let index = entry(&state, Action::Switch);
    let menu = state.menu.as_mut().unwrap();
    menu.selected = menu.visible().iter().position(|i| *i == index).unwrap();
    assert!(
        matches!(press(&mut state, "enter").as_slice(), [Effect::Switch(id)] if id == "local:a")
    );

    menu::open(&mut state, false);
    draw(&mut state, 160, 100);
    let index = entry(&state, Action::Switch);
    let position = state
        .menu
        .as_ref()
        .unwrap()
        .visible()
        .iter()
        .position(|i| *i == index)
        .unwrap();
    assert!(
        matches!(click(&mut state, Target::Menu, Some(position), MouseButton::Left).as_slice(), [Effect::Switch(id)] if id == "local:a")
    );
}

#[test]
fn every_action_has_a_menu_route_in_an_applicable_context() {
    // Physical movement/scrolling only. These operate the menu itself; all
    // semantic view controls (tabs, focus, markers, values) must stay in menus.
    const NAVIGATION: &[&str] = &["move", "select_test", "horizontal", "left_edge", "page"];
    let contexts: Vec<_> = [
        Screen::Workspace,
        Screen::Problem,
        Screen::Live,
        Screen::History,
        Screen::Comparison,
        Screen::PaletteResult,
        Screen::Stress,
        Screen::Transcript,
        Screen::Guided,
    ]
    .into_iter()
    .map(Context::Screen)
    .chain([
        Context::Palette,
        Context::PaletteConfirm,
        Context::Form,
        Context::FormReview,
        Context::StressForm,
        Context::StressConfirm,
        Context::StressControl,
        Context::Picker,
        Context::Contests,
        Context::Tasks,
        Context::Submission,
    ])
    .collect();
    for spec in crate::config::key_actions::ACTIONS {
        assert_eq!(
            actions::pure_navigation(spec.action),
            NAVIGATION.contains(&spec.action.name())
        );
        if NAVIGATION.contains(&spec.action.name()) {
            continue;
        }
        let mut state = fixture(Screen::Workspace);
        assert!(
            contexts.iter().any(|context| {
                let mut target = menu::Captured::new(&state);
                target.context = *context;
                if let Context::Screen(screen) = context {
                    state.screen = *screen;
                }
                menu::entries(&state, &target)
                    .iter()
                    .any(|e| e.descriptor.action.name() == spec.action.name())
            }),
            "missing menu route for {}",
            spec.action.name()
        );
    }
}

#[test]
fn contest_form_chooses_site_and_hands_off_without_switching() {
    let mut state = fixture(Screen::Workspace);
    menu::dispatch(&mut state, Action::Contests);
    assert_eq!(state.flows.form.as_ref().unwrap().command, "contests");
    assert!(press(&mut state, "enter").is_empty()); // review
    let effects = press(&mut state, "enter");
    let request = effects
        .iter()
        .find_map(|e| match e {
            Effect::Suspend(super::runner::Foreground::Console(request)) => Some(request),
            _ => None,
        })
        .unwrap();
    assert_eq!(request.args, ["contests", "codeforces", "--no-switch"]);
    assert_eq!(state.workspace_selection.as_deref(), Some("local:b"));
}

#[test]
fn footer_test_button_uses_the_viewed_problem_and_selected_test() {
    let mut state = fixture(Screen::Problem);
    state.test_selected = 1;
    draw(&mut state, 300, 48);
    let effects = click(
        &mut state,
        Target::Footer(Action::RunSelectedTest),
        None,
        MouseButton::Left,
    );
    let request = effects
        .iter()
        .find_map(|e| {
            if let Effect::Start(r) = e {
                Some(r)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(request.problem.as_deref(), Some("local:a"));
    assert!(
        request
            .args
            .windows(2)
            .any(|pair| pair == ["--case", "sample-2"])
    );
}

#[test]
fn availability_refreshes_without_retargeting_an_open_menu() {
    let mut state = fixture(Screen::Problem);
    state.active = true;
    menu::open(&mut state, false);
    let index = entry(&state, Action::RunSelectedTest);
    assert!(
        state.menu.as_ref().unwrap().entries[index]
            .availability
            .is_err()
    );
    state.active = false;
    state.test_selected = 1;
    state::update(&mut state, Msg::Tick);
    assert!(
        state.menu.as_ref().unwrap().entries[index]
            .availability
            .is_ok()
    );
    assert_eq!(
        state.menu.as_ref().unwrap().target.test.as_deref(),
        Some("sample-1")
    );
}

#[test]
fn delayed_menu_shortcuts_keep_the_captured_identity() {
    let mut state = fixture(Screen::Workspace);
    let (keys, diagnostics) = crate::config::key_tests::configured(
        "[ui.keys.global]\n's s'='edit'",
        crate::config::Platform::Linux,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    state.bindings = super::bindings::Bindings::new(keys);
    menu::open(&mut state, false);
    press(&mut state, "s");
    assert!(state.menu.is_some());
    state.problems.swap(0, 1);
    state.bindings.timeout(
        Context::Screen(Screen::Workspace),
        std::time::Instant::now() + std::time::Duration::from_millis(300),
    );
    assert!(state.bindings.popup_visible());
    assert!(state::update(&mut state, Msg::Tick).is_empty());
    assert!(
        matches!(press(&mut state, "s").as_slice(), [Effect::LoadEditorPath(id)] if id == "local:a")
    );
}

#[test]
fn comparison_and_history_menus_capture_row_identity() {
    use super::{compare, history};
    let mut state = fixture(Screen::Comparison);
    let report = state.reports["local:a"].clone();
    let snapshot = || {
        Box::new(history::Snapshot {
            raw: serde_json::json!({}),
            report: report.clone(),
            started: String::new(),
            command: "test".into(),
        })
    };
    state.history.compared = Some(Box::new(history::Compared {
        a: snapshot(),
        b: snapshot(),
        comparison: compare::Comparison {
            problem: "local:a".into(),
            older: "old".into(),
            newer: "new".into(),
            rows: ["sample-1", "sample-2"]
                .into_iter()
                .map(|id| compare::Row {
                    id: id.into(),
                    class: compare::Class::StillPassing,
                    reason: String::new(),
                })
                .collect(),
            selected: 0,
        },
    }));
    menu::open(&mut state, false);
    state
        .history
        .compared
        .as_mut()
        .unwrap()
        .comparison
        .rows
        .swap(0, 1);
    let index = entry(&state, Action::Open);
    menu::run(&mut state, index);
    assert_eq!(state.screen, Screen::Problem);
    assert_eq!(
        state.report().unwrap().tests[state.test_selected].id,
        "sample-1"
    );

    let mut state = fixture(Screen::History);
    state.history.entries = ["old", "new"]
        .into_iter()
        .map(|job| history::Entry {
            job: job.into(),
            loaded: None,
            pending: false,
        })
        .collect();
    menu::open(&mut state, false);
    state.history.entries.swap(0, 1);
    let index = entry(&state, Action::Mark);
    menu::run(&mut state, index);
    assert!(state.history.marked.contains("old"));
    assert!(!state.history.marked.contains("new"));
}

#[test]
fn stress_menu_captures_failure_and_disables_unavailable_retained_replay() {
    let mut state = fixture(Screen::Stress);
    state.stress.problem = "local:a".into();
    state.stress.listing.failures = ["failure-a", "failure-b"]
        .into_iter()
        .map(|id| super::stress::Failure {
            id: Some(id.into()),
            binaries: "none".into(),
            ..Default::default()
        })
        .collect();
    menu::open(&mut state, false);
    let saved = entry(&state, Action::Replay { preserved: true });
    assert_eq!(
        state.menu.as_ref().unwrap().entries[saved].availability,
        Err("Retained programs unavailable".into())
    );
    assert!(menu::run(&mut state, saved).is_empty());
    state.stress.listing.failures.swap(0, 1);
    let index = entry(&state, Action::Replay { preserved: false });
    let effects = menu::run(&mut state, index);
    let request = effects
        .iter()
        .find_map(|e| {
            if let Effect::Start(r) = e {
                Some(r)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(request.problem.as_deref(), Some("local:a"));
    assert!(
        request
            .args
            .windows(2)
            .any(|pair| pair == ["--replay", "failure-a"])
    );
}

#[test]
fn palette_keeps_actions_footer_visible_and_opens_its_own_menu() {
    let mut state = fixture(Screen::Workspace);
    press(&mut state, ":");
    let text = draw(&mut state, 80, 24);
    assert!(text.lines().last().unwrap().contains("Actions"));
    click(
        &mut state,
        Target::Footer(Action::Actions),
        None,
        MouseButton::Left,
    );
    assert_eq!(
        state.menu.as_ref().unwrap().target.context,
        Context::Palette
    );
    assert!(
        state
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.descriptor.action == Action::GuidedForm)
    );
}

#[test]
fn stress_menu_shows_control_bindings_from_the_effective_resolver() {
    let mut state = fixture(Screen::Stress);
    menu::open(&mut state, false);
    let edit = entry(&state, Action::Edit);
    assert_eq!(state.menu.as_ref().unwrap().entries[edit].key, "ctrl-e");
    let tests = entry(&state, Action::RunTests { failed: false });
    assert_eq!(state.menu.as_ref().unwrap().entries[tests].key, "ctrl-t");
}

#[test]
fn promotion_menu_applies_the_captured_failure_without_confirmation() {
    let mut state = fixture(Screen::Stress);
    state.stress.problem = "local:a".into();
    state.stress.listing.failures = ["failure-a", "failure-b"]
        .into_iter()
        .map(|id| super::stress::Failure {
            id: Some(id.into()),
            ..Default::default()
        })
        .collect();
    menu::open(&mut state, false);
    let index = entry(&state, Action::Promote);
    state.stress.selected = 1;
    assert!(
        matches!(menu::run(&mut state, index).as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), super::stress::Work::Promote { id, .. } if id == "failure-a"))
    );
    assert!(state.flows.archive.is_none());
}

#[test]
fn confirmation_popup_blocks_the_underlying_context_menu() {
    let mut state = fixture(Screen::Guided);
    state.flows.archive = Some(super::confirmation::Confirmation::new(
        &state,
        "Archive problem a".into(),
        vec![],
        "Undo: cpf restore <snapshot>".into(),
        super::confirmation::Class::Recoverable,
        super::confirmation::Pending::Archive,
    ));
    draw(&mut state, 120, 40);
    let rect = state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .find(|hit| hit.target == Target::Confirmation)
        .unwrap()
        .area;
    state::update(
        &mut state,
        Msg::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert!(state.menu.is_none());
    assert!(state.flows.archive.is_some());
}

#[test]
fn running_a_menu_action_accepts_the_workspace_filter_focus() {
    let mut state = fixture(Screen::Workspace);
    state.filtering = true;
    menu::open(&mut state, false);
    let index = entry(&state, Action::ChooseTests);
    let effects = menu::run(&mut state, index);
    assert!(!state.filtering);
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Picker(work)
        if matches!(work.as_ref(), super::picker::choices::Work::Load { problem, .. } if problem == "local:a"))));
    assert_eq!(
        state.picker.as_ref().unwrap().kind,
        super::picker::choices::Kind::RunTests
    );
}

#[test]
fn completed_job_and_removed_test_cannot_retarget_an_open_menu() {
    let mut state = fixture(Screen::Live);
    state.active = true;
    state.live.problem = "local:a".into();
    state.live.job = "job-a".into();
    state.live.started = Some(std::time::Instant::now());
    menu::open(&mut state, false);
    state.live.job = "job-b".into();
    state.live.started = Some(std::time::Instant::now());
    menu::refresh(&mut state);
    let index = entry(&state, Action::CancelJob);
    assert_eq!(
        state.menu.as_ref().unwrap().entries[index].availability,
        Err("The captured job has finished or been replaced".into())
    );
    assert!(menu::run(&mut state, index).is_empty());
    assert_eq!(state.live.cancels, 0);

    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    state.reports.get_mut("local:a").unwrap().tests.remove(0);
    menu::refresh(&mut state);
    let index = entry(&state, Action::RunSelectedTest);
    assert_eq!(
        state.menu.as_ref().unwrap().entries[index].availability,
        Err("The captured test is no longer available".into())
    );
    assert!(menu::run(&mut state, index).is_empty());
}

#[test]
fn a_menu_opened_without_a_job_does_not_acquire_a_later_job() {
    let mut state = fixture(Screen::Problem);
    menu::open(&mut state, false);
    state.active = true;
    state.live.job = "new-job".into();
    state.live.started = Some(std::time::Instant::now());
    menu::refresh(&mut state);
    let index = entry(&state, Action::CancelJob);
    assert_eq!(
        state.menu.as_ref().unwrap().entries[index].availability,
        Err("No running job was targeted".into())
    );
    assert!(menu::run(&mut state, index).is_empty());
    assert!(!state.quit);
    assert_eq!(state.live.cancels, 0);
}

#[test]
fn workspace_actions_work_without_an_item_target() {
    let mut state = State::new(true);
    menu::open(&mut state, false);
    let index = entry(&state, Action::Refresh);
    assert!(
        menu::run(&mut state, index)
            .iter()
            .any(|effect| matches!(effect, Effect::LoadWorkspace))
    );
    menu::open(&mut state, false);
    let index = entry(&state, Action::Archive);
    menu::run(&mut state, index);
    assert_eq!(state.flows.form.as_ref().unwrap().command, "archive");
}

#[test]
fn parameter_values_are_named_even_when_their_shortcut_is_unbound() {
    let mut state = fixture(Screen::Workspace);
    state.work_tab_count = 3;
    let (keys, diagnostics) = crate::config::key_tests::configured(
        "[ui.keys.global]\n'alt-2'='none'",
        crate::config::Platform::Linux,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    state.bindings = super::bindings::Bindings::new(keys);
    menu::open(&mut state, false);
    let index = entry(&state, Action::TabGo { n: 2 });
    let row = &state.menu.as_ref().unwrap().entries[index];
    assert!(row.key.is_empty());
    assert_eq!(row.descriptor.label, "Go to work tab 2");
    assert!(matches!(
        menu::run(&mut state, index).as_slice(),
        [Effect::Tab(Action::TabGo { n: 2 })]
    ));
}

#[test]
fn browser_availability_and_execution_use_the_captured_problem() {
    let mut state = fixture(Screen::Workspace);
    state.problems[0].url = Some("https://example.com/a".into());
    menu::open(&mut state, false);
    state.selected = 2; // b has no URL; a is still the menu target.
    menu::refresh(&mut state);
    let index = entry(&state, Action::OpenUrl);
    assert!(
        state.menu.as_ref().unwrap().entries[index]
            .availability
            .is_ok()
    );
    assert!(
        matches!(menu::run(&mut state, index).as_slice(), [Effect::OpenUrl(url)] if url == "https://example.com/a")
    );

    menu::open(&mut state, false);
    state.problems.remove(0);
    let index = entry(&state, Action::OpenUrl);
    assert!(menu::run(&mut state, index).is_empty());
    assert!(state.menu.is_some());
    assert!(state.note.contains("No page URL"));
}

#[test]
fn submission_close_actions_keep_their_contextual_meaning() {
    for action in [Action::Quit, Action::Back, Action::CopySource] {
        let mut state = fixture(Screen::Problem);
        state.submission = Some("Prepared source".into());
        menu::open(&mut state, false);
        let index = entry(&state, action);
        assert_eq!(
            state.menu.as_ref().unwrap().entries[index].descriptor.label,
            "Close submission result"
        );
        let effects = menu::run(&mut state, index);
        assert!(effects.is_empty(), "{action:?}: {effects:?}");
        assert!(!state.quit);
        assert!(state.submission.is_none());
    }
}

#[test]
fn stage_result_menu_targets_its_job_and_opens_the_submission_page() {
    let mut state = fixture(Screen::Guided);
    state.flows.stage_summary = true;
    state.live.problem = "local:b".into();
    state.flows.submit_url = Some("https://example.com/submit".into());
    menu::open(&mut state, false);
    assert_eq!(
        state.menu.as_ref().unwrap().target.problem.as_deref(),
        Some("local:b")
    );
    let index = entry(&state, Action::OpenUrl);
    assert!(
        matches!(menu::run(&mut state, index).as_slice(), [Effect::OpenUrl(url)] if url == "https://example.com/submit")
    );
}

#[test]
fn configured_command_footer_is_visible_and_clickable_for_the_viewed_target() {
    let mut state = fixture(Screen::Problem);
    let (keys, diagnostics) = crate::config::key_tests::configured(
        "[commands.check]\nargv=['check']\n[ui.keys.problem]\n'ctrl-x'={command='check'}",
        crate::config::Platform::Linux,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    state.bindings = super::bindings::Bindings::new(keys);
    let text = draw(&mut state, 120, 30);
    assert!(
        text.lines()
            .last()
            .unwrap()
            .contains("ctrl-x command check")
    );
    let hit = state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .find(|hit| hit.target == Target::BoundFooter)
        .unwrap();
    let effects = click(
        &mut state,
        Target::BoundFooter,
        hit.index,
        MouseButton::Left,
    );
    let work = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Palette(work) => Some(work),
            _ => None,
        })
        .unwrap();
    assert_eq!(work.argv, ["--problem", "local:a", "cmd", "check"]);
    assert_eq!(state.workspace_selection.as_deref(), Some("local:b"));
}

#[test]
fn form_menus_can_quit_during_edit_and_review() {
    for reviewing in [false, true] {
        let mut state = fixture(Screen::Workspace);
        state.palette.input = "fetch".into();
        super::flows::from_palette(&mut state);
        state.flows.form.as_mut().unwrap().reviewing = reviewing;
        menu::open(&mut state, false);
        let quit = entry(&state, Action::Quit);
        menu::run(&mut state, quit);
        assert!(state.quit);
    }
}
