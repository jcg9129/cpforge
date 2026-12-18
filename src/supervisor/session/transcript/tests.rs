use super::*;

fn transport(capacity: usize) -> ([Direction; 2], mpsc::Receiver<Message>) {
    let (queue, receiver) = mpsc::sync_channel(capacity);
    let shared = Arc::new(Mutex::new(Sequencer {
        mode: TranscriptMode::Session,
        queue: Some(queue),
        failure: Arc::new(OnceLock::new()),
        stats: std::array::from_fn(|_| TranscriptStatistics::default()),
        read: [0; 2],
        forwarded: [0; 2],
        closed: [false; 2],
        exited: [false; 2],
        raw_dropped: [false; 2],
        pending: Vec::new(),
        last_drop: None,
        sequence: 0,
        origin: Instant::now(),
    }));
    (
        std::array::from_fn(|index| Direction {
            shared: shared.clone(),
            index,
        }),
        receiver,
    )
}
fn root(direction: &Direction, role: Role, status: crate::supervisor::Termination) {
    let writer = Writer {
        handle: None,
        shared: direction.shared.clone(),
        final_record: Arc::new(OnceLock::new()),
        shutdown: Arc::new(Shutdown::default()),
        event_cursor: 0,
    };
    writer.root_exit(role, status);
}
fn event(message: Message) -> serde_json::Value {
    assert!(message.line.len() <= 512);
    let mut value: serde_json::Value = serde_json::from_slice(&message.line).unwrap();
    value["at_us"] = "0".into();
    value
}

#[test]
fn opposite_partial_prefixes_share_one_order_and_sample_before_increment() {
    let ([s, i], receiver) = transport(32);
    s.read(b"abcdef");
    i.read(b"UVWX");
    assert_eq!(s.write(|| Ok(2)).unwrap(), 2);
    assert_eq!(i.write(|| Ok(1)).unwrap(), 1);
    assert_eq!(s.write(|| Ok(1)).unwrap(), 1);
    assert_eq!(i.write(|| Ok(2)).unwrap(), 2);
    assert!(s.write(|| Err(io::ErrorKind::WouldBlock.into())).is_err());
    i.eof();
    root(
        &i,
        Role::I,
        crate::supervisor::Termination::Exited { code: 0 },
    );
    // I's root exit must leave the destination open for the final prefix.
    assert!(!i.shared.lock().unwrap().closed[1]);
    assert_eq!(i.write(|| Ok(1)).unwrap(), 1);
    i.close("eof", || {});
    s.eof();
    s.close("teardown", || {}); // the remaining three S bytes were cancelled
    root(
        &s,
        Role::S,
        crate::supervisor::Termination::Signalled {
            signal: 15,
            core_dumped: false,
        },
    );
    let actual: Vec<_> = receiver.try_iter().map(event).collect();
    let vectors: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../report/wire/fixtures/transcript_vectors.json"
    ))
    .unwrap();
    assert_eq!(actual, *vectors["events"].as_array().unwrap());
    assert_eq!(s.shared.lock().unwrap().forwarded, [3, 4]);
}

#[test]
fn nonblocking_attempt_and_close_hold_the_same_producer_lock() {
    let ([s, i], receiver) = transport(8);
    s.read(b"abcd");
    s.write(|| {
        assert!(i.shared.try_lock().is_err());
        Ok(2)
    })
    .unwrap();
    s.close("teardown", || assert!(i.shared.try_lock().is_err()));
    let entries: Vec<_> = receiver.try_iter().map(event).collect();
    assert_eq!(entries[1]["s_observed"], "4");
    assert_eq!(entries[1]["s_delivered"], "0");
    assert_eq!(entries[2]["offset"], "2");
    assert_eq!(entries[2]["s_delivered"], "2");
}

#[test]
fn queue_loss_includes_partial_forward_and_actual_close() {
    let ([s, i], receiver) = transport(1);
    s.read(b"abcd");
    assert_eq!(s.write(|| Ok(2)).unwrap(), 2);
    s.close("teardown", || {});
    let first = receiver.try_recv().unwrap();
    assert_eq!(first.bytes.as_ref(), b"abcd");
    i.read(b"x");
    let next = receiver.try_recv().unwrap();
    assert_eq!(next.gaps.len(), 1);
    let gap: serde_json::Value = serde_json::from_slice(&next.gaps[0]).unwrap();
    assert_eq!(gap["first"], "1");
    assert_eq!(gap["last"], "2");
    assert_eq!(gap["records"], "2");
    let state = s.shared.lock().unwrap();
    assert_eq!(state.forwarded, [2, 0]);
    assert!(state.closed[0]);
    assert!(!state.complete());
    assert_eq!(state.stats[0].gaps[0].records, 2);
}

#[test]
fn cap_charges_each_partial_write_close_and_root_exit() {
    let ([s, _], receiver) = transport(8);
    s.read(b"abcd");
    s.shared.lock().unwrap().stats[0].retained_records = RECORD_CAP - 1;
    s.write(|| Ok(1)).unwrap();
    s.write(|| Ok(1)).unwrap();
    s.close("teardown", || {});
    root(
        &s,
        Role::S,
        crate::supervisor::Termination::Exited { code: 0 },
    );
    assert_eq!(receiver.try_iter().count(), 2);
    let state = s.shared.lock().unwrap();
    assert_eq!(state.stats[0].retained_records, RECORD_CAP);
    assert_eq!(state.stats[0].gaps[0].records, 3);
    assert!(!state.complete());
}

#[test]
fn repeated_queue_saturation_keeps_only_bounded_gap_markers() {
    let ([s, _], receiver) = transport(1);
    s.read(&[0; 2000]);
    receiver.try_recv().unwrap();
    let mut markers = 0;
    for _ in 0..1000 {
        s.write(|| Ok(1)).unwrap(); // occupies the sole slot
        s.write(|| Ok(1)).unwrap(); // dropped prefix record
        let retained = receiver.try_recv().unwrap();
        markers += retained.gaps.len();
    }
    let state = s.shared.lock().unwrap();
    markers += state.pending.len();
    assert_eq!(markers, GAP_CAP);
    assert_eq!(state.stats[0].gaps.len(), GAP_CAP);
    let further = state.stats[0].further_gaps.as_ref().unwrap();
    assert_eq!(further.records, 1000 - GAP_CAP as u64);
    assert_eq!(further.ranges, 1000 - GAP_CAP as u64);
    assert_eq!(further.dropped_bytes, 0);
    let line: serde_json::Value = serde_json::from_slice(&gap_line(0, further, 0)).unwrap();
    assert_eq!(line["bytes"], "0");
}

#[tokio::test]
async fn overflow_gaps_count_only_lost_payload_across_retained_reads() {
    let ([s, i], receiver) = transport(1);
    i.read(b"seed");
    i.read(b"lost");
    i.read(b"more");
    receiver.try_recv().unwrap();
    for _ in 0..=GAP_CAP {
        s.read(b"abc"); // retained payload between dropped metadata events
        s.write(|| Ok(1)).unwrap();
        receiver.try_recv().unwrap();
    }
    s.read(b"kept");
    s.read(b"lost");
    assert_eq!(receiver.try_recv().unwrap().bytes.as_ref(), b"kept");
    s.eof();
    s.read(b"more");
    receiver.try_recv().unwrap();
    {
        let state = s.shared.lock().unwrap();
        let consecutive = &state.stats[1].gaps[0];
        assert_eq!(consecutive.records, 2);
        assert_eq!(consecutive.dropped_bytes, 8);
        let further = state.stats[0].further_gaps.as_ref().unwrap();
        assert_eq!(further.ranges, 3);
        assert_eq!(further.records, 3);
        assert_eq!(further.end_offset - further.start_offset, 12);
        assert_eq!(further.dropped_bytes, 8);
        let line: serde_json::Value = serde_json::from_slice(&gap_line(0, further, 0)).unwrap();
        assert_eq!(line["bytes"], "8");
    }
    let writer = Writer {
        handle: None,
        shared: s.shared.clone(),
        final_record: Arc::new(OnceLock::new()),
        shutdown: Arc::new(Shutdown::default()),
        event_cursor: 0,
    };
    let outcome = writer.finish(Instant::now() + Duration::from_secs(1)).await;
    assert_eq!(outcome.dropped_bytes, 16);
    match outcome.report("r00000/transcript") {
        crate::report::SessionTranscript::Gapped {
            gaps,
            dropped_records,
            dropped_bytes,
            ..
        } => {
            assert_eq!(gaps, GAP_CAP as u32 + 4);
            assert_eq!(dropped_records, GAP_CAP as u64 + 5);
            assert_eq!(dropped_bytes, 16);
        }
        other => panic!("expected gapped transcript: {other:?}"),
    }
}

#[test]
fn write_error_records_no_unaccepted_suffix_and_retry_errors_record_nothing() {
    let ([s, _], receiver) = transport(8);
    s.read(b"abcd");
    s.write(|| Ok(2)).unwrap();
    assert!(s.write(|| Err(io::ErrorKind::Interrupted.into())).is_err());
    assert!(
        s.write(|| Err(io::Error::from_raw_os_error(libc::EPIPE)))
            .is_err()
    );
    s.close("broken_pipe", || {});
    let entries: Vec<_> = receiver.try_iter().map(event).collect();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[2]["kind"], "write_failed");
    assert_eq!(entries[2]["offset"], "2");
    assert_eq!(entries[2]["os_error"], libc::EPIPE);
    assert_eq!(entries[3]["kind"], "close");
    assert_eq!(entries[3]["offset"], "2");
    assert_eq!(s.shared.lock().unwrap().forwarded[0], 2);
}

#[test]
fn a_closed_destination_rejects_attempts_without_calling_the_transport() {
    let ([s, _], receiver) = transport(4);
    s.read(b"abcd");
    s.close("teardown", || {});
    assert!(
        s.write(|| panic!("closed endpoint must not be written"))
            .is_err()
    );
    let events: Vec<_> = receiver.try_iter().map(event).collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["kind"], "close");
}

#[test]
fn nonblocking_read_and_observation_commit_share_the_transport_lock() {
    let ([s, i], receiver) = transport(4);
    let mut buffer = [0; 8];
    s.read_with(&mut buffer, |buffer| {
        assert!(i.shared.try_lock().is_err());
        buffer[..4].copy_from_slice(b"abcd");
        Ok(4)
    })
    .unwrap();
    i.read(b"x");
    i.write(|| Ok(1)).unwrap();
    let events: Vec<_> = receiver.try_iter().map(event).collect();
    assert_eq!(events[0]["kind"], "read");
    assert_eq!(events[0]["bytes"], 4);
    assert_eq!(events[2]["s_observed"], "4");
    assert_eq!(events[2]["s_delivered"], "0");
}

#[test]
fn playback_completes_with_one_solution_exit_and_no_invented_interactor() {
    let ([s, i], receiver) = transport(16);
    s.shared.lock().unwrap().mode = TranscriptMode::Playback;
    s.observed(b"answer");
    i.observed(b"input");
    i.write(|| Ok(5)).unwrap();
    i.observed(&[]);
    i.close("eof", || {});
    s.observed(&[]);
    s.close("teardown", || {});
    assert!(!s.shared.lock().unwrap().complete());
    root(
        &s,
        Role::S,
        crate::supervisor::Termination::Exited { code: 0 },
    );
    assert!(s.shared.lock().unwrap().complete());
    let events: Vec<_> = receiver.try_iter().map(event).collect();
    let exits: Vec<_> = events
        .iter()
        .filter(|event| event["kind"] == "root_exit")
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0]["side"], "solution");
    s.shared.lock().unwrap().mode = TranscriptMode::Session;
    assert!(!s.shared.lock().unwrap().complete());
}

#[test]
fn interactor_playback_completes_with_only_the_interactor_exit() {
    let ([s, i], receiver) = transport(16);
    s.shared.lock().unwrap().mode = TranscriptMode::PlaybackInteractor;
    i.observed(b"question");
    s.observed(b"response");
    s.write(|| Ok(8)).unwrap();
    s.observed(&[]);
    s.close("eof", || {});
    i.observed(&[]);
    i.close("teardown", || {});
    assert!(!s.shared.lock().unwrap().complete());
    root(
        &i,
        Role::I,
        crate::supervisor::Termination::Exited { code: 1 },
    );
    assert!(s.shared.lock().unwrap().complete());
    let exits: Vec<_> = receiver
        .try_iter()
        .map(event)
        .filter(|e| e["kind"] == "root_exit")
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0]["side"], "interactor");
    s.shared.lock().unwrap().mode = TranscriptMode::Session;
    assert!(!s.shared.lock().unwrap().complete());
}

#[test]
fn persistent_boundary_closes_the_case_without_closing_the_shared_solution() {
    let ([s, i], receiver) = transport(32);
    s.shared.lock().unwrap().mode = TranscriptMode::Persistent {
        session: 0,
        position: 1,
    };
    s.read(b"abcdef");
    i.read(b"UVWX");
    s.write(|| Ok(3)).unwrap();
    i.write(|| Ok(4)).unwrap();
    i.eof();
    i.close("eof", || {});
    root(
        &i,
        Role::I,
        crate::supervisor::Termination::Exited { code: 0 },
    );
    // An ordinary close may close a physical endpoint, but cannot replace the
    // measured persistent terminal event in the transcript.
    s.close("eof", || {});
    assert!(!s.shared.lock().unwrap().closed[0]);
    let writer = Writer {
        handle: None,
        shared: s.shared.clone(),
        final_record: Arc::new(OnceLock::new()),
        shutdown: Arc::new(Shutdown::default()),
        event_cursor: 0,
    };
    writer.boundary(4);
    assert!(s.shared.lock().unwrap().complete());
    let events: Vec<_> = receiver.try_iter().map(event).collect();
    let boundary = events.last().unwrap();
    assert_eq!(boundary["kind"], "boundary");
    assert_eq!(boundary["unconsumed"], "4");
    assert_eq!(boundary["offset"], "3");
    assert_eq!(boundary["s_observed"], "6");
    assert!(
        !events
            .iter()
            .any(|e| e["kind"] == "close" && e["direction"] == "s_to_i")
    );
}
