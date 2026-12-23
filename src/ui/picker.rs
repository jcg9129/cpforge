//! The switch picker shares the UI's terminal lifecycle, widgets and theme.
use std::path::Path;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};

use super::{documents::clean, theme::Theme};
use crate::{
    error::Error,
    names::Identifier,
    storage::{self, Record},
};

#[derive(Debug)]
struct Row {
    identity: String,
    title: String,
    status: String,
    tags: Vec<String>,
    activity: String,
    name: String,
}
#[derive(Debug, Default)]
struct Picker {
    rows: Vec<Row>,
    filter: String,
    selected: usize,
}
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Continue,
    Select(String),
    Cancel,
}
impl Picker {
    fn load(root: &Path) -> Result<Self, Error> {
        let (problems, _) = crate::organisation_read::problems(root)?;
        let mut rows = Vec::new();
        for problem in problems {
            let identity = &problem.selected.identity;
            let fields = problem.fields();
            let title = fields
                .and_then(|f| f.get("title"))
                .and_then(toml_edit::Item::as_str)
                .unwrap_or("");
            let tags =
                crate::organisation::tags(fields.and_then(|f| f.get("tags"))).unwrap_or_default();
            let fact = storage::facts::fact_path(
                identity.name(),
                &Identifier::new(storage::facts::SOLUTION_TARGET).expect("target"),
            );
            let mut activity =
                match storage::checked_path(root, &fact, false).map(storage::facts::read_fact) {
                    Ok(Record::Valid(fact)) => fact.finished_at,
                    _ => String::new(),
                };
            let fetch = storage::fetch::directory(root, identity.name()).join("status.toml");
            if let Ok(path) = storage::checked_path(root, &fetch, false) {
                if let Record::Valid(status) = storage::fetch::read_status(&path) {
                    let time = format!("{}.000Z", &status.attempted_at[..19]);
                    activity = activity.max(time);
                }
            }
            rows.push(Row {
                identity: identity.to_string(),
                title: title.into(),
                tags,
                status: problem.status().unwrap_or("unknown").into(),
                activity,
                name: identity.name().to_string(),
            });
        }
        rows.sort_by(|a, b| {
            b.activity
                .cmp(&a.activity)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Self {
            rows,
            ..Self::default()
        })
    }
    fn visible(&self) -> Vec<&Row> {
        let filter = self.filter.to_lowercase();
        self.rows
            .iter()
            .filter(|row| {
                row.identity.to_lowercase().contains(&filter)
                    || row.title.to_lowercase().contains(&filter)
                    || row
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&filter))
            })
            .collect()
    }
    fn key(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::Continue;
        }
        let count = self.visible().len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Action::Cancel,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Cancel;
            }
            KeyCode::Enter => {
                if let Some(row) = self.visible().get(self.selected) {
                    return Action::Select(row.identity.clone());
                }
            }
            KeyCode::Down => self.selected = (self.selected + 1).min(count.saturating_sub(1)),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Backspace => {
                self.filter.pop();
                self.selected = 0;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && self.filter.len() < 8192 =>
            {
                self.filter.push(c);
                self.selected = 0;
            }
            _ => {}
        }
        Action::Continue
    }
    fn draw(&self, frame: &mut Frame<'_>) {
        let theme = Theme::new(!crate::color::enabled());
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(frame.area());
        frame.render_widget(
            Paragraph::new(format!("Filter: {}", clean(&self.filter))).block(
                Block::default()
                    .title("Select problem")
                    .borders(Borders::ALL)
                    .border_style(theme.border()),
            ),
            areas[0],
        );
        let rows = self
            .visible()
            .iter()
            .map(|row| {
                ListItem::new(clean(&format!(
                    "{}  {}  {}",
                    row.identity, row.title, row.status
                )))
            })
            .collect::<Vec<_>>();
        let mut state = ListState::default().with_selected(Some(self.selected));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_style(theme.accent())
                .highlight_symbol("> ")
                .block(
                    Block::default()
                        .title("Problems · recent activity")
                        .borders(Borders::ALL)
                        .border_style(theme.border()),
                ),
            areas[1],
            &mut state,
        );
        frame.render_widget(
            Paragraph::new("Type to filter · Up/Down move · Enter select · Esc/q cancel")
                .style(theme.dim()),
            areas[2],
        );
    }
}

pub(super) fn run(root: &Path) -> Result<Option<String>, Error> {
    use super::*;
    let mut picker = Picker::load(root)?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    #[cfg(unix)]
    let _signals = SignalHandlers::install().map_err(ui_error)?;
    let _restore = Restore;
    enable_raw_mode().map_err(ui_error)?;
    crossterm::execute!(io::stderr(), EnterAlternateScreen, Hide).map_err(ui_error)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stderr())).map_err(ui_error)?;
    // Draw only after an event: an idle picker writes nothing to the terminal.
    let mut dirty = true;
    loop {
        #[cfg(unix)]
        if SIGNALS.exit_code().is_some() {
            return Ok(None);
        }
        if dirty {
            terminal
                .draw(|frame| picker.draw(frame))
                .map_err(ui_error)?;
            dirty = false;
        }
        let ready = match event::poll(std::time::Duration::from_millis(100)) {
            Ok(ready) => ready,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ui_error(error)),
        };
        if ready {
            let event = match event::read() {
                Ok(event) => event,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(ui_error(error)),
            };
            dirty = true;
            if let Event::Key(key) = event {
                match picker.key(key) {
                    Action::Select(identity) => return Ok(Some(identity)),
                    Action::Cancel => return Ok(None),
                    Action::Continue => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn picker() -> Picker {
        Picker {
            rows: vec![
                Row {
                    identity: "local:sum".into(),
                    title: "Sum".into(),
                    status: "new".into(),
                    tags: vec!["math".into()],
                    activity: String::new(),
                    name: "sum".into(),
                },
                Row {
                    identity: "cses:1068".into(),
                    title: "Weird Algorithm".into(),
                    status: "solved".into(),
                    tags: vec!["intro".into()],
                    activity: String::new(),
                    name: "1068".into(),
                },
            ],
            ..Picker::default()
        }
    }
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn filter_render_and_enter_select_the_visible_identity() {
        for filter in ["1068", "WEIRD", "intro"] {
            let mut picker = picker();
            for c in filter.chars() {
                assert_eq!(picker.key(key(KeyCode::Char(c))), Action::Continue);
            }
            let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
            terminal.draw(|frame| picker.draw(frame)).unwrap();
            let screen = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(
                screen.contains("cses:1068  Weird Algorithm  solved"),
                "{screen}"
            );
            assert!(!screen.contains("local:sum"), "{screen}");
            assert_eq!(
                picker.key(key(KeyCode::Enter)),
                Action::Select("cses:1068".into())
            );
        }
    }
    #[test]
    fn loading_orders_latest_run_or_fetch_then_problem_name() {
        use std::fs;
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let fixture = Fixture(
            std::env::temp_dir().join(format!("cpf-picker-{:032x}", u128::from_le_bytes(bits))),
        );
        let root = &fixture.0;
        for name in ["a", "b", "c", "d"] {
            let dir = root.join("problems").join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("problem.toml"),
                format!("schema=1\n[problem]\nid='local:{name}'\ntitle='{name}'\n"),
            )
            .unwrap();
        }
        let canonical = storage::paths::plain(&fs::canonicalize(root).unwrap());
        let root = &canonical;
        let fetch = root.join(".cpforge/fetch/b");
        fs::create_dir_all(&fetch).unwrap();
        fs::write(fetch.join("status.toml"), "schema=1\nattempted_at='2026-12-23T01:00:00Z'\noutcome='unchanged'\nrecovered=false\nreason=''\n").unwrap();
        let fact = storage::facts::FactRecord {
            epoch: storage::job::Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
            n: 0,
            job: storage::job::JobId::parse("20261223020000000-0123456789abcdef").unwrap(),
            finished_at: "2026-12-23T02:00:00.000Z".into(),
            verdict: crate::report::JobVerdict::Scored,
            source: [0; 32],
            tests: [0; 32],
            judge: None,
            capture_check: crate::jobs::CaptureCheck::Checked,
        };
        let path = root.join(storage::facts::fact_path(
            &Identifier::new("c").unwrap(),
            &Identifier::new("solution").unwrap(),
        ));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, fact.encode()).unwrap();
        let picker = Picker::load(root).unwrap();
        assert_eq!(
            picker
                .rows
                .iter()
                .map(|row| row.identity.as_str())
                .collect::<Vec<_>>(),
            ["local:c", "local:b", "local:a", "local:d"]
        );
    }

    #[test]
    fn cancellation_has_no_selection_effect() {
        for code in [KeyCode::Esc, KeyCode::Char('q')] {
            let mut picker = picker();
            picker.key(key(KeyCode::Char('s')));
            assert_eq!(picker.key(key(code)), Action::Cancel);
        }
    }
}
