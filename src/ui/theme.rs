//! Central theme tokens; monochrome retains chips through bold and reverse.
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
    pub fn brand(self) -> Style {
        if self.no_color {
            self.accent().add_modifier(Modifier::REVERSED)
        } else {
            self.accent().fg(Color::Black).bg(Color::Cyan)
        }
    }
    pub fn text(self) -> Style {
        self.color(Color::White, Modifier::empty())
    }
    pub fn dim(self) -> Style {
        self.color(Color::Gray, Modifier::DIM)
    }
    pub fn border(self) -> Style {
        self.color(Color::DarkGray, Modifier::DIM)
    }
    pub fn warning(self) -> Style {
        self.color(Color::Yellow, Modifier::BOLD)
    }
    pub fn running(self) -> Style {
        self.color(Color::Blue, Modifier::BOLD)
    }
    pub fn selection(self) -> Style {
        if self.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(Color::Rgb(30, 40, 48))
        }
    }
    pub fn workflow(self, status: &str) -> Style {
        match status {
            "solved" => self.color(Color::Green, Modifier::empty()),
            "trying" => self.warning(),
            "review" => self.running(),
            _ => self.dim(),
        }
    }
    pub fn verdict(self, verdict: &str) -> Style {
        let color = match verdict {
            "passed" | "succeeded" | "OK" => Color::Rgb(35, 105, 65),
            "wall_deadline" | "cpu_time_limit" | "session_limit" | "memory_limit" => {
                Color::Rgb(145, 95, 20)
            }
            "cancelled" | "not_run" | "unchecked" | "skipped" | "" => Color::DarkGray,
            "running" => Color::Blue,
            _ => Color::Rgb(145, 45, 55),
        };
        if self.no_color {
            Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default()
                .fg(Color::White)
                .bg(color)
                .add_modifier(Modifier::BOLD)
        }
    }
    pub fn bar(self, wall: Option<u64>, limit: Option<u64>) -> Style {
        match (wall, limit) {
            (Some(wall), Some(limit)) if limit > 0 && wall >= limit => {
                self.color(Color::Red, Modifier::BOLD)
            }
            (Some(wall), Some(limit))
                if limit > 0 && u128::from(wall) * 5 > u128::from(limit) * 4 =>
            {
                self.warning()
            }
            _ => self.accent(),
        }
    }
    pub fn difference(self, received: bool) -> Style {
        if self.no_color {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::UNDERLINED)
        } else {
            self.text()
                .bg(if received {
                    Color::Rgb(100, 35, 45)
                } else {
                    Color::Rgb(25, 80, 50)
                })
                .add_modifier(Modifier::UNDERLINED)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chips_selection_and_thresholds() {
        let theme = Theme { no_color: false };
        assert_ne!(theme.verdict("passed").bg, theme.verdict("wrong_answer").bg);
        assert_ne!(
            theme.verdict("wall_deadline").bg,
            theme.verdict("not_run").bg
        );
        assert!(theme.selection().bg.is_some());
        assert_eq!(theme.bar(Some(8), Some(10)), theme.accent());
        assert_eq!(theme.bar(Some(9), Some(10)), theme.warning());
        assert_eq!(theme.bar(Some(10), Some(10)).fg, Some(Color::Red));
        let mono = Theme { no_color: true };
        for style in [
            mono.brand(),
            mono.verdict("passed"),
            mono.verdict("wrong_answer"),
        ] {
            assert!(
                style
                    .add_modifier
                    .contains(Modifier::BOLD | Modifier::REVERSED)
            );
            assert!(style.fg.is_none() && style.bg.is_none());
        }
        assert_eq!(mono.workflow("todo"), mono.dim());
        assert_ne!(theme.difference(false).bg, theme.difference(true).bg);
    }
}
