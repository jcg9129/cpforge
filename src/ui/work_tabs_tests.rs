use super::*;
use crate::ui::runner::fake;
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyEvent, KeyModifiers, MouseEvent},
};

fn entry(name: &str) -> Entry {
    Entry {
        kind: Kind::Problem,
        reference: format!("local:{name}"),
    }
}
fn shell(names: &[&str]) -> Shell {
    let mut record = Tabs::default();
    for name in names {
        record.add(entry(name)).unwrap();
    }
    let mut shell = Shell::new(State::new(true), None, record, !names.is_empty());
    shell.effects.clear();
    shell
}
fn press(shell: &mut Shell, key: KeyCode) {
    shell.input(Msg::Key(KeyEvent::new(key, KeyModifiers::NONE)));
}
fn begin(shell: &mut Shell, runner: &fake::Runner, id: TabId) {
    let tab = shell.tab(id).unwrap();
    let problem = tab.target.as_ref().unwrap().reference.clone();
    let effects = tab.state.start_tests(Request::tests(problem, &[]), &[]);
    for effect in effects {
        if let Effect::Start(request) = effect {
            shell.request(id, request, runner);
        }
    }
}
fn finish(runner: &fake::Runner, n: usize, code: i32) {
    runner
        .events(n)
        .send(RunnerEvent::Exited {
            code: Some(code),
            stderr: Default::default(),
        })
        .unwrap();
}
fn report(problem: &str) -> Msg {
    Msg::DocumentLoaded(Box::new(Loaded::Report {
        problem: problem.into(),
        report: Ok(Some(Box::new(documents::Report {
            problem: problem.into(),
            job: "job-owned".into(),
            verdict: "passed".into(),
            ..Default::default()
        }))),
        notes: "owned notes".into(),
    }))
}
#[test]
fn moved_and_closed_tabs_keep_runner_and_document_ownership() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b", "c"]);
    let a = shell.current;
    let b = shell.tabs[1].id;
    let c = shell.tabs[2].id;
    begin(&mut shell, &runner, a);
    shell.action(Action::TabMoveRight);
    assert_eq!(shell.tabs[1].id, a);
    shell.close(b);
    runner
        .events(0)
        .send(RunnerEvent::Error("owned error".into()))
        .unwrap();
    shell.drain_events();
    assert_eq!(shell.tab(a).unwrap().state.note, "owned error");
    assert_ne!(shell.tab(c).unwrap().state.note, "owned error");
    shell.deliver(Some(a), report("local:a"));
    assert!(shell.tab(a).unwrap().state.reports.contains_key("local:a"));
    assert!(shell.tab(c).unwrap().state.reports.is_empty());
    shell.deliver(
        Some(a),
        Msg::Returned {
            result: Err("a editor failed".into()),
            note: "returned",
        },
    );
    assert_eq!(shell.tab(a).unwrap().state.note, "a editor failed");
    assert_ne!(shell.tab(c).unwrap().state.note, "a editor failed");
    let old = a;
    shell.close(a);
    shell.deliver(Some(old), report("local:a"));
    let new = shell.insert(entry("d"), None);
    assert!(new > old);
    shell.deliver(Some(old), Msg::TabNotice("late".into()));
    assert_ne!(shell.tab(new).unwrap().state.note, "late");
}
#[test]
fn background_completion_posts_badge_notice_and_optional_bell() {
    for bell in [false, true] {
        let runner = fake::Runner::default();
        let mut shell = shell(&["a", "b"]);
        shell.bell = bell;
        let a = shell.current;
        begin(&mut shell, &runner, a);
        shell.action(Action::TabNext);
        finish(&runner, 0, 0);
        shell.drain_events();
        assert_eq!(shell.tab(a).unwrap().badge(), "✓");
        assert_eq!(shell.notice.as_deref(), Some("tab 1 a: passed"));
        assert_eq!(shell.take_bells(), usize::from(bell));
        assert_eq!(shell.take_bells(), 0);
        press(&mut shell, KeyCode::Null);
        assert!(shell.notice.is_none());
    }
}
#[test]
fn cap_and_fifo_survive_reordering_and_queued_cancellation() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b", "c", "d"]);
    shell.max_running = 1;
    let ids: Vec<_> = shell.tabs.iter().map(|tab| tab.id).collect();
    for id in &ids {
        begin(&mut shell, &runner, *id);
    }
    assert_eq!(runner.problems(), [Some("local:a".into())]);
    assert_eq!(shell.tab(ids[1]).unwrap().badge(), "queued");
    shell.action(Action::TabMoveRight);
    finish(&runner, 0, 0);
    shell.drain_events();
    shell.admit(&runner);
    assert_eq!(
        runner.problems(),
        [Some("local:a".into()), Some("local:b".into())]
    );
    shell.cancel_effect(ids[2]);
    assert!(!shell.tab(ids[2]).unwrap().queued);
    finish(&runner, 1, 0);
    shell.drain_events();
    shell.admit(&runner);
    assert_eq!(
        runner.problems().last().unwrap().as_deref(),
        Some("local:d")
    );
    assert_eq!(runner.problems().len(), 3);
}
#[test]
fn close_and_quit_require_one_confirmation_and_cancel_every_owner() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b", "c"]);
    shell.max_running = 1;
    let a = shell.current;
    let b = shell.tabs[1].id;
    begin(&mut shell, &runner, a);
    begin(&mut shell, &runner, b);
    shell.action(Action::TabClose);
    assert_eq!(shell.confirm, Some(Confirmation::Close(a)));
    press(&mut shell, KeyCode::Esc);
    assert!(shell.tab(a).is_some());
    shell.action(Action::TabClose);
    press(&mut shell, KeyCode::Enter);
    assert!(runner.cancelled(0));
    assert!(shell.tab(a).is_none());
    shell.select(b);
    shell.action(Action::TabClose);
    assert_eq!(shell.confirm, Some(Confirmation::Close(b)));
    press(&mut shell, KeyCode::Enter);
    assert!(shell.queue.is_empty());
    assert!(shell.tab(b).is_none());

    let mut shell = self::shell(&["a", "b", "c"]);
    let ids: Vec<_> = shell.tabs.iter().map(|tab| tab.id).collect();
    for id in &ids {
        begin(&mut shell, &runner, *id);
    }
    press(&mut shell, KeyCode::Char('q'));
    assert_eq!(shell.confirm, Some(Confirmation::Quit));
    assert!(!shell.quit);
    press(&mut shell, KeyCode::Enter);
    assert!(shell.quit);
    assert!(shell.queue.is_empty());
    assert!(runner.cancelled(1));
    assert!(runner.cancelled(2));
}
#[test]
fn shell_confirmation_refuses_a_replaced_stress_job() {
    let mut shell = shell(&["a"]);
    let state = shell.current_state();
    state.active = true;
    state.stress.running = true;
    state.stress.live.job = "original-stress".into();
    shell.action(Action::TabClose);
    let confirm = shell.current_state().flows.archive.as_ref().unwrap();
    assert!(confirm.title.contains('a'));
    assert!(
        confirm
            .lines
            .iter()
            .any(|line| line.contains("original-stress"))
    );
    shell.current_state().stress.live.job = "replacement-stress".into();
    press(&mut shell, KeyCode::Enter);
    assert_eq!(shell.tabs.len(), 1);
    assert!(shell.current_state().note.contains("Running jobs changed"));
    assert!(shell.current_state().flows.archive.is_none());
    assert!(!shell.quit);
}
#[test]
fn one_workspace_load_broadcasts_even_when_initiating_tab_closes() {
    let mut shell = shell(&["a", "b"]);
    assert!(shell.begin_workspace_load());
    assert!(!shell.begin_workspace_load());
    let first = shell.current;
    shell.close(first);
    let problems = vec![documents::Problem {
        id: "local:new".into(),
        name: "new".into(),
        ..Default::default()
    }];
    shell.deliver(
        None,
        Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems.into())))),
    );
    assert!(!shell.workspace_loading);
    assert_eq!(shell.current_state().problems[0].id, "local:new");
    assert!(
        shell
            .effects
            .iter()
            .any(|(_, effect)| matches!(effect, Effect::LoadWorkspace))
    );
    let mut shell = self::shell(&["a", "b", "c"]);
    shell.deliver(
        None,
        Msg::DocumentLoaded(Box::new(Loaded::Workspace(Err("all tabs".into())))),
    );
    assert!(shell.tabs.iter().all(|tab| tab.state.note == "all tabs"));
}
#[test]
fn watch_messages_use_the_owner_even_with_identical_generations() {
    let mut shell = shell(&["a", "b"]);
    let a = shell.current;
    let b = shell.tabs[1].id;
    for tab in &mut shell.tabs {
        state::apply(&mut tab.state, Action::Watch);
    }
    shell.select(b);
    shell
        .messages
        .send((
            Some(a),
            Msg::Watch(super::super::watch::Notice::Failed {
                generation: 1,
                error: "a watch failed".into(),
            }),
        ))
        .unwrap();
    shell.drain_events();
    assert!(shell.tab(a).unwrap().state.note.contains("a watch failed"));
    assert!(!shell.tab(b).unwrap().state.note.contains("a watch failed"));
}
#[test]
fn one_implicit_tab_uses_the_exact_existing_view() {
    for ascii in [false, true] {
        let mut shell = shell(&[]);
        shell.current_state().ascii = ascii;
        let mut state = State::new(true);
        state.ascii = ascii;
        let mut before = Terminal::new(TestBackend::new(100, 30)).unwrap();
        let mut after = Terminal::new(TestBackend::new(100, 30)).unwrap();
        before
            .draw(|frame| super::super::view::view(&mut state, frame))
            .unwrap();
        after.draw(|frame| shell.draw(frame)).unwrap();
        assert_eq!(before.backend().buffer(), after.backend().buffer());
        assert!(shell.publications.is_empty());
        assert!(shell.hits.is_empty());
    }
}
#[test]
fn narrow_bar_keeps_current_visible_and_mouse_hits_follow_tabs() {
    let mut shell = shell(&["a_very_long_problem_name", "another_long_problem_name", "c"]);
    shell.action(Action::TabGo { n: 3 });
    for tab in &mut shell.tabs {
        tab.state.ascii = true;
        tab.finished = Some("passed".into());
    }
    for width in [1, 9, 20, 42, 100] {
        let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
        terminal.draw(|frame| shell.draw(frame)).unwrap();
        let text = super::super::test_support::buffer_text(terminal.backend().buffer());
        assert!(text.is_ascii());
        assert!(shell.hits.iter().any(|(_, id)| *id == shell.current));
        if width >= 9 {
            assert!(text.lines().next().unwrap().contains("3 c OK"));
        }
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 25)).unwrap();
    terminal.draw(|frame| shell.draw(frame)).unwrap();
    let (rect, id) = shell.hits[0];
    shell.input(Msg::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(shell.current, id);
}
#[test]
fn all_tabs_receive_resize_and_keep_their_own_navigation() {
    let mut shell = shell(&["a", "b"]);
    shell.tabs[0].state.filter = "tag:dp".into();
    shell.tabs[1].state.detail_scroll = 15;
    shell.input(Msg::Resize(91, 28));
    assert!(shell.tabs.iter().all(|tab| tab.state.size == (91, 27)));
    shell.action(Action::TabNext);
    assert_eq!(shell.current_state().detail_scroll, 15);
    shell.action(Action::TabPrev);
    assert_eq!(shell.current_state().filter, "tag:dp");
}
#[test]
fn shell_record_uses_w5a_order_current_duplicates_and_limit() {
    let mut shell = shell(&["a", "b", "c"]);
    shell.action(Action::TabGo { n: 2 });
    shell.action(Action::TabMoveRight);
    let record = shell.record().unwrap();
    assert_eq!(record.current(), Some(3));
    assert_eq!(record.entry(3).unwrap(), &entry("b"));
    shell.action(Action::TabAdd);
    assert_eq!(shell.tabs.len(), 3);
    shell.close(shell.tabs[0].id);
    let record = shell.record().unwrap();
    assert_eq!(record.entries().len(), 2);
    assert_eq!(
        record.entry(record.current().unwrap()).unwrap(),
        &entry("b")
    );
    let restored = Shell::new(State::new(true), None, record.clone(), true);
    assert_eq!(restored.record().unwrap(), record);
}
#[test]
fn tab_keys_sequences_rebinding_and_text_reservation() {
    let mut shell = shell(&["a", "b"]);
    press(&mut shell, KeyCode::Char('z'));
    press(&mut shell, KeyCode::Char('t'));
    assert!(
        shell
            .effects
            .iter()
            .any(|(_, effect)| matches!(effect, Effect::Tab(Action::TabNext)))
    );
    shell.effects.clear();
    shell.current_state().filtering = true;
    press(&mut shell, KeyCode::Char('z'));
    press(&mut shell, KeyCode::Char('t'));
    assert_eq!(shell.current_state().filter, "zt");
    assert!(
        !shell
            .effects
            .iter()
            .any(|(_, effect)| matches!(effect, Effect::Tab(_)))
    );
    let (keys, diagnostics) = crate::config::key_tests::configured(
        "[ui.keys.global]\nx={action='tab_go',n=2}",
        crate::config::Platform::Linux,
    );
    assert!(diagnostics.is_empty());
    shell.current_state().filtering = false;
    shell.current_state().bindings = super::super::bindings::Bindings::new(keys);
    press(&mut shell, KeyCode::Char('x'));
    assert!(
        shell
            .effects
            .iter()
            .any(|(_, effect)| matches!(effect, Effect::Tab(Action::TabGo { n: 2 })))
    );
}

#[derive(Debug)]
struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let path = std::env::current_dir().unwrap().join(format!(
            ".cpf-ui-tabs-test-{:016x}",
            u64::from_le_bytes(random)
        ));
        std::fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fixture.write("cpforge.toml", "schema=1\n");
        fixture.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        for name in ["a", "b", "c"] {
            fixture.write(
                &format!("problems/{name}/problem.toml"),
                &format!("schema=1\n[problem]\nid='local:{name}'\n"),
            );
        }
        fixture
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn publisher_flushes_the_last_w5a_snapshot_before_exit() {
    let workspace = Workspace::new();
    let mut shell = shell(&["a", "b", "c"]);
    shell.root = Some(workspace.0.clone());
    let publisher = Publisher::start(
        ProcessRunner {
            judge: Default::default(),
            cwd: workspace.0.clone(),
            config: None,
        },
        Some(workspace.0.clone()),
        shell.messages.clone(),
    );
    // These are record-only moves: no switch child or hook is involved.
    shell.action(Action::TabMoveRight);
    shell.action(Action::TabMoveRight);
    shell.flush_publications(&publisher);
    drop(publisher);
    let saved = tabs::load(&workspace.0).unwrap();
    assert_eq!(saved, shell.record().unwrap());
    let restored = Shell::new(
        State::new(true),
        Some(workspace.0.clone()),
        saved.clone(),
        true,
    );
    assert_eq!(restored.record().unwrap(), saved);
    assert_eq!(
        restored.tabs[restored.current_index()].target.as_ref(),
        Some(&entry("a"))
    );
}

#[test]
fn initial_selection_promotes_only_when_added_and_full_tabs_keep_saved_targets() {
    let mut shell = shell(&[]);
    shell.open_initial(entry("a"));
    assert!(!shell.recorded);
    assert!(shell.publications.iter().all(|work| work.record.is_none()));
    shell.current_state().detail_scroll = 17;
    shell.action(Action::TabAdd);
    assert!(shell.recorded);
    assert_eq!(shell.current_state().detail_scroll, 17);
    assert_eq!(shell.record().unwrap().entries(), &[entry("a")]);

    let mut shell = self::shell(&["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
    let original = shell.record().unwrap();
    shell.open_initial(entry("overflow"));
    assert_eq!(shell.tabs.len(), 9);
    assert_eq!(
        shell.current_state().problem.as_deref(),
        Some("local:overflow")
    );
    assert!(shell.notice.as_ref().unwrap().contains("limit is 9"));
    assert_eq!(shell.record().unwrap(), original);
}

#[test]
fn missing_startup_targets_are_dropped_with_a_notice_and_contests_keep_member_scope() {
    let workspace = Workspace::new();
    workspace.write(
        "contests/round/contest.toml",
        "schema=1\n[[problem]]\nid='local:a'\nlabel='a'\n[[problem]]\nid='local:b'\nlabel='b'\n",
    );
    let mut record = Tabs::default();
    record.add(entry("removed")).unwrap();
    record
        .add(Entry {
            kind: Kind::Contest,
            reference: "round".into(),
        })
        .unwrap();
    record.set_current(2).unwrap();
    let mut shell = Shell::new(State::new(true), Some(workspace.0.clone()), record, true);
    assert_eq!(shell.tabs.len(), 1);
    assert!(shell.notice.as_ref().unwrap().contains("removed"));
    let problems: Vec<_> = ["a", "b", "c"]
        .into_iter()
        .map(|name| documents::Problem {
            id: format!("local:{name}"),
            name: name.into(),
            ..Default::default()
        })
        .collect();
    shell.deliver(
        None,
        Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems.into())))),
    );
    let state = shell.current_state();
    assert_eq!(
        state
            .rows()
            .iter()
            .filter(|row| matches!(row, state::WorkspaceRow::Problem(_)))
            .count(),
        2
    );
    let effects = state::apply(state, Action::Open);
    assert_eq!(state.screen, Screen::Problem);
    assert!(matches!(
        state.problem.as_deref(),
        Some("local:a" | "local:b")
    ));
    // The selection preview has already requested the member's report.
    let opened = state.problem.clone().unwrap();
    assert!(
        state.pending.contains(&opened)
            || effects
                .iter()
                .any(|effect| matches!(effect, Effect::LoadReport { .. }))
    );
    state::apply(state, Action::Back);
    assert_eq!(state.screen, Screen::Workspace);
    assert_eq!(
        state
            .rows()
            .iter()
            .filter(|row| matches!(row, state::WorkspaceRow::Problem(_)))
            .count(),
        2
    );
}

#[test]
fn queued_stress_cancel_and_background_counterexample_follow_the_normal_job_path() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b", "c"]);
    shell.max_running = 1;
    let a = shell.current;
    let b = shell.tabs[1].id;
    begin(&mut shell, &runner, a);
    begin(&mut shell, &runner, b);
    shell.tab(b).unwrap().state.stress.running = true;
    shell.cancel_effect(b);
    let tab = shell.tab(b).unwrap();
    assert!(!tab.queued && !tab.state.active && !tab.state.stress.running);
    shell.tab(a).unwrap().state.stress.running = true;
    shell
        .tab(a)
        .unwrap()
        .state
        .stress
        .live
        .classes
        .insert("candidate_failure".into(), 1);
    shell.action(Action::TabGo { n: 3 });
    finish(&runner, 0, 3);
    shell.drain_events();
    assert_eq!(shell.tab(a).unwrap().badge(), "counterexample");
    assert!(
        shell
            .notice
            .as_ref()
            .unwrap()
            .contains("counterexample found")
    );
}

#[test]
fn closing_the_last_tab_returns_to_the_workspace_and_clears_the_record() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a"]);
    let id = shell.current;
    begin(&mut shell, &runner, id);
    shell.action(Action::TabClose);
    press(&mut shell, KeyCode::Enter);
    assert!(!shell.quit);
    assert_eq!(shell.tabs.len(), 1);
    assert_ne!(shell.current, id);
    assert!(shell.tabs[0].target.is_none());
    assert_eq!(shell.tabs[0].state.screen, Screen::Workspace);
    assert!(runner.cancelled(0));
    assert!(
        shell
            .publications
            .back()
            .unwrap()
            .record
            .as_ref()
            .unwrap()
            .entries()
            .is_empty()
    );
}

#[test]
fn console_runs_share_fifo_admission_and_can_be_cancelled_before_suspension() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b", "c"]);
    shell.max_running = 1;
    let a = shell.current;
    let b = shell.tabs[1].id;
    let c = shell.tabs[2].id;
    begin(&mut shell, &runner, a);
    let console = Request {
        problem: Some("local:b".into()),
        args: vec!["run".into()],
    };
    shell.tab(b).unwrap().state.busy = true;
    assert!(!shell.console_ready(b, console.clone()));
    begin(&mut shell, &runner, c);
    finish(&runner, 0, 0);
    shell.drain_events();
    shell.admit(&runner);
    assert_eq!(shell.running_count(), 1);
    assert_eq!(runner.problems().len(), 1);
    assert!(shell.effects.iter().any(|(id, effect)| *id == b
        && matches!(
            effect,
            Effect::Suspend(super::super::runner::Foreground::Console(_))
        )));
    assert!(shell.console_ready(b, console));
    shell.cancel_effect(b);
    assert!(!shell.tab(b).unwrap().state.busy);
    assert!(
        !shell
            .effects
            .iter()
            .any(|(id, effect)| *id == b && matches!(effect, Effect::Suspend(_)))
    );
    shell.admit(&runner);
    assert_eq!(
        runner.problems().last().unwrap().as_deref(),
        Some("local:c")
    );
}

#[test]
fn recovered_background_report_updates_the_pending_count_without_another_bell() {
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b"]);
    shell.bell = true;
    let a = shell.current;
    begin(&mut shell, &runner, a);
    shell.tab(a).unwrap().state.live.job = "owned-job".into();
    shell.action(Action::TabNext);
    finish(&runner, 0, 0);
    shell.drain_events();
    assert_eq!(shell.take_bells(), 1);
    let value = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/batch_scored_report.json"
    ))
    .unwrap();
    let mut report = documents::Report::parse(&value).unwrap();
    report.problem = "local:a".into();
    report.job = "owned-job".into();
    let total = report.tests.len();
    let passed = report
        .tests
        .iter()
        .filter(|test| test.verdict == "passed")
        .count();
    shell.deliver(
        Some(a),
        Msg::DocumentLoaded(Box::new(Loaded::Report {
            problem: "local:a".into(),
            report: Ok(Some(Box::new(report.clone()))),
            notes: String::new(),
        })),
    );
    assert_eq!(
        shell.notice.as_deref(),
        Some(format!("tab 1 a: {passed}/{total} passed").as_str())
    );
    assert_eq!(shell.take_bells(), 0);
    press(&mut shell, KeyCode::Null);
    shell.deliver(
        Some(a),
        Msg::DocumentLoaded(Box::new(Loaded::Report {
            problem: "local:a".into(),
            report: Ok(Some(Box::new(report))),
            notes: String::new(),
        })),
    );
    assert!(shell.notice.is_none());
}

#[test]
fn foreground_return_keeps_its_owner_and_marks_console_completion() {
    let mut shell = shell(&["a", "b"]);
    let a = shell.current;
    shell.tab(a).unwrap().state.busy = true;
    assert!(shell.console_ready(
        a,
        Request {
            problem: Some("local:a".into()),
            args: vec!["run".into()]
        }
    ));
    shell.begin_foreground(a);
    shell.action(Action::TabNext);
    shell.end_foreground(a);
    shell.deliver(
        Some(a),
        Msg::Returned {
            result: Err("console failed".into()),
            note: "returned",
        },
    );
    assert_eq!(shell.tab(a).unwrap().badge(), "✗");
    assert!(!shell.tab(a).unwrap().state.busy);
    assert_ne!(shell.current_state().note, "console failed");
    assert_eq!(shell.notice.as_deref(), Some("tab 1 a: failed"));
}

fn contest_shell() -> (Workspace, Shell) {
    let workspace = Workspace::new();
    let mut contest = "schema=1\n".to_owned();
    for name in ["a", "b", "c", "d", "e", "f", "g"] {
        contest.push_str(&format!("[[problem]]\nid='local:{name}'\nlabel='{name}'\n"));
    }
    workspace.write("contests/round/contest.toml", &contest);
    let mut record = Tabs::default();
    record.add(entry("c")).unwrap();
    record
        .add(Entry {
            kind: Kind::Contest,
            reference: "round".into(),
        })
        .unwrap();
    record.set_current(2).unwrap();
    let mut shell = Shell::new(State::new(true), Some(workspace.0.clone()), record, true);
    let problems: Vec<_> = ["a", "b", "c", "d", "e", "f", "g", "outside"]
        .into_iter()
        .map(|name| documents::Problem {
            id: format!("local:{name}"),
            name: name.into(),
            contests: vec!["round".into()],
            workflow: if matches!(name, "a" | "c" | "e" | "outside") {
                "solved"
            } else {
                "new"
            }
            .into(),
            ..Default::default()
        })
        .collect();
    shell.deliver(
        None,
        Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems.into())))),
    );
    shell.effects.clear();
    (workspace, shell)
}

#[test]
fn contest_member_back_preserves_filtered_selection_across_tab_switches() {
    let (_workspace, mut shell) = contest_shell();
    let contest = shell.current;
    press(&mut shell, KeyCode::Char('/'));
    for ch in "name:b".chars() {
        press(&mut shell, KeyCode::Char(ch));
    }
    press(&mut shell, KeyCode::Enter);
    let selected = shell.current_state().selected;
    assert_eq!(
        shell.current_state().selected_problem().unwrap().id,
        "local:b"
    );
    press(&mut shell, KeyCode::Enter);
    assert_eq!(shell.current_state().screen, Screen::Problem);
    assert_eq!(shell.current_state().problem.as_deref(), Some("local:b"));
    shell.action(Action::TabPrev);
    shell.action(Action::TabNext);
    assert_eq!(shell.current, contest);
    press(&mut shell, KeyCode::Esc);
    let state = shell.current_state();
    assert_eq!(state.screen, Screen::Workspace);
    assert_eq!(state.selected, selected);
    assert_eq!(state.filter, "name:b");
    assert_eq!(state.selected_problem().unwrap().id, "local:b");
    assert_eq!(shell.record().unwrap().entries()[1].kind, Kind::Contest);
}

#[test]
fn contest_badges_count_members_and_keep_the_running_member_when_navigating() {
    let (_workspace, mut shell) = contest_shell();
    let contest = shell.current;
    assert_eq!(shell.tab(contest).unwrap().badge(), "3/7 ✓");
    let runner = fake::Runner::default();
    let effects = shell
        .current_state()
        .start_tests(Request::tests("local:b".into(), &[]), &[]);
    for effect in effects {
        if let Effect::Start(request) = effect {
            shell.request(contest, request, &runner);
        }
    }
    press(&mut shell, KeyCode::Esc);
    // Opening another member must not relabel the running member's job.
    press(&mut shell, KeyCode::Enter);
    assert_eq!(shell.current_state().problem.as_deref(), Some("local:a"));
    assert_eq!(shell.tab(contest).unwrap().badge(), "3/7 ✓ · b ● running");
    press(&mut shell, KeyCode::Esc);
    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    terminal.draw(|frame| shell.draw(frame)).unwrap();
    let text = super::super::test_support::buffer_text(terminal.backend().buffer());
    assert!(text.contains("contest:round 3/7 ✓ · b ● running"), "{text}");
    assert!(text.contains("7 problems | 3 solved"), "{text}");
    let tab = shell.tab(contest).unwrap();
    tab.state.ascii = true;
    assert_eq!(tab.badge(), "3/7 OK | b * running");
    tab.state.stress.running = true;
    tab.state.stress.live.budget = Some((100, 1_000_000));
    tab.state.stress.live.retired = 41;
    assert_eq!(tab.badge(), "3/7 OK | b stress 41%");
    tab.queued = true;
    assert_eq!(tab.badge(), "3/7 OK | b queued");
    tab.queued = false;
    tab.state.stress.running = false;
    finish(&runner, 0, 0);
    shell.drain_events();
    assert_eq!(shell.tab(contest).unwrap().badge(), "3/7 OK");
    shell.tab(contest).unwrap().state.contest_members = Some(Default::default());
    assert_eq!(shell.tab(contest).unwrap().badge(), "0/0 OK");
}

#[test]
fn workspace_contest_row_adds_a_durable_member_scoped_tab_without_duplicates() {
    for implicit in [false, true] {
        let (_workspace, mut shell) = contest_shell();
        let contest = shell.current;
        shell.close(contest);
        if implicit {
            shell.tabs[0].target = None;
            shell.recorded = false;
        }
        shell.current_state().screen = Screen::Workspace;
        shell.current_state().selected = 0;
        assert!(matches!(
            shell.current_state().rows()[0],
            state::WorkspaceRow::Contest(_)
        ));
        shell.action(Action::TabAdd);
        let tab = &shell.tabs[shell.current_index()];
        assert_eq!(tab.target.as_ref().unwrap().kind, Kind::Contest);
        assert_eq!(tab.target.as_ref().unwrap().reference, "round");
        assert_eq!(tab.state.screen, Screen::Workspace);
        assert_eq!(tab.state.contest_members.as_ref().unwrap().len(), 7);
        assert!(tab.state.rows().iter().all(|row| match row {
            state::WorkspaceRow::Problem(i) => tab.state.problems[*i].id != "local:outside",
            _ => true,
        }));
        assert_eq!(tab.state.selected_problem().unwrap().id, "local:a");
        let record = shell.record().unwrap();
        assert_eq!(record.entries().len(), if implicit { 1 } else { 2 });
        assert_eq!(record.current(), Some(record.entries().len()));
        shell.current_state().selected = 0;
        shell.action(Action::TabAdd);
        assert_eq!(shell.record().unwrap(), record);
        assert!(shell.recorded);
    }
}

#[test]
fn synthetic_local_group_cannot_create_a_missing_contest_tab() {
    let mut shell = shell(&[]);
    shell.current_state().problems.push(documents::Problem {
        id: "local:a".into(),
        ..Default::default()
    });
    shell.current_state().selected = 0;
    shell.action(Action::TabAdd);
    assert!(shell.tabs[0].target.is_none());
    assert!(shell.notice.as_ref().unwrap().contains("saved contest"));
}

#[test]
fn restored_and_added_work_tabs_keep_the_resolved_theme() {
    use ratatui::style::{Color, Modifier};
    let theme = super::super::test_support::configured_theme(
        "[ui.theme]\npreset='light'\n[ui.theme.styles]\nselection='black italic bg:#abcdef'",
    );
    let mut record = Tabs::default();
    record.add(entry("a")).unwrap();
    record.add(entry("b")).unwrap();
    let mut shell = Shell::new(State::with_theme(theme), None, record, true);
    shell.insert(entry("c"), None);
    for tab in &shell.tabs {
        assert_eq!(tab.state.theme.palette, theme.palette);
        assert_eq!(tab.state.theme.text().fg, Some(Color::Reset));
    }
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|frame| shell.draw(frame)).unwrap();
    let cell = &terminal.backend().buffer()[(0, 0)];
    assert_eq!(cell.fg, Color::Black);
    assert_eq!(cell.bg, Color::Rgb(171, 205, 239));
    assert_eq!(cell.modifier, Modifier::ITALIC);
}

#[test]
fn navigation_and_restore_never_enqueue_a_switch() {
    let mut shell = shell(&["a", "b"]);
    assert!(shell.publications.is_empty());
    shell.open_initial(entry("b"));
    shell.action(Action::TabPrev);
    shell.action(Action::TabNext);
    shell.open_initial(entry("c"));
    assert!(
        shell
            .publications
            .iter()
            .all(|publication| publication.problem.is_none())
    );

    let (_workspace, mut shell) = contest_shell();
    press(&mut shell, KeyCode::Enter);
    assert_eq!(shell.current_state().screen, Screen::Problem);
    assert!(
        shell
            .publications
            .iter()
            .all(|publication| publication.problem.is_none())
    );
    assert!(
        !shell
            .effects
            .iter()
            .any(|(_, effect)| matches!(effect, Effect::Switch(_)))
    );
}

#[test]
fn explicit_switch_keys_capture_highlighted_or_viewed_identity_once() {
    let (_workspace, mut shell) = contest_shell();
    let highlighted = shell.current_state().selected_problem().unwrap().id.clone();
    shell.current_state().workspace_selection = Some("local:c".into());
    press(&mut shell, KeyCode::Char('s'));
    let (_, effect) = shell.effects.pop_front().unwrap();
    assert!(matches!(effect, Effect::Switch(ref id) if id == &highlighted));
    assert!(shell.effects.is_empty());
    if let Effect::Switch(problem) = effect {
        shell.switch(shell.current, problem);
    }
    assert_eq!(shell.publications.len(), 1);
    assert_eq!(
        shell.publications[0].problem.as_deref(),
        Some(highlighted.as_str())
    );

    shell.current_state().screen = Screen::Problem;
    shell.current_state().problem = Some("local:b".into());
    press(&mut shell, KeyCode::Char('s'));
    assert!(matches!(shell.effects.pop_front(), Some((_, Effect::Switch(id))) if id == "local:b"));
    assert!(shell.effects.is_empty());
    // Even on a problem differing from the selection, y retains source-copy.
    press(&mut shell, KeyCode::Char('y'));
    assert!(matches!(shell.effects.pop_front(), Some((_, Effect::Submit(id))) if id == "local:b"));
}

#[test]
fn contest_header_has_no_switch_and_completion_reloads_all_tabs() {
    let (_workspace, mut shell) = contest_shell();
    shell.current_state().selected = 0;
    assert!(matches!(
        shell.current_state().rows()[0],
        state::WorkspaceRow::Contest(_)
    ));
    press(&mut shell, KeyCode::Char('s'));
    assert!(shell.effects.is_empty());
    let owner = shell.current;
    shell.close(owner);
    shell.effects.clear();
    shell.deliver(Some(owner), Msg::SwitchFinished("Switched to b".into()));
    assert_eq!(shell.notice.as_deref(), Some("Switched to b"));
    assert_eq!(shell.current_state().note, "Switched to b");
    assert!(matches!(
        shell.effects.pop_front(),
        Some((_, Effect::LoadWorkspace))
    ));
    assert!(shell.effects.is_empty());
    shell.deliver(
        None,
        Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(documents::Workspace {
            problems: vec![documents::Problem {
                id: "local:b".into(),
                name: "b".into(),
                ..Default::default()
            }],
            selection: Some("local:b".into()),
        })))),
    );
    assert!(
        shell
            .tabs
            .iter()
            .all(|tab| tab.state.workspace_selection.as_deref() == Some("local:b"))
    );
    assert_eq!(shell.current_state().note, "Switched to b");
}

#[test]
fn switch_notice_distinguishes_publication_hook_failure_and_refusal() {
    use crate::ui::runner::Captured;
    let mut captured = Captured {
        stdout: b"local:b\n".to_vec(),
        code: Some(0),
        ..Default::default()
    };
    assert_eq!(switch_note("local:b", &captured), "Switched to b");
    assert_eq!(switch_note("b", &captured), "Switched to b");
    captured.stderr = b"cpf: warning: hook h: failed\ncpf: switch hooks: nonzero exit\n".to_vec();
    assert_eq!(
        switch_note("local:b", &captured),
        "Switched to b; on_switch hook failed: nonzero exit"
    );
    captured.stderr = b"cpf: warning: switch hook job: invalid command\n".to_vec();
    assert_eq!(
        switch_note("local:b", &captured),
        "Switched to b; on_switch hook failed: invalid command"
    );
    captured.stdout.clear();
    captured.code = Some(8);
    captured.stderr = b"missing problem".to_vec();
    assert_eq!(
        switch_note("local:b", &captured),
        "Switch to b failed: missing problem"
    );
}

#[test]
fn right_click_tab_opens_its_actions_without_switching_selection() {
    let mut shell = shell(&["a", "b"]);
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|f| shell.draw(f)).unwrap();
    let (rect, id) = shell.hits[1];
    shell.input(Msg::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(shell.current, id);
    let state = &shell.tab(id).unwrap().state;
    assert!(
        state
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.descriptor.action == Action::TabClose)
    );
    assert!(
        !shell
            .effects
            .iter()
            .any(|(_, e)| matches!(e, Effect::Switch(_)))
    );
}

#[test]
fn quit_buttons_cover_background_jobs_and_refuse_changed_owners() {
    for apply in [false, true] {
        let runner = fake::Runner::default();
        let mut shell = shell(&["a", "b"]);
        let owner = shell.current;
        begin(&mut shell, &runner, owner);
        shell.action(Action::TabNext);
        press(&mut shell, KeyCode::Char('q'));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| shell.draw(frame)).unwrap();
        let text = crate::ui::test_support::buffer_text(terminal.backend().buffer());
        assert!(text.contains("Quit UI with running jobs"));
        assert!(text.contains("Cancel job in tab 1 a"));
        let hit = shell
            .current_state()
            .mouse
            .hits
            .snapshot()
            .into_iter()
            .find(|hit| {
                hit.target == crate::ui::mouse::Target::Confirmation
                    && hit.index == Some(usize::from(!apply))
            })
            .unwrap();
        shell.input(Msg::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.area.x,
            row: hit.area.y,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(shell.quit, apply);
        assert_eq!(runner.cancelled(0), apply);
    }
    let runner = fake::Runner::default();
    let mut shell = shell(&["a", "b"]);
    let owner = shell.current;
    begin(&mut shell, &runner, owner);
    press(&mut shell, KeyCode::Char('q'));
    finish(&runner, 0, 0);
    shell.drain_events();
    press(&mut shell, KeyCode::Enter);
    assert!(!shell.quit);
    assert!(shell.current_state().note.contains("Running jobs changed"));
}
