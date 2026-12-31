//! OSC 8 is a post-render annotation. Cell symbols and ratatui's diff stay plain.
//! Ratatui 0.30.2 / crossterm 0.29.0: repaint through Backend to retain cell styles.
use ratatui::text::Span;
use ratatui::{
    backend::{Backend, CrosstermBackend},
    buffer::Buffer,
    layout::Rect,
};
use std::{
    cell::RefCell,
    io::{self, Write},
};

#[derive(Clone, Debug)]
struct Link {
    area: Rect,
    url: String,
}
#[derive(Debug, Default)]
pub(super) struct Links(RefCell<Vec<Link>>);
impl Links {
    /// Inspect the final buffer, so clipped text and covering overlays cannot
    /// leave invisible click targets. Only URLs supplied by the view are linked.
    pub fn detect<'a>(&self, buffer: &Buffer, urls: impl IntoIterator<Item = &'a str>) {
        let mut links = self.0.borrow_mut();
        links.clear();
        for url in urls {
            if url.chars().any(char::is_control) {
                continue;
            }
            for y in buffer.area.y..buffer.area.bottom() {
                let mut x = buffer.area.x;
                while x < buffer.area.right() {
                    let start = x;
                    let mut end = x;
                    let mut remaining = url;
                    while end < buffer.area.right() && !remaining.is_empty() {
                        let symbol = buffer[(end, y)].symbol();
                        if symbol.is_empty() || !remaining.starts_with(symbol) {
                            break;
                        }
                        remaining = &remaining[symbol.len()..];
                        end = end.saturating_add(Span::raw(symbol).width().max(1) as u16);
                    }
                    let clipped = end == buffer.area.right()
                        || (end < buffer.area.right()
                            && matches!(buffer[(end, y)].symbol(), "…" | "." | "│" | "|"));
                    if (remaining.is_empty() || clipped)
                        && url.len() - remaining.len() > "https://".len()
                    {
                        links.push(Link {
                            area: Rect::new(start, y, end - start, 1),
                            url: url.into(),
                        });
                        x = end;
                    } else {
                        x += 1;
                    }
                }
            }
        }
    }
    pub fn at(&self, x: u16, y: u16) -> Option<String> {
        self.0
            .borrow()
            .iter()
            .find(|link| link.area.contains((x, y).into()))
            .map(|link| link.url.clone())
    }
}
pub(super) fn enabled(configured: bool, ascii: bool, term: Option<&str>) -> bool {
    configured && !ascii && term != Some("dumb")
}

#[derive(Debug, Default)]
pub(super) struct Painter {
    previous: Vec<Rect>,
}
impl Painter {
    /// Repaint old annotations as well as new ones: an unchanged cell may have
    /// lost its URL when a modal opened or the selected problem changed.
    pub fn paint<W: Write>(
        &mut self,
        backend: &mut CrosstermBackend<W>,
        buffer: &Buffer,
        links: &Links,
        enabled: bool,
    ) -> io::Result<()> {
        if self.previous.is_empty() && (!enabled || links.0.borrow().is_empty()) {
            return Ok(());
        }
        use ratatui::crossterm::{
            cursor::{RestorePosition, SavePosition},
            queue,
            style::Print,
        };
        queue!(backend, SavePosition)?;
        queue!(backend, Print("\x1b]8;;\x1b\\"))?;
        for area in self.previous.drain(..) {
            repaint(backend, buffer, area)?;
        }
        if enabled {
            for link in links.0.borrow().iter() {
                if super::browser::validate(&link.url).is_err() {
                    continue;
                }
                queue!(backend, Print(format!("\x1b]8;;{}\x1b\\", link.url)))?;
                repaint(backend, buffer, link.area)?;
                queue!(backend, Print("\x1b]8;;\x1b\\"))?;
                self.previous.push(link.area);
            }
        }
        queue!(backend, RestorePosition)?;
        Backend::flush(backend)
    }
}
fn repaint<W: Write>(
    backend: &mut CrosstermBackend<W>,
    buffer: &Buffer,
    area: Rect,
) -> io::Result<()> {
    let area = area.intersection(buffer.area);
    let mut cells = Vec::new();
    for y in area.y..area.bottom() {
        let mut x = area.x;
        while x < area.right() {
            let cell = &buffer[(x, y)];
            cells.push((x, y, cell));
            x += Span::raw(cell.symbol()).width().max(1) as u16;
        }
    }
    backend.draw(cells.into_iter())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        documents::{Problem, Submission},
        state::{Effect, Screen, State},
    };
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    };
    fn paint(painter: &mut Painter, buffer: &Buffer, links: &Links, enabled: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        painter
            .paint(
                &mut CrosstermBackend::new(&mut bytes),
                buffer,
                links,
                enabled,
            )
            .unwrap();
        bytes
    }
    #[test]
    fn osc8_annotations_preserve_buffer_cells_and_clip_to_visible_text() {
        let url = "https://example.test/long/path?one=1&two=2";
        for screen in [Screen::Workspace, Screen::Problem] {
            for ascii in [false, true] {
                for term in [Some("xterm-256color"), Some("dumb")] {
                    let mut state = State::new(true);
                    state.screen = screen;
                    state.ascii = ascii;
                    state.problems.push(Problem {
                        id: "local:p".into(),
                        url: Some(url.into()),
                        ..Problem::default()
                    });
                    state.selected = 1;
                    state.problem = Some("local:p".into());
                    state.mouse.preview = true;
                    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
                    terminal
                        .draw(|frame| crate::ui::view::view(&mut state, frame))
                        .unwrap();
                    let buffer = terminal.backend().buffer().clone();
                    assert!(
                        crate::ui::test_support::buffer_text(&buffer)
                            .contains("https://example.test/")
                    );
                    let mut painter = Painter::default();
                    assert!(paint(&mut painter, &buffer, &state.links, false).is_empty());
                    let is_enabled = enabled(true, ascii, term);
                    let bytes = paint(&mut painter, &buffer, &state.links, is_enabled);
                    assert_eq!(bytes.windows(5).any(|b| b == b"\x1b]8;;"), is_enabled);
                    if is_enabled {
                        assert!(
                            String::from_utf8_lossy(&bytes)
                                .contains(&format!("\x1b]8;;{url}\x1b\\"))
                        );
                    }
                    assert_eq!(&buffer, terminal.backend().buffer());
                    // A repaint with hyperlinks switched off clears prior links.
                    let cleared = paint(&mut painter, &buffer, &state.links, false);
                    assert_eq!(!cleared.is_empty(), is_enabled);
                    let link = state.links.0.borrow()[0].clone();
                    let effects = crate::ui::mouse::update(
                        &mut state,
                        MouseEvent {
                            kind: MouseEventKind::Down(MouseButton::Left),
                            column: link.area.x,
                            row: link.area.y,
                            modifiers: KeyModifiers::NONE,
                        },
                    );
                    assert!(
                        matches!(effects.as_slice(), [Effect::OpenUrl(target)] if target == url)
                    );
                }
            }
        }
        assert!(!enabled(false, false, Some("xterm")));
        let mut buffer = Buffer::empty(Rect::new(0, 0, 23, 1));
        buffer.set_string(0, 0, url, ratatui::style::Style::default());
        let links = Links::default();
        links.detect(&buffer, [url]);
        assert_eq!(links.0.borrow()[0].area.width, 23);
        assert_eq!(links.0.borrow()[0].url, url);
        let snapshot = buffer.clone();
        paint(&mut Painter::default(), &buffer, &links, true);
        assert_eq!(snapshot, buffer);
        buffer.reset(); // A covering overlay must remove the target.
        links.detect(&buffer, [url]);
        assert!(links.0.borrow().is_empty());
    }
    #[test]
    fn clicking_a_non_http_url_refuses_without_a_helper_or_osc_target() {
        let mut state = State::new(true);
        state.screen = Screen::Problem;
        state.problem = Some("local:p".into());
        state.problems.push(Problem {
            id: "local:p".into(),
            url: Some("file:///tmp/problem".into()),
            ..Problem::default()
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| crate::ui::view::view(&mut state, frame))
            .unwrap();
        let link = state.links.0.borrow()[0].clone();
        let effects = crate::ui::mouse::update(
            &mut state,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: link.area.x,
                row: link.area.y,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert!(effects.is_empty());
        assert!(state.note.contains("only http:// and https://"));
        let bytes = paint(
            &mut Painter::default(),
            terminal.backend().buffer(),
            &state.links,
            true,
        );
        assert!(!String::from_utf8_lossy(&bytes).contains("file:///"));
    }
    #[test]
    fn submission_url_is_shown_linked_and_clickable() {
        let url = "https://example.test/submit";
        let mut value: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../tests/fixtures/submit/submit.json"))
                .unwrap();
        value["submission"]["submit_url"] = serde_json::from_slice(
            &crate::report::wire::encode_native_summary(std::ffi::OsStr::new(url), 512),
        )
        .unwrap();
        let result =
            crate::ui::documents::submission(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(result.contains(url));
        assert_eq!(result.url.as_deref(), Some(url));
        let mut state = State::new(true);
        state.submission = Some(Submission {
            text: result.text,
            url: result.url,
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| crate::ui::view::view(&mut state, frame))
            .unwrap();
        assert!(crate::ui::test_support::buffer_text(terminal.backend().buffer()).contains(url));
        let link = state.links.0.borrow()[0].clone();
        assert_eq!(state.links.at(link.area.x, link.area.y), Some(url.into()));
    }
}
