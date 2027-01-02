//! Effective map and deterministic sequence state shared by UI and picker.
use super::actions::{Action, Context, Key, KeyMap};
use crate::config::{
    Origin,
    keys::{Target, UserKeys},
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct EffectiveBinding {
    pub keys: Vec<Key>,
    pub target: Target,
    pub origin: Option<Origin>,
}
impl EffectiveBinding {
    pub fn text(&self) -> String {
        self.keys
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    }
}
#[derive(Debug)]
struct Pending {
    keys: Vec<Key>,
    context: Context,
    started: Instant,
    shown: bool,
}
#[derive(Debug, Default)]
pub struct Bindings {
    pub user: UserKeys,
    pub mode: Option<String>,
    pub screen: super::state::Screen,
    pending: Option<Pending>,
}
impl Bindings {
    pub fn new(user: UserKeys) -> Self {
        Self {
            user,
            ..Self::default()
        }
    }
    pub fn leave_mode(&mut self) -> bool {
        self.pending = None;
        self.mode.take().is_some()
    }
    pub fn enter_mode(&mut self, name: String) {
        self.pending = None;
        self.mode = Some(name);
    }
    pub fn clear_pending(&mut self) {
        self.pending = None;
    }
    fn default_action(&self, context: Context, key: Key) -> Option<Action> {
        KeyMap::defaults().resolve_context_without(context, key, &|scope, candidate| {
            self.user
                .blocks_default(scope, &candidate.to_string(), self.screen_scope(context))
                || self
                    .user
                    .blocks_default(scope, &key.to_string(), self.screen_scope(context))
        })
    }
    fn screen_scope(&self, context: Context) -> &str {
        let scope = context.scope_name();
        if scope.is_empty() {
            self.screen.name()
        } else {
            scope
        }
    }
    pub fn effective(&self, context: Context) -> Vec<EffectiveBinding> {
        self.user
            .effective_in(context, self.screen_scope(context), self.mode.as_deref())
            .into_iter()
            .map(|binding| EffectiveBinding {
                keys: binding
                    .keys
                    .iter()
                    .map(|text| text.parse().expect("validated key"))
                    .collect(),
                target: binding.target,
                origin: binding.origin,
            })
            .collect()
    }
    pub fn hint_for(&self, context: Context, action: Action) -> Option<String> {
        let mut effective = self.effective(context);
        effective.sort_by_key(|binding| binding.origin.is_none());
        effective
            .into_iter()
            .find(|binding| binding.target == Target::Action(action))
            .map(|binding| binding.text())
    }
    fn single(&self, context: Context, key: Key) -> Option<Target> {
        self.effective(context)
            .into_iter()
            .find(|binding| binding.keys == [key])
            .map(|binding| binding.target)
            .or_else(|| self.default_action(context, key).map(Target::Action))
    }
    pub fn hint(&self) -> Option<String> {
        self.pending.as_ref().map(|pending| {
            let text = pending
                .keys
                .iter()
                .enumerate()
                .map(|(index, key)| {
                    if index == 0 && self.user.leader.as_deref() == Some(key.to_string().as_str()) {
                        "leader".into()
                    } else {
                        key.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!("{text} …")
        })
    }
    pub fn popup_visible(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.shown)
    }
    pub fn continuations(&self) -> Vec<(String, String, Target)> {
        let Some(pending) = self.pending.as_ref().filter(|p| p.shown) else {
            return Vec::new();
        };
        self.effective(pending.context)
            .into_iter()
            .filter(|binding| {
                binding.keys.len() > pending.keys.len() && binding.keys.starts_with(&pending.keys)
            })
            .map(|binding| {
                let key = binding.keys[pending.keys.len()..]
                    .iter()
                    .map(|key| key.label())
                    .collect::<Vec<_>>()
                    .join(" ");
                let label = match &binding.target {
                    Target::Action(action) => action.description().to_owned(),
                    Target::Command(name) => format!("Run {name}"),
                    Target::Mode(name) => format!("Enter {name} mode"),
                    Target::None => "Unbound".into(),
                };
                (key, label, binding.target)
            })
            .collect()
    }
    pub fn timeout(&mut self, context: Context, now: Instant) -> Vec<Target> {
        let Some(pending) = &self.pending else {
            return Vec::new();
        };
        if pending.context != context {
            self.pending = None;
            return Vec::new();
        }
        if pending.shown {
            return Vec::new();
        }
        if now.duration_since(pending.started) >= Duration::from_millis(300) {
            self.pending.as_mut().expect("pending").shown = true;
            return Vec::new();
        }
        Vec::new()
    }
    pub fn press(&mut self, context: Context, key: Key, now: Instant) -> Vec<Target> {
        let mut result = self.timeout(context, now);
        if key.code == ratatui::crossterm::event::KeyCode::Esc {
            let pending = self.pending.take().is_some();
            if self.leave_mode() || pending {
                return result;
            }
        }
        let popup = self.popup_visible();
        let mut keys = self
            .pending
            .take()
            .map_or_else(Vec::new, |pending| pending.keys);
        keys.push(key);
        let effective = self.effective(context);
        if effective
            .iter()
            .any(|binding| binding.keys.len() > keys.len() && binding.keys.starts_with(&keys))
        {
            self.pending = Some(Pending {
                keys,
                context,
                started: now,
                shown: false,
            });
        } else if let Some(binding) = effective.iter().find(|binding| binding.keys == keys) {
            result.push(binding.target.clone());
        } else if popup {
            // A displayed continuation chooser consumes an unbound key.
        } else if keys.len() > 1 {
            if let Some(target) = self.single(context, keys[0]) {
                result.push(target);
            }
            // Process the unmatched suffix as fresh input, preserving all keys.
            for key in &keys[1..] {
                result.extend(self.press(context, *key, now));
            }
        } else if let Some(target) = self.single(context, key) {
            result.push(target);
        }
        result
    }
}

#[derive(Debug)]
pub struct Settings {
    pub keys: UserKeys,
    pub max_running: usize,
    pub bell: bool,
    pub hyperlinks: bool,
    pub theme: super::theme::Theme,
}

pub fn load_settings(
    cwd: &std::path::Path,
    config_path: Option<std::path::PathBuf>,
) -> Result<Settings, crate::error::Error> {
    use crate::config::{self, ConfigRequest, Environment};
    let loaded = config::load_config(&ConfigRequest {
        current_dir: cwd.into(),
        config_path,
        operation: config::Operation::Inspect,
        workspace_root: crate::workspace::find_optional_root(cwd)?,
        environment: Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(Into::into),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        ..ConfigRequest::default()
    });
    if loaded.has_errors() {
        return Err(crate::error::Error::Config(
            config::ConfigErrors {
                diagnostics: loaded.diagnostics().to_vec(),
            }
            .to_string(),
        ));
    }
    for diagnostic in loaded
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == config::Severity::Warning)
    {
        crate::stderrln!("cpf: warning: {diagnostic}");
    }
    let max_running = loaded
        .merged()
        .at(&["ui", "tabs", "max_running"])
        .and_then(|node| match node.value {
            config::EffectiveValue::Scalar(config::RawValue::Integer(n)) => usize::try_from(n).ok(),
            _ => None,
        })
        .unwrap_or(2);
    let bell = loaded
        .merged()
        .at(&["ui", "bell"])
        .and_then(config::EffectiveNode::boolean)
        .unwrap_or(false);
    Ok(Settings {
        keys: config::keys::effective(loaded.merged()).0,
        max_running,
        bell,
        hyperlinks: loaded
            .merged()
            .at(&["ui", "hyperlinks"])
            .and_then(config::EffectiveNode::boolean)
            .unwrap_or(true),
        theme: super::theme::Theme::resolve(
            &config::theme::effective(loaded.merged()),
            crate::color::enabled() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
            super::theme::truecolor(std::env::var("COLORTERM").ok().as_deref()),
        ),
    })
}

pub fn draw_popup(
    bindings: &Bindings,
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    theme: super::theme::Theme,
    hits: &super::mouse::Hits,
) {
    use ratatui::{
        layout::Rect,
        widgets::{Block, Borders, Clear, Paragraph},
    };
    let rows = bindings.continuations();
    if rows.is_empty() {
        return;
    }
    let width = area.width.saturating_sub(4).min(70);
    let height = area.height.saturating_sub(4).min(rows.len() as u16 + 3);
    let popup = Rect::new(
        area.right().saturating_sub(width + 2),
        area.bottom().saturating_sub(height + 2),
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Block::default()
            .title(format!(
                " {} · choose continuation · Esc cancel ",
                bindings.hint().unwrap_or_default()
            ))
            .borders(Borders::ALL)
            .style(theme.text()),
        popup,
    );
    hits.add(area, super::mouse::Target::Sequence, None);
    let inner = super::mouse::inner(popup);
    for (i, (key, label, _)) in rows.into_iter().take(usize::from(inner.height)).enumerate() {
        let rect = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        frame.render_widget(
            Paragraph::new(format!("{}  {}", key, super::documents::clean(&label)))
                .style(theme.accent()),
            rect,
        );
        hits.add(rect, super::mouse::Target::Sequence, Some(i));
    }
}
