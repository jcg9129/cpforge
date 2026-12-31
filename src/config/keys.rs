//! User-only declarative UI bindings, validated before terminal setup.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Diagnostic, EffectiveNode, EffectiveValue, MergedConfig, Origin, OverlayRole, RawNode,
    RawValue, Severity,
};
use super::{key_action::Action, key_actions as action_config};

pub const SCREENS: &[&str] = &[
    "workspace",
    "problem",
    "live",
    "history",
    "comparison",
    "palette_result",
    "stress",
    "transcript",
    "guided",
    "picker",
    "contests",
    "tasks",
];
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Action(Action),
    Command(String),
    Mode(String),
    None,
}
impl Target {
    #[cfg(feature = "ui")]
    pub fn label(&self) -> String {
        match self {
            Self::Action(action) => action.name().into(),
            Self::Command(name) => format!("command {name}"),
            Self::Mode(name) => format!("mode {name}"),
            Self::None => "none".into(),
        }
    }
    #[cfg(feature = "ui")]
    pub fn description(&self) -> String {
        match self {
            Self::Action(action) => action.description().into(),
            _ => self.label(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub scope: String,
    pub keys: Vec<String>,
    pub target: Target,
    pub origin: Origin,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserKeys {
    pub leader: Option<String>,
    pub bindings: Vec<Binding>,
    pub modes: BTreeMap<String, Origin>,
}
fn diagnostic(node: &RawNode, path: &str, message: impl Into<String>) -> Diagnostic {
    let mut origin = node.origin.clone();
    if !path.is_empty() {
        if let Some(child) = node.get(path) {
            origin = child.origin.clone();
        } else {
            origin.key_path.push('.');
            origin.key_path.push_str(path);
        }
    }
    Diagnostic {
        severity: Severity::Error,
        message: message.into(),
        origin,
        second_origin: None,
    }
}
// Configuration diagnostics are built once at load time; boxing them would
// only complicate the shared collector.
#[allow(clippy::result_large_err)]
fn target(node: &RawNode) -> Result<Target, Diagnostic> {
    if let Some(name) = node.string() {
        return if name == "none" {
            Ok(Target::None)
        } else {
            action_config::parse(name, None)
                .map(Target::Action)
                .map_err(|(_, message)| diagnostic(node, "", message))
        };
    }
    let entries = node
        .table()
        .ok_or_else(|| diagnostic(node, "", "expected action name or binding table"))?;
    if let Some(action) = entries.get("action") {
        let name = action
            .string()
            .ok_or_else(|| diagnostic(action, "", "expected action name"))?;
        return action_config::parse(name, Some(node))
            .map(Target::Action)
            .map_err(|(path, message)| diagnostic(node, &path, message));
    }
    for (field, constructor) in [
        ("command", Target::Command as fn(String) -> Target),
        ("mode", Target::Mode),
    ] {
        if let Some(value) = entries.get(field) {
            if let Some(extra) = entries.keys().find(|key| key.as_str() != field) {
                return Err(diagnostic(node, extra, "unexpected binding field"));
            }
            let name = value
                .string()
                .filter(|name| super::syntax::name_valid(name, false))
                .ok_or_else(|| diagnostic(value, "", format!("expected a valid {field} name")))?;
            return Ok(constructor(name.into()));
        }
    }
    Err(diagnostic(
        node,
        "",
        "binding requires action, command or mode",
    ))
}
fn sequence(text: &str, leader: Option<String>, allow_leader: bool) -> Result<Vec<String>, String> {
    let words: Vec<_> = text.split(' ').collect();
    if words.len() > 4 {
        return Err("key sequence is longer than 4 keys".into());
    }
    words
        .into_iter()
        .map(|word| {
            if word == "leader" {
                leader
                    .clone()
                    .or_else(|| allow_leader.then(|| "leader".into()))
                    .ok_or_else(|| "leader used without ui.keys.leader set".into())
            } else {
                if !valid_key(word) {
                    return Err("invalid canonical key text".into());
                }
                Ok(word.to_owned())
            }
        })
        .collect()
}

/// Phase 1 checks every branch, including inactive platform overlays.
pub(super) fn validate(ui: &mut RawNode) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    let Some(table) = ui.table() else {
        return vec![diagnostic(ui, "", "expected a table")];
    };
    for (name, value) in table {
        match name.as_str() {
            "keys" => {}
            "theme" => errors.extend(super::theme::validate(value)),
            "bell" | "hyperlinks" if matches!(value.value, RawValue::Boolean(_)) => {}
            "bell" | "hyperlinks" => errors.push(diagnostic(value, "", "expected a boolean")),
            "tabs" => {
                if let Some(tabs) = value.table() {
                    for (key, node) in tabs {
                        if key != "max_running" {
                            errors.push(diagnostic(node, "", "unknown UI tabs setting"));
                        } else if !matches!(node.value, RawValue::Integer(1..=9)) {
                            errors.push(diagnostic(node, "", "expected an integer in 1..=9"));
                        }
                    }
                } else {
                    errors.push(diagnostic(value, "", "expected a table"));
                }
            }
            _ => errors.push(diagnostic(value, "", "unknown UI setting")),
        }
    }
    if let RawValue::Table(table) = &mut ui.value {
        if let Some(keys) = table.get_mut("keys") {
            validate_keys(keys, false, &mut errors);
        }
    }
    errors
}
fn validate_keys(keys: &mut RawNode, overlaid: bool, errors: &mut Vec<Diagnostic>) {
    let RawValue::Table(table) = &mut keys.value else {
        errors.push(diagnostic(keys, "", "expected a table"));
        return;
    };
    for (scope, node) in table {
        if super::syntax::overlay(scope) && !overlaid {
            node.overlay = Some(OverlayRole::Site);
            validate_keys(node, true, errors);
        } else if scope == "leader" {
            if node
                .string()
                .and_then(|text| sequence(text, None, false).ok())
                .is_none_or(|keys| keys.len() != 1)
            {
                errors.push(diagnostic(node, "", "expected one canonical leader key"));
            }
        } else if scope == "mode" {
            if let Some(modes) = node.table() {
                for (name, table) in modes {
                    if !super::syntax::name_valid(name, true) {
                        errors.push(diagnostic(table, "", "invalid mode name"));
                    }
                    validate_table(table, true, errors);
                }
            } else {
                errors.push(diagnostic(node, "", "expected mode tables"));
            }
        } else if scope == "global" || SCREENS.contains(&scope.as_str()) {
            validate_table(node, false, errors);
        } else {
            errors.push(diagnostic(node, "", "unknown screen or key scope"));
        }
    }
}
fn validate_table(table: &RawNode, mode: bool, errors: &mut Vec<Diagnostic>) {
    let Some(entries) = table.table() else {
        errors.push(diagnostic(table, "", "expected a key table"));
        return;
    };
    for (text, value) in entries {
        match sequence(text, None, true) {
            Ok(keys) if mode && keys.iter().any(|key| key == "esc") => {
                errors.push(diagnostic(value, "", "Esc cannot be bound inside a mode"))
            }
            Ok(_) => {}
            Err(message) => errors.push(diagnostic(value, "", message)),
        }
        if let Err(error) = target(value) {
            errors.push(error);
        }
    }
}
fn raw(node: &EffectiveNode) -> RawNode {
    let value = match &node.value {
        EffectiveValue::Table(entries) => RawValue::Table(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), raw(value)))
                .collect(),
        ),
        EffectiveValue::Array(entries) => RawValue::Array(entries.iter().map(raw).collect()),
        EffectiveValue::Scalar(value) => value.clone(),
    };
    RawNode {
        value,
        origin: node.origin.clone(),
        invalid: false,
        typed: None,
        overlay: None,
        rejected: false,
    }
}

/// Phase 2 checks expanded sequences and references against resolved commands.
pub fn effective(merged: &MergedConfig) -> (UserKeys, Vec<Diagnostic>) {
    let mut result = UserKeys::default();
    let mut errors = Vec::new();
    let Some(node) = merged.at(&["ui", "keys"]) else {
        return (result, errors);
    };
    let keys = raw(node);
    let Some(scopes) = keys.table() else {
        return (result, errors);
    };
    result.leader = keys
        .get("leader")
        .and_then(RawNode::string)
        .filter(|key| valid_key(key))
        .map(str::to_owned);
    for (scope, table) in scopes {
        if scope == "mode" {
            if let Some(modes) = table.table() {
                for (name, table) in modes {
                    result.modes.insert(name.clone(), table.origin.clone());
                    read_table(&format!("mode.{name}"), table, &mut result, &mut errors);
                }
            }
        } else if scope == "global" || SCREENS.contains(&scope.as_str()) {
            read_table(scope, table, &mut result, &mut errors);
        }
    }
    for binding in result
        .bindings
        .iter()
        .filter(|binding| binding.target != Target::None && binding.keys.len() > 1)
    {
        let first = &binding.keys[0];
        let replaced = result
            .bindings
            .iter()
            .any(|entry| entry.scope == binding.scope && entry.keys == [first.as_str()]);
        if replaced {
            continue;
        }
        let ambiguous = super::key_defaults::rows().iter().any(|row| {
            let same_scope = match row.scope {
                super::key_defaults::Scope::Global => binding.scope == "global",
                super::key_defaults::Scope::Context(context) => {
                    binding.scope == context.scope_name()
                }
                super::key_defaults::Scope::Screens(screens) => {
                    screens.iter().any(|screen| binding.scope == screen.name())
                }
            };
            same_scope && row.bindings.iter().any(|(key, _)| *key == first.as_str())
        });
        if ambiguous {
            errors.push(Diagnostic { severity: Severity::Error,
                message: format!("ambiguous sequence prefix with default binding {first:?}; unbind it in this scope"),
                origin: binding.origin.clone(), second_origin: None });
        }
    }
    let mut referenced = BTreeSet::new();
    for binding in &result.bindings {
        let message = match &binding.target {
            Target::Mode(name) => {
                referenced.insert(name.as_str());
                (!result.modes.contains_key(name)).then(|| format!("mode {name:?} is not defined"))
            }
            Target::Command(name) => (!merged
                .commands()
                .is_some_and(|commands| commands.contains_key(name)))
            .then(|| format!("command {name:?} is not in [commands]")),
            _ => None,
        };
        if let Some(message) = message {
            let field = if matches!(binding.target, Target::Mode(_)) {
                "mode"
            } else {
                "command"
            };
            let mut origin = binding.origin.clone();
            origin.key_path.push('.');
            origin.key_path.push_str(field);
            errors.push(Diagnostic {
                severity: Severity::Error,
                message,
                origin,
                second_origin: None,
            });
        }
    }
    for (name, origin) in &result.modes {
        if !referenced.contains(name.as_str()) {
            errors.push(Diagnostic {
                severity: Severity::Warning,
                message: format!("mode {name:?} is never referenced"),
                origin: origin.clone(),
                second_origin: None,
            });
        }
    }
    (result, errors)
}
fn read_table(scope: &str, table: &RawNode, result: &mut UserKeys, errors: &mut Vec<Diagnostic>) {
    let Some(entries) = table.table() else {
        return;
    };
    let start = result.bindings.len();
    for (text, value) in entries {
        let keys = match sequence(text, result.leader.clone(), false) {
            Ok(keys) => keys,
            Err(message) => {
                errors.push(diagnostic(value, "", message));
                continue;
            }
        };
        let Ok(target) = target(value) else {
            continue;
        };
        if scope.starts_with("mode.") && keys.iter().any(|key| key == "esc") {
            errors.push(diagnostic(value, "", "Esc cannot be bound inside a mode"));
        }
        for previous in &result.bindings[start..] {
            if previous.keys == keys
                || (previous.target != Target::None
                    && target != Target::None
                    && (previous.keys.starts_with(&keys) || keys.starts_with(&previous.keys)))
            {
                errors.push(Diagnostic {
                    severity: Severity::Error,
                    message: if previous.keys == keys {
                        "duplicate key binding"
                    } else {
                        "ambiguous sequence prefix"
                    }
                    .into(),
                    origin: value.origin.clone(),
                    second_origin: Some(previous.origin.clone()),
                });
            }
        }
        result.bindings.push(Binding {
            scope: scope.into(),
            keys,
            target,
            origin: value.origin.clone(),
        });
    }
}

/// W4b canonical text grammar; independent of the optional terminal dependency.
pub fn valid_key(mut text: &str) -> bool {
    // Modifiers may come in any order (`alt-ctrl-q` = `ctrl-alt-q`), as the
    // terminal key parser accepts and normalises them; each at most once.
    let mut modifiers = [false; 3];
    for _ in 0..3 {
        let Some((index, prefix)) = ["ctrl-", "alt-", "shift-"]
            .iter()
            .enumerate()
            .find(|(_, prefix)| text.starts_with(**prefix))
        else {
            break;
        };
        if modifiers[index] {
            return false;
        }
        modifiers[index] = true;
        text = &text[prefix.len()..];
    }
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return !modifiers[2] && !c.is_control() && !c.is_whitespace();
    }
    if matches!(
        text,
        "space"
            | "enter"
            | "esc"
            | "backspace"
            | "tab"
            | "up"
            | "down"
            | "left"
            | "right"
            | "pgup"
            | "pgdn"
            | "home"
            | "end"
            | "insert"
            | "delete"
    ) {
        return text != "space" || !modifiers[2];
    }
    text.strip_prefix('f').is_some_and(|number| {
        !number.starts_with('0')
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && number.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
    })
}

#[derive(Clone, Debug)]
pub struct EffectiveBinding {
    pub keys: Vec<String>,
    pub target: Target,
    pub origin: Option<Origin>,
}
impl UserKeys {
    pub fn blocks_default(
        &self,
        scope: super::key_defaults::Scope,
        key: &str,
        screen_scope: &str,
    ) -> bool {
        use super::key_defaults::Scope;
        self.bindings.iter().any(|binding| {
            let matches_scope = match scope {
                Scope::Context(context) => {
                    let scope = context.scope_name();
                    binding.scope
                        == if scope.is_empty() {
                            screen_scope
                        } else {
                            scope
                        }
                }
                Scope::Global => binding.scope == "global",
                Scope::Screens(screens) => {
                    binding.scope == screen_scope
                        && screens.iter().any(|screen| screen.name() == screen_scope)
                }
            };
            matches_scope
                && (binding.keys == key.split_whitespace().collect::<Vec<_>>()
                    || (key.contains(' ')
                        && binding.keys == [key.split_whitespace().next().expect("default key")]))
        })
    }
    /// Effective concrete bindings, in help order, with user entries replacing
    /// defaults only within their own scope before lookup precedence is applied.
    pub fn effective(
        &self,
        context: super::key_context::Context,
        mode: Option<&str>,
    ) -> Vec<EffectiveBinding> {
        self.effective_in(context, context.scope_name(), mode)
    }
    pub fn effective_in(
        &self,
        context: super::key_context::Context,
        screen_scope: &str,
        mode: Option<&str>,
    ) -> Vec<EffectiveBinding> {
        use super::{
            key_context::Context,
            key_defaults::{self, Scope},
        };
        let mut result = Vec::new();
        let global = matches!(
            context,
            Context::Screen(_) | Context::StressControl | Context::Help
        );
        for row in key_defaults::rows() {
            let applies = match row.scope {
                Scope::Context(bound) => bound == context,
                Scope::Global => global,
                Scope::Screens(screens) => {
                    global
                        && matches!(context, Context::Screen(screen) if screens.contains(&screen))
                }
            };
            if !applies {
                continue;
            }
            for (key, action) in row.bindings {
                if self.blocks_default(row.scope, key, screen_scope)
                    || result.iter().any(|binding: &EffectiveBinding| {
                        binding.keys == key.split_whitespace().collect::<Vec<_>>()
                    })
                {
                    continue;
                }
                result.push(EffectiveBinding {
                    keys: key.split_whitespace().map(str::to_owned).collect(),
                    target: Target::Action(*action),
                    origin: None,
                });
            }
        }
        for scope in [
            Some("global".to_owned()),
            Some(screen_scope.to_owned()),
            mode.map(|name| format!("mode.{name}")),
        ]
        .into_iter()
        .flatten()
        {
            for binding in self
                .bindings
                .iter()
                .filter(|binding| binding.scope == scope && binding.target != Target::None)
            {
                result.retain(|previous| previous.keys != binding.keys);
                result.push(EffectiveBinding {
                    keys: binding.keys.clone(),
                    target: binding.target.clone(),
                    origin: Some(binding.origin.clone()),
                });
            }
        }
        result
    }
}

impl Target {
    pub fn text(&self) -> String {
        match self {
            Self::Action(action) => super::key_actions::text(*action),
            Self::Command(name) => format!("{{ command = {name:?} }}"),
            Self::Mode(name) => format!("{{ mode = {name:?} }}"),
            Self::None => "\"none\"".into(),
        }
    }
}
/// Inspection includes global, each screen, and each mode's own declarations.
pub fn inspection(user: &UserKeys) -> BTreeMap<String, Vec<EffectiveBinding>> {
    use super::key_context::{Context, Screen};
    let mut scopes = BTreeMap::new();
    // Help has global defaults and no screen defaults except its back key.
    let mut global = Vec::new();
    for row in super::key_defaults::rows()
        .iter()
        .filter(|row| row.scope == super::key_defaults::Scope::Global)
    {
        for (key, action) in row.bindings {
            if !user.blocks_default(row.scope, key, "") {
                global.push(EffectiveBinding {
                    keys: key.split_whitespace().map(str::to_owned).collect(),
                    target: Target::Action(*action),
                    origin: None,
                });
            }
        }
    }
    global.extend(
        user.bindings
            .iter()
            .filter(|binding| binding.scope == "global" && binding.target != Target::None)
            .map(|binding| EffectiveBinding {
                keys: binding.keys.clone(),
                target: binding.target.clone(),
                origin: Some(binding.origin.clone()),
            }),
    );
    scopes.insert("global".into(), global);
    for screen in [
        Screen::Workspace,
        Screen::Problem,
        Screen::Live,
        Screen::History,
        Screen::Comparison,
        Screen::PaletteResult,
        Screen::Stress,
        Screen::Transcript,
        Screen::Guided,
    ] {
        scopes.insert(
            screen.name().into(),
            user.effective(Context::Screen(screen), None),
        );
    }
    for context in [Context::Picker, Context::Contests, Context::Tasks] {
        scopes.insert(context.scope_name().into(), user.effective(context, None));
    }
    for mode in user.modes.keys() {
        let scope = format!("mode.{mode}");
        scopes.insert(
            scope.clone(),
            user.bindings
                .iter()
                .filter(|binding| binding.scope == scope && binding.target != Target::None)
                .map(|binding| EffectiveBinding {
                    keys: binding.keys.clone(),
                    target: binding.target.clone(),
                    origin: Some(binding.origin.clone()),
                })
                .collect(),
        );
    }
    scopes
}
