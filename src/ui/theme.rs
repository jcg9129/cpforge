//! Central theme tokens; monochrome uses modifiers and retains verdict labels.
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub no_color: bool,
}
impl Theme {
    fn color(self, color: Color, modifier: Modifier) -> Style {
        let style = Style::default().add_modifier(modifier);
        if self.no_color {
            style
        } else {
            style.fg(color)
        }
    }
    pub fn accent(self) -> Style {
        self.color(Color::Cyan, Modifier::BOLD)
    }
    pub fn text(self) -> Style {
        self.color(Color::White, Modifier::empty())
    }
    pub fn dim(self) -> Style {
        self.color(Color::Gray, Modifier::DIM)
    }
    pub fn faint(self) -> Style {
        self.color(Color::DarkGray, Modifier::DIM)
    }
    pub fn border(self) -> Style {
        self.color(Color::DarkGray, Modifier::empty())
    }
    pub fn selection(self) -> Style {
        self.accent().add_modifier(Modifier::REVERSED)
    }
    pub fn verdict(self, verdict: &str) -> Style {
        let color = match verdict {
            "passed" | "succeeded" => Color::Green,
            "wall_deadline" | "cpu_time_limit" | "session_limit" | "memory_limit" => {
                Color::Rgb(230, 170, 65)
            }
            "cancelled" | "not_run" | "unchecked" | "skipped" | "" => Color::Yellow,
            _ => Color::Red,
        };
        self.color(color, Modifier::BOLD)
    }
}
