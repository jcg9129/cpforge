use super::*;
use crate::ui::{documents, state::update, view};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    style::{Color, Modifier},
};
use std::collections::VecDeque;
use std::fs;
use std::time::{Duration, Instant};

fn press(state: &mut State, key: char) -> Vec<Effect> {
    update(
        state,
        Msg::Key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE)),
    )
}
fn fixture() -> State {
    let mut state = State::new(true);
    state.problems = documents::listing(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
    state.problem = Some("local:p".into());
    state.screen = Screen::Problem;
    state.note.clear();
    let report = report("20260101000000000-0000000000000001");
    state.reports.insert("local:p".into(), report);
    state
}
fn report(job: &str) -> Box<documents::Report> {
    let value = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/batch_scored_report.json"
    ))
    .unwrap();
    let mut report = Box::new(documents::Report::parse(&value).unwrap());
    report.problem = "local:p".into();
    report.job = job.into();
    report
}
fn enable(state: &mut State) -> u64 {
    let effects = press(state, 'W');
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Watch(Control::Start { .. })))
    );
    let generation = state.watch.target.as_ref().unwrap().generation;
    let problem = state.watch.target.as_ref().unwrap().problem.clone();
    update(
        state,
        Msg::Watch(Notice::Ready {
            generation,
            files: 7,
            problem,
            zone: jiff::tz::TimeZone::UTC,
        }),
    );
    generation
}
fn change(state: &mut State, generation: u64, description: &str) -> Vec<Effect> {
    update(
        state,
        Msg::Watch(Notice::Changed {
            generation,
            files: 8,
            trigger: Trigger(format!("{description} (+2 more) | 12:34:56")),
        }),
    )
}
fn starts(effects: &[Effect]) -> Vec<&Request> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Start(request) => Some(request),
            _ => None,
        })
        .collect()
}
fn exited(state: &mut State, job: &str) -> Vec<Effect> {
    state.live.job = job.into();
    update(
        state,
        Msg::Runner(RunnerEvent::Exited {
            code: Some(0),
            stderr: VecDeque::new(),
        }),
    )
}
fn recovered(state: &mut State, job: &str) -> Vec<Effect> {
    update(
        state,
        Msg::DocumentLoaded(Box::new(Loaded::Report {
            problem: "local:p".into(),
            report: Ok(Some(report(job))),
            notes: String::new(),
        })),
    )
}

#[test]
fn idle_change_uses_last_all_failed_or_one_selection_and_keeps_runner_contract() {
    for selection in [
        KeyCode::Char('t'),
        KeyCode::Char('T'),
        KeyCode::Char('D'),
        KeyCode::Enter,
    ] {
        let mut state = fixture();
        let first = update(
            &mut state,
            Msg::Key(KeyEvent::new(selection, KeyModifiers::NONE)),
        );
        let expected = starts(&first)[0].args.clone();
        exited(&mut state, "20260101000000000-0000000000000002");
        recovered(&mut state, "20260101000000000-0000000000000002");
        let generation = enable(&mut state);
        let effects = change(&mut state, generation, "solution.py");
        let requests = starts(&effects);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].problem.as_deref(), Some("local:p"));
        assert_eq!(requests[0].args, expected);
        assert!(state.active);
        assert_eq!(state.screen, Screen::Live);
        assert!(
            state
                .watch
                .running
                .as_ref()
                .unwrap()
                .label
                .trigger
                .0
                .contains("solution.py")
        );
        assert!(starts(&update(&mut state, Msg::Tick)).is_empty());
    }
}

#[test]
fn running_changes_queue_once_or_cancel_once_without_forcing_termination() {
    for cancel in [false, true] {
        let mut state = fixture();
        let generation = enable(&mut state);
        if cancel {
            press(&mut state, 'A');
        }
        press(&mut state, 't');
        let effects = change(&mut state, generation, "first.py");
        assert!(starts(&effects).is_empty());
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::Cancel))
                .count(),
            usize::from(cancel)
        );
        for description in ["second.py", "third.py"] {
            let effects = change(&mut state, generation, description);
            assert!(starts(&effects).is_empty());
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::Cancel))
            );
        }
        assert!(
            state
                .watch
                .pending
                .as_ref()
                .unwrap()
                .0
                .starts_with("first.py")
        );
        assert!(state.watch.running.as_ref().unwrap().label.stale);
        assert_eq!(state.live.cancels, u32::from(cancel));
        assert!(starts(&exited(&mut state, "20260101000000000-0000000000000002")).is_empty());
        let effects = recovered(&mut state, "20260101000000000-0000000000000002");
        assert_eq!(starts(&effects).len(), 1);
        assert!(state.watch.pending.is_none());
        assert!(
            state
                .watch
                .running
                .as_ref()
                .unwrap()
                .label
                .trigger
                .0
                .starts_with("first.py")
        );
        assert!(starts(&update(&mut state, Msg::Tick)).is_empty());
        assert!(state.watch.stale.contains("local:p"));
        exited(&mut state, "20260101000000000-0000000000000003");
        assert!(starts(&recovered(&mut state, "20260101000000000-0000000000000003")).is_empty());
        assert!(!state.watch.stale.contains("local:p"));
        assert!(state.watch.labels["20260101000000000-0000000000000002"].stale);
        assert!(!state.watch.labels["20260101000000000-0000000000000003"].stale);
    }
}

#[test]
fn enabling_cancel_with_pending_change_and_manual_cancel_never_escalate() {
    let mut state = fixture();
    let generation = enable(&mut state);
    press(&mut state, 't');
    change(&mut state, generation, "first");
    let effects = press(&mut state, 'A');
    assert!(effects.iter().any(|e| matches!(e, Effect::Cancel)));
    assert_eq!(state.live.cancels, 1);
    press(&mut state, 'A');
    assert!(
        !press(&mut state, 'A')
            .iter()
            .any(|e| matches!(e, Effect::Cancel))
    );
    let mut state = fixture();
    let generation = enable(&mut state);
    press(&mut state, 'A');
    press(&mut state, 't');
    press(&mut state, 'x');
    assert!(
        !change(&mut state, generation, "edit")
            .iter()
            .any(|e| matches!(e, Effect::Cancel))
    );
    assert_eq!(state.live.cancels, 1);
}

#[test]
fn escape_keeps_watch_and_switching_moves_it_and_rejects_old_messages() {
    let mut state = fixture();
    let first = enable(&mut state);
    update(
        &mut state,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(state.screen, Screen::Workspace);
    assert_eq!(state.watch.target.as_ref().unwrap().problem, "local:p");
    state.screen = Screen::Problem;
    state.problem = Some("local:other".into());
    let next = enable(&mut state);
    assert_ne!(first, next);
    assert!(change(&mut state, first, "old problem").is_empty());
    assert!(state.watch.pending.is_none());
    let effects = change(&mut state, next, "other.py");
    assert_eq!(starts(&effects)[0].problem.as_deref(), Some("local:other"));
    state.screen = Screen::Problem;
    assert!(
        press(&mut state, 'W')
            .iter()
            .any(|e| matches!(e, Effect::Watch(Control::Stop)))
    );
    assert!(state.watch.target.is_none());
    assert!(change(&mut state, next, "late").is_empty());
}

#[test]
fn errors_stop_watch_clear_pending_and_remain_visible_after_other_updates() {
    for error in [
        "watch set is too large (more than 20 000 entries)",
        "I/O failed\x1b",
    ] {
        let mut state = fixture();
        let generation = enable(&mut state);
        press(&mut state, 't');
        change(&mut state, generation, "edit");
        let effects = update(
            &mut state,
            Msg::Watch(Notice::Failed {
                generation,
                error: error.into(),
            }),
        );
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Watch(Control::Stop)))
        );
        assert!(state.watch.target.is_none());
        assert!(state.watch.pending.is_none());
        assert!(state.note.starts_with("Watch stopped:"));
        assert!(!state.note.contains('\x1b'));
        exited(&mut state, "20260101000000000-0000000000000002");
        assert!(starts(&recovered(&mut state, "20260101000000000-0000000000000002")).is_empty());
        assert!(super::error(&state).unwrap().starts_with("Watch stopped:"));
        assert!(starts(&change(&mut state, generation, "late")).is_empty());
    }
}

#[test]
fn changed_result_stays_stale_when_recovery_has_no_report_or_an_old_report() {
    let mut state = fixture();
    let generation = enable(&mut state);
    change(&mut state, generation, "first");
    change(&mut state, generation, "second");
    exited(&mut state, "20260101000000000-0000000000000002");
    recovered(&mut state, "20260101000000000-0000000000000002");
    exited(&mut state, "20260101000000000-0000000000000003");
    recovered(&mut state, "20260101000000000-0000000000000001");
    assert!(state.watch.stale.contains("local:p"));
    assert!(
        !state
            .watch
            .labels
            .contains_key("20260101000000000-0000000000000001")
    );
}

#[test]
fn watch_and_stale_change_labels_fit_small_large_and_monochrome_screens() {
    for (width, height) in [(80, 24), (100, 30), (160, 48)] {
        for no_color in [false, true] {
            for screen in [Screen::Workspace, Screen::Problem, Screen::Live] {
                let mut state = fixture();
                state.no_color = no_color;
                state.theme = crate::ui::theme::Theme::new(no_color);
                let generation = enable(&mut state);
                change(&mut state, generation, "solution.py");
                state.live.job = "20260101000000000-0000000000000002".into();
                update(&mut state, Msg::Tick);
                change(&mut state, generation, "changed again");
                state.screen = screen;
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| view::view(&mut state, frame))
                    .unwrap();
                let mut text = String::new();
                for row in terminal
                    .backend()
                    .buffer()
                    .content
                    .chunks(usize::from(width))
                {
                    let line: String = crate::ui::test_support::row_text(row);
                    assert!(Line::from(line.as_str()).width() <= usize::from(width));
                    assert!(!line.chars().any(char::is_control));
                    text.push_str(&line);
                    text.push('\n');
                }
                assert!(text.contains("[A] cancel on change: off"), "{text}");
                assert!(text.contains("rerun queued"), "{text}");
                if screen != Screen::Workspace {
                    assert!(
                        text.lines()
                            .next()
                            .unwrap()
                            .contains("stale | watching 8 files"),
                        "{text}"
                    );
                }
                if screen == Screen::Live {
                    for expected in ["stale | change: solution.py", "+2 more", "12:34:56"] {
                        assert!(text.contains(expected), "{text}");
                    }
                }
                if no_color {
                    for cell in &terminal.backend().buffer().content {
                        assert_eq!(cell.fg, Color::Reset);
                        assert_eq!(cell.bg, Color::Reset);
                    }
                    assert!(
                        terminal
                            .backend()
                            .buffer()
                            .content
                            .iter()
                            .any(|cell| cell.style().add_modifier.contains(Modifier::BOLD))
                    );
                }
            }
        }
    }
}

#[test]
fn late_report_delivery_cannot_replace_a_new_watch_result() {
    let mut state = fixture();
    let generation = enable(&mut state);
    change(&mut state, generation, "first");
    // A cached preview delivered while the new child is active is ignored.
    recovered(&mut state, "20260101000000000-0000000000000001");
    assert!(state.active);
    exited(&mut state, "20260101000000000-0000000000000002");
    recovered(&mut state, "20260101000000000-0000000000000002");
    recovered(&mut state, "20260101000000000-0000000000000001");
    assert_eq!(
        state.reports["local:p"].job,
        "20260101000000000-0000000000000002"
    );
}

#[test]
fn old_preview_after_exit_keeps_failed_rerun_waiting_for_the_matching_final_report() {
    for no_failures in [false, true] {
        let mut state = fixture();
        let generation = enable(&mut state);
        press(&mut state, 'T');
        change(&mut state, generation, "solution.py");
        assert!(starts(&exited(&mut state, "20260101000000000-0000000000000002")).is_empty());

        let effects = recovered(&mut state, "20260101000000000-0000000000000001");
        assert!(starts(&effects).is_empty());
        assert!(!state.active);
        assert_eq!(
            state.watch.recovering.as_ref().unwrap().job,
            "20260101000000000-0000000000000002"
        );
        assert!(state.watch.pending.is_some());
        assert!(starts(&update(&mut state, Msg::Tick)).is_empty());

        let mut latest = report("20260101000000000-0000000000000002");
        latest.tests[0].id = "new-case".into();
        if no_failures {
            latest.tests[0].verdict = "passed".into();
        }
        let effects = update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Report {
                problem: "local:p".into(),
                report: Ok(Some(latest)),
                notes: String::new(),
            })),
        );
        assert!(state.watch.recovering.is_none());
        assert!(state.watch.pending.is_none());
        assert_eq!(
            state.reports["local:p"].job,
            "20260101000000000-0000000000000002"
        );
        if no_failures {
            assert!(starts(&effects).is_empty());
            assert!(!state.active);
            assert!(state.note.contains("no failed tests"));
        } else {
            let requests = starts(&effects);
            assert_eq!(requests.len(), 1);
            assert_eq!(
                requests[0].args,
                Request::tests("local:p".into(), &["new-case".into()]).args
            );
            assert!(state.active);
        }
    }
}

#[test]
fn pre_admission_refusal_keeps_its_inline_result_and_change_label_after_exit() {
    let mut state = fixture();
    let generation = enable(&mut state);
    change(&mut state, generation, "solution.py");
    for bytes in [
        include_bytes!("../report/wire/fixtures/header.json").as_slice(),
        include_bytes!("../report/wire/fixtures/final_refusal.json").as_slice(),
    ] {
        update(&mut state, Msg::Runner(RunnerEvent::Line(bytes.to_vec())));
    }
    let effects = update(
        &mut state,
        Msg::Runner(RunnerEvent::Exited {
            code: Some(10),
            stderr: VecDeque::new(),
        }),
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::LoadReport { .. }))
    );
    assert_eq!(state.reports["local:p"].verdict, "refused");
    assert!(state.watch.recovering.is_none());
    assert!(
        state.watch.unadmitted["local:p"]
            .trigger
            .0
            .contains("solution.py")
    );
    recovered(&mut state, "20260101000000000-0000000000000001");
    assert_eq!(state.reports["local:p"].verdict, "refused");
    for (width, height) in [(80, 24), (100, 30), (160, 48)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| view::view(&mut state, frame))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("change: solution.py"), "{text}");
        assert!(
            text.contains("refused") || text.contains("Refused"),
            "{text}"
        );
    }
}

#[test]
fn pre_admission_refusal_clears_stale_only_when_inputs_did_not_change_during_the_run() {
    for changed_during_run in [false, true] {
        let mut state = fixture();
        let generation = enable(&mut state);
        change(&mut state, generation, "solution.py");
        assert!(state.watch.stale.contains("local:p"));
        for bytes in [
            include_bytes!("../report/wire/fixtures/header.json").as_slice(),
            include_bytes!("../report/wire/fixtures/final_refusal.json").as_slice(),
        ] {
            update(&mut state, Msg::Runner(RunnerEvent::Line(bytes.to_vec())));
        }
        if changed_during_run {
            change(&mut state, generation, "second.py");
        }
        let effects = update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(10),
                stderr: VecDeque::new(),
            }),
        );
        assert!(state.watch.recovering.is_none());
        assert_eq!(state.watch.unadmitted["local:p"].stale, changed_during_run);
        assert_eq!(state.watch.stale.contains("local:p"), changed_during_run);
        assert_eq!(starts(&effects).len(), usize::from(changed_during_run));
        assert_eq!(
            status(&state).unwrap().starts_with("stale"),
            changed_during_run
        );
    }
}

#[test]
fn long_escaped_change_paths_keep_change_count_and_time_visible() {
    let change = crate::watch::Change {
        paths: vec![PathBuf::from(format!("{}\x1b", "界".repeat(120)))],
        total: 9,
    };
    let trigger = Trigger::now(Some(&change), std::path::Path::new(""));
    assert!(!trigger.0.chars().any(char::is_control));
    assert!(trigger.0.contains(r"\x1B"));
    let label = Label {
        problem: "local:p".into(),
        trigger,
        revision: 1,
        stale: true,
    };
    for width in [80, 160] {
        let line = change_line(&label, width, Theme::new(false));
        assert!(Line::from(line.as_str()).width() <= width);
        assert!(line.contains("(+8 more)"));
        assert!(line.contains(Theme::new(false).glyphs().ellipsis));
        assert!(line.contains(label.trigger.0.rsplit_once(" | ").unwrap().1));
    }
}

#[test]
fn quit_discards_a_pending_rerun() {
    let mut state = fixture();
    let generation = enable(&mut state);
    press(&mut state, 't');
    change(&mut state, generation, "edit");
    press(&mut state, 'q');
    assert!(state.quit);
    exited(&mut state, "20260101000000000-0000000000000002");
    assert!(starts(&recovered(&mut state, "20260101000000000-0000000000000002")).is_empty());
}

#[test]
fn watch_help_lists_both_keys_at_both_sizes() {
    for (width, height) in [(80, 24), (100, 30), (160, 48)] {
        for screen in [Screen::Workspace, Screen::Problem] {
            let mut state = fixture();
            enable(&mut state);
            state.screen = screen;
            press(&mut state, '?');
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| view::view(&mut state, frame))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(text.contains("Toggle watch for selected problem"), "{text}");
            assert!(
                text.contains("Watch: cancel running job on change"),
                "{text}"
            );
            assert!(text.contains("Esc close"), "{text}");
        }
    }
}

#[test]
fn failed_selection_is_recomputed_and_an_empty_selection_does_not_run_all_tests() {
    for empty in [false, true] {
        let mut state = fixture();
        press(&mut state, 'T');
        exited(&mut state, "20260101000000000-0000000000000002");
        let mut latest = report("20260101000000000-0000000000000002");
        latest.tests[0].id = "new-case".into();
        if empty {
            latest.tests[0].verdict = "passed".into();
        }
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Report {
                problem: "local:p".into(),
                report: Ok(Some(latest)),
                notes: String::new(),
            })),
        );
        let generation = enable(&mut state);
        let effects = change(&mut state, generation, "edit");
        if empty {
            assert!(starts(&effects).is_empty());
            assert!(state.note.contains("no failed tests"));
            assert!(state.watch.stale.contains("local:p"));
        } else {
            assert_eq!(
                starts(&effects)[0].args,
                Request::tests("local:p".into(), &["new-case".into()]).args
            );
        }
    }
}

#[test]
fn resolved_problem_alias_keeps_watch_and_selection_bound_to_the_identity() {
    let mut state = fixture();
    state.problem = Some("p".into());
    press(&mut state, 'W');
    let generation = state.watch.target.as_ref().unwrap().generation;
    state
        .watch
        .selections
        .insert("p".into(), Selection::Cases(vec!["chosen".into()]));
    update(
        &mut state,
        Msg::Watch(Notice::Ready {
            generation,
            files: 6,
            problem: "local:p".into(),
            zone: jiff::tz::TimeZone::UTC,
        }),
    );
    assert_eq!(state.problem.as_deref(), Some("local:p"));
    let effects = change(&mut state, generation, "edit");
    assert_eq!(
        starts(&effects)[0].args,
        Request::tests("local:p".into(), &["chosen".into()]).args
    );
}

#[cfg(target_os = "linux")]
#[test]
fn raw_path_bytes_are_escaped_in_the_trigger() {
    use std::os::unix::ffi::OsStringExt;
    let change = crate::watch::Change {
        paths: vec![PathBuf::from(std::ffi::OsString::from_vec(
            b"file\xff\x1b".to_vec(),
        ))],
        total: 1,
    };
    let trigger = Trigger::now(Some(&change), std::path::Path::new(""));
    assert!(trigger.0.starts_with(r"file\xFF\x1B (+0 more)"));
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "ui-watch-{}",
                crate::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(path.join("problems").join("p")).unwrap();
        let root = Self(crate::storage::paths::plain(
            &fs::canonicalize(path).unwrap(),
        ));
        fs::write(root.0.join("cpforge.toml"), "schema = 1\n").unwrap();
        fs::write(root.0.join("user.toml"), "schema = 1\n").unwrap();
        let problem = root.0.join("problems").join("p");
        fs::write(problem.join("problem.toml"), "schema = 1\n[problem]\nid = 'local:p'\n[config]\nlanguage = 'python'\nsources = ['solution.py']\n").unwrap();
        fs::write(problem.join("solution.py"), "print(1)\n").unwrap();
        fs::write(problem.join("tests.toml"), "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n").unwrap();
        fs::create_dir_all(problem.join("tests")).unwrap();
        fs::write(problem.join("tests").join("a.in"), "1\n").unwrap();
        fs::write(problem.join("tests").join("a.ans"), "1\n").unwrap();
        root
    }
    fn runner(&self) -> ProcessRunner {
        ProcessRunner {
            judge: Default::default(),
            cwd: self.0.clone(),
            config: Some(self.0.join("user.toml")),
        }
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn declaration_refresh_matches_cli_inputs_and_preserves_declarations_through_invalid_edits() {
    let directory = Directory::new();
    let runner = directory.runner();
    let mut inputs = Inputs::load(&runner, 1, "local:p").unwrap();
    let cli = crate::watch_inputs::load(
        &inputs.root,
        &runner.cwd,
        &inputs.problem,
        None,
        runner.config.clone(),
    )
    .unwrap();
    assert_eq!(inputs.set.paths, cli.paths);
    assert_eq!(inputs.set.exclude, cli.exclude);
    assert!(!directory.0.join(".cpforge").exists());
    let problem = directory.0.join("problems").join("p");
    fs::write(problem.join("problem.toml"), "schema = 1\n[problem]\nid = 'local:p'\n[config]\nlanguage = 'python'\nsources = ['other.py']\n").unwrap();
    fs::write(problem.join("other.py"), "print(42)\n").unwrap();
    inputs.refresh(&runner).unwrap();
    assert!(inputs.set.paths.contains(&problem.join("other.py")));
    assert!(!inputs.set.paths.contains(&problem.join("solution.py")));
    fs::write(problem.join("problem.toml"), "invalid = [").unwrap();
    inputs.refresh(&runner).unwrap();
    assert!(inputs.set.paths.contains(&problem.join("other.py")));
    assert!(!directory.0.join(".cpforge").exists());
}

fn bounded_drop(polling: Polling) {
    let (done, inbox) = mpsc::channel();
    let worker = thread::spawn(move || {
        drop(polling);
        let _ = done.send(());
    });
    inbox
        .recv_timeout(Duration::from_secs(3))
        .expect("poller stop and join exceeded real-time bound");
    worker.join().unwrap();
}
#[test]
fn poller_start_stable_change_stop_and_join_have_real_time_bounds() {
    let directory = Directory::new();
    let (messages, inbox) = mpsc::channel();
    let polling = Polling::start(directory.runner(), messages).unwrap();
    let tab = super::super::work_tabs::TabId::for_test(7);
    polling.send(
        tab,
        Control::Start {
            generation: 1,
            problem: "local:p".into(),
        },
    );
    let (owner, ready) = inbox.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(owner, Some(tab));
    assert!(matches!(ready, Msg::Watch(Notice::Ready { generation: 1, files, .. }) if files >= 6));
    fs::write(
        directory.0.join("problems").join("p").join("solution.py"),
        "print(123456)\n",
    )
    .unwrap();
    let (_, changed) = inbox.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        changed,
        Msg::Watch(Notice::Changed { generation: 1, .. })
    ));
    polling.send(tab, Control::Stop);
    // An immediate subsequent start must baseline afresh and remain joined on quit.
    polling.send(
        tab,
        Control::Start {
            generation: 2,
            problem: "local:p".into(),
        },
    );
    assert!(matches!(
        inbox.recv_timeout(Duration::from_secs(5)).unwrap().1,
        Msg::Watch(Notice::Ready { generation: 2, .. })
    ));
    let start = Instant::now();
    bounded_drop(polling);
    assert!(start.elapsed() < Duration::from_secs(3));
    let (messages, _inbox) = mpsc::channel();
    bounded_drop(Polling::start(directory.runner(), messages).unwrap());
}
#[test]
fn poller_reports_load_errors_and_can_be_joined() {
    let directory = Directory::new();
    let (messages, inbox) = mpsc::channel();
    let polling = Polling::start(directory.runner(), messages).unwrap();
    let tab = super::super::work_tabs::TabId::for_test(7);
    polling.send(
        tab,
        Control::Start {
            generation: 4,
            problem: "local:missing".into(),
        },
    );
    assert!(matches!(
        inbox.recv_timeout(Duration::from_secs(5)).unwrap().1,
        Msg::Watch(Notice::Failed { generation: 4, .. })
    ));
    bounded_drop(polling);
}
