//! Cross-screen presentation and input regressions; no processes are started.
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    style::{Color, Modifier},
    widgets::Paragraph,
};

use super::{
    compare, details, documents, forms, history,
    mouse::{Hit, Target},
    palette,
    runner::Captured,
    state::{self, Msg, Screen, State},
    stress,
    test_support::{buffer_text, row_text},
    theme::{Glyphs, Theme},
    transcript, view,
};

const SIZES: [(u16, u16); 3] = [(80, 24), (100, 30), (160, 48)];
const SCREENS: [Screen; 9] = [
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

fn fixture(screen: Screen) -> State {
    let raw = crate::report::wire::read::read_json(include_bytes!(
        "../report/wire/fixtures/passing.json"
    ))
    .unwrap();
    let mut report = documents::Report::parse(&raw).unwrap();
    let snapshot = history::Snapshot {
        raw,
        report: Box::new(report.clone()),
        started: "12:00:00".into(),
        command: "test".into(),
    };
    let mut state = State::new(false);
    state.problem = Some(report.problem.clone());
    // These are presentation rows projected from a validated report, rather
    // than fabricated schema-1 execution records.
    report.tests = (0..40)
        .map(|index| {
            let mut test = report.tests[0].clone();
            test.id = format!("test-{index:02}");
            test.group = if index < 20 { "sample" } else { "custom" }.into();
            test.run.wall_us = Some(1);
            test.run.limit_us = Some(10_000_000);
            test
        })
        .collect();
    state.problems = (0..40)
        .map(|index| {
            let name = if index == 0 {
                "user界e\u{301}".into()
            } else {
                format!("problem-{index}")
            };
            documents::Problem {
                id: if index == 0 {
                    report.problem.clone()
                } else {
                    format!("local:p{index}")
                },
                title: Some(name.clone()),
                name,
                verdict: "passed".into(),
                workflow: "trying".into(),
                ..Default::default()
            }
        })
        .collect();
    state.selected = 1;
    state
        .notes
        .insert(report.problem.clone(), "user界e\u{301}\nnotes".into());
    state
        .reports
        .insert(report.problem.clone(), Box::new(report));
    state.history.entries = (0..40)
        .map(|_| history::Entry {
            job: snapshot.report.job.clone(),
            loaded: Some(Ok(Box::new(snapshot.clone()))),
            pending: false,
        })
        .collect();
    let comparison = compare::Comparison {
        problem: snapshot.report.problem.clone(),
        older: snapshot.report.job.clone(),
        newer: snapshot.report.job.clone(),
        rows: (0..40)
            .map(|index| compare::Row {
                id: format!("test-{index:02}"),
                class: compare::Class::Fixed,
                reason: "Failed -> passed".into(),
            })
            .collect(),
        selected: 0,
    };
    state.history.compared = Some(Box::new(history::Compared {
        comparison,
        a: Box::new(snapshot.clone()),
        b: Box::new(snapshot),
    }));
    state.palette.result = Some(Box::new(Captured {
        stdout: b"output\x1b\xff\nsecond line".to_vec(),
        code: Some(0),
        ..Default::default()
    }));
    state.stress.problem = state.problem.clone().unwrap();
    state.stress.listing.failures = (0..40)
        .map(|index| stress::Failure {
            id: None,
            name: format!("failure-{index}"),
            state: "unreadable".into(),
            detail: "retained input unavailable".into(),
            ..Default::default()
        })
        .collect();
    state.live.rows = (0..40)
        .map(|index| {
            (
                format!("test-{index:02}"),
                state::LiveRow {
                    phase: "running".into(),
                    started: Some(std::time::Instant::now()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state.timeline.data = Some(Box::new(transcript::Data {
        rows: (0..40)
            .map(|index| transcript::Row {
                at: index as u64,
                direction: Some(index % 2),
                offset: 0,
                bytes: 3,
                kind: transcript::Kind::Read,
            })
            .collect(),
        raw: [b"abc".to_vec(), b"def".to_vec()],
        truncated: true,
    }));
    state.flows.form = Some(Box::new(forms::Form::new("test").unwrap()));
    state.screen = screen;
    if screen == Screen::Problem {
        let expected = details::Capture::bytes(b"first line\nexpected value\n", 1);
        let received = details::Capture::bytes(b"first line\nreceived value", 0);
        let rows = details::align(&expected.lines, &received.lines);
        state.detail = Some((
            state.detail_key().unwrap(),
            Box::new(details::Detail {
                expected,
                received,
                rows,
                focus: 1,
            }),
        ));
        state.whitespace = true;
    }
    state
}

fn draw(state: &mut State, width: u16, height: u16) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| view::view(state, frame)).unwrap();
    terminal
}
fn mouse(state: &mut State, kind: MouseEventKind, x: u16, y: u16) {
    state::update(
        state,
        Msg::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }),
    );
}
fn hit(state: &State, target: Target, index: Option<usize>) -> Hit {
    state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .find(|hit| hit.target == target && hit.index == index)
        .unwrap()
}
fn click(state: &mut State, hit: Hit) {
    mouse(
        state,
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    );
}

#[test]
fn wide_glyph_projection_skips_continuations_and_preserves_combining_marks() {
    let mut terminal = Terminal::new(TestBackend::new(8, 1)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new("a界e\u{301}z"), frame.area()))
        .unwrap();
    assert_eq!(
        buffer_text(terminal.backend().buffer()),
        "a界e\u{301}z   \n"
    );
}

#[test]
fn every_screen_and_overlay_fits_all_sizes_and_ascii_preserves_user_text() {
    for (width, height) in SIZES {
        for screen in SCREENS {
            for ascii in [false, true] {
                for no_color in [false, true] {
                    let mut state = fixture(screen);
                    state.ascii = ascii;
                    state.no_color = no_color;
                    state.truecolor = true;
                    state.theme = Theme::resolve(&Default::default(), !no_color, true);
                    for mode in 0..3 {
                        state.menu = None;
                        state.help = mode == 1;
                        if mode == 2 {
                            palette::open(&mut state);
                        }
                        let terminal = draw(&mut state, width, height);
                        let buffer = terminal.backend().buffer();
                        assert_eq!(
                            buffer.content.len(),
                            usize::from(width) * usize::from(height)
                        );
                        let text = buffer_text(buffer);
                        if ascii {
                            assert!(ascii_except_user_data(&text), "{screen:?}: {text}");
                        }
                        if no_color {
                            assert!(
                                buffer
                                    .content
                                    .iter()
                                    .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
                            );
                        }
                        if mode == 0 && screen == Screen::Workspace {
                            assert!(text.contains("user界e\u{301}"), "{text}");
                        }
                    }
                }
            }
        }
    }
}

/// The fixture's problem name and notes are user data, which ASCII mode keeps.
fn ascii_except_user_data(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii() || matches!(c, '界' | '\u{301}'))
}
#[test]
fn ascii_forms_results_and_stress_charts_use_the_same_glyph_table() {
    for (width, height) in SIZES {
        for name in forms::COMMANDS {
            let mut state = fixture(Screen::Guided);
            state.ascii = true;
            state.flows.form = Some(Box::new(forms::Form::new(name).unwrap()));
            let terminal = draw(&mut state, width, height);
            assert!(ascii_except_user_data(&buffer_text(
                terminal.backend().buffer()
            )));
        }
        for mode in 0..4 {
            let mut state = fixture(Screen::Stress);
            state.ascii = true;
            match mode {
                0 => {
                    state.stress.form = Some(stress::Form::default());
                }
                1 => {
                    state.stress.live.started = Some(std::time::Instant::now());
                    state.stress.live.rates.extend([(0, 2), (1, 5)]);
                }
                2 => {
                    state.stress.live.shrink = Some(Default::default());
                }
                _ => {
                    state.stress.detail = Some(("saved input".into(), Box::default()));
                }
            }
            let terminal = draw(&mut state, width, height);
            assert!(ascii_except_user_data(&buffer_text(
                terminal.backend().buffer()
            )));
        }
        let mut state = fixture(Screen::Guided);
        state.ascii = true;
        state.flows.form = None;
        state.flows.title = "Doctor / configuration".into();
        state.flows.lines = vec!["Capabilities".into(), "Limits support".into()];
        assert!(ascii_except_user_data(&buffer_text(
            draw(&mut state, width, height).backend().buffer()
        )));
    }
}

#[test]
fn clicks_select_visible_rows_and_focus_every_list_or_table() {
    for (screen, target) in [
        (Screen::Workspace, Target::Workspace),
        (Screen::Problem, Target::Tests),
        (Screen::Live, Target::Live),
        (Screen::History, Target::History),
        (Screen::Comparison, Target::Comparison),
        (Screen::Stress, Target::Stress),
        (Screen::Transcript, Target::Timeline),
    ] {
        for (width, height) in SIZES {
            let mut state = fixture(screen);
            draw(&mut state, width, height);
            let row = state
                .mouse
                .hits
                .snapshot()
                .into_iter()
                .filter(|hit| hit.target == target && hit.index.is_some())
                .nth(1)
                .unwrap();
            click(&mut state, row);
            let selected = match screen {
                Screen::Workspace => state.selected,
                Screen::Problem | Screen::Live => state.test_selected,
                Screen::History => state.history.selected,
                Screen::Comparison => state.history.compared.as_ref().unwrap().comparison.selected,
                Screen::Stress => state.stress.selected,
                Screen::Transcript => state.timeline.selected,
                _ => unreachable!(),
            };
            assert_eq!(Some(selected), row.index, "{screen:?}");
            assert_eq!(state.mouse.focus, Some(target));
        }
    }
}

#[test]
fn pending_stress_promotion_confirmation_ignores_clicks() {
    let mut state = fixture(Screen::Stress);
    draw(&mut state, 160, 48);
    let rows: Vec<_> = state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .filter(|hit| hit.target == Target::Stress && hit.index.is_some())
        .collect();
    assert!(rows.len() >= 2);
    click(&mut state, rows[0]);
    state.stress.confirm = Some("pending".into());
    click(&mut state, rows[1]);
    assert_eq!(Some(state.stress.selected), rows[0].index);
    assert_eq!(state.stress.confirm.as_deref(), Some("pending"));
}

#[test]
fn scrolled_grouped_and_filtered_lists_keep_exact_row_indices() {
    for screen in [
        Screen::Workspace,
        Screen::Problem,
        Screen::Live,
        Screen::History,
        Screen::Comparison,
        Screen::Stress,
        Screen::Transcript,
    ] {
        let mut state = fixture(screen);
        state.selected = 35;
        state.test_selected = 35;
        state.history.selected = 35;
        state.history.compared.as_mut().unwrap().comparison.selected = 35;
        state.stress.selected = 35;
        state.timeline.selected = 35;
        state.timeline.filter = 2;
        draw(&mut state, 100, 30);
        for row in state.mouse.hits.snapshot().into_iter().filter(|hit| {
            hit.index.is_some() && !matches!(hit.target, Target::Tab | Target::PreviewTab)
        }) {
            click(&mut state, row);
            match row.target {
                Target::Workspace => assert_eq!(state.selected, row.index.unwrap()),
                Target::Tests | Target::Live => assert_eq!(state.test_selected, row.index.unwrap()),
                Target::History => assert_eq!(state.history.selected, row.index.unwrap()),
                Target::Comparison => assert_eq!(
                    state.history.compared.as_ref().unwrap().comparison.selected,
                    row.index.unwrap()
                ),
                Target::Stress => assert_eq!(state.stress.selected, row.index.unwrap()),
                Target::Timeline => {
                    assert_eq!(state.timeline.selected, row.index.unwrap());
                    assert_eq!(row.index.unwrap() % 2, 1);
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn tabs_wheel_and_border_drag_use_saved_rectangles_and_persist_until_exit() {
    let mut state = fixture(Screen::Problem);
    draw(&mut state, 100, 30);
    let tab = hit(&state, Target::Tab, Some(1));
    click(&mut state, tab);
    assert_eq!(state.tab, 1);
    assert!(state.detail_focused);
    state.tab = 0;
    let pane = hit(&state, Target::Detail, None);
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        pane.area.x + 1,
        pane.area.y + 5,
    );
    assert_eq!(state.detail_scroll, 1);
    assert_eq!(state.test_selected, 0);
    let row = hit(&state, Target::Tests, Some(0));
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        row.area.x,
        row.area.y,
    );
    assert_eq!(state.test_selected, 1);
    assert!(!state.detail_focused);
    let split = state.mouse.split.unwrap();
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        split.border.x,
        split.border.y + 4,
    );
    // Changing the terminal size alone cannot alter the stored drag geometry.
    state.size = (160, 48);
    mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 99, 10);
    assert_eq!(state.mouse.percent, Some(75));
    mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 0, 10);
    assert_eq!(state.mouse.percent, Some(25));
    mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 10);
    assert!(state.mouse.dragging.is_none());
    draw(&mut state, 100, 30);
    assert_eq!(state.mouse.split.unwrap().border.x, 24);
    draw(&mut state, 80, 24);
    assert!(state.mouse.split.is_none());
    draw(&mut state, 160, 48);
    assert_eq!(state.mouse.split.unwrap().border.x, 39);
}

#[test]
fn compact_preview_palette_and_modal_mouse_ownership() {
    let mut state = fixture(Screen::Workspace);
    draw(&mut state, 80, 24);
    let tab = hit(&state, Target::PreviewTab, Some(1));
    click(&mut state, tab);
    assert!(state.mouse.preview);
    let terminal = draw(&mut state, 80, 24);
    assert!(buffer_text(terminal.backend().buffer()).contains("notes"));
    let preview = hit(&state, Target::Preview, None);
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        preview.area.x + 1,
        preview.area.y + 1,
    );
    assert_eq!(state.mouse.preview_scroll, 0);
    palette::open(&mut state);
    draw(&mut state, 80, 24);
    let choice = state
        .mouse
        .hits
        .snapshot()
        .into_iter()
        .filter(|hit| hit.target == Target::Palette && hit.index.is_some())
        .nth(1)
        .unwrap();
    let inserted = state.palette.choices[choice.index.unwrap()].word.clone();
    click(&mut state, choice);
    assert_eq!(state.palette.input, format!("{inserted} "));
    assert!(state.palette.open && !state.palette.running);
    state.palette.open = false;
    state.help = true;
    draw(&mut state, 80, 24);
    let selected = state.selected;
    click(&mut state, tab);
    assert_eq!(state.selected, selected);
    let popup = hit(&state, Target::Menu, None);
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        popup.area.x + 1,
        popup.area.y + 1,
    );
    assert_eq!(state.menu.as_ref().unwrap().selected, 1);
    state::update(&mut state, Msg::Resize(100, 30));
    assert!(state.mouse.screen.is_none());
    click(&mut state, tab);
    assert_eq!(state.selected, selected);
}

#[test]
fn tiny_times_have_a_mark_and_theme_modes_keep_monochrome_cues() {
    for (unicode, full) in [(true, Glyphs::UNICODE.full), (false, Glyphs::ASCII.full)] {
        assert!(super::format::bar(Some(1), Some(u64::MAX), unicode).starts_with(full));
        assert!(!super::format::bar(Some(0), Some(u64::MAX), unicode).starts_with(full));
    }
    assert_eq!(super::format::bar_width(Some(1), Some(1), false, 0), "");
    for (width, height) in SIZES {
        let mut state = fixture(Screen::Problem);
        state.ascii = true;
        let terminal = draw(&mut state, width, height);
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("<1 ms"), "{text}");
        assert!(text.contains('#'), "{text}");
        state.mouse.percent = Some(25);
        let terminal = draw(&mut state, width, height);
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("<1 ms"), "{text}");
        assert!(text.contains('#'), "{text}");
    }
    let plain = Theme::new(false);
    let rgb = Theme::resolve(&Default::default(), true, true);
    assert!(matches!(rgb.selection().bg, Some(Color::Rgb(..))));
    assert!(!matches!(plain.selection().bg, Some(Color::Rgb(..))));
    assert_ne!(plain.verdict("passed").bg, rgb.verdict("passed").bg);
    let mono = Theme::resolve(&Default::default(), false, true);
    for style in [
        mono.selection(),
        mono.verdict("passed"),
        mono.difference(true),
    ] {
        assert!(style.fg.is_none() && style.bg.is_none());
        assert!(
            style
                .add_modifier
                .intersects(Modifier::BOLD | Modifier::REVERSED | Modifier::UNDERLINED)
        );
    }
    assert!(super::theme::truecolor(Some("truecolor")));
    assert!(super::theme::truecolor(Some("24bit")));
    assert!(!super::theme::truecolor(Some("256color")));
}

#[test]
fn detail_tabs_and_watch_offsets_use_ascii_and_saved_mouse_targets() {
    for (width, height) in SIZES {
        for tab in 0..5 {
            let mut state = fixture(Screen::Problem);
            state.ascii = true;
            if tab == 4 {
                let raw = crate::report::wire::read::read_json(include_bytes!(
                    "../report/wire/fixtures/interactive_report.json"
                ))
                .unwrap();
                let report = documents::Report::parse(&raw).unwrap();
                state.problem = Some(report.problem.clone());
                state
                    .reports
                    .insert(report.problem.clone(), Box::new(report));
            }
            state.tab = tab;
            let key = state.detail_key().unwrap();
            state.detail.as_mut().unwrap().0 = key;
            super::watch::toggle(&mut state);
            let terminal = draw(&mut state, width, height);
            let text = buffer_text(terminal.backend().buffer());
            assert!(
                text.chars()
                    .all(|c| c.is_ascii() || matches!(c, '界' | '\u{301}')),
                "{text}"
            );
            let row = hit(&state, Target::Tests, Some(0));
            assert!(row.area.y >= 4);
            // Input uses this frame's rectangles even before another render.
            state.size = (160, 48);
            click(&mut state, row);
            assert_eq!(state.test_selected, 0);
        }
    }
}

#[test]
fn wheel_scrolls_results_forms_chunks_and_help_with_rendered_limits() {
    for (screen, target) in [
        (Screen::PaletteResult, Target::Result),
        (Screen::Guided, Target::Guided),
        (Screen::Transcript, Target::Chunk),
        (Screen::Stress, Target::Output),
    ] {
        let mut state = fixture(screen);
        state.palette.result.as_mut().unwrap().stdout = b"line\n".repeat(100);
        state.flows.form = None;
        state.flows.lines = vec!["line".into(); 100];
        if screen == Screen::Transcript {
            let data = state.timeline.data.as_mut().unwrap();
            data.raw[0] = vec![b'x'; 1600];
            data.rows[0].bytes = 1600;
        }
        if screen == Screen::Stress {
            state.stress.listing.failures[0].detail = "long detail ".repeat(200);
        }
        draw(&mut state, 80, 24);
        let pane = state
            .mouse
            .hits
            .snapshot()
            .into_iter()
            .rev()
            .find(|hit| hit.target == target && hit.scroll_limit.is_some())
            .unwrap();
        for _ in 0..200 {
            mouse(
                &mut state,
                MouseEventKind::ScrollDown,
                pane.area.x + 1,
                pane.area.y + 1,
            );
        }
        let scroll = match screen {
            Screen::PaletteResult => state.palette.scroll,
            Screen::Guided => state.flows.scroll,
            Screen::Transcript => state.timeline.chunk_scroll,
            Screen::Stress => state.stress.pane_scroll,
            _ => unreachable!(),
        };
        assert_eq!(scroll, pane.scroll_limit.unwrap());
        mouse(
            &mut state,
            MouseEventKind::ScrollUp,
            pane.area.x + 1,
            pane.area.y + 1,
        );
        let scroll = match screen {
            Screen::PaletteResult => state.palette.scroll,
            Screen::Guided => state.flows.scroll,
            Screen::Transcript => state.timeline.chunk_scroll,
            Screen::Stress => state.stress.pane_scroll,
            _ => unreachable!(),
        };
        assert_eq!(scroll, pane.scroll_limit.unwrap().saturating_sub(1));
    }
    let mut state = fixture(Screen::Problem);
    state.help = true;
    draw(&mut state, 80, 24);
    let popup = hit(&state, Target::Menu, None);
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        popup.area.x + 1,
        popup.area.y + 1,
    );
    assert_eq!(state.menu.as_ref().unwrap().selected, 1);
}

#[test]
fn mouse_focus_accepts_the_workspace_filter_before_scrolling_rows() {
    let mut state = fixture(Screen::Workspace);
    state.filtering = true;
    state.filter = "problem".into();
    draw(&mut state, 100, 30);
    let row = hit(&state, Target::Workspace, Some(1));
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        row.area.x,
        row.area.y,
    );
    assert!(!state.filtering);
    assert_eq!(state.filter, "problem");
    assert_eq!(state.selected, 2);
}

#[test]
fn log_and_submission_overlays_scroll_without_changing_underlying_rows() {
    let mut state = fixture(Screen::Problem);
    state.logs = true;
    state.stderr = (0..100).map(|line| format!("stderr {line}")).collect();
    draw(&mut state, 80, 24);
    let logs = hit(&state, Target::Logs, None);
    mouse(
        &mut state,
        MouseEventKind::ScrollUp,
        logs.area.x + 1,
        logs.area.y + 1,
    );
    assert_eq!(state.mouse.logs_scroll, 1);
    assert_eq!(state.test_selected, 0);
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        logs.area.x + 1,
        logs.area.y + 1,
    );
    assert_eq!(state.mouse.logs_scroll, 0);
    state.submission = Some("file entry\n".repeat(100).into());
    draw(&mut state, 80, 24);
    let submission = hit(&state, Target::Submission, None);
    mouse(
        &mut state,
        MouseEventKind::ScrollDown,
        submission.area.x + 1,
        submission.area.y + 1,
    );
    assert_eq!(state.mouse.submission_scroll, 1);
    assert_eq!(state.test_selected, 0);
}

#[test]
fn history_and_comparison_headers_clean_and_clip_problem_titles() {
    for width in [80, 100] {
        for ascii in [false, true] {
            for screen in [Screen::History, Screen::Comparison] {
                for title in [
                    None,
                    Some("Title\n\x1b".to_owned()),
                    Some("Long title ".repeat(20)),
                    Some("界".repeat(100)),
                ] {
                    let problems = [documents::Problem {
                        id: "local:p".into(),
                        name: title.clone().unwrap_or_else(|| "local:p".into()),
                        title: title.clone(),
                        ..Default::default()
                    }];
                    let history = history::History {
                        filter: Some("local:p".into()),
                        ..Default::default()
                    };
                    let comparison = compare::Comparison {
                        problem: "local:p".into(),
                        older: "20260101000000000-0000000000abcdef".into(),
                        newer: "20260101000000000-0000000000fedcba".into(),
                        rows: vec![compare::Row {
                            id: "a".into(),
                            class: compare::Class::Regressed,
                            reason: "Passed -> failed".into(),
                        }],
                        ..Default::default()
                    };
                    let mut theme = Theme::new(true);
                    theme.ascii = ascii;
                    let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
                    terminal
                        .draw(|frame| {
                            let hits = Default::default();
                            if screen == Screen::History {
                                history::view(
                                    &history,
                                    &problems,
                                    frame,
                                    frame.area(),
                                    theme,
                                    &hits,
                                );
                            } else {
                                compare::view(
                                    &comparison,
                                    &problems,
                                    frame,
                                    frame.area(),
                                    theme,
                                    &hits,
                                );
                            }
                        })
                        .unwrap();
                    let header =
                        row_text(&terminal.backend().buffer().content[..usize::from(width)]);
                    assert!(!header.contains(['\n', '\x1b']), "{header}");
                    assert!(!header.contains("local:p"), "{header}");
                    if screen == Screen::History {
                        assert!(header.contains("History | p"), "{header}");
                        assert!(header.contains(" | newest 500 jobs "), "{header}");
                    } else {
                        assert!(header.contains("Comparison | p"), "{header}");
                        assert!(
                            header.contains(" | abcdef -> fedcba | 1 regressed "),
                            "{header}"
                        );
                    }
                    if let Some(title) = title {
                        assert!(
                            header.contains(if ascii { "p - " } else { "p — " }),
                            "{header}"
                        );
                        if title.starts_with("Title") {
                            assert!(header.contains("Title\\n\\u{1b}"), "{header}");
                        } else {
                            assert!(header.contains(theme.glyphs().ellipsis), "{header}");
                        }
                        if title.starts_with('界') {
                            let reserved = if screen == Screen::History {
                                " History | ".len() + " | newest 500 jobs ".len()
                            } else {
                                " Comparison | ".len() + " | abcdef -> fedcba | 1 regressed ".len()
                            };
                            let capacity = usize::from(width) - 2 - reserved;
                            assert_eq!(
                                header.matches('界').count(),
                                (capacity - 5) / 2,
                                "{header}"
                            );
                        }
                    } else {
                        assert!(
                            !header.contains(if ascii { "p - " } else { "p — " }),
                            "{header}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn configured_light_and_override_palettes_reach_workspace_cells() {
    for (text, expected_fg, expected_bg, italic) in [
        (
            "[ui.theme]\npreset='light'",
            Color::Reset,
            Color::Rgb(220, 230, 240),
            false,
        ),
        (
            "[ui.theme.styles]\nselection='black italic bg:#abcdef'",
            Color::Black,
            Color::Rgb(171, 205, 239),
            true,
        ),
    ] {
        let mut state = fixture(Screen::Workspace);
        state.theme = super::test_support::configured_theme(text);
        let terminal = draw(&mut state, 100, 30);
        let buffer = terminal.backend().buffer();
        let cells: Vec<_> = buffer
            .content
            .iter()
            .filter(|c| c.bg == expected_bg)
            .collect();
        assert!(cells.len() > 20, "{}", buffer_text(buffer));
        // Selection applies across the row, including its otherwise unstyled padding.
        let padding = cells.iter().find(|c| c.symbol() == " ").unwrap();
        assert_eq!(padding.fg, expected_fg);
        assert_eq!(padding.modifier.contains(Modifier::ITALIC), italic);
        assert_eq!(state.theme.text().fg, Some(Color::Reset));
        if text.contains("light") {
            assert!(buffer.content.iter().any(|c| c.fg == Color::DarkGray));
            assert!(
                !buffer
                    .content
                    .iter()
                    .any(|c| c.bg == Color::Reset && matches!(c.fg, Color::White | Color::Gray))
            );
        }
    }
}

#[test]
fn verdict_override_renders_its_own_foreground_background_and_modifiers() {
    let mut state = fixture(Screen::Workspace);
    state.theme = super::test_support::configured_theme(
        "[ui.theme.styles]\npassed='black italic bg:#abcdef'",
    );
    let terminal = draw(&mut state, 100, 30);
    let buffer = terminal.backend().buffer();
    let cells: Vec<_> = buffer
        .content
        .iter()
        .filter(|cell| cell.bg == Color::Rgb(171, 205, 239))
        .collect();
    assert!(cells.len() >= 4, "{}", buffer_text(buffer));
    for cell in cells {
        assert_eq!(cell.fg, Color::Black);
        assert_eq!(cell.modifier, Modifier::ITALIC);
    }
}
