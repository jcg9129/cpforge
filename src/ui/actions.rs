//! Stable UI vocabulary. Text editing is deliberately handled before bindings.
use super::{
    default_keys::{Row, Scope},
    state::Screen,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::{fmt, str::FromStr, sync::OnceLock};

pub use crate::config::key_action::{Action, Playback};

/// The character carries its case; Shift is redundant for printable keys.
/// BackTab is normalized to Shift-Tab, including terminals that omit Shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}
impl Key {
    pub fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        let (code, mut modifiers) = if code == KeyCode::BackTab {
            (KeyCode::Tab, modifiers | KeyModifiers::SHIFT)
        } else {
            (code, modifiers)
        };
        if matches!(code, KeyCode::Char(_)) {
            modifiers.remove(KeyModifiers::SHIFT);
        }
        Self { code, modifiers }
    }
    pub fn label(self) -> String {
        let mut label = String::new();
        for (modifier, prefix) in [
            (KeyModifiers::CONTROL, "Ctrl-"),
            (KeyModifiers::ALT, "Alt-"),
            (KeyModifiers::SHIFT, "Shift-"),
        ] {
            if self.modifiers.contains(modifier) {
                label.push_str(prefix);
            }
        }
        if self.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(self.code, KeyCode::Char(c) if c.is_uppercase())
        {
            label.push_str("Shift-");
        }
        let code = match self.code {
            KeyCode::Char(' ') => "Space".into(),
            KeyCode::Char(c) if self.modifiers.contains(KeyModifiers::CONTROL) => {
                c.to_uppercase().collect()
            }
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::Up => "Up".into(),
            KeyCode::Down => "Down".into(),
            KeyCode::Left => "Left".into(),
            KeyCode::Right => "Right".into(),
            KeyCode::PageUp => "PgUp".into(),
            KeyCode::PageDown => "PgDn".into(),
            _ => self.to_string().to_uppercase(),
        };
        label.push_str(&code);
        label
    }
}
impl From<KeyEvent> for Key {
    fn from(event: KeyEvent) -> Self {
        let mut modifiers = event.modifiers;
        // Crossterm represents reverse Tab with BackTab. Preserve the old
        // code-only handling of a literal Tab event carrying a Shift flag.
        if event.code == KeyCode::Tab {
            modifiers.remove(KeyModifiers::SHIFT);
        }
        Self::new(event.code, modifiers)
    }
}
impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, name) in [
            (KeyModifiers::CONTROL, "ctrl-"),
            (KeyModifiers::ALT, "alt-"),
            (KeyModifiers::SHIFT, "shift-"),
        ] {
            if self.modifiers.contains(modifier) {
                f.write_str(name)?;
            }
        }
        match self.code {
            KeyCode::Char(' ') => f.write_str("space"),
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::Enter => f.write_str("enter"),
            KeyCode::Esc => f.write_str("esc"),
            KeyCode::Backspace => f.write_str("backspace"),
            KeyCode::Tab => f.write_str("tab"),
            KeyCode::Up => f.write_str("up"),
            KeyCode::Down => f.write_str("down"),
            KeyCode::Left => f.write_str("left"),
            KeyCode::Right => f.write_str("right"),
            KeyCode::PageUp => f.write_str("pgup"),
            KeyCode::PageDown => f.write_str("pgdn"),
            KeyCode::Home => f.write_str("home"),
            KeyCode::End => f.write_str("end"),
            KeyCode::Insert => f.write_str("insert"),
            KeyCode::Delete => f.write_str("delete"),
            KeyCode::F(n) => write!(f, "f{n}"),
            _ => Err(fmt::Error),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseKeyError;
impl fmt::Display for ParseKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid UI key")
    }
}
impl std::error::Error for ParseKeyError {}
impl FromStr for Key {
    type Err = ParseKeyError;
    fn from_str(mut text: &str) -> Result<Self, Self::Err> {
        // Accept modifier permutations and normalize them when displaying.
        // Configuration spelling is checked separately by valid_key.
        let mut modifiers = KeyModifiers::NONE;
        while let Some((prefix, modifier)) = [
            ("ctrl-", KeyModifiers::CONTROL),
            ("alt-", KeyModifiers::ALT),
            ("shift-", KeyModifiers::SHIFT),
        ]
        .into_iter()
        .find(|(prefix, _)| text.starts_with(prefix))
        {
            if modifiers.contains(modifier) {
                return Err(ParseKeyError);
            }
            modifiers.insert(modifier);
            text = &text[prefix.len()..];
        }
        let code = match text {
            "space" => KeyCode::Char(' '),
            "enter" => KeyCode::Enter,
            "esc" => KeyCode::Esc,
            "backspace" => KeyCode::Backspace,
            "tab" => KeyCode::Tab,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "pgup" => KeyCode::PageUp,
            "pgdn" => KeyCode::PageDown,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "insert" => KeyCode::Insert,
            "delete" => KeyCode::Delete,
            _ => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if !c.is_control() && !c.is_whitespace() => KeyCode::Char(c),
                    _ => {
                        let number = text.strip_prefix('f').ok_or(ParseKeyError)?;
                        if number.starts_with('0')
                            || !number.bytes().all(|byte| byte.is_ascii_digit())
                        {
                            return Err(ParseKeyError);
                        }
                        let n: u8 = number.parse().map_err(|_| ParseKeyError)?;
                        if !(1..=24).contains(&n) {
                            return Err(ParseKeyError);
                        }
                        KeyCode::F(n)
                    }
                }
            }
        };
        // Case is explicit, rather than a second spelling such as shift-t.
        if matches!(code, KeyCode::Char(_)) && modifiers.contains(KeyModifiers::SHIFT) {
            return Err(ParseKeyError);
        }
        Ok(Self::new(code, modifiers))
    }
}

pub use crate::config::key_context::Context;

#[derive(Clone, Copy, Debug)]
struct Binding {
    scope: Scope,
    key: Key,
    action: Action,
}

/// Parsed default rows. User layers are applied by the effective binding map.
#[derive(Debug)]
pub struct KeyMap {
    bindings: Vec<Binding>,
    groups: &'static [Row],
}
impl Default for KeyMap {
    fn default() -> Self {
        let groups = super::default_keys::rows();
        let bindings = groups
            .iter()
            .flat_map(|row| {
                row.bindings.iter().filter_map(move |(key, action)| {
                    Some(Binding {
                        scope: row.scope,
                        key: key.parse().ok()?,
                        action: *action,
                    })
                })
            })
            .collect();
        Self { bindings, groups }
    }
}
impl KeyMap {
    pub fn defaults() -> &'static Self {
        static DEFAULTS: OnceLock<KeyMap> = OnceLock::new();
        DEFAULTS.get_or_init(Self::default)
    }
    pub fn groups(&self) -> &'static [Row] {
        self.groups
    }
    pub fn resolve(&self, screen: Screen, key: Key) -> Option<Action> {
        self.resolve_context(Context::Screen(screen), key)
    }
    pub fn resolve_context(&self, context: Context, key: Key) -> Option<Action> {
        self.resolve_context_without(context, key, &|_, _| false)
    }
    pub fn resolve_context_without(
        &self,
        context: Context,
        key: Key,
        blocked: &dyn Fn(Scope, Key) -> bool,
    ) -> Option<Action> {
        if matches!(context, Context::Screen(Screen::Stress))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            return self.resolve_context_without(Context::StressControl, key, blocked);
        }
        let lookup = |candidate: Key, global: bool| {
            self.bindings.iter().filter(|binding| !blocked(binding.scope, binding.key)).find_map(|binding| {
                let applies = match binding.scope {
                    Scope::Context(bound) => bound == context,
                    Scope::Global => global,
                    Scope::Screens(screens) => global && matches!(context, Context::Screen(screen) if screens.contains(&screen)),
                };
                (applies && binding.key == candidate).then_some(binding.action)
            })
        };
        // Historically Ctrl-modified letters fall through to code-only screen
        // shortcuts, except Ctrl-P/C and the palette's Ctrl-F/Up/Down.
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let global = matches!(
            context,
            Context::Screen(_) | Context::StressControl | Context::Help
        );
        // Preserve exact modified bindings before the legacy modifier fallback.
        if let Some(action) = lookup(key, global) {
            return Some(action);
        }
        let mut candidate = key;
        candidate.modifiers.remove(
            KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META,
        );
        if candidate.code != KeyCode::Tab {
            candidate.modifiers.remove(KeyModifiers::SHIFT);
        }
        if let Some(action) = lookup(candidate, global) {
            return Some(action);
        }
        if control
            && (context == Context::StressForm
                || (matches!(context, Context::Palette | Context::PaletteConfirm)
                    && matches!(key.code, KeyCode::Char(_))))
        {
            return None;
        }
        candidate.modifiers.remove(KeyModifiers::CONTROL);
        if context == Context::StressControl {
            return self.bindings.iter().filter(|binding| !blocked(binding.scope, binding.key)).find_map(|binding| {
                let global = binding.scope == Scope::Global
                    || matches!(binding.scope, Scope::Screens(screens) if screens.contains(&Screen::Stress));
                let allowed = !matches!(binding.action, Action::Move { .. } | Action::Back);
                (global && allowed && binding.key == candidate).then_some(binding.action)
            });
        }
        lookup(candidate, global)
    }
}
