//! Shared UI style grammar and palette resolution, including builds without the UI.
use super::{Diagnostic, EffectiveNode, MergedConfig, Origin, RawNode, Severity};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(usize)]
pub enum Role {
    Accent,
    Brand,
    Text,
    Dim,
    Border,
    Warning,
    Running,
    Selection,
    Solved,
    Trying,
    Review,
    Todo,
    Passed,
    Limit,
    Neutral,
    VerdictRunning,
    Failed,
    OverLimit,
    DiffReceived,
    DiffExpected,
}
impl Role {
    pub const ALL: [Self; 20] = [
        Self::Accent,
        Self::Brand,
        Self::Text,
        Self::Dim,
        Self::Border,
        Self::Warning,
        Self::Running,
        Self::Selection,
        Self::Solved,
        Self::Trying,
        Self::Review,
        Self::Todo,
        Self::Passed,
        Self::Limit,
        Self::Neutral,
        Self::VerdictRunning,
        Self::Failed,
        Self::OverLimit,
        Self::DiffReceived,
        Self::DiffExpected,
    ];
    pub fn name(self) -> &'static str {
        [
            "accent",
            "brand",
            "text",
            "dim",
            "border",
            "warning",
            "running",
            "selection",
            "solved",
            "trying",
            "review",
            "todo",
            "passed",
            "limit",
            "neutral",
            "verdict-running",
            "failed",
            "over-limit",
            "diff-received",
            "diff-expected",
        ][self as usize]
    }
    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }
}

// ANSI indices 0..15 have a single canonical spelling. In ratatui, ANSI white
// (7) is Gray, bright-black (8) is DarkGray, and bright-white (15) is White.
const NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright-black",
    "bright-red",
    "bright-green",
    "bright-yellow",
    "bright-blue",
    "bright-magenta",
    "bright-cyan",
    "bright-white",
];
const MODIFIERS: [&str; 5] = ["bold", "dim", "italic", "underline", "reverse"];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Ansi(u8),
    Indexed(u8),
    Rgb(u8, u8, u8),
    Default,
}
impl Color {
    fn parse(token: &str) -> Result<Self, String> {
        let token = match token {
            "gray" => "white",
            "dark-gray" => "bright-black",
            _ => token,
        };
        if token == "default" {
            return Ok(Self::Default);
        }
        if let Some(i) = NAMES.iter().position(|name| *name == token) {
            return Ok(Self::Ansi(i as u8));
        }
        if let Some(hex) = token.strip_prefix('#') {
            if hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                let rgb = u32::from_str_radix(hex, 16).expect("hex digits");
                return Ok(Self::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
            }
            return Err(format!("invalid RGB color {token:?}; expected #rrggbb"));
        }
        if !token.is_empty() && token.bytes().all(|c| c.is_ascii_digit()) {
            return token
                .parse::<u8>()
                .map(Self::Indexed)
                .map_err(|_| format!("color index {token:?} must be in 0..=255"));
        }
        Err(format!("invalid color or style token {token:?}"))
    }
    fn normalized(self) -> String {
        match self {
            Self::Ansi(i) => NAMES[usize::from(i)].into(),
            Self::Indexed(i) => i.to_string(),
            Self::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            Self::Default => "default".into(),
        }
    }
    #[cfg(feature = "ui")]
    fn ratatui(self) -> ratatui::style::Color {
        use ratatui::style::Color as C;
        match self {
            Self::Ansi(i) => [
                C::Black,
                C::Red,
                C::Green,
                C::Yellow,
                C::Blue,
                C::Magenta,
                C::Cyan,
                C::Gray,
                C::DarkGray,
                C::LightRed,
                C::LightGreen,
                C::LightYellow,
                C::LightBlue,
                C::LightMagenta,
                C::LightCyan,
                C::White,
            ][usize::from(i)],
            Self::Indexed(i) => C::Indexed(i),
            Self::Rgb(r, g, b) => C::Rgb(r, g, b),
            Self::Default => C::Reset,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    modifiers: u8,
}
impl Style {
    pub fn parse(text: &str) -> Result<Self, String> {
        let lower = text.to_ascii_lowercase();
        let tokens: Vec<_> = lower.split_whitespace().collect();
        if tokens.is_empty() {
            return Err("empty style; write none instead".into());
        }
        if tokens.contains(&"none") {
            return if tokens.len() == 1 {
                Ok(Self::default())
            } else {
                Err("none must stand alone".into())
            };
        }
        let mut style = Self::default();
        for token in tokens {
            if let Some(i) = MODIFIERS.iter().position(|name| *name == token) {
                let bit = 1 << i;
                if style.modifiers & bit != 0 {
                    return Err(format!("duplicate modifier {token:?}"));
                }
                style.modifiers |= bit;
            } else if let Some(color) = token.strip_prefix("bg:") {
                let color = Color::parse(color)?;
                if style.bg.replace(color).is_some() {
                    return Err("duplicate background color".into());
                }
            } else {
                let color = Color::parse(token)?;
                if style.fg.replace(color).is_some() {
                    return Err("duplicate foreground color".into());
                }
            }
        }
        Ok(style)
    }
    pub fn normalized(self) -> String {
        let mut tokens = Vec::new();
        if let Some(fg) = self.fg {
            tokens.push(fg.normalized());
        }
        if let Some(bg) = self.bg {
            tokens.push(format!("bg:{}", bg.normalized()));
        }
        for (i, name) in MODIFIERS.iter().enumerate() {
            if self.modifiers & (1 << i) != 0 {
                tokens.push((*name).into());
            }
        }
        if tokens.is_empty() {
            "none".into()
        } else {
            tokens.join(" ")
        }
    }
    #[cfg(feature = "ui")]
    pub fn ratatui(self) -> ratatui::style::Style {
        use ratatui::style::{Modifier as M, Style as S};
        let mut style = S::default();
        if let Some(fg) = self.fg {
            style = style.fg(fg.ratatui());
        }
        if let Some(bg) = self.bg {
            style = style.bg(bg.ratatui());
        }
        for (i, modifier) in [M::BOLD, M::DIM, M::ITALIC, M::UNDERLINED, M::REVERSED]
            .into_iter()
            .enumerate()
        {
            if self.modifiers & (1 << i) != 0 {
                style = style.add_modifier(modifier);
            }
        }
        style
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Preset {
    #[default]
    Dark,
    Light,
    Mono,
}
impl Preset {
    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Mono => "mono",
        }
    }
    fn parse(text: &str) -> Result<Self, String> {
        match text {
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            "mono" => Ok(Self::Mono),
            _ => Err(format!(
                "unknown theme preset {text:?}; expected dark, light or mono"
            )),
        }
    }
    pub fn palette(self, truecolor: bool) -> [Style; 20] {
        let mut styles = match self {
            Self::Dark => [
                "cyan bold",
                "black bg:cyan bold",
                "default",
                "white dim",
                "bright-black dim",
                "yellow bold",
                "blue bold",
                "bg:bright-black",
                "green",
                "yellow bold",
                "blue bold",
                "white dim",
                "bright-white bg:green bold",
                "bright-white bg:yellow bold",
                "bright-white bg:bright-black bold",
                "bright-white bg:blue bold",
                "bright-white bg:red bold",
                "red bold",
                "bright-white bg:red underline",
                "bright-white bg:green underline",
            ],
            Self::Light => [
                "blue bold",
                "bright-white bg:blue bold",
                "default",
                "bright-black dim",
                "bright-black dim",
                "magenta bold",
                "blue bold",
                "bg:254",
                "green",
                "magenta bold",
                "blue bold",
                "bright-black dim",
                "bright-white bg:green bold",
                "black bg:yellow bold",
                "bright-white bg:bright-black bold",
                "bright-white bg:blue bold",
                "bright-white bg:red bold",
                "red bold",
                "black bg:217 underline",
                "black bg:157 underline",
            ],
            Self::Mono => [
                "bold",
                "bold reverse",
                "none",
                "dim",
                "dim",
                "bold",
                "bold",
                "bold reverse",
                "none",
                "bold",
                "bold",
                "dim",
                "bold reverse",
                "bold reverse",
                "bold reverse",
                "bold reverse",
                "bold reverse",
                "bold",
                "underline reverse",
                "underline reverse",
            ],
        };
        if truecolor {
            match self {
                Self::Dark => {
                    styles[Role::Selection as usize] = "bg:#1e2830";
                    styles[Role::Passed as usize] = "bright-white bg:#1e4631 bold";
                    styles[Role::Limit as usize] = "bright-white bg:#53411d bold";
                    styles[Role::Failed as usize] = "bright-white bg:#52252d bold";
                    styles[Role::DiffReceived as usize] = "bright-white bg:#52252d underline";
                    styles[Role::DiffExpected as usize] = "bright-white bg:#1e4631 underline";
                }
                Self::Light => {
                    styles[Role::Selection as usize] = "bg:#dce6f0";
                    styles[Role::DiffReceived as usize] = "black bg:#f4c7ce underline";
                    styles[Role::DiffExpected as usize] = "black bg:#c6efce underline";
                }
                Self::Mono => {}
            }
        }
        styles.map(|s| Style::parse(s).expect("preset style"))
    }
}
#[derive(Clone, Debug, Default)]
pub struct UserTheme {
    pub preset: Preset,
    pub preset_origin: Option<Origin>,
    pub overrides: BTreeMap<Role, (Style, Origin)>,
}
impl UserTheme {
    pub fn resolve(&self, color_enabled: bool, truecolor: bool) -> [Style; 20] {
        if !color_enabled {
            return Preset::Mono.palette(false);
        }
        let mut palette = self.preset.palette(truecolor);
        for (role, (style, _)) in &self.overrides {
            palette[*role as usize] = *style;
        }
        palette
    }
    pub fn origin(&self, role: Role) -> Option<&Origin> {
        self.overrides.get(&role).map(|(_, origin)| origin)
    }
}
fn diagnostic(node: &RawNode, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        message: message.into(),
        origin: node.origin.clone(),
        second_origin: None,
    }
}
pub(super) fn validate(node: &RawNode) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    let Some(table) = node.table() else {
        return vec![diagnostic(node, "expected a theme table")];
    };
    for (key, value) in table {
        match key.as_str() {
            "preset" => match value.string() {
                Some(s) => {
                    if let Err(message) = Preset::parse(s) {
                        errors.push(diagnostic(value, message));
                    }
                }
                None => errors.push(diagnostic(value, "expected a preset string")),
            },
            "styles" => {
                if let Some(styles) = value.table() {
                    for (role, value) in styles {
                        if Role::parse(role).is_none() {
                            errors.push(diagnostic(
                                value,
                                super::sites::unknown_name(
                                    "theme role",
                                    role,
                                    Role::ALL.map(Role::name),
                                ),
                            ));
                        }
                        match value.string() {
                            Some(s) => {
                                if let Err(message) = Style::parse(s) {
                                    errors.push(diagnostic(value, message));
                                }
                            }
                            None => errors.push(diagnostic(value, "expected a style string")),
                        }
                    }
                } else {
                    errors.push(diagnostic(value, "expected a styles table"));
                }
            }
            _ => errors.push(diagnostic(value, "unknown UI theme setting")),
        }
    }
    errors
}
pub fn effective(merged: &MergedConfig) -> UserTheme {
    let mut result = UserTheme::default();
    if let Some(node) = merged.at(&["ui", "theme"]) {
        if let Some(preset) = node.get("preset") {
            result.preset = preset
                .string()
                .and_then(|s| Preset::parse(s).ok())
                .unwrap_or_default();
            result.preset_origin = Some(preset.origin.clone());
        }
        if let Some(styles) = node.get("styles").and_then(EffectiveNode::table) {
            for (name, node) in styles {
                if let (Some(role), Some(style)) = (
                    Role::parse(name),
                    node.string().and_then(|s| Style::parse(s).ok()),
                ) {
                    result.overrides.insert(role, (style, node.origin.clone()));
                }
            }
        }
    }
    result
}

/// Terminal capability affects preset backgrounds, never explicit RGB overrides.
pub fn truecolor(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("truecolor") || v.eq_ignore_ascii_case("24bit"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_grammar_all_colors_modifiers_and_normalization() {
        for (i, name) in NAMES.iter().enumerate() {
            for (prefix, background) in [("", false), ("bg:", true)] {
                let style = Style::parse(&format!("{prefix}{}", name.to_uppercase())).unwrap();
                assert_eq!(
                    if background { style.bg } else { style.fg },
                    Some(Color::Ansi(i as u8))
                );
                assert_eq!(style.normalized(), format!("{prefix}{name}"));
            }
        }
        for (text, normalized) in [
            ("gray", "white"),
            ("dark-gray", "bright-black"),
            ("BG:GRAY", "bg:white"),
            ("bg:dark-gray", "bg:bright-black"),
            ("000", "0"),
            ("255", "255"),
            ("#Ab12CD", "#ab12cd"),
            ("BG:DEFAULT", "bg:default"),
            ("default", "default"),
            ("NONE", "none"),
            (
                "REVERSE italic BOLD dim UNDERLINE bg:255 #AA0033",
                "#aa0033 bg:255 bold dim italic underline reverse",
            ),
            ("bg:0", "bg:0"),
            ("bg:#FFFFFF", "bg:#ffffff"),
        ] {
            let style = Style::parse(text).unwrap();
            assert_eq!(style.normalized(), normalized);
            assert_eq!(Style::parse(normalized).unwrap(), style);
        }
        for i in 0..=255 {
            assert_eq!(
                Style::parse(&i.to_string()).unwrap().fg,
                Some(Color::Indexed(i))
            );
        }
        for modifier in MODIFIERS {
            assert!(
                Style::parse(&format!("{modifier} {modifier}"))
                    .unwrap_err()
                    .contains("duplicate modifier")
            );
        }
    }

    #[test]
    fn theme_grammar_rejects_all_error_forms() {
        for (text, error) in [
            ("", "empty style"),
            ("   ", "empty style"),
            ("none bold", "stand alone"),
            ("red none", "stand alone"),
            ("none none", "stand alone"),
            ("red blue", "duplicate foreground"),
            ("default #123456", "duplicate foreground"),
            ("bg:red bg:default", "duplicate background"),
            ("bold BOLD", "duplicate modifier"),
            ("256", "0..=255"),
            ("bg:9999999999999999999999", "0..=255"),
            ("-1", "invalid color"),
            ("bg:", "invalid color"),
            ("bg:wat", "invalid color"),
            ("blink", "invalid color"),
            ("#123", "invalid RGB"),
            ("#12345g", "invalid RGB"),
            ("#ééé", "invalid RGB"),
            ("bg:#1234567", "invalid RGB"),
            ("rgb(1,2,3)", "invalid color"),
            ("1.5", "invalid color"),
        ] {
            assert!(Style::parse(text).unwrap_err().contains(error), "{text}");
        }
    }

    #[test]
    fn every_role_override_replaces_the_preset_and_forced_mono_ignores_all() {
        let origin = Origin {
            file: "user.toml".into(),
            line: Some(1),
            col: Some(1),
            key_path: "ui.theme.styles".into(),
            span: None,
        };
        let replacement = Style::parse("#123456 italic").unwrap();
        for preset in [Preset::Dark, Preset::Light, Preset::Mono] {
            let user = UserTheme {
                preset,
                overrides: Role::ALL
                    .into_iter()
                    .map(|role| (role, (replacement, origin.clone())))
                    .collect(),
                ..Default::default()
            };
            for rgb in [false, true] {
                assert_eq!(user.resolve(true, rgb), [replacement; 20]);
                assert_eq!(user.resolve(false, rgb), Preset::Mono.palette(false));
            }
        }
    }

    #[test]
    fn theme_presets_and_override_resolution() {
        let origin = Origin {
            file: "user.toml".into(),
            line: Some(3),
            col: Some(1),
            key_path: "ui.theme.styles.passed".into(),
            span: None,
        };
        let mut user = UserTheme::default();
        user.overrides.insert(
            Role::Passed,
            (Style::parse("none").unwrap(), origin.clone()),
        );
        user.overrides.insert(
            Role::Selection,
            (Style::parse("#123456 italic").unwrap(), origin),
        );
        assert_eq!(
            user.resolve(true, false)[Role::Passed as usize],
            Style::default()
        );
        assert_eq!(
            user.resolve(true, false)[Role::Selection as usize].normalized(),
            "#123456 italic"
        );
        assert_eq!(user.resolve(false, true), Preset::Mono.palette(false));
        user.preset = Preset::Mono;
        assert_eq!(
            user.resolve(true, true)[Role::Selection as usize].normalized(),
            "#123456 italic"
        );
        for rgb in [false, true] {
            assert_eq!(Preset::Mono.palette(rgb), Preset::Mono.palette(false));
            for style in Preset::Light.palette(rgb) {
                if style.bg.is_none() || style.bg == Some(Color::Default) {
                    assert!(!matches!(style.fg, Some(Color::Ansi(7 | 15))), "{style:?}");
                }
            }
        }
    }
}
