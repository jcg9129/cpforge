//! Central theme tokens; monochrome retains chips through bold and reverse.
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub no_color: bool,
    pub ascii: bool,
    pub truecolor: bool,
    pub split: Option<u16>,
}
impl Theme {
    pub fn new(no_color: bool) -> Self {
        Self {
            no_color,
            ascii: false,
            truecolor: false,
            split: None,
        }
    }
    pub fn chip(self, verdict: &str) -> &'static str {
        let label = super::format::chip(verdict);
        if label == Glyphs::UNICODE.pending {
            self.glyphs().pending
        } else {
            label
        }
    }
    pub fn glyphs(self) -> Glyphs {
        if self.ascii {
            Glyphs::ASCII
        } else {
            Glyphs::UNICODE
        }
    }
    pub fn borders(self) -> ratatui::symbols::border::Set<'static> {
        if self.ascii {
            ASCII_BORDER
        } else {
            ratatui::symbols::border::PLAIN
        }
    }
    pub fn rounded_borders(self) -> ratatui::symbols::border::Set<'static> {
        if self.ascii {
            ASCII_BORDER
        } else {
            ratatui::symbols::border::ROUNDED
        }
    }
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
            Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else if self.truecolor {
            Style::default().bg(Color::Rgb(30, 40, 48))
        } else {
            Style::default().bg(Color::DarkGray)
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
            "passed" | "succeeded" | "OK" => {
                if self.truecolor {
                    Color::Rgb(30, 70, 49)
                } else {
                    Color::Green
                }
            }
            "wall_deadline" | "cpu_time_limit" | "session_limit" | "memory_limit" => {
                if self.truecolor {
                    Color::Rgb(83, 65, 29)
                } else {
                    Color::Yellow
                }
            }
            "cancelled" | "not_run" | "unchecked" | "skipped" | "" => Color::DarkGray,
            "running" => Color::Blue,
            _ => {
                if self.truecolor {
                    Color::Rgb(82, 37, 45)
                } else {
                    Color::Red
                }
            }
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
                .bg(match (received, self.truecolor) {
                    (true, true) => Color::Rgb(82, 37, 45),
                    (true, false) => Color::Red,
                    (false, true) => Color::Rgb(30, 70, 49),
                    (false, false) => Color::Green,
                })
                .add_modifier(Modifier::UNDERLINED)
        }
    }
}

/// All terminal drawing symbols live here. ASCII variants occupy one cell too.
#[derive(Clone, Copy, Debug)]
pub struct Glyphs {
    pub top: &'static str,
    pub vertical: &'static str,
    pub bottom: &'static str,
    pub left: &'static str,
    pub right: &'static str,
    pub folded: &'static str,
    pub expanded: &'static str,
    pub edited: &'static str,
    pub ellipsis: &'static str,
    pub missing: &'static str,
    pub title_separator: &'static str,
    pub minus: &'static str,
    pub check: &'static str,
    pub pending: &'static str,
    pub full: &'static str,
    pub empty: &'static str,
    pub spinner: [&'static str; 10],
    pub whitespace: char,
}
impl Glyphs {
    pub const ASCII: Self = Self {
        top: "+",
        vertical: "|",
        bottom: "+",
        left: "+",
        right: "+",
        folded: ">",
        expanded: "v",
        edited: "*",
        ellipsis: ".",
        missing: "<LF>",
        title_separator: "-",
        minus: "-",
        check: "ok",
        pending: " ..  ",
        full: "#",
        empty: "-",
        spinner: ["|", "/", "-", "\\", "|", "/", "-", "\\", "|", "/"],
        whitespace: '.',
    };
    pub const UNICODE: Self = Self {
        top: "┬",
        vertical: "│",
        bottom: "┴",
        left: "├",
        right: "┤",
        folded: "▸",
        expanded: "▾",
        edited: "●",
        ellipsis: "…",
        missing: "⏎",
        title_separator: "—",
        minus: "−",
        check: "✓",
        pending: " ··  ",
        full: "▰",
        empty: "▱",
        spinner: ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
        whitespace: '·',
    };
}
pub const ASCII_BORDER: ratatui::symbols::border::Set<'static> = ratatui::symbols::border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};
pub const ASCII_BARS: ratatui::symbols::bar::Set<'static> = ratatui::symbols::bar::Set {
    full: "#",
    seven_eighths: "#",
    three_quarters: "#",
    five_eighths: "#",
    half: "#",
    three_eighths: "#",
    one_quarter: "#",
    one_eighth: "#",
    empty: " ",
};
pub fn truecolor(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        value.eq_ignore_ascii_case("truecolor") || value.eq_ignore_ascii_case("24bit")
    })
}
pub fn ascii_mode(explicit: bool) -> bool {
    ascii_capabilities(
        explicit,
        std::env::var("TERM").ok().as_deref(),
        super::format::unicode(),
    )
}

fn ascii_capabilities(explicit: bool, term: Option<&str>, utf8: bool) -> bool {
    explicit || term == Some("linux") || !utf8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chips_selection_and_thresholds() {
        let theme = Theme::new(false);
        assert_ne!(theme.verdict("passed").bg, theme.verdict("wrong_answer").bg);
        assert_ne!(
            theme.verdict("wall_deadline").bg,
            theme.verdict("not_run").bg
        );
        assert!(theme.selection().bg.is_some());
        assert_eq!(theme.bar(Some(8), Some(10)), theme.accent());
        assert_eq!(theme.bar(Some(9), Some(10)), theme.warning());
        assert_eq!(theme.bar(Some(10), Some(10)).fg, Some(Color::Red));
        let mono = Theme::new(true);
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
    #[test]
    fn capabilities_and_ascii_symbols_are_deterministic() {
        assert!(ascii_capabilities(true, Some("xterm"), true));
        assert!(ascii_capabilities(false, Some("linux"), true));
        assert!(ascii_capabilities(false, Some("xterm"), false));
        assert!(!ascii_capabilities(false, Some("xterm"), true));
        assert!(format!("{:?}", Glyphs::ASCII).is_ascii());
    }
}
