use super::*;
use crate::ui::{
    documents::Report,
    runner::RunnerEvent,
    state::{self, Effect, Loaded, Msg, Screen, State},
    transcript_state, view,
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    style::{Color, Modifier},
    text::Line,
};

// Preserve the oracle's exact ordered bytes (including the event hash), rather
// than reserializing JSON maps into a different member order.
fn fixture() -> (Vec<u8>, Vec<u8>, [Vec<u8>; 2]) {
    let source = include_str!("../report/wire/fixtures/transcript_vectors.json");
    let (events, meta) = source
        .strip_prefix("{\"events\":[")
        .unwrap()
        .split_once("],\"meta\":")
        .unwrap();
    let events = format!("{}\n", events.replace("},{", "}\n{"));
    (
        meta.trim_end()
            .strip_suffix('}')
            .unwrap()
            .as_bytes()
            .to_vec(),
        events.into_bytes(),
        [b"abcdef".to_vec(), b"UVWX".to_vec()],
    )
}
fn parsed() -> Data {
    let (meta, events, raw) = fixture();
    Data::parse(&meta, &events, raw, false)
}
fn assert_valid(data: &Data) {
    for row in &data.rows {
        assert!(!matches!(&row.kind, Kind::Error(_)), "{row:?}");
    }
}
fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
    state::update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}
fn source_state() -> State {
    let value = read::read_json(include_bytes!(
        "../report/wire/fixtures/interactive_report.json"
    ))
    .unwrap();
    let mut report = Report::parse(&value).unwrap();
    // Presentation-only model: a retained path does not change a wire fixture.
    report.tests[0].session.as_mut().unwrap().dir = Some("r00001/transcript".into());
    let mut state = State::new(false);
    state.problem = Some(report.problem.clone());
    state
        .reports
        .insert(report.problem.clone(), Box::new(report));
    state.screen = Screen::Problem;
    state
}
fn timeline() -> State {
    load_timeline(source_state())
}
fn load_timeline(mut state: State) -> State {
    assert!(matches!(
        press(&mut state, KeyCode::Char('I')).as_slice(),
        [Effect::LoadTranscript { .. }]
    ));
    let key = state.timeline.key.clone();
    state::update(
        &mut state,
        Msg::DocumentLoaded(Box::new(Loaded::Transcript {
            key,
            data: Box::new(parsed()),
        })),
    );
    state
}
fn playback(outcome: &str) -> Box<Playback> {
    let replay = include_str!("../report/wire/fixtures/playback_vectors.jsonl")
        .lines()
        .map(|line| read::read_json(line.as_bytes()).unwrap())
        .find(|r| r["outcome"] == outcome && r["source"]["kind"] == "job")
        .unwrap();
    Playback::parse(&serde_json::json!({"replay":replay})).unwrap()
}

#[test]
fn ordered_partial_prefix_fixture_keeps_reads_forwards_and_terminal_markers() {
    let data = parsed();
    assert_valid(&data);
    assert_eq!(data.rows.len(), 13);
    assert_eq!(data.chunk(&data.rows[0]), b"abcdef");
    assert_eq!(data.chunk(&data.rows[2]), b"ab");
    assert_eq!(data.chunk(&data.rows[4]), b"c");
    assert_eq!(data.chunk(&data.rows[8]), b"X");
    assert!(matches!(&data.rows[6].kind, Kind::Marker(s) if s == "EOF"));
    assert!(matches!(&data.rows[7].kind, Kind::Marker(s) if s == "I exit 0"));
    assert!(matches!(&data.rows[9].kind, Kind::Marker(s) if s == "close | eof"));
    assert!(matches!(&data.rows[12].kind, Kind::Marker(s) if s == "S terminated (SIGTERM)"));
}

#[test]
fn corrupt_unknown_duplicate_truncated_and_out_of_range_records_stop_inline() {
    let (meta, events, raw) = fixture();
    for replacement in [
        b"{bad json}\n".as_slice(),
        br#"{"seq":"1","at_us":"0","kind":"future","direction":"i_to_s"}
"#,
        br#"{"seq":"1","seq":"1","at_us":"0","kind":"eof","direction":"i_to_s","offset":"0"}
"#,
        br#"{"seq":"1","at_us":"0","kind":"read","direction":"i_to_s","offset":"18446744073709551615","bytes":2}
"#,
        br#"{"seq":"1","at_us":"0","kind":"read","direction":"i_to_s","offset":"0","bytes":5}
"#,
        b"{\"seq\":\"1\"}",
    ] {
        let mut lines = events.split_inclusive(|b| *b == b'\n');
        let mut corrupt = lines.next().unwrap().to_vec();
        corrupt.extend_from_slice(replacement);
        corrupt.extend_from_slice(lines.next().unwrap()); // must never reach this row
        let data = Data::parse(&meta, &corrupt, raw.clone(), false);
        assert_eq!(data.rows.len(), 2, "{data:?}");
        assert!(matches!(data.rows[0].kind, Kind::Read));
        assert!(matches!(data.rows[1].kind, Kind::Error(_)));
    }
    let data = Data::parse(&meta, &events[..events.len() - 1], raw.clone(), false);
    assert!(matches!(data.rows.last().unwrap().kind, Kind::Error(_)));
    let data = Data::parse(&meta, &events, raw, true);
    assert!(data.truncated);
    assert!(matches!(&data.rows.last().unwrap().kind, Kind::Error(s) if s.contains("truncated")));
    let data = Data::parse(b"{\"schema\":99}", &events, [Vec::new(), Vec::new()], false);
    assert_eq!(data.rows.len(), 1);
    assert!(
        matches!(&data.rows[0].kind, Kind::Error(s) if s.contains("unknown transcript format"))
    );
}

// Modified transport fixtures have their counters and hashes resealed, so the
// gap tests exercise valid files rather than unrelated metadata failures.
fn reseal(meta: &[u8], records: &[Value], raw: &[Vec<u8>; 2]) -> (Vec<u8>, Vec<u8>) {
    let mut meta = read::read_json(meta).unwrap();
    let mut events = Vec::new();
    for record in records {
        events.extend(serde_json::to_vec(record).unwrap());
        events.push(b'\n');
    }
    meta["events"] = records.len().to_string().into();
    for (bytes, key) in [
        (&events[..], "events_sha256"),
        (&raw[0][..], "s_sha256"),
        (&raw[1][..], "i_sha256"),
    ] {
        meta[key] = format!("{:x}", Sha256::digest(bytes)).into();
    }
    (serde_json::to_vec(&meta).unwrap(), events)
}

#[test]
fn strict_pause_threshold_and_explicit_gap_markers() {
    let (meta, events, raw) = fixture();
    let mut records: Vec<_> = events
        .split_inclusive(|b| *b == b'\n')
        .map(|line| read::read_json(line).unwrap())
        .collect();
    for (index, record) in records.iter_mut().enumerate() {
        record["at_us"] = (if index == 0 { 100_000 } else { 200_001_u64 })
            .to_string()
            .into();
    }
    let (meta, events) = reseal(&meta, &records, &raw);
    let data = Data::parse(&meta, &events, raw.clone(), false);
    assert_valid(&data);
    assert_eq!(data.rows.len(), 14);
    assert!(matches!(data.rows[0].kind, Kind::Read));
    assert!(matches!(data.rows[1].kind, Kind::Gap(100_001)));

    let mut meta_value = read::read_json(&meta).unwrap();
    meta_value["complete"] = false.into();
    // Stored seq stays consecutive; first/last refer to producer observations.
    records.insert(2, serde_json::json!({"seq":"2","at_us":"200001","kind":"gap","direction":"s_to_i","first":"2","last":"4","records":"3","bytes":"0"}));
    records.insert(3, serde_json::json!({"seq":"3","at_us":"200001","kind":"gap","direction":"i_to_s","first":"5","last":"7","records":"3","bytes":"0"}));
    for (i, record) in records.iter_mut().enumerate() {
        record["seq"] = i.to_string().into();
    }
    let (meta, events) = reseal(&serde_json::to_vec(&meta_value).unwrap(), &records, &raw);
    let data = Data::parse(&meta, &events, raw, false);
    assert_valid(&data);
    assert!(
        data.rows.iter().any(
            |r| matches!(&r.kind, Kind::Marker(s) if s.contains("3 records / 0 bytes dropped"))
        )
    );
}

#[test]
fn metadata_hash_counters_and_terminal_evidence_are_checked() {
    let (meta, events, raw) = fixture();
    for field in ["events", "s_read", "s_forwarded"] {
        let mut value = read::read_json(&meta).unwrap();
        value[field] = "99".into();
        let data = Data::parse(
            &serde_json::to_vec(&value).unwrap(),
            &events,
            raw.clone(),
            false,
        );
        assert!(
            matches!(data.rows.last().unwrap().kind, Kind::Error(_)),
            "{field}"
        );
    }
    let mut altered = raw.clone();
    altered[0][0] = b'z';
    let data = Data::parse(&meta, &events, altered, false);
    assert!(
        matches!(&data.rows.last().unwrap().kind, Kind::Error(s) if s.contains("SHA") || s.contains("sha256"))
    );
    let mut records: Vec<_> = events
        .split_inclusive(|b| *b == b'\n')
        .map(|line| read::read_json(line).unwrap())
        .collect();
    records.pop();
    let (meta, events) = reseal(&meta, &records, &raw);
    let data = Data::parse(&meta, &events, raw, false);
    assert!(matches!(&data.rows.last().unwrap().kind, Kind::Error(s) if s.contains("incomplete")));
}

struct Directory(std::path::PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::current_dir()
            .unwrap()
            .join(format!(".ui-transcript-{}-{index}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn retained_files_load_from_interactor_run_and_reads_obey_total_budget() {
    let root = Directory::new();
    std::fs::write(root.0.join("cpforge.toml"), b"").unwrap();
    let job = "20260101000000000-0123456789abcdef";
    let base = root.0.join(".cpforge").join("runs").join(job);
    let directory = base.join("r00001").join("transcript");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::create_dir(base.join("inputs")).unwrap();
    std::fs::write(base.join("inputs").join("a.in"), b"input\n").unwrap();
    std::fs::write(base.join("inputs").join("a.ans"), b"answer\n").unwrap();
    let (meta, events, raw) = fixture();
    for (name, bytes) in [
        ("meta.json", &meta),
        ("events.jsonl", &events),
        ("s_to_i.bin", &raw[0]),
        ("i_to_s.bin", &raw[1]),
    ] {
        std::fs::write(directory.join(name), bytes).unwrap();
    }
    let session = Session {
        persistent: false,
        dir: Some("r00001/transcript".into()),
        status: "complete".into(),
        header: String::new(),
        counts: String::new(),
    };
    let data = Data::load(&root.0, job, &session);
    assert_valid(&data);
    assert_eq!(data.rows.len(), 13);
    std::fs::remove_file(directory.join("i_to_s.bin")).unwrap();
    assert!(matches!(
        Data::load(&root.0, job, &session).rows[0].kind,
        Kind::Error(_)
    ));
    let invalid = Session {
        dir: Some("../outside".into()),
        ..session
    };
    assert!(
        matches!(&Data::load(&root.0, job, &invalid).rows[0].kind, Kind::Error(s) if s.contains("invalid transcript path"))
    );

    let large = root.0.join("large");
    std::fs::File::create(&large)
        .unwrap()
        .set_len((TOTAL_CAP * 2) as u64)
        .unwrap();
    let mut budget = TOTAL_CAP;
    let (first, cut) = bounded_file(&large, FILE_CAP, &mut budget).unwrap();
    assert!(cut);
    assert_eq!(first.len(), FILE_CAP);
    let (second, cut) = bounded_file(&large, TOTAL_CAP, &mut budget).unwrap();
    assert!(cut);
    assert_eq!(first.len() + second.len(), TOTAL_CAP);
    assert_eq!(budget, 0);
    let (empty, cut) = bounded_file(&large, FILE_CAP, &mut budget).unwrap();
    assert!(cut && empty.is_empty());
}

#[test]
fn navigation_direction_filter_stale_delivery_and_divergence_mapping() {
    let mut state = timeline();
    state
        .timeline
        .accept("stale".into(), Box::new(Data::error("stale data".into())));
    assert_valid(state.timeline.data.as_ref().unwrap());
    press(&mut state, KeyCode::Char('f'));
    assert_eq!(state.timeline.filter, 1);
    assert_eq!(state.timeline.visible(), [0, 2, 4, 7, 10, 11, 12]);
    press(&mut state, KeyCode::Char('G'));
    assert_eq!(state.timeline.selected, 12);
    press(&mut state, KeyCode::Char('N'));
    assert_eq!(state.timeline.selected, 11);
    press(&mut state, KeyCode::Char('g'));
    press(&mut state, KeyCode::Char('n'));
    assert_eq!(state.timeline.selected, 7);
    press(&mut state, KeyCode::Char('f'));
    assert_eq!(state.timeline.visible(), [1, 3, 5, 6, 7, 8, 9, 12]);
    for (outcome, expected) in [("diverged", 0), ("premature_eof", 0), ("extra_output", 10)] {
        state.timeline.playback = Some(playback(outcome));
        press(&mut state, KeyCode::Char('D'));
        assert_eq!(state.timeline.selected, expected);
        assert_eq!(state.timeline.filter, 0);
    }
    state.timeline.playback = Some(playback("stalled"));
    press(&mut state, KeyCode::Char('D'));
    assert!(state.note.contains("No divergence offset"));
    state.timeline.playback = Some(playback("diverged"));
    state.timeline.playback.as_mut().unwrap().offset = Some(u64::MAX);
    assert_eq!(state.timeline.divergence(), None);
    press(&mut state, KeyCode::Esc);
    assert_eq!(state.screen, Screen::Problem);
}

#[test]
fn playback_modes_use_live_screen_and_explicit_argv() {
    for (mode, modifier) in [
        ('P', None),
        ('B', Some("--replay-binaries")),
        ('E', Some("--eager")),
    ] {
        let mut state = timeline();
        let selector = format!("{}/a", state.timeline.source_job);
        let effects = press(&mut state, KeyCode::Char(mode));
        let [Effect::Start(request)] = effects.as_slice() else {
            panic!("expected playback request: {effects:?}");
        };
        let mut expected = vec!["test", "--events", "--replay-transcript", &selector];
        expected.extend(modifier);
        assert_eq!(
            request.args,
            expected
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(request.problem.as_deref(), Some("local:a"));
        assert!(state.active);
        assert_eq!(state.screen, Screen::Live);
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Transcript);
        assert!(press(&mut state, KeyCode::Char(mode)).is_empty());
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Problem);
        assert!(state.timeline.awaiting_playback);
    }
}

fn send_event(state: &mut State, value: &Value) {
    state::update(
        state,
        Msg::Runner(RunnerEvent::Line(serde_json::to_vec(value).unwrap())),
    );
}
fn start_stream(state: &mut State, job: Option<&str>) {
    let header = read::read_json(include_bytes!("../report/wire/fixtures/header.json")).unwrap();
    send_event(state, &header);
    if let Some(job) = job {
        let mut started =
            read::read_json(include_bytes!("../report/wire/fixtures/job_started.json")).unwrap();
        started["job"] = job.into();
        send_event(state, &started);
    }
}
fn deliver(state: &mut State, report: &Value) {
    start_stream(state, report["job"]["id"].as_str());
    if report["outcome"] != "refused" {
        let mut finished =
            read::read_json(include_bytes!("../report/wire/fixtures/job_finished.json")).unwrap();
        finished["job"] = report["job"]["id"].clone();
        finished["seq"] = "1".into();
        finished["verdict"] = report["result"]["verdict"].clone();
        send_event(state, &finished);
    }
    send_event(
        state,
        &serde_json::json!({"event":"report", "report":report}),
    );
}

fn select_other_problem(state: &mut State) {
    // Presentation-only cache entry for a different selected problem.
    let mut report = state.timeline.saved_report.as_ref().unwrap().clone();
    report.problem = "local:other".into();
    state.problem = Some(report.problem.clone());
    state.reports.insert(report.problem.clone(), report);
    state.screen = Screen::Problem;
}

#[test]
fn switched_problem_recovers_playback_by_job_and_releases_source_reload() {
    let mut state = timeline();
    let source_job = state.timeline.source_job.clone();
    press(&mut state, KeyCode::Char('P'));
    let reports = read::read_json(include_bytes!(
        "../report/wire/fixtures/playback_reports.json"
    ))
    .unwrap();
    let mut report = Box::new(Report::parse(&reports[0]).unwrap());
    report.job = "20260101000000001-0123456789abcdef".into();
    report.playback = Some(playback("diverged"));
    let playback = report.playback.as_mut().unwrap();
    playback.source_job.clone_from(&source_job);
    playback.source_test.clone_from(&state.timeline.source_test);
    playback.offset = Some(3);
    start_stream(&mut state, Some(&report.job));
    select_other_problem(&mut state);
    // An unrelated reload must not control completion or source restoration.
    state.pending.insert("local:other".into());
    let effects = state::update(
        &mut state,
        Msg::Runner(RunnerEvent::Exited {
            code: Some(1),
            stderr: Default::default(),
        }),
    );
    assert!(effects.iter().any(|effect| matches!(
        effect, Effect::LoadReport { problem, job: Some(job) }
            if problem == "local:a" && job == &report.job
    )));
    assert!(state.timeline.awaiting_playback);
    assert!(state.timeline.saved_report.is_some());
    state::update(
        &mut state,
        Msg::DocumentLoaded(Box::new(Loaded::Report {
            problem: "local:a".into(),
            report: Ok(Some(report)),
            notes: String::new(),
        })),
    );
    assert!(!state.timeline.awaiting_playback);
    assert!(state.timeline.saved_report.is_none());
    assert_eq!(state.problem.as_deref(), Some("local:a"));
    assert_eq!(state.report().unwrap().job, source_job);
    assert_eq!(state.screen, Screen::Transcript);
    state.timeline.selected = 12;
    press(&mut state, KeyCode::Char('D'));
    assert_eq!(state.timeline.selected, 0);
    assert!(matches!(
        press(&mut state, KeyCode::Char('P')).as_slice(),
        [Effect::Start(_)]
    ));
}

#[test]
fn cached_refusals_are_ignored_until_the_current_child_refuses() {
    let refusal = read::read_json(include_bytes!("../report/wire/fixtures/refusal.json")).unwrap();
    for selected in ["local:a", "local:other"] {
        let mut state = timeline();
        press(&mut state, KeyCode::Char('B'));
        select_other_problem(&mut state);
        let mut cached = Box::new(Report::parse(&refusal).unwrap());
        cached.summary = "Refused: previous child".into();
        state.reports.insert(selected.into(), cached);
        state.problem = Some(selected.into());
        state::update(&mut state, Msg::Tick);
        assert!(state.timeline.awaiting_playback);
        assert!(state.timeline.message.is_empty());
        deliver(&mut state, &refusal);
        assert!(!state.timeline.awaiting_playback);
        assert_eq!(state.timeline.message, "Refused: invalid configuration");
        assert_eq!(state.problem.as_deref(), Some("local:a"));
        assert_eq!(state.screen, Screen::Transcript);
        state::update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(7),
                stderr: Default::default(),
            }),
        );
        state::update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Report {
                problem: "local:a".into(),
                report: Ok(None),
                notes: String::new(),
            })),
        );
        assert!(matches!(
            press(&mut state, KeyCode::Char('P')).as_slice(),
            [Effect::Start(_)]
        ));
        assert!(!state.live.refusal_seen);
    }
}

#[test]
fn cut_stream_and_cancel_clear_playback_after_unsuccessful_job_reload() {
    let refusal = read::read_json(include_bytes!("../report/wire/fixtures/refusal.json")).unwrap();
    for cancel in [false, true] {
        for recovered in [
            Ok(None),
            Err("report unavailable".into()),
            Ok(Some(Box::new(Report::parse(&refusal).unwrap()))),
            Ok(Some(source_state().reports["local:a"].clone())),
        ] {
            let mut state = timeline();
            let source_job = state.timeline.source_job.clone();
            press(&mut state, KeyCode::Char('P'));
            start_stream(&mut state, Some("20260101000000001-0123456789abcdef"));
            select_other_problem(&mut state);
            if cancel {
                // Switching problems may also queue a detail load.
                assert!(
                    press(&mut state, KeyCode::Char('x'))
                        .iter()
                        .any(|e| matches!(e, Effect::Cancel))
                );
            }
            state::update(
                &mut state,
                Msg::Runner(RunnerEvent::Exited {
                    code: None,
                    stderr: Default::default(),
                }),
            );
            assert!(state.timeline.awaiting_playback);
            assert!(state.timeline.saved_report.is_some());
            state::update(
                &mut state,
                Msg::DocumentLoaded(Box::new(Loaded::Report {
                    problem: "local:a".into(),
                    report: recovered,
                    notes: String::new(),
                })),
            );
            assert!(!state.timeline.awaiting_playback);
            assert!(state.timeline.saved_report.is_none());
            assert!(state.timeline.playback.is_none());
            assert!(!state.timeline.message.starts_with("Refused:"));
            assert_eq!(state.report().unwrap().job, source_job);
            assert_eq!(state.screen, Screen::Transcript);
            assert!(matches!(
                press(&mut state, KeyCode::Char('P')).as_slice(),
                [Effect::Start(_)]
            ));
        }
    }
}

#[test]
fn playback_reports_preserve_source_through_final_and_persisted_reload() {
    let mut state = source_state();
    let report = state.reports.get_mut("local:a").unwrap();
    let mut second = report.tests[0].clone();
    second.id = "b".into();
    report.tests.push(second);
    state.test_selected = 1;
    let mut state = load_timeline(state);
    let source_job = state.timeline.source_job.clone();
    press(&mut state, KeyCode::Char('P'));
    let reports = read::read_json(include_bytes!(
        "../report/wire/fixtures/playback_reports.json"
    ))
    .unwrap();
    let mut wire = reports[0].clone();
    let playback_job = "20260101000000001-0123456789abcdef";
    wire["job"]["id"] = playback_job.into();
    wire["job"]["dir"] = format!(".cpforge/runs/{playback_job}").into();
    wire["replay"]["source"]["job"] = source_job.clone().into();
    wire["replay"]["source"]["test"] = "b".into();
    wire["replay"]["offset"] = "3".into();
    wire["replay"]["outcome"] = "diverged".into();
    wire["replay"]["expected_byte"] = 100.into();
    wire["replay"]["actual_byte"] = 255.into();
    wire["result"]["pre_delivery_exit"]["code"] = 1.into();
    let report = Box::new(Report::parse(&wire).unwrap());
    select_other_problem(&mut state);
    deliver(&mut state, &wire);
    assert!(!state.timeline.awaiting_playback);
    assert_eq!(state.screen, Screen::Transcript);
    assert_eq!(state.report().unwrap().job, source_job);
    assert_eq!(state.report().unwrap().tests.len(), 2);
    assert_eq!(state.timeline.divergence(), Some(0));
    state::update(
        &mut state,
        Msg::Runner(RunnerEvent::Exited {
            code: Some(1),
            stderr: Default::default(),
        }),
    );
    assert!(state.pending.contains("local:a"));
    state::update(
        &mut state,
        Msg::DocumentLoaded(Box::new(Loaded::Report {
            problem: "local:a".into(),
            report: Ok(Some(report)),
            notes: String::new(),
        })),
    );
    assert_eq!(state.report().unwrap().job, source_job);
    press(&mut state, KeyCode::Esc);
    assert_eq!(state.screen, Screen::Problem);
    assert_eq!(state.test_selected, 1);
    assert_eq!(state.report().unwrap().tests[state.test_selected].id, "b");
}

#[test]
fn chunk_pages_cover_every_byte_and_divergence_reveals_a_deep_offset() {
    let mut state = timeline();
    let data = state.timeline.data.as_mut().unwrap();
    data.raw[0] = vec![b'x'; 4096];
    data.rows[0].bytes = 4096;
    press(&mut state, KeyCode::PageDown);
    assert_eq!(state.timeline.chunk_scroll, 3);
    press(&mut state, KeyCode::PageUp);
    assert_eq!(state.timeline.chunk_scroll, 0);
    state.timeline.playback = Some(playback("diverged"));
    state.timeline.playback.as_mut().unwrap().offset = Some(2048);
    press(&mut state, KeyCode::Char('D'));
    assert_eq!(state.timeline.chunk_scroll, 128);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| view::view(&mut state, frame))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(text.contains("00002048"), "{text}");
    state.timeline.chunk_scroll = usize::MAX;
    press(&mut state, KeyCode::PageDown);
    assert_eq!(state.timeline.chunk_scroll, 253);
    press(&mut state, KeyCode::PageUp);
    assert_eq!(state.timeline.chunk_scroll, 250);
}

#[test]
fn all_session_vectors_get_summary_but_batch_tests_have_four_tabs() {
    let vectors = read::read_json(include_bytes!(
        "../report/wire/fixtures/session_vectors.json"
    ))
    .unwrap();
    for session in vectors.as_array().unwrap() {
        let model = Session::parse(
            &serde_json::json!({"session":session}),
            &doc::Run::default(),
            true,
        )
        .unwrap();
        assert!(!model.header.is_empty());
        assert!(!model.status.is_empty());
    }
    let mut state = source_state();
    assert_eq!(transcript_state::tab_count(&state), 5);
    for _ in 0..4 {
        press(&mut state, KeyCode::Char(']'));
    }
    assert_eq!(state.tab, 4);
    let effects = state::update(&mut state, Msg::Tick);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::LoadDetail { tab: 4, .. }))
    );
    assert_eq!(transcript_state::tab_name(&state), "Transcript");
    state.reports.get_mut("local:a").unwrap().tests[0].session = None;
    state::update(&mut state, Msg::Tick);
    assert_eq!(state.tab, 0);
    assert_eq!(transcript_state::tab_count(&state), 4);
}

#[test]
fn failed_writer_path_uses_the_recorded_interactor_execution() {
    let report = read::read_json(include_bytes!(
        "../report/wire/fixtures/interactive_report.json"
    ))
    .unwrap();
    let mut test = report["tests"][0].clone();
    test["session"]["transcript"] =
        serde_json::json!({"kind":"failed","format":2,"error":"disk full","at_offset":"0"});
    let session = Session::from_report(&test, &doc::Run::default(), &report).unwrap();
    assert_eq!(session.dir.as_deref(), Some("r00001/transcript"));
    assert_eq!(session.status, "failed | disk full");
    assert!(
        Session::parse(
            &serde_json::json!({"session":null}),
            &doc::Run::default(),
            true
        )
        .unwrap()
        .dir
        .is_none()
    );
    assert!(
        Session::parse(
            &serde_json::json!({"session":null}),
            &doc::Run::default(),
            false
        )
        .is_none()
    );
}

#[test]
fn child_failure_cancellation_and_refusal_leave_inline_diagnostics() {
    for cancel in [false, true] {
        let mut state = timeline();
        press(&mut state, KeyCode::Char('P'));
        select_other_problem(&mut state);
        if cancel {
            // Switching problems may also queue a detail load.
            assert!(
                press(&mut state, KeyCode::Char('x'))
                    .iter()
                    .any(|e| matches!(e, Effect::Cancel))
            );
        }
        state::update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(10),
                stderr: Default::default(),
            }),
        );
        assert_eq!(state.screen, Screen::Transcript);
        assert!(state.timeline.message.contains("exit 10"));
        assert!(!state.timeline.awaiting_playback);
    }

    let mut state = timeline();
    press(&mut state, KeyCode::Char('B'));
    let refusal = read::read_json(include_bytes!("../report/wire/fixtures/refusal.json")).unwrap();
    deliver(&mut state, &refusal);
    assert!(state.timeline.message.starts_with("Refused:"));
    assert_eq!(state.screen, Screen::Transcript);
    assert!(!state.timeline.awaiting_playback);
}

#[test]
fn timeline_and_summary_fit_both_sizes_with_escaped_bytes_and_monochrome_marks() {
    for (width, height) in [(80, 24), (100, 30), (160, 48)] {
        for no_color in [false, true] {
            let mut state = timeline();
            state.no_color = no_color;
            state.theme = crate::ui::theme::Theme::new(no_color);
            state.timeline.data.as_mut().unwrap().raw[0] = b"a\x1b\xffdef".to_vec();
            state.timeline.playback = Some(playback("diverged"));
            state.timeline.message = state.timeline.playback.as_ref().unwrap().summary.clone();
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            for screen in [Screen::Transcript, Screen::Problem] {
                state.screen = screen;
                if screen == Screen::Problem {
                    state.tab = 4;
                }
                terminal
                    .draw(|frame| view::view(&mut state, frame))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let mut text = String::new();
                for row in buffer.content.chunks(usize::from(width)) {
                    let line: String = crate::ui::test_support::row_text(row);
                    assert!(Line::from(line.as_str()).width() <= usize::from(width));
                    assert!(!line.chars().any(char::is_control));
                    text.push_str(&line);
                    text.push('\n');
                }
                for expected in ["Transcript", "\\x1B\\xFF"] {
                    assert!(text.contains(expected), "missing {expected}: {text}");
                }
                if screen == Screen::Transcript {
                    assert!(text.contains("diverged at byte 3"), "{text}");
                    assert!(text.contains("Full chunk"));
                    assert!(
                        buffer
                            .content
                            .iter()
                            .any(|c| c.style().add_modifier.contains(Modifier::UNDERLINED))
                    );
                } else {
                    assert!(text.contains("I | open transcript timeline"));
                }
                if no_color {
                    assert!(
                        buffer
                            .content
                            .iter()
                            .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
                    );
                }
            }
            state.screen = Screen::Transcript;
            state.help = true;
            terminal
                .draw(|frame| view::view(&mut state, frame))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            for expected in [
                "Play back with retained programs",
                "Jump to report divergence",
                "Next gap or marker",
            ] {
                assert!(text.contains(expected), "{text}");
            }
            state.help = false;
            state.menu = None;
            state.timeline.playback = Some(playback("extra_output"));
            state.timeline.selected = 0;
            terminal
                .draw(|frame| view::view(&mut state, frame))
                .unwrap();
            let cell = &terminal.backend().buffer().content[7 * usize::from(width) + 14];
            assert!(cell.style().add_modifier.contains(Modifier::DIM));

            let mut data = Data::error("broken record\x1b".into());
            data.truncated = true;
            state.timeline.data = Some(Box::new(data));
            terminal
                .draw(|frame| view::view(&mut state, frame))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(
                text.contains("TRUNCATED") && text.contains("ERROR: broken record\\u{1b}"),
                "{text}"
            );
        }
    }
}

#[test]
fn schema_two_interactor_playback_is_labelled_in_history_and_job_summary() {
    let reports: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../report/wire/fixtures/playback_reports.json"
    ))
    .unwrap();
    let value = reports
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["replay"]["side"] == "interactor")
        .unwrap();
    let report = crate::ui::documents::Report::parse(value).unwrap();
    assert!(report.summary.contains("interactor playback"));
    assert!(report.playback.unwrap().summary.contains("judge matched"));
    let legacy: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../report/wire/fixtures/schema1_passing.json"
    ))
    .unwrap();
    crate::ui::documents::Report::parse(&legacy).unwrap();
}

#[test]
fn format_three_timeline_displays_a_case_boundary_without_a_solution_exit() {
    let vector = read::read_json(include_bytes!(
        "../report/wire/fixtures/persistent_transcript_vectors.json"
    ))
    .unwrap();
    let raw = [b"abcdef".to_vec(), b"UVWX".to_vec()];
    let (meta, events) = reseal(
        &serde_json::to_vec(&vector["meta"]).unwrap(),
        vector["events"].as_array().unwrap(),
        &raw,
    );
    let data = Data::parse(&meta, &events, raw.clone(), false);
    assert_valid(&data);
    assert!(
        matches!(&data.rows.last().unwrap().kind, Kind::Marker(s) if s == "boundary | 4 bytes unconsumed")
    );
    let mut legacy = read::read_json(&meta).unwrap();
    legacy["schema"] = 2.into();
    legacy.as_object_mut().unwrap().remove("persistent");
    let data = Data::parse(&serde_json::to_vec(&legacy).unwrap(), &events, raw, false);
    assert!(data.rows.iter().any(|r| matches!(r.kind, Kind::Error(_))));
}

#[test]
fn persistent_history_shows_position_and_timeline_uses_interactor_playback() {
    let value = read::read_json(include_bytes!(
        "../report/wire/fixtures/persistent_report.json"
    ))
    .unwrap();
    let report = Report::parse(&value).unwrap();
    assert_eq!(report.tests[0].position.as_deref(), Some("1/1"));
    assert!(
        report.tests[0]
            .session
            .as_ref()
            .unwrap()
            .header
            .contains("case 1/1")
    );
    for mode in ['P', 'E'] {
        let mut state = timeline();
        state.timeline.session.as_mut().unwrap().persistent = true;
        let effects = press(&mut state, KeyCode::Char(mode));
        let [Effect::Start(request)] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        assert_eq!(request.args[0], "interactor-test");
        assert_eq!(request.args.iter().any(|arg| arg == "--eager"), mode == 'E');
    }
    let mut state = timeline();
    state.timeline.session.as_mut().unwrap().persistent = true;
    assert!(press(&mut state, KeyCode::Char('B')).is_empty());
    assert!(!state.active);
    assert!(state.note.contains("current-interactor playback"));
}
