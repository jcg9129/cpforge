use super::state::{Effect, Picker};
use crate::{
    cli::{Cli, Command},
    config::{Platform, key_action::Action},
    contests::{
        ContestEntry, Phase,
        interactive::{Response, Session},
    },
    sites,
    storage::contest_index::Index,
};
use clap::Parser;
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
};

fn entry(id: &str, phase: Phase) -> ContestEntry {
    ContestEntry {
        identity: format!("atcoder:{id}"),
        title: format!("Synthetic {id}"),
        url: format!("https://atcoder.jp/contests/{id}/tasks"),
        phase,
        start: Some("2026-12-27T12:00:00Z".into()),
        duration_seconds: Some(6000),
        fetchable: phase != Phase::Upcoming,
        score: None,
    }
}
fn picker(flags: &[&str]) -> Picker {
    let cli = Cli::try_parse_from(
        ["cpf", "contests", "atcoder"]
            .into_iter()
            .chain(flags.iter().copied()),
    )
    .unwrap();
    let Some(Command::Contests(args)) = cli.command else {
        panic!("contests");
    };
    Picker::new(
        Session {
            args,
            config: None,
            index: Index {
                entries: vec![
                    entry("old", Phase::Ended),
                    entry("future", Phase::Upcoming),
                    entry("live", Phase::Running),
                ],
                ..Index::default()
            },
            path: "index.json".into(),
            base: "cache".into(),
            workspace: Some("workspace".into()),
            offline: false,
            refresh: false,
            switch: false,
        },
        Default::default(),
    )
}
fn key(picker: &mut Picker, text: &str) -> Effect {
    let key: super::super::actions::Key = text.parse().unwrap();
    picker.key(KeyEvent::new(key.code, key.modifiers))
}
fn type_query(picker: &mut Picker, text: &str) {
    for c in text.chars() {
        picker.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
}
fn tasks(picker: &mut Picker) {
    assert_eq!(picker.apply(Action::Open), Effect::Enumerate);
    let members = [('A', "Product"), ('B', "Traveling"), ('C', "Checker")]
        .into_iter()
        .map(|(label, title)| {
            let sites::Resolved::Problem(problem) = sites::resolve(&format!(
                "https://atcoder.jp/contests/live/tasks/live_{}",
                label.to_ascii_lowercase()
            ))
            .unwrap() else {
                panic!("task");
            };
            sites::Member {
                label: label.to_string(),
                title: Some(title.into()),
                problem,
            }
        })
        .collect();
    picker.response(Response::Tasks {
        identity: "atcoder:live".into(),
        result: Ok(members),
    });
}
fn fetch(picker: &mut Picker) -> Effect {
    assert_eq!(key(picker, "enter"), Effect::None);
    assert!(picker.confirmation.is_some());
    key(picker, "enter")
}
fn argv(effect: Effect) -> (Vec<String>, String) {
    let Effect::Fetch { args, first } = effect else {
        panic!("expected fetch: {effect:?}");
    };
    (
        args.into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect(),
        first,
    )
}
#[test]
fn initial_query_filtering_invalid_query_retains_rows_and_cursor() {
    let mut p = picker(&["-q", "phase:ended title:old"]);
    assert_eq!(p.visible()[0].identity, "atcoder:old");
    for _ in 0..3 {
        key(&mut p, "backspace");
    }
    assert_eq!(p.visible().len(), 1);
    assert!(
        p.search
            .line(crate::query::CONTEST_FIELDS)
            .contains("query:")
    );
    assert!(
        p.search
            .line(crate::query::CONTEST_FIELDS)
            .contains("empty value")
    );
    let p = picker(&["-q", "unknown:value"]);
    assert_eq!(p.visible().len(), 3);
    assert!(
        p.search
            .line(crate::query::CONTEST_FIELDS)
            .contains("query:1")
    );
}
#[test]
fn navigation_boundaries_and_last_row_requests_older_without_overlap() {
    let mut p = picker(&[]);
    key(&mut p, "down");
    assert_eq!(p.search.selected, 1);
    key(&mut p, "pgdn");
    assert_eq!(p.search.selected, 2);
    assert!(p.background());
    assert!(p.request(Effect::Older).is_some());
    assert!(!p.background());
    key(&mut p, "home");
    assert_eq!(p.search.selected, 0);
    key(&mut p, "up");
    assert_eq!(p.search.selected, 0);
    key(&mut p, "end");
    assert_eq!(p.search.selected, 2);
    key(&mut p, "pgup");
    assert_eq!(p.search.selected, 0);
}
#[test]
fn unfetchable_and_upcoming_stay_with_footer() {
    let mut p = picker(&[]);
    p.session
        .index
        .entries
        .iter_mut()
        .find(|row| row.phase == Phase::Running)
        .unwrap()
        .fetchable = false;
    assert_eq!(key(&mut p, "enter"), Effect::None);
    assert!(p.note.contains("not fetchable"));
    key(&mut p, "down");
    assert_eq!(key(&mut p, "enter"), Effect::None);
    assert!(p.note.contains("no tasks"));
    assert!(p.tasks.is_none());
}
#[test]
fn all_tasks_default_toggle_filtered_row_select_all_none_and_fetch_request() {
    let mut p = picker(&[]);
    tasks(&mut p);
    assert!(
        p.tasks
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .all(|row| row.selected)
    );
    let (all, first) = argv(fetch(&mut p));
    assert!(!all.iter().any(|arg| arg == "--only"));
    assert_eq!(first, "atcoder:live_a");
    type_query(&mut p, "travel");
    assert_eq!(p.tasks.as_ref().unwrap().visible(), [1]);
    key(&mut p, "tab");
    key(&mut p, "space");
    assert!(!p.tasks.as_ref().unwrap().rows[1].selected);
    let (some, _) = argv(fetch(&mut p));
    assert_eq!(&some[some.len() - 4..], ["--only", "A", "--only", "C"]);
    key(&mut p, "n");
    assert_eq!(key(&mut p, "enter"), Effect::None);
    assert!(p.note.contains("at least one"));
    key(&mut p, "a");
    assert!(
        p.tasks
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .all(|row| row.selected)
    );
    let (all, _) = argv(fetch(&mut p));
    assert!(!all.iter().any(|arg| arg == "--only"));
}
#[test]
fn esc_preserves_contest_search_selection_and_ignores_late_enumeration() {
    let mut p = picker(&["-q", "synthetic"]);
    key(&mut p, "down");
    key(&mut p, "down");
    assert_eq!(key(&mut p, "enter"), Effect::Enumerate);
    p.request(Effect::Enumerate);
    assert_eq!(key(&mut p, "esc"), Effect::None);
    p.response(Response::Tasks {
        identity: "atcoder:old".into(),
        result: Ok(Vec::new()),
    });
    assert!(p.tasks.is_none());
    assert_eq!(p.search.text, "synthetic");
    assert_eq!(p.search.selected, 2);
    assert_eq!(key(&mut p, "esc"), Effect::Quit);
}
#[test]
fn no_hits_search_older_continues_to_hit_or_archive_end() {
    // A bare word can fuzzy-match across the title and identity together.
    let mut p = picker(&["-q", "title:needle"]);
    assert!(p.visible().is_empty());
    assert_eq!(key(&mut p, "enter"), Effect::Older);
    p.request(Effect::Older);
    let index = p.session.index.clone();
    p.response(Response::Index(index));
    assert!(p.visible().is_empty());
    assert!(p.background());
    let mut index = p.session.index.clone();
    index.merge(vec![entry("needle", Phase::Ended)]);
    p.response(Response::Index(index));
    assert!(!p.background());
    assert_eq!(p.visible().len(), 1);
    p.session.index.archive_complete = true;
    assert!(!p.can_load());
}
#[test]
fn outside_workspace_and_offline_fetch_arguments() {
    let mut p = picker(&[]);
    tasks(&mut p);
    p.session.workspace = None;
    assert_eq!(key(&mut p, "enter"), Effect::None);
    assert_eq!(p.note, "open a workspace to fetch (cpf init)");
    p.session.workspace = Some("workspace".into());
    p.session.offline = true;
    let (args, _) = argv(fetch(&mut p));
    assert!(args.iter().any(|arg| arg == "--offline"));
    assert!(!p.can_load());
    assert_eq!(p.age(), "offline");
}
#[test]
fn configured_actions_and_printable_query_precedence_in_both_tables() {
    let mut p = picker(&[]);
    let (user, diagnostics) = crate::config::key_tests::configured(
        "[ui.keys.contests]\nf2='last'\nj='last'\n[ui.keys.tasks]\nf3='select_none'\nx='toggle_value'",
        Platform::Linux,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    p.bindings = super::super::bindings::Bindings::new(user);
    key(&mut p, "f2");
    assert_eq!(p.search.selected, 2);
    key(&mut p, "j");
    assert_eq!(p.search.text, "j");
    assert_eq!(p.search.selected, 0);
    key(&mut p, "backspace");
    tasks(&mut p);
    key(&mut p, "f3");
    assert!(
        p.tasks
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .all(|row| !row.selected)
    );
    key(&mut p, "x");
    assert_eq!(p.tasks.as_ref().unwrap().search.text, "x");
    key(&mut p, "backspace");
    key(&mut p, "tab");
    key(&mut p, "x");
    assert!(p.tasks.as_ref().unwrap().rows[0].selected);
}
#[test]
fn task_query_invalid_input_retains_rows_and_default_space_types() {
    let mut p = picker(&[]);
    tasks(&mut p);
    type_query(&mut p, "label:B");
    key(&mut p, "space");
    assert_eq!(p.tasks.as_ref().unwrap().search.text, "label:B ");
    type_query(&mut p, "title:travel");
    for _ in 0..6 {
        key(&mut p, "backspace");
    }
    assert_eq!(p.tasks.as_ref().unwrap().visible(), [1]);
    assert!(p.tasks.as_ref().unwrap().query_line().contains("query:"));
}
#[test]
fn screens_render_queries_phase_local_time_task_titles_and_loading_hints() {
    let mut p = picker(&[]);
    let mut terminal = Terminal::new(TestBackend::new(120, 25)).unwrap();
    terminal
        .draw(|frame| p.draw(frame, None, super::Theme::new(false)))
        .unwrap();
    let text = super::super::test_support::buffer_text(terminal.backend().buffer());
    assert!(text.contains("Contests · atcoder"));
    assert!(text.contains("running"));
    tasks(&mut p);
    terminal
        .draw(|frame| p.draw(frame, None, super::Theme::new(false)))
        .unwrap();
    let text = super::super::test_support::buffer_text(terminal.backend().buffer());
    assert!(text.contains("3/3 selected"));
    assert!(text.contains("[x] A  Product"));
}

#[test]
fn configured_selection_reaches_contest_and_task_picker_cells() {
    use ratatui::style::{Color, Modifier};
    let theme = super::super::test_support::configured_theme(
        "[ui.theme]\npreset='light'\n[ui.theme.styles]\nselection='black italic bg:#abcdef'",
    );
    let mut p = picker(&[]);
    let mut terminal = Terminal::new(TestBackend::new(120, 25)).unwrap();
    for task_screen in [false, true] {
        if task_screen {
            tasks(&mut p);
        }
        terminal.draw(|frame| p.draw(frame, None, theme)).unwrap();
        // Padding avoids the independently styled phase label in a contest row.
        let cell = &terminal.backend().buffer()[(110, 5)];
        assert_eq!(cell.fg, Color::Black);
        assert_eq!(cell.bg, Color::Rgb(171, 205, 239));
        assert_eq!(cell.modifier, Modifier::ITALIC);
    }
}

#[test]
fn browser_action_opens_selected_contest_and_respects_query_focus() {
    let mut p = picker(&[]);
    assert_eq!(key(&mut p, "v"), Effect::None);
    assert_eq!(p.search.text, "v");
    p.search.text.clear();
    p = picker(&[]);
    key(&mut p, "tab");
    let expected = p.visible()[p.search.selected].url.clone();
    assert_eq!(key(&mut p, "v"), Effect::OpenUrl(expected.clone()));
    tasks(&mut p);
    assert_eq!(p.apply(Action::OpenUrl), Effect::OpenUrl(expected));
    p.tasks.as_mut().unwrap().contest.url = "file:///tmp/a".into();
    assert_eq!(p.apply(Action::OpenUrl), Effect::None);
    assert!(p.note.contains("only http:// and https://"));
}

#[test]
fn menus_preserve_contest_and_task_targets_and_space_keeps_toggling_tasks() {
    let mut picker = picker(&[]);
    picker.search.list_focus = true;
    key(&mut picker, "space");
    let captured = picker.menu.as_ref().unwrap().target.contest.clone();
    assert!(captured.is_some());
    picker.search.selected = 1;
    let index = picker
        .menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.descriptor.action == Action::OpenUrl)
        .unwrap();
    let menu = picker.menu.as_mut().unwrap();
    menu.selected = menu.visible().iter().position(|i| *i == index).unwrap();
    assert!(
        matches!(key(&mut picker, "enter"), Effect::OpenUrl(url) if Some(&url) == captured.as_ref())
    );

    picker.search.selected = 0;
    tasks(&mut picker);
    picker.tasks.as_mut().unwrap().search.list_focus = true;
    let before = picker.tasks.as_ref().unwrap().rows[0].selected;
    key(&mut picker, "space");
    assert_eq!(picker.tasks.as_ref().unwrap().rows[0].selected, !before);
    assert!(picker.menu.is_none());
    picker.open_menu(false);
    assert!(
        picker
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.descriptor.action == Action::ToggleValue)
    );
    assert!(
        picker
            .menu
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.descriptor.action == Action::SelectAll)
    );
}

#[test]
fn contest_and_task_footer_and_right_click_open_shared_action_menu() {
    use super::super::mouse::Target;
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut picker = picker(&[]);
    for task_screen in [false, true] {
        if task_screen {
            tasks(&mut picker);
        }
        let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
        terminal
            .draw(|f| picker.draw(f, None, super::Theme::new(true)))
            .unwrap();
        let row = picker
            .hits
            .snapshot()
            .into_iter()
            .find(|h| h.target == Target::ContestRow && h.index == Some(0))
            .unwrap();
        picker.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: row.area.x,
            row: row.area.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(picker.menu.is_some());
        key(&mut picker, "esc");
        terminal
            .draw(|f| picker.draw(f, None, super::Theme::new(true)))
            .unwrap();
        let footer = picker
            .hits
            .snapshot()
            .into_iter()
            .find(|h| h.target == Target::Footer(Action::Actions))
            .unwrap();
        picker.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: footer.area.x,
            row: footer.area.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(picker.menu.is_some());
        key(&mut picker, "esc");
    }
}

#[test]
fn unavailable_contest_actions_show_a_reason_and_cannot_run() {
    let mut picker = picker(&[]);
    picker.search.selected = picker.visible().iter().position(|c| !c.fetchable).unwrap();
    picker.open_menu(false);
    let menu = picker.menu.as_mut().unwrap();
    let index = menu
        .entries
        .iter()
        .position(|e| e.descriptor.action == Action::Open)
        .unwrap();
    assert_eq!(
        menu.entries[index].availability,
        Err("Contest has no fetchable tasks".into())
    );
    menu.selected = menu.visible().iter().position(|i| *i == index).unwrap();
    assert_eq!(key(&mut picker, "enter"), Effect::None);
    assert_eq!(picker.note, "Contest has no fetchable tasks");
    assert!(picker.menu.is_some());
    assert!(picker.tasks.is_none());
}

#[test]
fn closing_the_picker_does_not_require_its_captured_contest_to_survive() {
    let mut picker = picker(&[]);
    picker.open_menu(false);
    picker.session.index.entries.clear();
    let menu = picker.menu.as_mut().unwrap();
    let index = menu
        .entries
        .iter()
        .position(|e| e.descriptor.action == Action::Quit)
        .unwrap();
    menu.selected = menu.visible().iter().position(|i| *i == index).unwrap();
    assert_eq!(key(&mut picker, "enter"), Effect::Quit);
}

#[test]
fn delayed_menu_binding_uses_the_captured_contest_after_refresh() {
    use crate::ui::{actions::Context, bindings::Bindings};
    use std::time::{Duration, Instant};
    let mut picker = picker(&[]);
    let (keys, diagnostics) =
        crate::config::key_tests::configured("[ui.keys.global]\n'v v'='open_url'", Platform::Linux);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    picker.bindings = Bindings::new(keys);
    picker.open_menu(false);
    let url = picker
        .menu
        .as_ref()
        .unwrap()
        .target
        .contest
        .clone()
        .unwrap();
    key(&mut picker, "v");
    picker.search.selected = 1;
    let targets = picker
        .bindings
        .timeout(Context::Contests, Instant::now() + Duration::from_secs(2));
    assert!(targets.is_empty() && picker.bindings.popup_visible());
    assert_eq!(key(&mut picker, "v"), Effect::OpenUrl(url));
}

#[test]
fn menu_availability_refreshes_for_its_captured_contest() {
    let mut picker = picker(&[]);
    picker.request(Effect::Refresh);
    picker.open_menu(false);
    let open = picker
        .menu
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.descriptor.action == Action::Open)
        .unwrap();
    assert_eq!(
        picker.menu.as_ref().unwrap().entries[open].availability,
        Err("Contest data is loading".into())
    );
    picker.search.selected = 1; // The current row is an unfetchable upcoming contest.
    picker.response(Response::Index(picker.session.index.clone()));
    picker.refresh_menu();
    assert!(
        picker.menu.as_ref().unwrap().entries[open]
            .availability
            .is_ok()
    );
    let mut index = picker.session.index.clone();
    index
        .entries
        .retain(|entry| entry.identity != "atcoder:live");
    picker.response(Response::Index(index));
    picker.refresh_menu();
    assert_eq!(
        picker.menu.as_ref().unwrap().entries[open].availability,
        Err("The captured contest is no longer available".into())
    );
}

#[test]
fn fetch_review_cancels_without_fetch_and_refuses_replaced_tasks() {
    let mut p = picker(&[]);
    tasks(&mut p);
    assert_eq!(key(&mut p, "enter"), Effect::None);
    assert!(p.confirmation.is_some());
    assert_eq!(key(&mut p, "esc"), Effect::None);
    assert_eq!(p.note, "Cancelled; nothing changed");
    assert!(p.confirmation.is_none());
    assert_eq!(key(&mut p, "enter"), Effect::None);
    p.tasks.as_mut().unwrap().rows[0].identity = "local:replacement".into();
    assert_eq!(key(&mut p, "enter"), Effect::None);
    assert!(p.note.contains("Selected tasks changed"));
    assert!(p.confirmation.is_none());
}
