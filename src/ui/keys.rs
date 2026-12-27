//! Help and footer groups come from the same rows as key resolution.
use super::{
    actions::{Action, Context, Key, KeyMap},
    default_keys::Scope,
    state::Screen,
};
pub type Entry = (String, &'static str, &'static str);
pub fn entries(screen: Screen) -> Vec<Entry> {
    KeyMap::defaults()
        .groups()
        .iter()
        .filter(|row| {
            row.screen.is_none_or(|local| local == screen)
                && !matches!(row.scope, Scope::Screens(screens) if !screens.contains(&screen))
                && !matches!(
                    row.scope,
                    Scope::Context(Context::Picker | Context::Contests | Context::Tasks)
                )
        })
        .map(|row| (row.key_text(), row.label(), row.description()))
        .collect()
}

/// A compact hint chooses the first default alias for an action in its context.
fn hint(context: Context, action: Action) -> String {
    let rows = KeyMap::defaults().groups();
    rows.iter()
        .filter(|row| row.scope == Scope::Context(context))
        .chain(rows.iter().filter(|row| row.scope == Scope::Global))
        .flat_map(|row| row.bindings)
        .find_map(|(key, bound)| {
            (*bound == action).then(|| key.parse::<Key>().expect("default key").label())
        })
        .expect("default hint binding")
}
pub fn help_title() -> String {
    let help = hint(Context::Help, Action::Help);
    let back = hint(Context::Help, Action::Back);
    let description = Action::Help.description();
    format!(" Keys | {help} / {back} {description} | wheel scroll ")
}
pub fn picker_footer() -> String {
    let up = hint(Context::Picker, Action::Move { down: false });
    let down = hint(Context::Picker, Action::Move { down: true });
    let select = hint(Context::Picker, Action::Open);
    let back = hint(Context::Picker, Action::Back);
    let quit = hint(Context::Picker, Action::Quit);
    format!(
        "Type query (tag:dp, OR, -word) · {up}/{down} move · {select} select · {back}/{quit} cancel"
    )
}

pub fn entries_for(state: &super::state::State) -> Vec<(String, String, String)> {
    if state.bindings.user.bindings.is_empty() && state.bindings.mode.is_none() {
        return entries(state.screen)
            .into_iter()
            .map(|(key, label, description)| (key, label.into(), description.into()))
            .collect();
    }
    let mut bindings = state.bindings.effective(Context::Screen(state.screen));
    bindings.sort_by_key(|binding| binding.origin.is_none());
    bindings
        .into_iter()
        .map(|binding| {
            (
                binding.text(),
                binding.target.label(),
                binding.target.description(),
            )
        })
        .collect()
}
pub fn help_title_for(state: &super::state::State) -> String {
    if state.bindings.user.bindings.is_empty() {
        return help_title();
    }
    let bindings = state.bindings.effective(Context::Help);
    let help = bindings
        .iter()
        .filter(|binding| binding.target == crate::config::keys::Target::Action(Action::Help))
        .map(super::bindings::EffectiveBinding::text)
        .collect::<Vec<_>>()
        .join(" / ");
    format!(" Keys | {help} close help | wheel scroll ")
}
