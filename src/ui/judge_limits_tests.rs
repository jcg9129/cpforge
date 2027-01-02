use super::{
    documents as doc,
    state::{Screen, State},
    view,
};
use crate::{
    config::{
        self,
        judge_limits::{Mode, Policy},
    },
    judge_limits::OverJudge,
};
use ratatui::{Terminal, backend::TestBackend};

fn policy() -> Policy {
    let mut policy = Policy::compose(
        &config::compose(&[], config::Platform::host()),
        "python",
        None,
    );
    policy.time_ms = Some(1000);
    policy.memory_bytes = Some(256 << 20);
    policy
}
fn state(screen: Screen) -> State {
    let mut state = State::new(false);
    state.ascii = true;
    state.problems = vec![doc::Problem {
        id: "local:p".into(),
        name: "p".into(),
        site: "local".into(),
        judge: Some(policy()),
        ..doc::Problem::default()
    }];
    state.problem = Some("local:p".into());
    state.screen = screen;
    let value = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/batch_scored_report.json"
    ))
    .unwrap();
    let mut report = doc::Report::parse(&value).unwrap();
    report.judge = Some(policy());
    report.tests[0].run.wall_us = Some(12_000);
    report.tests[0].run.limit_us = Some(10_000_000);
    report.tests[0].run.memory = "3250586 bytes (root, final)".into();
    state.reports.insert("local:p".into(), Box::new(report));
    state
}
fn draw(state: &mut State, width: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
    terminal.draw(|frame| view::view(state, frame)).unwrap();
    super::test_support::buffer_text(terminal.backend().buffer())
}
#[test]
fn judge_header_preview_list_column_and_narrow_layout() {
    let mut state = state(Screen::Problem);
    let text = draw(&mut state, 180);
    assert!(
        text.lines()
            .next()
            .unwrap()
            .contains("Judge: 1 s | 256 MiB"),
        "{text}"
    );
    state.screen = Screen::Workspace;
    state.selected = 1;
    let wide = draw(&mut state, 200);
    assert!(
        wide.lines()
            .filter(|line| line.contains("Judge: 1 s | 256 MiB"))
            .count()
            >= 2,
        "{wide}"
    );
    let narrow = draw(&mut state, 80);
    assert!(!narrow.contains("Judge:"), "{narrow}");
    state.mouse.preview = true;
    assert!(draw(&mut state, 80).contains("Judge: 1 s | 256 MiB"));
    state.problems[0].judge = None;
    assert!(draw(&mut state, 80).contains("Judge limits: not published"));
}
#[test]
fn judge_detail_distinguishes_local_deadline_and_marks_advisory_exceedances() {
    let mut state = state(Screen::Problem);
    let text = draw(&mut state, 200);
    assert!(text.contains("time 12 ms (local stop 10 s)"), "{text}");
    assert!(text.contains("memory 3.1 MiB (judge 256 MiB)"), "{text}");
    let report = state.reports.get_mut("local:p").unwrap();
    report.deadline_source = "judge".into();
    report.tests[0].run.limit_us = Some(1_000_000);
    report.judge.as_mut().unwrap().time.mode = Mode::Enforce;
    report.tests[0].over_judge = vec![OverJudge {
        kind: "time".into(),
        measured: "1420000".into(),
        limit: "1000000".into(),
        basis: "cpu".into(),
    }];
    let text = draw(&mut state, 200);
    assert!(text.contains("time 12 ms (judge limit 1 s)"), "{text}");
    assert!(text.contains("! "), "{text}");
    assert!(text.contains("CPU, over the judge's 1 s limit"), "{text}");
    state.reports.get_mut("local:p").unwrap().tests[0]
        .run
        .memory = "unavailable".into();
    assert!(draw(&mut state, 200).contains("memory not measured"));
}
