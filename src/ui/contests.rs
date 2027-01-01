//! Contest discovery and task selection share the terminal lifecycle of switch.
mod state;
#[cfg(test)]
mod tests;
use super::{
    documents::clean,
    runner::{ProcessRunner, Request, RunnerEvent},
    theme::Theme,
};
use crate::{
    contests::interactive::{Session, Worker},
    error::Error,
    exit::ExitCode,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use state::{Effect, Picker};
use std::collections::VecDeque;

impl Picker {
    fn draw(&mut self, frame: &mut Frame<'_>, output: Option<&VecDeque<String>>, theme: Theme) {
        self.hits.clear();
        frame.render_widget(Block::default().style(theme.text()), frame.area());
        let areas = Layout::vertical([
            Constraint::Length(4),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(frame.area());
        self.page = usize::from(areas[1].height.saturating_sub(2)).max(1);
        let (title, query, selected, rows) = if let Some(output) = output {
            (
                "Fetch results".into(),
                "Fetching selected tasks".into(),
                0,
                output
                    .iter()
                    .skip(output.len().saturating_sub(self.page))
                    .map(|line| ListItem::new(clean(line)))
                    .collect(),
            )
        } else if let Some(tasks) = &self.tasks {
            let rows = tasks
                .visible()
                .into_iter()
                .map(|i| {
                    let row = &tasks.rows[i];
                    ListItem::new(clean(&format!(
                        "[{}] {}  {}",
                        if row.selected { 'x' } else { ' ' },
                        row.label,
                        row.title
                    )))
                })
                .collect::<Vec<_>>();
            (
                format!(
                    "Tasks · {} · {}/{} selected",
                    tasks.contest.title,
                    tasks.rows.iter().filter(|row| row.selected).count(),
                    tasks.rows.len()
                ),
                tasks.query_line(),
                tasks.search.selected,
                if tasks.loaded {
                    rows
                } else {
                    vec![ListItem::new("Loading tasks…")]
                },
            )
        } else {
            let zone = crate::organisation_dates::zone_for_dates(true);
            let entries = self.visible();
            let table = crate::contests::table(&entries, &zone);
            let mut rows = entries
                .iter()
                .zip(table.lines().skip(1))
                .map(|(entry, row)| {
                    let style = match entry.phase {
                        crate::contests::Phase::Running => theme.running(),
                        crate::contests::Phase::Upcoming => theme.warning(),
                        crate::contests::Phase::Ended => theme.dim(),
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("[{:^8}]", entry.phase.token()), style),
                        Span::raw(clean(row.get(9..).unwrap_or_default())),
                    ]))
                })
                .collect::<Vec<_>>();
            if self.loading_older {
                rows.push(ListItem::new("loading older contests…"));
            } else if rows.is_empty() && self.can_load() {
                rows.push(ListItem::new("search older contests (Enter)"));
            } else if rows.is_empty() {
                rows.push(ListItem::new("No contests match"));
            }
            (
                format!(
                    "Contests · {} · {} · {}",
                    self.session.args.site,
                    self.kind(),
                    self.age()
                ),
                self.search.line(crate::query::CONTEST_FIELDS),
                self.search.selected,
                rows,
            )
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(clean(&query)),
                Line::from(clean(
                    &self
                        .tasks
                        .as_ref()
                        .map(|tasks| tasks.contest.url.clone())
                        .or_else(|| {
                            self.visible()
                                .get(self.search.selected)
                                .map(|entry| entry.url.clone())
                        })
                        .unwrap_or_default(),
                )),
            ])
            .block(
                Block::default()
                    .title(clean(&title))
                    .borders(Borders::ALL)
                    .border_style(theme.border()),
            ),
            areas[0],
        );
        let mut selection = ListState::default().with_selected(Some(selected));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_style(theme.selection())
                .highlight_symbol("> ")
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(theme.border()),
                ),
            areas[1],
            &mut selection,
        );
        let row_area = super::mouse::inner(areas[1]);
        self.hits.rows(
            row_area,
            super::mouse::Target::ContestRow,
            selection.offset()..selection.offset() + usize::from(row_area.height),
        );
        let mut footer = self.bindings.hint().unwrap_or_else(|| {
            if !self.note.is_empty() {
                return self.note.clone();
            }
            let list_focus = self.tasks.as_ref().map_or(self.search.list_focus, |tasks| tasks.search.list_focus);
            if list_focus {
                "List focus · Tab edits query · letter/Space bindings active · arrows move".into()
            } else {
                "Query focus · printable keys type (including j/k/Space) · arrows move · Tab list shortcuts".into()
            }
        });
        if let Some(mode) = &self.bindings.mode {
            footer = format!("mode {mode} (Esc leaves) · {footer}");
        }
        frame.render_widget(Paragraph::new(clean(&footer)).style(theme.dim()), areas[2]);
        let context = self.context();
        let mut descriptors = super::actions::descriptors().to_vec();
        descriptors.sort_by_key(|d| match d.action {
            super::actions::Action::Actions => 0,
            super::actions::Action::Palette => 1,
            super::actions::Action::Help => 2,
            _ => 3,
        });
        let mut x = areas[2].x;
        let mut shown = Vec::new();
        for descriptor in descriptors.into_iter().filter(|d| d.applies(context)) {
            if shown.contains(&descriptor.action)
                || super::actions::pure_navigation(descriptor.action)
            {
                continue;
            }
            shown.push(descriptor.action);
            let key = self
                .bindings
                .hint_for(context, descriptor.action)
                .or_else(|| {
                    matches!(
                        descriptor.action,
                        super::actions::Action::Palette | super::actions::Action::Help
                    )
                    .then(|| {
                        self.bindings.hint_for(
                            super::actions::Context::Screen(super::state::Screen::Workspace),
                            descriptor.action,
                        )
                    })
                    .flatten()
                })
                .unwrap_or_default();
            let label = match descriptor.action {
                super::actions::Action::Actions => "Actions",
                super::actions::Action::Palette => "Commands",
                super::actions::Action::Help => "Help",
                _ => descriptor.label,
            };
            let text = format!(" {key} {label} ");
            let width = Line::from(text.clone()).width() as u16;
            if width > areas[2].right().saturating_sub(x) {
                continue;
            }
            let rect = ratatui::layout::Rect::new(x, areas[2].y + 1, width, 1);
            frame.render_widget(Paragraph::new(text).style(theme.accent()), rect);
            self.hits
                .add(rect, super::mouse::Target::Footer(descriptor.action), None);
            x += width;
        }
        if let Some(menu) = &self.menu {
            super::menu::draw_menu(menu, &self.hits, frame, frame.area(), theme);
        }
        let url = self
            .tasks
            .as_ref()
            .map(|tasks| tasks.contest.url.clone())
            .or_else(|| {
                self.visible()
                    .get(self.search.selected)
                    .map(|entry| entry.url.clone())
            });
        self.links.detect(frame.buffer_mut(), url.as_deref());
    }
}

pub(crate) fn run(session: Session) -> Result<ExitCode, Error> {
    use super::{
        CrosstermBackend, EnterAlternateScreen, Event, Hide, Restore, Terminal, bindings,
        crossterm, enable_raw_mode, event, io, restore, runner, ui_error,
    };
    #[cfg(unix)]
    use super::{SIGNALS, SignalHandlers};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let cwd = std::env::current_dir().map_err(|error| Error::Workspace(error.to_string()))?;
    let settings = bindings::load_settings(&cwd, session.config.clone())?;
    let theme = settings.theme;
    let hyperlinks = super::hyperlinks::enabled(
        settings.hyperlinks,
        theme.ascii,
        std::env::var("TERM").ok().as_deref(),
    );
    let bindings = bindings::Bindings::new(settings.keys);
    let runner = ProcessRunner {
        cwd,
        config: session.config.clone(),
    };
    let refresh = session.refresh;
    let mut picker = Picker::new(session.clone(), bindings);
    let worker = Worker::start(session);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    #[cfg(unix)]
    let _signals = SignalHandlers::install().map_err(ui_error)?;
    let _restore = Restore;
    enable_raw_mode().map_err(ui_error)?;
    crossterm::execute!(
        io::stderr(),
        EnterAlternateScreen,
        event::EnableMouseCapture,
        Hide
    )
    .map_err(ui_error)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stderr())).map_err(ui_error)?;
    let (events, incoming) = mpsc::channel();
    let mut job: Option<runner::RunningJob> = None;
    let mut output: Option<VecDeque<String>> = None;
    let mut finished: Option<ExitCode> = None;
    let mut switch_to: Option<String> = None;
    let mut fetch_code: Option<ExitCode> = None;
    let mut dirty = true;
    let mut browser_workers = super::Workers::new();
    let (browser_messages, browser_incoming) = mpsc::channel();
    let mut link_painter = super::hyperlinks::Painter::default();
    if refresh && let Some(request) = picker.request(Effect::Refresh) {
        worker.send(request);
    }
    loop {
        #[cfg(unix)]
        if let Some(code) = SIGNALS.exit_code() {
            return Ok(code);
        }
        while let Ok(note) = browser_incoming.try_recv() {
            picker.note = note;
            dirty = true;
        }
        while let Ok(response) = worker.responses.try_recv() {
            picker.response(response);
            dirty = true;
        }
        while let Ok(event) = incoming.try_recv() {
            dirty = true;
            let lines = output.get_or_insert_with(VecDeque::new);
            match event {
                RunnerEvent::Line(line) => {
                    if lines.len() == 500 {
                        lines.pop_front();
                    }
                    lines.push_back(clean(&String::from_utf8_lossy(&line)));
                }
                RunnerEvent::Error(error) => lines.push_back(error),
                RunnerEvent::Exited { code, .. } => {
                    job.take();
                    let code = exit_code(code);
                    let fetch_status = *fetch_code.get_or_insert(code);
                    if code == ExitCode::Success
                        && let Some(identity) = switch_to.take()
                    {
                        lines.push_back(format!("Switching to {identity}…"));
                        job = Some(
                            runner
                                .start_text(
                                    Request {
                                        problem: None,
                                        args: vec!["switch".into(), identity.into()],
                                    },
                                    events.clone(),
                                )
                                .map_err(ui_error)?,
                        );
                        continue;
                    }
                    finished = Some(fetch_status);
                    picker.note = if code == ExitCode::Success {
                        "Fetch finished · press any key to exit".into()
                    } else if fetch_status == ExitCode::Success {
                        format!(
                            "Fetched; switch failed (exit {}) · press any key to exit",
                            code as u8
                        )
                    } else {
                        format!(
                            "Fetch failed (exit {}) · press any key to exit",
                            fetch_status as u8
                        )
                    };
                }
            }
        }
        if output.is_none()
            && picker.background()
            && let Some(request) = picker.request(Effect::Older)
        {
            worker.send(request);
            dirty = true;
        }
        let context = picker.context();
        let pending = picker.bindings.hint().is_some();
        let targets = picker.bindings.timeout(context, Instant::now());
        dirty |= pending && picker.bindings.hint().is_none();
        let mut effect = if output.is_none() {
            picker.targets(targets)
        } else {
            Effect::None
        };
        if dirty {
            let buffer = terminal
                .draw(|frame| picker.draw(frame, output.as_ref(), theme))
                .map_err(ui_error)?
                .buffer
                .clone();
            link_painter
                .paint(terminal.backend_mut(), &buffer, &picker.links, hyperlinks)
                .map_err(ui_error)?;
            dirty = false;
        }
        let ready = match event::poll(Duration::from_millis(50)) {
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
            if let Event::Mouse(mouse) = event {
                if output.is_none() {
                    effect = picker.mouse(mouse);
                }
            } else if let Event::Key(key) = event {
                if key.kind == ratatui::crossterm::event::KeyEventKind::Release {
                    continue;
                }
                if let Some(code) = finished {
                    return Ok(code);
                }
                if output.is_some() {
                    if key.code == ratatui::crossterm::event::KeyCode::Esc
                        || (key.code == ratatui::crossterm::event::KeyCode::Char('c')
                            && key
                                .modifiers
                                .contains(ratatui::crossterm::event::KeyModifiers::CONTROL))
                    {
                        if let Some(job) = &job {
                            job.cancel();
                            picker.note = "Cancelling fetch…".into();
                        }
                    }
                } else {
                    effect = picker.key(key);
                }
            }
        }
        match effect {
            Effect::Quit => return Ok(ExitCode::Success),
            Effect::Fetch { args, first } => {
                switch_to = picker.session.switch.then_some(first);
                output = Some(VecDeque::new());
                picker.note = "Fetching… · Esc cancels".into();
                job = Some(
                    runner
                        .start_text(
                            Request {
                                problem: None,
                                args,
                            },
                            events.clone(),
                        )
                        .map_err(ui_error)?,
                );
                dirty = true;
            }
            Effect::OpenUrl(url) => {
                let cwd = runner.cwd.clone();
                let messages = browser_messages.clone();
                browser_workers.start(move |stop| {
                    let _ = messages.send(super::browser::open(&cwd, &url, &stop));
                });
            }
            Effect::None => {}
            other => {
                if let Some(request) = picker.request(other) {
                    worker.send(request);
                    dirty = true;
                }
            }
        }
    }
}

fn exit_code(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::Success,
        Some(1) => ExitCode::Failed,
        Some(2) => ExitCode::Usage,
        Some(3) => ExitCode::BuildFailed,
        Some(4) => ExitCode::NotVerified,
        Some(5) => ExitCode::CheckerFailed,
        Some(6 | 130) => ExitCode::Cancelled,
        Some(7) => ExitCode::Config,
        Some(8) => ExitCode::Workspace,
        Some(9) => ExitCode::Partial,
        Some(10) => ExitCode::Infrastructure,
        Some(11) => ExitCode::Delivery,
        Some(12) => ExitCode::Site,
        _ => ExitCode::Internal,
    }
}
