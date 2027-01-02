use super::super::{
    mouse::Target,
    state::{self, Effect, Msg, Screen},
};
use super::*;
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{MouseButton, MouseEvent, MouseEventKind},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let root =
            std::env::temp_dir().join(format!("cpf-task-{:032x}", u128::from_le_bytes(bits)));
        std::fs::create_dir_all(root.join("problems/p/tests")).unwrap();
        std::fs::create_dir_all(root.join("contests")).unwrap();
        std::fs::write(root.join("cpforge.toml"), "schema = 1\n").unwrap();
        std::fs::write(
            root.join("problems/p/problem.toml"),
            "schema = 1\n[problem]\nid='local:p'\n[config]\nlanguage='python'\n",
        )
        .unwrap();
        std::fs::write(
            root.join("user.toml"),
            "schema=1\n[languages.python.profiles.fast.run]\ndeadline_s=4\n",
        )
        .unwrap();
        Self(crate::storage::paths::plain(
            &std::fs::canonicalize(root).unwrap(),
        ))
    }
    fn state(&self) -> State {
        let mut s = State::new(true);
        s.screen = Screen::Problem;
        s.problem = Some("local:p".into());
        s.palette.cwd = Some(self.0.clone());
        s.palette.config = Some(self.0.join("user.toml"));
        s
    }
    fn catalog(&self) {
        std::fs::write(self.0.join("problems/p/tests.toml"), "schema=1\n[[test]]\nid='custom-1'\ninput='tests/custom-1.in'\norigin='custom'\nenabled=true\n").unwrap();
        std::fs::write(self.0.join("problems/p/tests/custom-1.in"), "old\n").unwrap();
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn set(form: &mut Form, id: &str, value: &str) {
    form.field_mut(id).value = value.into();
}
fn focus(form: &mut Form, control: Control) {
    form.focus = form.controls().iter().position(|c| *c == control).unwrap();
}
fn press(form: &mut Form, code: KeyCode) -> Intent {
    form.key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn field_index(form: &Form, id: &str) -> usize {
    form.fields.iter().position(|f| f.id == id).unwrap()
}
fn draw(state: &mut State, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| super::super::view::view(state, frame))
        .unwrap();
    super::super::test_support::buffer_text(terminal.backend().buffer())
}
fn click(state: &mut State, target: Target, index: Option<usize>) -> Vec<Effect> {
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
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.area.x,
            row: hit.area.y,
            modifiers: KeyModifiers::NONE,
        }),
    )
}

#[test]
fn add_test_defaults_validation_collision_choices_and_literal_multiline_argv() {
    let workspace = Workspace::new();
    workspace.catalog();
    let mut form = Form::new(&workspace.state(), Task::AddTest);
    assert_eq!(form.value("id"), "custom-2");
    assert!(form.checked("enabled"));
    assert!(form.argv().unwrap_err().contains("Input is required"));
    let input = " 1\t2\r\n\n  ";
    let answer = " 3 \n\n";
    let i = field_index(&form, "input");
    focus(&mut form, Control::Field(i));
    form.paste(input);
    assert_eq!(form.value("input").as_bytes(), input.as_bytes());
    assert!(matches!(press(&mut form, KeyCode::Enter), Intent::None));
    assert_eq!(form.value("input"), format!("{input}\n"));
    set(&mut form, "input", input);
    set(&mut form, "answer", answer);
    let argv = form.argv().unwrap();
    assert_eq!(
        argv,
        [
            "--problem",
            "local:p",
            "test",
            "add",
            "--id",
            "custom-2",
            &format!("--input-text={input}"),
            &format!("--answer-text={answer}")
        ]
    );
    let prepared = super::super::palette::prepare_argv(argv.clone()).unwrap();
    assert_eq!(prepared.argv, argv);
    set(&mut form, "id", "custom-1");
    assert!(form.argv().unwrap_err().contains("already exists"));
    assert!(
        form.controls().contains(&Control::NewId) && form.controls().contains(&Control::Replace)
    );
    form.activate(Control::NewId);
    assert_eq!(form.value("id"), "custom-2");
    set(&mut form, "id", "custom-1");
    form.argv().unwrap_err();
    form.activate(Control::Replace);
    let prepared = super::super::palette::prepare_argv(form.argv().unwrap()).unwrap();
    assert_eq!(
        prepared.confirm,
        super::super::confirmation::Class::Recoverable
    );
    let mut state = workspace.state();
    let effects = super::super::palette::execute(&mut state, prepared);
    assert!(effects.is_empty());
    assert!(state.flows.archive.is_some());
    assert!(
        super::super::confirmation::key(
            &mut state,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        )
        .is_empty()
    );
    assert_eq!(
        std::fs::read(workspace.0.join("problems/p/tests/custom-1.in")).unwrap(),
        b"old\n"
    );
}

#[test]
fn add_problem_missing_existing_destination_title_language_contest_and_template() {
    let workspace = Workspace::new();
    let mut form = Form::new(&workspace.state(), Task::AddProblem);
    assert_eq!(form.directory, workspace.0);
    assert!(form.value("contest").is_empty());
    assert!(form.argv().is_err());
    set(&mut form, "name", "p");
    assert!(form.argv().unwrap_err().contains("already exists"));
    set(&mut form, "name", "new");
    set(&mut form, "title", "A human title");
    set(&mut form, "language", "python");
    set(&mut form, "template", "No template");
    assert_eq!(
        form.argv().unwrap(),
        [
            "add",
            "new",
            "--title=A human title",
            "--language=python",
            "--no-template"
        ]
    );
    assert!(
        matches!(&form.field("language").kind, Kind::Choice(v) if v.contains(&"python".into()))
    );
    assert!(
        matches!(&form.field("contest").kind, Kind::Choice(v) if v.first().unwrap().is_empty())
    );
    assert!(form.note().contains("problems"));
}

#[test]
fn fetch_url_detection_saved_html_and_explicit_empty_approval() {
    let workspace = Workspace::new();
    let mut form = Form::new(&workspace.state(), Task::Fetch);
    assert!(!form.checked("empty"));
    assert!(form.argv().is_err());
    assert_eq!(form.directory, workspace.0);
    set(&mut form, "url", "https://cses.fi/problemset/task/1068");
    assert!(form.note().contains("Detected problem: cses:1068"));
    let expected = [
        "fetch",
        "https://cses.fi/problemset/task/1068",
        "--json",
        "--no-switch",
    ];
    assert_eq!(form.argv().unwrap(), expected);
    set(&mut form, "empty", "true");
    assert!(form.argv().unwrap().contains(&"--create-on-failure".into()));
    let file = workspace.0.join("saved page.html");
    std::fs::write(&file, "saved").unwrap();
    form.field_mut("html").file = Some(file.clone());
    assert!(form.argv().is_err()); // clap rejects ambiguous fallback with saved HTML
    set(&mut form, "empty", "");
    let argv = form.argv().unwrap();
    assert_eq!(&argv[4..], ["--from-html", file.to_str().unwrap()]);
    set(&mut form, "url", "https://atcoder.jp/contests/abc086");
    assert!(form.note().contains("Detected contest"));
}

#[test]
fn run_defaults_multiselect_deadline_jobs_profiles_debug_and_cache_validation() {
    let workspace = Workspace::new();
    workspace.catalog();
    let mut form = Form::new(&workspace.state(), Task::Run);
    assert_eq!(
        form.argv().unwrap(),
        [
            "--problem",
            "local:p",
            "test",
            "--jobs=1",
            "--judge-time=warn",
            "--judge-memory=warn",
            "--events"
        ]
    );
    assert!(
        matches!(&form.field("profile").kind, Kind::Choice(values) if values.contains(&"fast".into()))
    );
    set(&mut form, "deadline", "not a duration");
    assert!(form.argv().is_err());
    set(&mut form, "deadline", "500ms");
    set(&mut form, "jobs", "5");
    assert!(form.argv().is_err());
    set(&mut form, "jobs", "4");
    form.field_mut("tests").chosen = vec!["custom-1".into(), "literal id with spaces".into()];
    set(&mut form, "profile", "fast");
    set(&mut form, "no_cache", "true");
    assert_eq!(
        form.argv().unwrap(),
        [
            "--problem",
            "local:p",
            "test",
            "--case",
            "custom-1",
            "--case",
            "literal id with spaces",
            "--jobs=4",
            "--judge-time=warn",
            "--judge-memory=warn",
            "--deadline=500ms",
            "--profile=fast",
            "--no-cache",
            "--events"
        ]
    );
    set(&mut form, "debug", "true");
    assert!(form.argv().is_err());
}

#[test]
fn preparation_defaults_and_test_copy_choices_build_the_documented_cli() {
    let workspace = Workspace::new();
    let mut form = Form::new(&workspace.state(), Task::Prepare);
    assert!(form.checked("test"));
    assert!(!form.checked("copy"));
    assert_eq!(
        form.argv().unwrap(),
        [
            "--problem",
            "local:p",
            "submit-prep",
            "--test",
            "--no-copy",
            "--events"
        ]
    );
    set(&mut form, "profile", "fast");
    set(&mut form, "test", "");
    set(&mut form, "copy", "true");
    assert_eq!(
        form.argv().unwrap(),
        [
            "--problem",
            "local:p",
            "submit-prep",
            "--profile=fast",
            "--no-test",
            "--copy",
            "--events"
        ]
    );
}

#[test]
fn every_form_has_collapsed_advanced_details_focused_enter_and_cancel_without_work() {
    let workspace = Workspace::new();
    for task in [
        Task::AddTest,
        Task::AddProblem,
        Task::Fetch,
        Task::Run,
        Task::Prepare,
    ] {
        let mut form = Form::new(&workspace.state(), task);
        assert!(!form.advanced && !form.details);
        assert!(
            form.fields
                .iter()
                .enumerate()
                .filter(|(_, f)| f.advanced)
                .all(|(i, _)| !form.controls().contains(&Control::Field(i)))
        );
        assert!(matches!(press(&mut form, KeyCode::Enter), Intent::None));
        form.activate(Control::Advanced);
        assert!(form.advanced);
        assert!(
            form.fields
                .iter()
                .enumerate()
                .filter(|(_, f)| f.advanced)
                .all(|(i, _)| form.controls().contains(&Control::Field(i)))
        );
        form.activate(Control::Details);
        assert!(form.details);
        assert!(matches!(form.activate(Control::Cancel), Intent::Cancel));
        let mut state = workspace.state();
        super::super::flows::open(
            &mut state,
            match task {
                Task::AddTest => "test-add",
                Task::AddProblem => "add",
                Task::Fetch => "fetch",
                Task::Run => "test",
                Task::Prepare => "submit-prep",
            },
        );
        assert!(key(&mut state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).is_empty());
        assert!(!state.active && !state.busy && state.flows.task.is_none());
    }
}

#[test]
fn browser_click_import_cancel_and_picker_staged_multiselect() {
    let workspace = Workspace::new();
    workspace.catalog();
    let mut state = workspace.state();
    super::super::flows::open(&mut state, "test-add");
    let i = field_index(state.flows.task.as_ref().unwrap(), "input");
    activate(&mut state, Control::Browse(i));
    state
        .flows
        .task
        .as_mut()
        .unwrap()
        .browser
        .as_mut()
        .unwrap()
        .1
        .directory = workspace.0.join("problems/p/tests");
    state
        .flows
        .task
        .as_mut()
        .unwrap()
        .browser
        .as_mut()
        .unwrap()
        .1
        .refresh();
    draw(&mut state, 100, 30);
    click(&mut state, Target::TaskOverlay, Some(1));
    assert_eq!(
        state.flows.task.as_ref().unwrap().field("input").file,
        Some(workspace.0.join("problems/p/tests/custom-1.in"))
    );
    activate(&mut state, Control::Browse(i));
    draw(&mut state, 100, 30);
    click(&mut state, Target::TaskOverlayCancel, None);
    assert!(state.flows.task.as_ref().unwrap().browser.is_none());
    activate(&mut state, Control::Cancel);
    super::super::flows::open(&mut state, "test");
    activate(&mut state, Control::Field(0));
    draw(&mut state, 100, 30);
    click(&mut state, Target::TaskOverlay, Some(0));
    click(&mut state, Target::TaskOverlayAccept, None);
    assert!(state.flows.task.as_ref().unwrap().choices.is_some());
    click(&mut state, Target::TaskOverlay, Some(0));
    assert!(
        state
            .flows
            .task
            .as_ref()
            .unwrap()
            .field("tests")
            .chosen
            .is_empty()
    );
    draw(&mut state, 100, 30);
    click(&mut state, Target::TaskOverlayAccept, None);
    assert_eq!(
        state.flows.task.as_ref().unwrap().field("tests").chosen,
        ["custom-1"]
    );
}

#[test]
fn task_controls_render_and_click_at_all_supported_sizes_with_literal_preview() {
    let workspace = Workspace::new();
    for (w, h) in [(80, 24), (100, 30), (160, 48)] {
        for name in ["test-add", "add", "fetch", "test", "submit-prep"] {
            let mut state = workspace.state();
            super::super::flows::open(&mut state, name);
            let text = draw(&mut state, w, h);
            assert!(
                text.contains("Advanced")
                    && text.contains("Command details")
                    && text.contains("Cancel"),
                "{text}"
            );
            let form = state.flows.task.as_mut().unwrap();
            let index = form
                .controls()
                .iter()
                .position(|c| *c == Control::Details)
                .unwrap();
            click(&mut state, Target::TaskControl, Some(index));
            let text = draw(&mut state, w, h);
            assert!(text.contains("--color never"), "{text}");
            let index = state
                .flows
                .task
                .as_ref()
                .unwrap()
                .controls()
                .iter()
                .position(|c| *c == Control::Cancel)
                .unwrap();
            assert!(click(&mut state, Target::TaskControl, Some(index)).is_empty());
            assert!(state.flows.task.is_none());
        }
    }
}

#[test]
fn task_footer_actions_commands_and_help_buttons_run_their_actions() {
    let workspace = Workspace::new();
    for action in [
        super::super::actions::Action::Actions,
        super::super::actions::Action::Palette,
        super::super::actions::Action::Help,
    ] {
        let mut state = workspace.state();
        super::super::flows::open(&mut state, "test-add");
        draw(&mut state, 100, 30);
        assert!(click(&mut state, Target::Footer(action), None).is_empty());
        if action == super::super::actions::Action::Palette {
            assert!(state.palette.open);
        } else {
            assert!(state.menu.is_some());
        }
    }
}

#[test]
fn imported_missing_files_are_refused_before_any_work_and_paste_does_not_activate_controls() {
    let workspace = Workspace::new();
    let mut state = workspace.state();
    super::super::flows::open(&mut state, "test-add");
    let form = state.flows.task.as_mut().unwrap();
    form.field_mut("input").file = Some(workspace.0.join("missing input.txt"));
    assert!(form.argv().unwrap_err().contains("existing regular file"));
    let i = field_index(form, "input");
    focus(form, Control::Field(i));
    assert!(state::update(&mut state, Msg::Paste(" \r\n\t\n".into())).is_empty());
    assert_eq!(
        state.flows.task.as_ref().unwrap().value("input").as_bytes(),
        b" \r\n\t\n"
    );
    assert!(!state.active && !state.busy);
}

#[test]
fn saved_html_can_identify_its_url_without_typing_one_and_requests_missing_metadata() {
    let workspace = Workspace::new();
    let mut form = Form::new(&workspace.state(), Task::Fetch);
    let path = workspace.0.join("saved.html");
    for html in [
        "<link rel='canonical' href='https://cses.fi/problemset/task/1068'>",
        "<meta property='og:url' content='https://cses.fi/problemset/task/1068'>",
    ] {
        std::fs::write(&path, html).unwrap();
        set(&mut form, "url", "");
        form.field_mut("html").file = Some(path.clone());
        let argv = form.argv().unwrap();
        assert_eq!(argv[1], "https://cses.fi/problemset/task/1068");
        assert!(form.note().contains("Detected problem"));
    }
    std::fs::write(&path, "<html>No URL</html>").unwrap();
    set(&mut form, "url", "");
    assert!(form.argv().unwrap_err().contains("original URL"));
}

#[test]
fn bracketed_paste_keeps_palette_filter_and_generic_forms_usable_without_running_text() {
    let workspace = Workspace::new();
    let mut state = workspace.state();
    super::super::flows::open(&mut state, "test-add");
    super::super::palette::open(&mut state);
    assert!(state::update(&mut state, Msg::Paste("status\nq".into())).is_empty());
    assert_eq!(state.palette.input, "status\nq");
    assert!(!state.quit && !state.active);
    state.palette.open = false;
    state.screen = Screen::Workspace;
    state.filtering = true;
    assert!(state::update(&mut state, Msg::Paste("qj/".into())).is_empty());
    assert_eq!(state.filter, "qj/");
    assert!(!state.quit);
    state.filtering = false;
    state.palette.input = "fetch".into();
    super::super::flows::from_palette(&mut state);
    assert!(
        state::update(
            &mut state,
            Msg::Paste("https://cses.fi/problemset/task/1068".into())
        )
        .is_empty()
    );
    assert_eq!(
        state.flows.form.as_ref().unwrap().fields[0].value,
        "https://cses.fi/problemset/task/1068"
    );
}

#[test]
fn run_form_judge_modes_start_from_config_and_offer_independent_choices() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.0.join("user.toml"),
        "schema=1\n[judge_limits]\ntime='off'\nmemory='enforce'\n",
    )
    .unwrap();
    let mut form = Form::new(&workspace.state(), Task::Run);
    assert_eq!(form.value("judge_time"), "off");
    assert_eq!(form.value("judge_memory"), "enforce");
    assert!(
        matches!(&form.field("judge_memory").kind, Kind::Choice(values) if values == &["off", "warn", "enforce"])
    );
    set(&mut form, "judge_time", "warn");
    let argv = form.argv().unwrap();
    assert!(argv.contains(&"--judge-time=warn".into()));
    assert!(argv.contains(&"--judge-memory=enforce".into()));
}
