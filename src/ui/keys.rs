//! Help and footer groups come from the same rows as key resolution.
use super::{
    actions::{Action, Context, Key, KeyMap},
    default_keys::Scope,
};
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

#[cfg(test)]
pub fn entries_for(state: &super::state::State) -> Vec<(String, String, String)> {
    let target = super::menu::Captured::new(state);
    super::menu::entries(state, &target)
        .into_iter()
        .map(|entry| {
            (
                entry.key,
                entry.descriptor.id.into(),
                entry.descriptor.description.into(),
            )
        })
        .collect()
}
