use super::super::super::{
    actions::Action,
    documents::{Problem, Report},
    menu,
    state::{self, Msg},
};
use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn fixture(kind: Kind) -> State {
    let mut state = State::new(true);
    state.problems = vec![
        Problem {
            id: "local:a".into(),
            name: "a".into(),
            title: Some("Dynamic programming".into()),
            contests: vec!["round-1".into()],
            workflow: "new".into(),
            tags: vec!["greedy".into()],
            ..Default::default()
        },
        Problem {
            id: "local:b".into(),
            name: "b".into(),
            title: Some("Deep paths".into()),
            contests: vec!["round-2".into()],
            workflow: "solved".into(),
            tags: vec!["dp".into(), "GREEDY".into()],
            ..Default::default()
        },
    ];
    state.selected = 1;
    state.problem = Some("local:a".into());
    state.workspace_selection = Some("local:b".into());
    state.screen = if kind == Kind::Failure {
        Screen::Stress
    } else {
        Screen::Problem
    };
    let raw = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/passing.json"
    ))
    .unwrap();
    let mut report = Report::parse(&raw).unwrap();
    report.problem = "local:a".into();
    report.tests[0].id = "small".into();
    let mut second = report.tests[0].clone();
    second.id = "large".into();
    second.group = "edge cases".into();
    second.verdict = "wrong_answer".into();
    second.display = "WA".into();
    report.tests.push(second);
    state.reports.insert("local:a".into(), Box::new(report));
    state.stress.problem = "local:a".into();
    state.stress.listing.failures = [11, 22]
        .into_iter()
        .map(|seed| super::super::super::stress::Failure {
            id: Some(format!("failure-{seed}")),
            seed: Some(seed),
            verdict: if seed == 11 {
                "wrong_answer"
            } else {
                "wall_deadline"
            }
            .into(),
            class: if seed == 11 {
                "candidate_failure"
            } else {
                "oracle_failure"
            }
            .into(),
            ..Default::default()
        })
        .collect();
    state
}
fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
    key(state, KeyEvent::new(code, KeyModifiers::NONE))
}
fn type_text(state: &mut State, text: &str) {
    for c in text.chars() {
        assert!(press(state, KeyCode::Char(c)).is_empty());
    }
}
fn ready(state: &mut State, kind: Kind) {
    open(state, kind);
    let rows = match kind {
        Kind::Status => vec![
            Choice::new("new", "new", "Not started"),
            Choice::new("solved", "solved", "Solved"),
        ],
        Kind::RunTests => state
            .report()
            .unwrap()
            .tests
            .iter()
            .map(|t| {
                let mut c = Choice::new(&t.id, &t.id, &t.verdict);
                c.checked = true;
                c
            })
            .collect(),
        _ => return,
    };
    let epoch = state.picker.as_ref().unwrap().epoch;
    loaded(
        state,
        Loaded::Rows {
            epoch,
            result: Ok(rows),
        },
    );
}
fn draw_state(state: &mut State, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|f| super::super::super::view::view(state, f))
        .unwrap();
    super::super::super::test_support::buffer_text(terminal.backend().buffer())
}

#[test]
fn every_picker_ranks_contiguous_and_word_start_matches_and_shows_empty_state() {
    for kind in [
        Kind::Status,
        Kind::Tags,
        Kind::Problem,
        Kind::Test,
        Kind::RunTests,
        Kind::Failure,
    ] {
        let mut state = fixture(kind);
        ready(&mut state, kind);
        let model = state.picker.as_mut().unwrap();
        model.rows = vec![
            Choice::new("a", "deep", ""),
            Choice::new("b", "adp", ""),
            Choice::new("c", "dp", ""),
            Choice::new("d", "a dp", ""),
        ];
        model.query = "dp".into();
        assert_eq!(model.visible(), [2, 3, 1, 0], "{kind:?}");
        model.query = "1x".into();
        assert!(model.visible().is_empty());
        let expected = model.empty();
        let screen = draw_state(&mut state, 100, 32);
        // Tags also offer an additive row for a valid new tag.
        if kind != Kind::Tags {
            assert!(screen.contains(&expected), "{kind:?}: {screen}");
        } else {
            assert!(screen.contains("Add tag \"1x\""));
            state.picker.as_mut().unwrap().query = "!".into();
            assert!(draw_state(&mut state, 100, 32).contains("No tags match \"!\""));
        }
        assert!(press(&mut state, KeyCode::Esc).is_empty());
    }
}

#[test]
fn every_picker_captures_target_and_navigation_and_cancel_have_no_actions() {
    for kind in [
        Kind::Status,
        Kind::Tags,
        Kind::Problem,
        Kind::Test,
        Kind::RunTests,
        Kind::Failure,
    ] {
        let mut state = fixture(kind);
        ready(&mut state, kind);
        let before = (
            state.problem.clone(),
            state.workspace_selection.clone(),
            state.test_selected,
            state.stress.selected,
            state.problems[0].tags.clone(),
        );
        assert_eq!(
            state.picker.as_ref().unwrap().target.problem.as_deref(),
            Some("local:a")
        );
        for code in [
            KeyCode::Down,
            KeyCode::PageDown,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::Up,
        ] {
            assert!(press(&mut state, code).is_empty());
        }
        if matches!(kind, Kind::Tags | Kind::RunTests) {
            assert!(press(&mut state, KeyCode::Char(' ')).is_empty());
        }
        assert!(press(&mut state, KeyCode::Esc).is_empty());
        assert!(state.picker.is_none());
        assert_eq!(
            before,
            (
                state.problem.clone(),
                state.workspace_selection.clone(),
                state.test_selected,
                state.stress.selected,
                state.problems[0].tags.clone()
            )
        );
    }
}

#[test]
fn status_choice_is_one_captured_mark_and_reloads_after_completion() {
    let mut state = fixture(Kind::Status);
    ready(&mut state, Kind::Status);
    assert!(draw_state(&mut state, 100, 32).contains("current"));
    press(&mut state, KeyCode::Down);
    state.problem = Some("local:b".into());
    let effects = press(&mut state, KeyCode::Enter);
    assert!(
        matches!(effects.as_slice(), [Effect::Picker(work)] if matches!(work.as_ref(), Work::Mark { problem, status } if problem == "local:a" && status == "solved"))
    );
    assert!(state.picker.is_none());
    assert!(press(&mut state, KeyCode::Enter).is_empty());
    assert!(matches!(
        loaded(&mut state, Loaded::Applied(Ok("marked".into()))).as_slice(),
        [Effect::LoadWorkspace]
    ));
}

#[test]
fn tags_count_case_insensitively_preview_exact_change_set_and_apply_once() {
    let mut state = fixture(Kind::Tags);
    ready(&mut state, Kind::Tags);
    assert_eq!(state.picker.as_ref().unwrap().rows[1].detail, "2 problems");
    press(&mut state, KeyCode::Char(' ')); // dp on
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Char(' ')); // greedy off
    assert_eq!(
        state.picker.as_ref().unwrap().change_line(),
        "Changes: +dp -greedy"
    );
    state.problem = Some("local:b".into());
    let effects = press(&mut state, KeyCode::Enter);
    assert!(
        matches!(effects.as_slice(), [Effect::Picker(work)] if matches!(work.as_ref(), Work::Tags { problem, add, remove } if problem == "local:a" && add == &["dp"] && remove == &["greedy"]))
    );
    assert_eq!(state.problems[0].tags, ["greedy"]);
    assert!(press(&mut state, KeyCode::Enter).is_empty());
}

#[test]
fn new_tags_can_be_staged_or_applied_and_invalid_or_existing_names_are_not_offered() {
    let mut state = fixture(Kind::Tags);
    ready(&mut state, Kind::Tags);
    type_text(&mut state, "graphs");
    assert_eq!(state.picker.as_ref().unwrap().add_name(), Some("graphs"));
    press(&mut state, KeyCode::Char(' '));
    assert!(
        state
            .picker
            .as_ref()
            .unwrap()
            .change_line()
            .contains("+graphs")
    );
    type_text(&mut state, "DP");
    assert!(state.picker.as_ref().unwrap().add_name().is_none());
    state.picker.as_mut().unwrap().query = "bad!".into();
    assert!(state.picker.as_ref().unwrap().add_name().is_none());
    state.picker.as_mut().unwrap().query = "geometry".into();
    let effects = press(&mut state, KeyCode::Enter);
    assert!(
        matches!(effects.as_slice(), [Effect::Picker(work)] if matches!(work.as_ref(), Work::Tags { add, remove, .. } if add == &["geometry", "graphs"] && remove.is_empty()))
    );
}

#[test]
fn go_problem_searches_all_problems_and_enter_only_opens_a_view() {
    let mut state = fixture(Kind::Problem);
    state.workspace_selection = Some("local:a".into());
    state.filter = "id:a".into();
    state.contest_members = Some(["local:a".into()].into());
    ready(&mut state, Kind::Problem);
    type_text(&mut state, "round-2");
    let screen = draw_state(&mut state, 120, 32);
    assert!(screen.contains("viewing only"));
    assert!(screen.contains("s switch"));
    let effects = press(&mut state, KeyCode::Enter);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Switch(_))));
    assert_eq!(state.problem.as_deref(), Some("local:b"));
    assert_eq!(state.workspace_selection.as_deref(), Some("local:a"));
    assert_eq!(state.screen, Screen::Problem);
    assert_eq!(
        effects
            .iter()
            .filter(|e| matches!(e, Effect::LoadReport { problem, .. } if problem == "local:b"))
            .count(),
        1
    );
}

#[test]
fn go_problem_types_s_in_filter_and_switches_only_with_explicit_list_shortcut() {
    let mut state = fixture(Kind::Problem);
    ready(&mut state, Kind::Problem);
    type_text(&mut state, "solved");
    assert_eq!(state.picker.as_ref().unwrap().query, "solved");
    press(&mut state, KeyCode::Down);
    assert!(
        matches!(press(&mut state, KeyCode::Char('s')).as_slice(), [Effect::Switch(problem)] if problem == "local:b")
    );
}

#[test]
fn test_picker_searches_label_and_verdict_and_jumps_by_id_after_reordering() {
    for query in ["large", "edge", "WA", "wrong_answer"] {
        let mut state = fixture(Kind::Test);
        ready(&mut state, Kind::Test);
        type_text(&mut state, query);
        state.reports.get_mut("local:a").unwrap().tests.reverse();
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert_eq!(
            state.report().unwrap().tests[state.test_selected].id,
            "large"
        );
        assert_eq!(state.workspace_selection.as_deref(), Some("local:b"));
    }
    let mut state = fixture(Kind::Test);
    ready(&mut state, Kind::Test);
    state.reports.get_mut("local:a").unwrap().job = "replacement-job".into();
    press(&mut state, KeyCode::Enter);
    assert!(state.note.contains("no longer available"));
}

#[test]
fn run_tests_picker_runs_exactly_the_checked_ids_for_captured_problem() {
    let mut state = fixture(Kind::RunTests);
    ready(&mut state, Kind::RunTests);
    press(&mut state, KeyCode::Char(' '));
    state.problem = Some("local:b".into());
    let effects = press(&mut state, KeyCode::Enter);
    assert!(
        matches!(effects.as_slice(), [Effect::Start(request)] if request.problem.as_deref() == Some("local:a") && request.args == ["test", "--events", "--case", "large"].map(std::ffi::OsString::from))
    );
    assert!(press(&mut state, KeyCode::Enter).is_empty());
    let mut state = fixture(Kind::RunTests);
    ready(&mut state, Kind::RunTests);
    for row in &mut state.picker.as_mut().unwrap().rows {
        row.checked = false;
    }
    assert!(press(&mut state, KeyCode::Enter).is_empty());
    assert!(state.picker.is_some());
    assert!(state.note.contains("at least one"));
}

#[test]
fn stress_picker_searches_seed_or_verdict_and_resolves_reordered_failure_identity() {
    for query in ["22", "oracle", "wall_deadline"] {
        let mut state = fixture(Kind::Failure);
        ready(&mut state, Kind::Failure);
        type_text(&mut state, query);
        state.stress.listing.failures.reverse();
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert_eq!(
            state.stress.listing.failures[state.stress.selected].seed,
            Some(22)
        );
        assert!(state.picker.is_none());
    }
}

#[test]
fn mouse_motion_never_acts_and_click_chooses_once_or_stages_multiple_selection() {
    for kind in [
        Kind::Status,
        Kind::Tags,
        Kind::Problem,
        Kind::Test,
        Kind::RunTests,
        Kind::Failure,
    ] {
        let mut state = fixture(kind);
        ready(&mut state, kind);
        draw_state(&mut state, 100, 32);
        let hit = state
            .mouse
            .hits
            .snapshot()
            .into_iter()
            .find(|h| h.target == Target::Picker && h.index == Some(1))
            .unwrap();
        let mut event = MouseEvent {
            kind: MouseEventKind::Moved,
            column: hit.area.x,
            row: hit.area.y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(mouse(&mut state, event).is_empty());
        assert!(state.picker.is_some());
        event.kind = MouseEventKind::Down(MouseButton::Left);
        let effects = mouse(&mut state, event);
        if matches!(kind, Kind::Tags | Kind::RunTests) {
            assert!(effects.is_empty());
            assert!(state.picker.is_some());
        } else {
            assert!(state.picker.is_none());
        }
    }
}

#[test]
fn late_rows_after_cancel_or_reopen_cannot_retarget_a_picker() {
    let mut state = fixture(Kind::Status);
    open(&mut state, Kind::Status);
    let epoch = state.picker.as_ref().unwrap().epoch;
    press(&mut state, KeyCode::Esc);
    loaded(
        &mut state,
        Loaded::Rows {
            epoch,
            result: Ok(Vec::new()),
        },
    );
    assert!(state.picker.is_none());
    open(&mut state, Kind::Status);
    loaded(
        &mut state,
        Loaded::Rows {
            epoch,
            result: Ok(vec![Choice::new("bad", "bad", "")]),
        },
    );
    assert!(state.picker.as_ref().unwrap().loading);
}

#[test]
fn pickers_fit_supported_terminal_sizes_and_highlight_matched_characters() {
    for kind in [
        Kind::Status,
        Kind::Tags,
        Kind::Problem,
        Kind::Test,
        Kind::RunTests,
        Kind::Failure,
    ] {
        for (width, height) in [(20, 8), (60, 20), (100, 32), (160, 50)] {
            let mut state = fixture(kind);
            ready(&mut state, kind);
            draw_state(&mut state, width, height);
        }
    }
    let line = highlighted("a dynamic path", &Pattern::new("dp"), Theme::new(false));
    assert_eq!(
        line.spans
            .iter()
            .filter(|s| s.style == Theme::new(false).accent())
            .map(|s| s.content.to_string())
            .collect::<String>(),
        "dp"
    );
}

#[test]
fn no_menu_entry_opens_a_prefilled_palette_and_every_picker_has_a_menu_route() {
    for screen in [Screen::Workspace, Screen::Problem, Screen::Stress] {
        let mut state = fixture(Kind::Test);
        state.screen = screen;
        menu::open(&mut state, false);
        let actions: Vec<_> = state
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .filter(|e| e.availability.is_ok())
            .map(|e| e.descriptor.action)
            .collect();
        for action in actions {
            let mut fresh = fixture(Kind::Test);
            fresh.screen = screen;
            menu::open(&mut fresh, false);
            let index = fresh
                .menu
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .position(|e| e.descriptor.action == action)
                .unwrap();
            menu::run(&mut fresh, index);
            assert!(
                !fresh.palette.open || fresh.palette.input.is_empty(),
                "{screen:?} {action:?}"
            );
        }
    }
    for (action, kind) in [
        (Action::SetStatus, Kind::Status),
        (Action::Tags, Kind::Tags),
        (Action::GoProblem, Kind::Problem),
        (Action::FindTest, Kind::Test),
        (Action::ChooseTests, Kind::RunTests),
        (Action::FindFailure, Kind::Failure),
    ] {
        let mut state = fixture(kind);
        menu::open(&mut state, false);
        let index = state
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| e.descriptor.action == action)
            .unwrap();
        menu::run(&mut state, index);
        assert_eq!(state.picker.as_ref().unwrap().kind, kind);
    }
}

#[test]
fn notes_action_captures_target_and_uses_editor_suspension_without_palette() {
    let mut state = fixture(Kind::Test);
    let effects = menu::dispatch(&mut state, Action::Notes);
    assert!(
        matches!(effects.as_slice(), [Effect::Picker(work)] if matches!(work.as_ref(), Work::Notes(problem) if problem == "local:a"))
    );
    assert!(state.note.contains("template if absent"));
    assert!(!state.palette.open);
    let path = std::path::PathBuf::from("notes.md");
    assert!(
        matches!(loaded(&mut state, Loaded::Notes(Ok(NotesPath { path: path.clone(), created: true }))).as_slice(), [Effect::Suspend(super::super::super::runner::Foreground::Editor(p))] if p == &path)
    );
    assert!(state.busy);
    state::update(
        &mut state,
        Msg::Returned {
            result: Ok(()),
            note: "Editor returned",
        },
    );
    assert!(!state.busy);
    assert!(
        state
            .note
            .contains("Created notes from the normal template")
    );
}

struct Workspace(std::path::PathBuf);
impl Workspace {
    fn new() -> Self {
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let scratch = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let base = scratch.join(format!("cpf-choice-{:032x}", u128::from_le_bytes(bits)));
        std::fs::create_dir_all(base.join("problems/a/tests")).unwrap();
        std::fs::create_dir_all(base.join(".cpforge")).unwrap();
        let root = crate::storage::paths::plain(&std::fs::canonicalize(base).unwrap());
        let workspace = Self(root);
        workspace.write("cpforge.toml", "schema=1\n");
        workspace.write("user.toml", "schema=1\n[status]\nvalues=['review']\n");
        workspace.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        workspace.write(
            ".cpforge/state.toml",
            "schema=1\ncurrent_problem='local:a'\n",
        );
        workspace.write("problems/a/problem.toml", "schema=1\n[problem]\nid='local:a'\nstatus='new'\ntags=['greedy'] # keep this comment\n");
        workspace
    }
    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.0.join(path), text).unwrap();
    }
    fn runner(&self) -> ProcessRunner {
        ProcessRunner {
            judge: Default::default(),
            cwd: self.0.clone(),
            config: Some(self.0.join("user.toml")),
        }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn status_worker_uses_the_mark_vocabulary_including_custom_values() {
    let workspace = Workspace::new();
    let result = work(
        &workspace.runner(),
        Work::Load {
            epoch: 7,
            kind: Kind::Status,
            problem: "local:a".into(),
        },
        &AtomicBool::new(false),
    );
    let Loaded::Rows {
        epoch: 7,
        result: Ok(rows),
    } = result
    else {
        panic!("{result:?}")
    };
    assert_eq!(
        rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["new", "in-progress", "solved", "skipped", "review"]
    );
    for row in rows {
        crate::organisation::vocabulary(
            &workspace.0,
            workspace.0.clone(),
            Some(workspace.0.join("user.toml")),
            &row.id,
        )
        .unwrap();
    }
    workspace.write("user.toml", "schema=1\n[status]\nvalues=3\n");
    assert!(matches!(
        work(
            &workspace.runner(),
            Work::Load {
                epoch: 8,
                kind: Kind::Status,
                problem: "local:a".into()
            },
            &AtomicBool::new(false)
        ),
        Loaded::Rows { result: Err(_), .. }
    ));
}

#[test]
fn tags_worker_applies_both_changes_in_one_record_and_preserves_selection_and_comments() {
    let workspace = Workspace::new();
    let before = std::fs::read(workspace.0.join(".cpforge/state.toml")).unwrap();
    let result = work(
        &workspace.runner(),
        Work::Tags {
            problem: "local:a".into(),
            add: vec!["dp".into()],
            remove: vec!["greedy".into()],
        },
        &AtomicBool::new(false),
    );
    assert!(matches!(result, Loaded::Applied(Ok(_))), "{result:?}");
    let record = std::fs::read_to_string(workspace.0.join("problems/a/problem.toml")).unwrap();
    let document: toml_edit::DocumentMut = record.parse().unwrap();
    assert_eq!(
        crate::organisation::tags(document["problem"].get("tags")).unwrap(),
        ["dp"]
    );
    assert!(record.contains("# keep this comment"));
    assert_eq!(
        before,
        std::fs::read(workspace.0.join(".cpforge/state.toml")).unwrap()
    );
    let result = work(
        &workspace.runner(),
        Work::Tags {
            problem: "local:a".into(),
            add: vec!["invalid!".into()],
            remove: vec!["dp".into()],
        },
        &AtomicBool::new(false),
    );
    assert!(matches!(result, Loaded::Applied(Err(_))));
    assert_eq!(
        record,
        std::fs::read_to_string(workspace.0.join("problems/a/problem.toml")).unwrap()
    );
}

#[test]
fn test_worker_lists_enabled_catalog_cases_even_without_a_previous_report() {
    let workspace = Workspace::new();
    workspace.write("problems/a/tests.toml", "schema=1\n[[test]]\nid='small'\ninput='tests/small.in'\norigin='custom'\nenabled=true\n[[test]]\nid='disabled'\ninput='tests/disabled.in'\norigin='custom'\nenabled=false\n");
    let result = work(
        &workspace.runner(),
        Work::Load {
            epoch: 1,
            kind: Kind::RunTests,
            problem: "local:a".into(),
        },
        &AtomicBool::new(false),
    );
    let Loaded::Rows {
        result: Ok(rows), ..
    } = result
    else {
        panic!("{result:?}")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "small");
    assert!(rows[0].checked);
}

#[test]
fn notes_document_preserves_native_paths_and_reports_template_creation() {
    for state in ["created", "existing"] {
        let value = serde_json::json!({"schema":1,"document":"notes","platform":"unix","state":state,"path":{"utf8":"/tmp/notes with spaces.md"}});
        let result = notes_path(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(
            result.path,
            std::path::PathBuf::from("/tmp/notes with spaces.md")
        );
        assert_eq!(result.created, state == "created");
    }
    assert!(notes_path(br#"{"schema":1,"document":"notes","platform":"unix","state":"not_regular","path":{"utf8":"/tmp/fifo"}}"#).is_err());
}
