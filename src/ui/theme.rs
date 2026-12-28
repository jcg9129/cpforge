//! Central theme tokens; each role has one fully resolved style.
use crate::config::theme::{Role, UserTheme};
use ratatui::style::Style;
#[cfg(test)]
use ratatui::style::{Color, Modifier};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub no_color: bool,
    pub ascii: bool,
    pub truecolor: bool,
    pub split: Option<u16>,
    pub palette: [Style; 20],
}
impl Theme {
    #[cfg(test)]
    pub fn new(no_color: bool) -> Self {
        Self::resolve(&UserTheme::default(), !no_color, false)
    }
    pub fn resolve(user: &UserTheme, color_enabled: bool, truecolor: bool) -> Self {
        Self {
            no_color: !color_enabled,
            ascii: false,
            truecolor,
            split: None,
            palette: user
                .resolve(color_enabled, truecolor)
                .map(|style| style.ratatui()),
        }
    }
    fn role(self, role: Role) -> Style {
        self.palette[role as usize]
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
    pub fn accent(self) -> Style {
        self.role(Role::Accent)
    }
    pub fn brand(self) -> Style {
        self.role(Role::Brand)
    }
    pub fn text(self) -> Style {
        self.role(Role::Text)
    }
    pub fn dim(self) -> Style {
        self.role(Role::Dim)
    }
    pub fn border(self) -> Style {
        self.role(Role::Border)
    }
    pub fn warning(self) -> Style {
        self.role(Role::Warning)
    }
    pub fn running(self) -> Style {
        self.role(Role::Running)
    }
    pub fn selection(self) -> Style {
        self.role(Role::Selection)
    }
    pub fn workflow(self, status: &str) -> Style {
        self.role(match status {
            "solved" => Role::Solved,
            "trying" => Role::Trying,
            "review" => Role::Review,
            _ => Role::Todo,
        })
    }
    pub fn verdict(self, verdict: &str) -> Style {
        self.role(match verdict {
            "passed" | "succeeded" | "OK" => Role::Passed,
            "wall_deadline" | "cpu_time_limit" | "session_limit" | "memory_limit" => Role::Limit,
            "cancelled" | "not_run" | "unchecked" | "skipped" | "" => Role::Neutral,
            "running" => Role::VerdictRunning,
            _ => Role::Failed,
        })
    }
    pub fn bar(self, wall: Option<u64>, limit: Option<u64>) -> Style {
        match (wall, limit) {
            (Some(wall), Some(limit)) if limit > 0 && wall >= limit => self.role(Role::OverLimit),
            (Some(wall), Some(limit))
                if limit > 0 && u128::from(wall) * 5 > u128::from(limit) * 4 =>
            {
                self.warning()
            }
            _ => self.accent(),
        }
    }
    pub fn difference(self, received: bool) -> Style {
        self.role(if received {
            Role::DiffReceived
        } else {
            Role::DiffExpected
        })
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
pub use crate::config::theme::truecolor;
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

#[cfg(test)]
mod preset_tests {
    use super::*;
    use crate::config::theme::{Preset, Role};

    #[test]
    fn dark_preserves_legacy_styles_with_terminal_default_text() {
        let fg = |c, m| Style::default().fg(c).add_modifier(m);
        let chip = |c| {
            Style::default()
                .fg(Color::White)
                .bg(c)
                .add_modifier(Modifier::BOLD)
        };
        for rgb in [false, true] {
            let good = if rgb {
                Color::Rgb(30, 70, 49)
            } else {
                Color::Green
            };
            let bad = if rgb {
                Color::Rgb(82, 37, 45)
            } else {
                Color::Red
            };
            let limit = if rgb {
                Color::Rgb(83, 65, 29)
            } else {
                Color::Yellow
            };
            let expected = [
                fg(Color::Cyan, Modifier::BOLD),
                fg(Color::Black, Modifier::BOLD).bg(Color::Cyan),
                Style::default().fg(Color::Reset),
                fg(Color::Gray, Modifier::DIM),
                fg(Color::DarkGray, Modifier::DIM),
                fg(Color::Yellow, Modifier::BOLD),
                fg(Color::Blue, Modifier::BOLD),
                Style::default().bg(if rgb {
                    Color::Rgb(30, 40, 48)
                } else {
                    Color::DarkGray
                }),
                fg(Color::Green, Modifier::empty()),
                fg(Color::Yellow, Modifier::BOLD),
                fg(Color::Blue, Modifier::BOLD),
                fg(Color::Gray, Modifier::DIM),
                chip(good),
                chip(limit),
                chip(Color::DarkGray),
                chip(Color::Blue),
                chip(bad),
                fg(Color::Red, Modifier::BOLD),
                fg(Color::White, Modifier::UNDERLINED).bg(bad),
                fg(Color::White, Modifier::UNDERLINED).bg(good),
            ];
            assert_eq!(
                Theme::resolve(&UserTheme::default(), true, rgb).palette,
                expected
            );
        }
    }

    #[test]
    fn mono_matches_legacy_no_color_and_roles_remain_independent() {
        let style = |m| Style::default().add_modifier(m);
        let b = Modifier::BOLD;
        let d = Modifier::DIM;
        let r = Modifier::REVERSED;
        let u = Modifier::UNDERLINED;
        let expected = [
            style(b),
            style(b | r),
            Style::default(),
            style(d),
            style(d),
            style(b),
            style(b),
            style(b | r),
            Style::default(),
            style(b),
            style(b),
            style(d),
            style(b | r),
            style(b | r),
            style(b | r),
            style(b | r),
            style(b | r),
            style(b),
            style(r | u),
            style(r | u),
        ];
        assert_eq!(Theme::new(true).palette, expected);
        let mut user = UserTheme {
            preset: Preset::Mono,
            ..Default::default()
        };
        let merged = crate::config::compose(&[], crate::config::Platform::Linux);
        let origin = merged.root.origin.clone();
        user.overrides.insert(
            Role::Passed,
            (crate::config::theme::Style::parse("none").unwrap(), origin),
        );
        let theme = Theme::resolve(&user, true, true);
        for verdict in ["passed", "succeeded", "OK"] {
            assert_eq!(theme.verdict(verdict), Style::default());
        }
        assert_eq!(theme.verdict("wrong_answer"), style(b | r));
        assert_eq!(Theme::resolve(&user, false, true).palette, expected);
    }
}
