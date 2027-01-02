use std::ffi::OsString;

use ratatui::{Terminal, backend::TestBackend, style::Color};
use serde_json::{Value, json};

use super::*;
use crate::ui::state::{self, Msg};

const ID: &str = "f-0123456789abcdef0123456789abcdef-0-0";
const REPORT_FAILURE: &str = "f-0123456789abcdef0123456789abcdef-1-0";
fn fixture(bytes: &[u8]) -> Value {
    crate::report::wire::read::read_json(bytes).unwrap()
}
fn documents() -> Value {
    fixture(include_bytes!(
        "../report/wire/fixtures/stress_failures_documents.json"
    ))
}
fn listing() -> Listing {
    io::listing(&serde_json::to_vec(&documents()[1]).unwrap()).unwrap()
}
fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
    state::update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}
fn list_generation(effects: &[Effect]) -> u64 {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Stress(work) => match work.as_ref() {
                Work::List { generation, .. } => Some(*generation),
                _ => None,
            },
            _ => None,
        })
        .unwrap()
}
fn header(live: &mut Live) {
    live.line(br#"{"schema":1,"document":"event_stream","platform":"unix","command":"stress","cpf_version":"0.1.1","output":false}"#).unwrap();
}
fn report() -> Value {
    // Existing frozen report and stress-member vectors, combined as a stress job.
    let mut report = fixture(include_bytes!("../report/wire/fixtures/passing.json"));
    report["command"] = "stress".into();
    report["job"]["kind"] = "stress".into();
    report["executions"] = json!([]);
    report["tests"] = json!([]);
    report["fact"] = Value::Null;
    report["result"]["verdict"] = "passed".into();
    report["result"]["primary_verdict"] = "passed".into();
    report["result"]["counts"]["primary"]["planned"] = 0.into();
    report["result"]["counts"]["primary"]["started"] = 0.into();
    report["result"]["counts"]["tests"] = 0.into();
    report["result"]["counts"]["by_verdict"]["passed"] = 0.into();
    report["result"]["counts"]["by_class"]["exited_zero"] = 0.into();
    report["stress"] = fixture(include_bytes!(
        "../report/wire/fixtures/stress_vectors.json"
    ))[0]
        .clone();
    report
}
fn shrink_fixture() -> Value {
    let mut shrink =
        fixture(include_bytes!("../report/wire/fixtures/shrink_events.json"))[5]["shrink"].clone();
    shrink["attempts"] = 3.into();
    shrink["budget"]["attempts"] = 3.into();
    shrink["budget"]["extra_seeds"] = 0.into();
    shrink["from"] = json!({"seed":"7","size":"100","bytes":"100"});
    shrink["to"] = json!({"seed":"7","size":"4","bytes":"40"});
    shrink["elapsed_us"] = "1000".into();
    shrink["best_attempt"] = 2.into();
    shrink["original"] = REPORT_FAILURE.into();
    shrink["saved"] = format!("{REPORT_FAILURE}-s").into();
    shrink["publication"]["path"] = format!("problems/a/stress/failures/{REPORT_FAILURE}-s").into();
    shrink
}
fn summaries() -> Vec<Value> {
    // min=3/max=100: 3 passes, 6 matches, then refinement 4 matches.
    [
        (0, "3", "30", false),
        (1, "6", "60", true),
        (2, "4", "40", true),
    ]
    .into_iter()
    .map(|(attempt, size, bytes, predicate)| {
        let runs: Vec<_> = ["generator", "brute", "candidate"]
            .into_iter()
            .map(|role| {
                json!({
                    "role":role, "class":"exited_zero", "record":null
                })
            })
            .collect();
        json!({
            "schema":1, "attempt":attempt, "seed":"7", "size":size,
            "seeds":{"generator":"7","interactor":null,"solution":null},
            "class":if predicate {"candidate_failure"} else {"passed"},
            "candidate_verdict":if predicate { Some("wrong_answer") } else { None },
            "predicate":predicate, "input_bytes":bytes, "runs":runs
        })
    })
    .collect()
}
fn shrink_report() -> Value {
    let mut value = report();
    value["result"]["verdict"] = "candidate_failure".into();
    value["result"]["primary_verdict"] = "candidate_failure".into();
    value["result"]["pre_delivery_exit"]["code"] = 1.into();
    value["timing"]["duration_us"] = "10000".into();
    value["stress"] = fixture(include_bytes!(
        "../report/wire/fixtures/stress_vectors.json"
    ))[1]
        .clone();
    value["stress"]["failures"][0]["id"] = REPORT_FAILURE.into();
    value["stress"]["failures"][0]["saved"]["path"] =
        format!("problems/a/stress/failures/{REPORT_FAILURE}").into();
    value["stress"]["stop"]["reason"] = "failure".into();
    value["stress"]["shrink"] = shrink_fixture();
    value
}
#[test]
fn saved_failure_document_vectors_and_strict_rejections() {
    for v in documents().as_array().unwrap() {
        io::listing(&serde_json::to_vec(v).unwrap()).unwrap();
    }
    let listing = listing();
    assert_eq!(listing.problem, "local:p");
    assert_eq!(listing.dropped, u32::MAX);
    let failure = &listing.failures[0];
    assert_eq!(failure.id.as_deref(), Some(ID));
    assert_eq!(failure.class, "candidate_failure");
    assert_eq!(failure.seed, Some(u64::MAX));
    assert_eq!(failure.created, "2026-11-23T10:15:00.000Z");
    assert_eq!(failure.binaries, "all");
    assert_eq!(listing.failures[1].state, "malformed");
    assert!(failure.size.is_none()); // Not supplied by the listing document.
    for (key, bad) in [
        ("seed", json!(7)),
        ("class", json!("passed")),
        ("state", json!("future")),
        ("id", json!("../../input")),
    ] {
        let mut value = documents()[1].clone();
        value["entries"][0][key] = bad;
        assert!(io::listing(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    assert!(io::listing(br#"{"schema":1,"schema":1}"#).is_err());
    let refused = json!({"schema":1,"document":"error","platform":"windows","command":"stress","class":"workspace","exit":8,"error":{"kind":"no_selection","message":"Select a problem","path":null},"diagnostics":[],"diagnostics_dropped":0});
    assert!(
        io::listing(&serde_json::to_vec(&refused).unwrap())
            .unwrap_err()
            .contains("Select a problem")
    );
}
#[test]
fn clap_defaults_argv_and_search_validation() {
    let mut form = Form::default();
    let request = form.request("local:p".into()).unwrap();
    assert_eq!(request.args, ["stress", "--events"].map(OsString::from));
    form.values = ["50", "2s", "19", "false", "true", "3", "500ms"]
        .map(str::to_owned)
        .into();
    assert_eq!(
        form.request("local:p".into()).unwrap().args,
        [
            "stress",
            "--events",
            "--iterations",
            "50",
            "--time",
            "2s",
            "--seed",
            "19",
            "--shrink",
            "--shrink-attempts",
            "3",
            "--shrink-time",
            "500ms"
        ]
        .map(OsString::from)
    );
    form.values[0] = "0".into();
    assert!(form.request("local:p".into()).is_err());
    form.values[0] = "50".into();
    form.values[3] = "true".into();
    assert!(form.request("local:p".into()).is_err());
    for (binaries, flag) in [(false, "--replay"), (true, "--replay-binaries")] {
        let request = replay("local:p".into(), ID.into(), binaries);
        assert_eq!(request.problem.as_deref(), Some("local:p"));
        assert_eq!(
            request.args,
            ["stress", "--events", flag, ID].map(OsString::from)
        );
        let mut args = vec![OsString::from("cpf")];
        args.extend(request.args);
        crate::cli::Cli::try_parse_from(args).unwrap();
    }
    assert_eq!(
        promote("local:p".into(), ID.into()).args,
        ["test", "add", "--from-stress", ID].map(OsString::from)
    );
}
#[test]
fn recorded_iterations_count_observations_without_inventing_budgets() {
    let mut live = Live::default();
    header(&mut live);
    let events = fixture(include_bytes!(
        "../report/wire/fixtures/iteration_events.json"
    ));
    let mut saved = None;
    for event in events.as_array().unwrap() {
        saved = live
            .line(&serde_json::to_vec(event).unwrap())
            .unwrap()
            .or(saved);
    }
    assert_eq!(live.retired, 2);
    assert_eq!(live.iteration, Some(u64::MAX));
    assert_eq!(live.classes["candidate_failure"], 1);
    assert_eq!(
        saved.as_deref(),
        Some("f-0123456789abcdef0123456789abcdef-1-10004")
    );
    assert!(live.budget.is_none());
    assert!(live.reader.cut());
    live.apply_report(&report()).unwrap();
    assert_eq!(live.budget, Some((1, 1_000_000)));
    assert_eq!(live.classes["passed"], 1);
    assert!(!live.classes.contains_key("candidate_failure"));
}
#[test]
fn rates_keep_sixty_seconds_including_idle_buckets() {
    let mut live = Live::default();
    live.sample(0, true);
    live.sample(0, true);
    live.sample(2, true);
    assert_eq!(
        live.rates
            .iter()
            .map(|(_, count)| *count)
            .collect::<Vec<_>>(),
        [2, 0, 1]
    );
    live.sample(70, false);
    assert_eq!(live.rates.len(), 60);
    assert!(live.rates.iter().all(|(_, count)| *count == 0));
    assert_eq!(live.rates.front().unwrap().0, 11);
}
#[test]
fn drops_cut_recovery_and_windows_refusal_follow_the_shared_reader() {
    let mut live = Live::default();
    header(&mut live);
    live.line(br#"{"event":"iteration_finished","seq":"2","iteration":"0","class":"passed","role":"none","reason":"passed","saved":null}"#).unwrap();
    assert_eq!(live.reader.gaps, 2);
    let finish = json!({"event":"job_finished","seq":"3","job":"20260101000000000-0123456789abcdef","verdict":"passed","report":null,"dropped":"2"});
    live.line(&serde_json::to_vec(&finish).unwrap()).unwrap();
    let final_event = json!({"event":"report","report":report()});
    live.line(&serde_json::to_vec(&final_event).unwrap())
        .unwrap();
    assert!(!live.reader.cut());
    assert_eq!(live.reader.dropped, 2);
    assert_eq!(live.retired, 1);
    assert!(live.line(&serde_json::to_vec(&finish).unwrap()).is_err());
    let mut refused = fixture(include_bytes!("../report/wire/fixtures/refusal.json"));
    refused["platform"] = "windows".into();
    refused["command"] = "stress".into();
    refused["refusal"]["class"] = "infrastructure".into();
    refused["refusal"]["error"]["message"] = "Job commands are unsupported on Windows".into();
    refused["result"]["pre_delivery_exit"]["code"] = 10.into();
    let mut live = Live::default();
    header(&mut live);
    live.line(&serde_json::to_vec(&json!({"event":"report","report":refused})).unwrap())
        .unwrap();
    assert!(live.verdict.contains("unsupported on Windows"));
    assert!(!live.reader.cut());
    let mut state = State::new(false);
    state.problem = Some("local:a".into());
    open(&mut state);
    start(&mut state, replay("local:a".into(), ID.into(), false));
    state.stress.live.job = "20260101000000000-0123456789abcdef".into();
    let effects = runner(
        &mut state,
        RunnerEvent::Exited {
            code: Some(11),
            stderr: VecDeque::new(),
        },
    );
    assert!(!state.active);
    assert!(!state.stress.running);
    assert!(state.note.contains("Lost the live output"));
    assert!(
        effects.iter().any(
            |e| matches!(e, Effect::Stress(work) if matches!(work.as_ref(), Work::Final { .. }))
        )
    );
}
#[test]
fn shrink_events_and_report_extract_only_improving_steps() {
    let mut live = Live::default();
    header(&mut live);
    for event in fixture(include_bytes!("../report/wire/fixtures/shrink_events.json"))
        .as_array()
        .unwrap()
    {
        live.line(&serde_json::to_vec(event).unwrap()).unwrap();
    }
    let shrink = live.shrink.as_ref().unwrap();
    assert_eq!(shrink.attempts, 1000);
    assert_eq!(shrink.steps, [(999, 96)]);
    assert_eq!(live.retired, 0);
    assert!(live.classes.is_empty());
    live.apply_report(&shrink_report()).unwrap();
    let shrink = live.shrink.as_mut().unwrap();
    shrink.extract(100, &summaries()).unwrap();
    assert_eq!(shrink.steps, [(1, 6), (2, 4)]);
    assert_eq!(shrink.final_size, 4);
    assert_eq!(shrink.stop, "attempts");
    assert!(!shrink.incomplete);
    assert_eq!(
        view::step_points(shrink),
        [
            (0.0, 100.0),
            (1.0, 100.0),
            (1.0, 6.0),
            (2.0, 6.0),
            (2.0, 4.0)
        ]
    );
    shrink.extract(100, &summaries()[..1]).unwrap();
    assert!(shrink.incomplete);
}
#[test]
fn key_dispatch_promotes_without_confirmation_and_refreshes() {
    let mut state = State::new(false);
    state.problem = Some("local:p".into());
    state.screen = Screen::Problem;
    assert!(!press(&mut state, KeyCode::Char('S')).is_empty());
    assert_eq!(state.screen, Screen::Stress);
    state.stress.listing = listing();
    let effects = press(&mut state, KeyCode::Char('p'));
    assert!(state.flows.archive.is_none());
    assert!(state.busy);
    assert!(
        matches!(effects.as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), Work::Promote { id, .. } if id == ID))
    );
    let effects = loaded(
        &mut state,
        Loaded::Promoted {
            problem: "local:p".into(),
            id: ID.into(),
            result: Ok("stress-1".into()),
        },
    );
    assert!(state.note.contains("stress-1"));
    assert!(!state.busy);
    assert!(effects.iter().any(
        |effect| matches!(effect, Effect::LoadReport { problem, .. } if problem == "local:p")
    ));
    let generation = list_generation(&effects);
    loaded(
        &mut state,
        Loaded::List {
            problem: "local:p".into(),
            generation,
            result: Ok(listing()),
        },
    );
    assert_eq!(
        state.stress.listing.failures[0].promoted.as_deref(),
        Some("stress-1")
    );
    press(&mut state, KeyCode::Char('o'));
    assert_eq!(state.stress.detail_pending.as_deref(), Some(ID));
    press(&mut state, KeyCode::Esc);
    assert_eq!(state.screen, Screen::Problem);
    press(&mut state, KeyCode::Char('S'));
    state.stress.listing.failures[0].binaries = "partial".into();
    assert!(press(&mut state, KeyCode::Char('b')).is_empty());
    assert!(!state.active);
    press(&mut state, KeyCode::Enter);
    assert!(state.active);
    assert!(matches!(
        press(&mut state, KeyCode::Char('x')).as_slice(),
        [Effect::Cancel]
    ));
    assert!(state.note.starts_with("Cancellation requested"));
}
#[test]
fn minimized_input_tracks_selection_and_retained_unpublished_best() {
    let mut state = State::new(false);
    state.problem = Some("local:p".into());
    open(&mut state);
    state.stress.listing = listing();
    let mut shrink = Shrink::report(&shrink_fixture()).unwrap();
    shrink.original = ID.into();
    let best = format!("{ID}-s");
    shrink.saved = Some(best.clone());
    state.stress.live.shrink = Some(shrink);
    let effects = press(&mut state, KeyCode::Char('o'));
    assert!(
        matches!(effects.as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), Work::Input { id, .. } if id == &best))
    );
    state.stress.listing.failures.push(Failure {
        id: Some(REPORT_FAILURE.into()),
        ..Failure::default()
    });
    state.stress.selected = 2;
    let effects = press(&mut state, KeyCode::Char('o'));
    assert!(
        matches!(effects.as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), Work::Input { id, .. } if id == REPORT_FAILURE))
    );
    state.stress.selected = 0;
    state.stress.live.shrink.as_mut().unwrap().saved = None;
    let effects = press(&mut state, KeyCode::Char('o'));
    assert!(
        matches!(effects.as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), Work::ShrinkInput { id, .. } if id == ID))
    );
    press(&mut state, KeyCode::Esc);
    assert!(state.stress.detail_pending.is_none());
}
#[test]
fn saves_during_a_list_load_queue_a_fresh_snapshot() {
    let mut state = State::new(false);
    state.problem = Some("local:p".into());
    let generation = list_generation(&open(&mut state));
    start(&mut state, replay("local:p".into(), ID.into(), false));
    header(&mut state.stress.live);
    let event = json!({"event":"iteration_finished", "seq":"0", "iteration":"0", "class":"candidate_failure", "role":"candidate", "reason":"wrong_answer", "saved":ID});
    let effects = runner(
        &mut state,
        RunnerEvent::Line(serde_json::to_vec(&event).unwrap()),
    );
    assert!(effects.is_empty());
    assert!(state.stress.list_again);
    let effects = loaded(
        &mut state,
        Loaded::List {
            problem: "local:p".into(),
            generation,
            result: Ok(listing()),
        },
    );
    assert!(!state.stress.list_again);
    assert!(
        matches!(effects.as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), Work::List { .. }))
    );
    assert!(list_generation(&effects) > generation);
}
#[test]
fn exit_listing_responses_keep_the_newest_snapshot_in_either_order() {
    for newest_first in [false, true] {
        let mut state = State::new(false);
        state.problem = Some("local:p".into());
        let older = list_generation(&open(&mut state));
        start(&mut state, replay("local:p".into(), ID.into(), false));
        let effects = state::update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(0),
                stderr: VecDeque::new(),
            }),
        );
        let newer = list_generation(&effects);
        assert!(newer > older);
        let mut responses = [
            (
                older,
                Ok(Listing {
                    problem: "local:p".into(),
                    ..Listing::default()
                }),
            ),
            (newer, Ok(listing())),
        ];
        if newest_first {
            responses.reverse();
        }
        let mut newest_received = false;
        for (generation, result) in responses {
            let effects = state::update(
                &mut state,
                Msg::DocumentLoaded(Box::new(state::Loaded::Stress(Box::new(Loaded::List {
                    problem: "local:p".into(),
                    generation,
                    result,
                })))),
            );
            assert!(effects.is_empty());
            newest_received |= generation == newer;
            assert_eq!(state.stress.loading, !newest_received);
            assert_eq!(state.stress.listing.failures.is_empty(), !newest_received);
        }
        assert_eq!(state.stress.listing.failures[0].id.as_deref(), Some(ID));
        state.note = "Current status".into();
        let effects = state::update(
            &mut state,
            Msg::DocumentLoaded(Box::new(state::Loaded::Stress(Box::new(Loaded::List {
                problem: "local:p".into(),
                generation: older,
                result: Err("stale error".into()),
            })))),
        );
        assert!(effects.is_empty());
        assert_eq!(state.note, "Current status");
        assert_eq!(state.stress.listing.failures[0].id.as_deref(), Some(ID));
    }
}
#[test]
fn reopening_a_problem_does_not_reuse_listing_generations() {
    let mut state = State::new(false);
    state.problem = Some("local:p".into());
    let older = list_generation(&open(&mut state));
    state.problem = Some("local:other".into());
    let other = list_generation(&open(&mut state));
    state.problem = Some("local:p".into());
    let newer = list_generation(&open(&mut state));
    assert!(other > older);
    assert!(newer > other);
    let effects = state::update(
        &mut state,
        Msg::DocumentLoaded(Box::new(state::Loaded::Stress(Box::new(Loaded::List {
            problem: "local:p".into(),
            generation: older,
            result: Ok(listing()),
        })))),
    );
    assert!(effects.is_empty());
    assert!(state.stress.loading);
    assert!(state.stress.listing.failures.is_empty());
}
#[test]
fn mismatched_drops_and_nonzero_empty_stream_stay_inline() {
    let mut live = Live::default();
    header(&mut live);
    live.line(br#"{"event":"job_finished","seq":"1","job":"20260101000000000-0123456789abcdef","verdict":"passed","report":null,"dropped":"0"}"#).unwrap();
    let final_event = json!({"event":"report","report":report()});
    assert!(
        live.line(&serde_json::to_vec(&final_event).unwrap())
            .unwrap_err()
            .contains("gap/drop")
    );
    assert!(live.reader.cut());
    let mut state = State::new(false);
    runner(
        &mut state,
        RunnerEvent::Error("cut stream: unterminated line".into()),
    );
    assert!(state.note.contains("unterminated"));
    runner(
        &mut state,
        RunnerEvent::Exited {
            code: Some(10),
            stderr: VecDeque::from(["unsupported platform".into()]),
        },
    );
    assert!(state.note.contains("10"));
    assert!(state.note.contains("unsupported platform"));
}
#[test]
fn stress_list_live_shrink_form_and_input_fit_both_sizes_and_no_color() {
    for (width, height) in [(80, 24), (100, 30), (160, 48)] {
        for no_color in [false, true] {
            for mode in 0..5 {
                let mut state = State::new(no_color);
                state.problem = Some("local:p".into());
                open(&mut state);
                state.stress.listing = listing();
                state.stress.listing.dropped = 0;
                state.stress.loading = false;
                match mode {
                    1 => {
                        state.stress.live.started = Some(Instant::now());
                        state.stress.live.retired = 7;
                        state.stress.live.sample(0, true);
                    }
                    2 => {
                        state.stress.live.shrink = Some(Shrink::report(&shrink_fixture()).unwrap());
                        state
                            .stress
                            .live
                            .shrink
                            .as_mut()
                            .unwrap()
                            .extract(100, &summaries())
                            .unwrap();
                    }
                    3 => state.stress.form = Some(Form::default()),
                    4 => {
                        state.stress.detail = Some((
                            ID.into(),
                            Box::new(Input {
                                input: crate::ui::details::Capture::bytes(b"a\x1b\xff\n", 3),
                                answer: crate::ui::details::Capture::bytes(b"yes\n", 0),
                            }),
                        ))
                    }
                    _ => {}
                }
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| crate::ui::view::view(&mut state, frame))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                assert_eq!(
                    buffer.content.len(),
                    usize::from(width) * usize::from(height)
                );
                let text = buffer
                    .content
                    .chunks(usize::from(width))
                    .map(crate::ui::test_support::row_text)
                    .collect::<Vec<_>>()
                    .join("\n");
                let expected = match mode {
                    1 => "iterations/s",
                    2 => "accepted steps",
                    3 => "New stress search",
                    4 => r"a\x1B\xFF",
                    _ => "Saved failures",
                };
                assert!(
                    text.contains(expected),
                    "{width}x{height} mode {mode}: {text}"
                );
                assert!(!text.contains('\x1b'));
                for token in [
                    "candidate_failure",
                    "schedule_exhausted",
                    "Some(",
                    "None",
                    "Exited {",
                ] {
                    assert!(!text.contains(token), "{text}");
                }
                if no_color {
                    assert!(
                        buffer
                            .content
                            .iter()
                            .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
                    );
                }
            }
        }
    }
}
#[test]
fn stress_panes_fit_the_widest_terminal() {
    let model = Model::default();
    let width = u16::MAX;
    let mut terminal = Terminal::new(TestBackend::new(width, 3)).unwrap();
    terminal
        .draw(|frame| {
            view::render(
                &model,
                frame,
                ratatui::layout::Rect::new(0, 0, width, 3),
                crate::ui::theme::Theme::new(false),
                &Default::default(),
            );
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    // The right pane starts on the left pane's edge; the borders merge.
    assert_eq!(buffer.content[26_213].symbol(), "┬");
    assert_eq!(buffer.content[usize::from(width) - 1].symbol(), "┐");
}

#[test]
fn promotion_reads_the_printed_test_id_and_reports_failures() {
    use crate::ui::runner::Captured;
    let captured = |code, stdout: &str, stderr: &str| Captured {
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
        code,
        ..Captured::default()
    };
    assert_eq!(
        super::io::promoted(captured(Some(0), "stress-1\n", "")).unwrap(),
        "stress-1"
    );
    assert!(super::io::promoted(captured(Some(0), "", "")).is_err());
    assert!(super::io::promoted(captured(Some(0), "a\nb\n", "")).is_err());
    assert!(super::io::promoted(captured(Some(0), "not an id!\n", "")).is_err());
    let refused =
        super::io::promoted(captured(Some(8), "", "cpf: error: \x1b[31mbad\n")).unwrap_err();
    assert!(refused.starts_with("exit 8: cpf: error:"));
    assert!(!refused.contains('\x1b'));
}

#[test]
fn search_form_keeps_text_and_legacy_global_shortcuts() {
    let mut state = State::new(true);
    state.screen = Screen::Stress;
    press(&mut state, KeyCode::Char('n'));
    for c in "j/".chars() {
        press(&mut state, KeyCode::Char(c));
    }
    let form = state.stress.form.as_ref().unwrap();
    assert!(form.values[form.selected].ends_with("j/"));
    press(&mut state, KeyCode::Char('q'));
    assert!(state.quit);
}

#[test]
fn final_stress_report_shows_judge_warnings_without_changing_verdict() {
    let mut report = report();
    report["stress"]["over_judge_runs"] = "2".into();
    report["stress"]["over_judge_dropped"] = "1".into();
    report["stress"]["over_judge"] = json!([{
        "iteration":"0", "role":"candidate", "over_judge":[{
            "kind":"time", "measured":"1420000", "limit":"1000000", "basis":"cpu"
        }]
    }]);
    let mut model = Model::default();
    model.live.apply_report(&report).unwrap();
    assert_eq!(model.live.verdict, "passed");
    assert_eq!(model.live.judge_warnings.len(), 3);
    let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
    terminal
        .draw(|frame| {
            render(
                &model,
                frame,
                frame.area(),
                crate::ui::theme::Theme::new(false),
                &crate::ui::mouse::Hits::default(),
            )
        })
        .unwrap();
    let text = crate::ui::test_support::buffer_text(terminal.backend().buffer());
    assert!(text.contains("2 over judge limits"), "{text}");
    assert!(text.contains("CPU, over the judge's 1 s limit"), "{text}");
    assert!(
        text.contains("1 further judge warning runs omitted"),
        "{text}"
    );
}

#[test]
fn selected_failure_debugger_loads_its_input_and_suspends() {
    let mut state = State::new(true);
    state.screen = Screen::Stress;
    state.stress.problem = "local:a".into();
    state.stress.listing.failures.push(Failure {
        id: Some("selected-failure".into()),
        ..Failure::default()
    });
    let effects = apply(&mut state, Action::DebuggerFailure).unwrap();
    assert!(
        matches!(effects.as_slice(), [Effect::Stress(work)] if matches!(work.as_ref(), Work::Debug { id, problem } if id == "selected-failure" && problem == "local:a"))
    );
    let request = Request {
        problem: Some("local:a".into()),
        args: vec!["debug".into(), "--input".into(), "/selected/input".into()],
    };
    let effects = loaded(
        &mut state,
        Loaded::Debug {
            problem: "local:a".into(),
            result: Ok(request),
        },
    );
    assert!(
        matches!(effects.as_slice(), [Effect::Suspend(super::super::runner::Foreground::Debugger(request))] if request.args == ["debug", "--input", "/selected/input"].map(std::ffi::OsString::from))
    );
}
