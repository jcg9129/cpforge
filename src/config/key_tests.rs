//! In-memory configuration contract checks; no programs or terminal required.
use super::{key_action::Action, key_actions, keys::*, *};

fn layer(text: &str, kind: LayerKind, platform: Platform) -> RawLayer {
    parse(
        text.as_bytes(),
        &LayerSource {
            kind,
            file: "/user/config.toml".into(),
        },
        &Environment::default(),
        platform,
    )
}
pub(crate) fn configured(text: &str, platform: Platform) -> (UserKeys, Vec<Diagnostic>) {
    let merged = compose(&[layer(text, LayerKind::DefaultUser, platform)], platform);
    let (keys, mut diagnostics) = effective(&merged);
    diagnostics.extend(merged.diagnostics);
    (keys, diagnostics)
}
fn valid(text: &str) -> UserKeys {
    let (keys, diagnostics) = configured(text, Platform::Linux);
    assert!(
        diagnostics.iter().all(|d| d.severity != Severity::Error),
        "{diagnostics:?}"
    );
    keys
}
fn error(text: &str, path: &str, message: &str) {
    let (_, diagnostics) = configured(text, Platform::Linux);
    assert!(
        diagnostics.iter().any(|d| d.severity == Severity::Error
            && d.origin.key_path == path
            && d.message.contains(message)),
        "expected {path}: {message}; got {diagnostics:?}"
    );
}
#[test]
fn values_aliases_and_all_action_parameters() {
    let keys = valid(
        r#"
[commands.my-check]
argv = ["check"]
[ui.keys]
leader = "ctrl-a"
[ui.keys.global]
"q" = "quit"
"leader f" = "filter"
"g g" = { action = "boundary", last = false }
[ui.keys.workspace]
"t" = "run_tests"
"T" = { action = "run_tests", failed = true }
"x" = { command = "my-check" }
"ctrl-r" = { mode = "review" }
"W" = "none"
[ui.keys.mode.review]
"j" = "move_down"
"k" = { action = "move_up" }
"h" = { action = "horizontal", columns = -2 }
"p" = { action = "playback", mode = "eager" }
"#,
    );
    assert_eq!(keys.leader.as_deref(), Some("ctrl-a"));
    assert!(
        keys.bindings
            .iter()
            .any(|binding| binding.keys == ["ctrl-a", "f"])
    );
    assert!(
        keys.bindings
            .iter()
            .any(|binding| binding.target == Target::Command("my-check".into()))
    );
    for (name, action) in key_actions::ALIASES {
        let keys = valid(&format!("[ui.keys.global]\nx = {name:?}"));
        assert_eq!(keys.bindings[0].target, Target::Action(*action));
    }
    assert_eq!(key_actions::ACTIONS.len(), 72);
    for spec in key_actions::ACTIONS {
        let value = key_actions::text(spec.action);
        let keys = valid(&format!("[ui.keys.global]\nx = {value}"));
        assert_eq!(keys.bindings[0].target, Target::Action(spec.action));
        assert_eq!(
            key_actions::parse(spec.action.name(), None).unwrap(),
            spec.action
        );
    }
}
#[test]
fn validation_errors_name_exact_toml_paths() {
    for (text, path, message) in [
        ("[ui.keys.typo]\nx='quit'", "ui.keys.typo", "unknown screen"),
        (
            "[ui.keys.mode.\"bad name\"]\nx='quit'",
            "ui.keys.mode.\"bad name\"",
            "invalid mode name",
        ),
        (
            "[ui.keys.global]\nx='unknown'",
            "ui.keys.global.x",
            "unknown action",
        ),
        (
            "[ui.keys.global]\nx={action='unknown'}",
            "ui.keys.global.x.action",
            "unknown action",
        ),
        (
            "[ui.keys.global]\nx={action='move'}",
            "ui.keys.global.x.down",
            "missing action parameter",
        ),
        (
            "[ui.keys.global]\nx={action='move',down=1}",
            "ui.keys.global.x.down",
            "expected bool",
        ),
        (
            "[ui.keys.global]\nx={action='move',down=true,extra=false}",
            "ui.keys.global.x.extra",
            "unexpected action parameter",
        ),
        (
            "[ui.keys.global]\nx={action='quit',down=true}",
            "ui.keys.global.x.down",
            "unexpected action parameter",
        ),
        (
            "[ui.keys.global]\nx={action='horizontal',columns=2147483648}",
            "ui.keys.global.x.columns",
            "expected i32",
        ),
        (
            "[ui.keys.global]\nx={action='playback',mode='fast'}",
            "ui.keys.global.x.mode",
            "expected current",
        ),
        (
            "[ui.keys.global]\nx={command='missing'}",
            "ui.keys.global.x.command",
            "not in [commands]",
        ),
        (
            "[ui.keys.global]\nx={mode='missing'}",
            "ui.keys.global.x.mode",
            "not defined",
        ),
        (
            "[ui.keys.global]\n'ctrl-nope'='quit'",
            "ui.keys.global.ctrl-nope",
            "invalid canonical key",
        ),
        (
            "[ui.keys.global]\n'a b c d e'='quit'",
            "ui.keys.global.\"a b c d e\"",
            "longer than 4",
        ),
        (
            "[ui.keys.global]\n'leader f'='filter'",
            "ui.keys.global.\"leader f\"",
            "leader used without",
        ),
        (
            "[ui.keys.global]\ng='quit'\n'g g'='help'",
            "ui.keys.global.\"g g\"",
            "ambiguous sequence prefix",
        ),
        (
            "[ui.keys.global]\nx='quit'\nx='help'",
            "ui.keys.global.x",
            "duplicate key",
        ),
        (
            "[ui.keys]\nleader='ctrl-a'\n[ui.keys.global]\n'ctrl-a f'='quit'\n'leader f'='help'",
            "ui.keys.global.\"leader f\"",
            "duplicate key binding",
        ),
        (
            "[ui.keys.mode.review]\nesc='quit'",
            "ui.keys.mode.review.esc",
            "Esc cannot be bound",
        ),
        (
            "[ui.keys]\nleader='esc'\n[ui.keys.mode.review]\nleader='quit'",
            "ui.keys.mode.review.leader",
            "Esc cannot be bound",
        ),
        (
            "[ui.keys.global]\nx={command='check',mode='review'}",
            "ui.keys.global.x.mode",
            "unexpected binding field",
        ),
        (
            "[ui.keys.global]\nx=42",
            "ui.keys.global.x",
            "expected action name",
        ),
        (
            "[ui.keys.global] # comment\n'='='quit'\n'='='help'",
            "ui.keys.global.\"=\"",
            "duplicate key",
        ),
        (
            "[ui.keys.workspace]\n't t'='quit'",
            "ui.keys.workspace.\"t t\"",
            "ambiguous sequence prefix with default",
        ),
    ] {
        error(text, path, message);
    }
}
#[test]
fn overlays_replace_binding_values_as_units_and_references_resolve_after_composition() {
    let text = r#"
[ui.keys.workspace]
x = { action = "run_tests", failed = true }
[ui.keys.unix.workspace]
x = { action = "horizontal", columns = 2 }
[ui.keys.macos.workspace]
x = { mode = "review" }
[ui.keys.macos.mode.review]
j = "move_down"
[ui.keys.windows.workspace]
x = "filter"
"#;
    for (platform, expected) in [
        (
            Platform::Linux,
            Target::Action(Action::Horizontal { columns: 2 }),
        ),
        (Platform::Macos, Target::Mode("review".into())),
        (Platform::Windows, Target::Action(Action::Filter)),
    ] {
        let (keys, diagnostics) = configured(text, platform);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let binding = keys
            .bindings
            .iter()
            .find(|binding| binding.scope == "workspace" && binding.keys == ["x"])
            .unwrap();
        assert_eq!(binding.target, expected);
    }
    let user = layer(
        "[ui.keys.workspace]\nx={command='check'}",
        LayerKind::DefaultUser,
        Platform::Linux,
    );
    let workspace = layer(
        "[commands.check]\nargv=['check']",
        LayerKind::Workspace,
        Platform::Linux,
    );
    let merged = compose(&[user, workspace], Platform::Linux);
    assert!(effective(&merged).1.is_empty());
}
#[test]
fn unbinding_a_default_prefix_allows_a_sequence_in_that_scope() {
    let keys = valid("[ui.keys.workspace]\nt='none'\n't t'='run_failed_tests'");
    assert_eq!(keys.bindings.len(), 2);
}
#[test]
fn unused_mode_warns_and_workspace_ui_is_rejected() {
    let (_, diagnostics) = configured("[ui.keys.mode.review]\nj='move_down'", Platform::Linux);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.origin.key_path == "ui.keys.mode.review" && d.severity == Severity::Warning)
    );
    let layer = layer(
        "[ui.keys.workspace]\nx='quit'",
        LayerKind::Workspace,
        Platform::Linux,
    );
    assert!(
        layer
            .diagnostics
            .iter()
            .any(|d| d.origin.key_path == "ui" && d.message == "ui.keys is a user setting")
    );
}
#[test]
fn reference_action_table_cannot_drift() {
    let mut table = String::from(
        "| Action | Parameters | String shorthand | Description |\n|---|---|---|---|\n",
    );
    for spec in key_actions::ACTIONS {
        let name = spec.action.name();
        let parameters = spec.parameters().replace('|', "\\|");
        let shorthand = key_actions::text(spec.action);
        let description = spec.action.description();
        table.push_str(&format!(
            "| `{name}` | {parameters} | `{shorthand}` | {description} |\n"
        ));
    }
    for (name, action) in key_actions::ALIASES {
        let shorthand = key_actions::text(*action);
        let description = action.description();
        table.push_str(&format!(
            "| `{name}` | — (alias) | `{shorthand}` | {description} |\n"
        ));
    }
    // include_str! resolves the source-relative path on every platform;
    // Git may check the Markdown out with CRLF on Windows.
    let reference = include_str!("../../docs/commands.md").replace("\r\n", "\n");
    let actual = reference
        .split_once("<!-- ui-actions:start -->\n")
        .expect("UI action reference start marker")
        .1
        .split_once("<!-- ui-actions:end -->")
        .expect("UI action reference end marker")
        .0;
    assert_eq!(actual, table);
}

#[test]
fn work_tab_settings_and_tab_number_ranges() {
    for value in ["0", "10", "-1", "true", "'2'", "2.5"] {
        error(
            &format!("[ui.tabs]\nmax_running={value}"),
            "ui.tabs.max_running",
            "integer in 1..=9",
        );
    }
    error("[ui]\nbell='yes'", "ui.bell", "boolean");
    error(
        "[ui.tabs]\nmax_running=2\nother=1",
        "ui.tabs.other",
        "unknown",
    );
    for n in 1..=9 {
        valid(&format!(
            "[ui]\nbell=true\n[ui.tabs]\nmax_running={n}\n[ui.keys.global]\nx={{action='tab_go',n={n}}}"
        ));
    }
    for n in [0, 10, -1] {
        error(
            &format!("[ui.keys.global]\nx={{action='tab_go',n={n}}}"),
            "ui.keys.global.x.n",
            "1..9",
        );
    }
    let merged = compose(&[], Platform::Linux);
    assert_eq!(
        merged.at(&["ui", "bell"]).and_then(EffectiveNode::boolean),
        Some(false)
    );
    assert!(matches!(
        merged.at(&["ui", "tabs", "max_running"]).unwrap().value,
        EffectiveValue::Scalar(RawValue::Integer(2))
    ));
}

/// The terminal reference's key table is generated from the default key rows,
/// with the same key text and descriptions as the `?` overlay, so help and
/// documentation cannot drift. On failure, paste the printed table between
/// the `ui-keys` markers in `docs/commands.md`.
#[cfg(feature = "ui")]
#[test]
fn terminal_reference_key_table_matches_the_default_rows() {
    use super::key_context::{Context, Screen};
    use super::key_defaults::Scope;

    fn screen(screen: Screen) -> &'static str {
        match screen {
            Screen::Workspace => "Workspace",
            Screen::Problem => "Problem",
            Screen::Live => "Live",
            Screen::History => "History",
            Screen::Comparison => "Comparison",
            Screen::PaletteResult => "Command result",
            Screen::Stress => "Stress",
            Screen::Transcript => "Transcript",
            Screen::Guided => "Guided form",
        }
    }
    fn scope(scope: &Scope) -> String {
        match scope {
            Scope::Global => "All".into(),
            Scope::Screens(screens) => screens
                .iter()
                .map(|s| screen(*s))
                .collect::<Vec<_>>()
                .join(", "),
            Scope::Context(context) => match context {
                Context::Screen(s) => screen(*s).into(),
                Context::Palette => "Palette".into(),
                Context::PaletteConfirm => "Confirmation".into(),
                Context::Form => "Form".into(),
                Context::FormReview => "Form review".into(),
                Context::StressForm => "Stress form".into(),
                Context::StressConfirm => "Stress promotion review".into(),
                Context::StressControl => "Stress".into(),
                Context::Picker => "Picker".into(),
                Context::Contests => "Contest picker".into(),
                Context::Tasks => "Contest tasks".into(),
                Context::Submission => "Submission result".into(),
                Context::Help => "Help".into(),
            },
        }
    }

    let mut table = String::from("| Screen | Keys | Action |\n|---|---|---|\n");
    for descriptor in crate::ui::actions::descriptors() {
        let context = match descriptor.scope {
            Scope::Context(context) => context,
            Scope::Screens(screens) => Context::Screen(screens[0]),
            Scope::Global => Context::Screen(Screen::Workspace),
        };
        let mut bindings = crate::ui::bindings::Bindings::default();
        if let Context::Screen(screen) = context {
            bindings.screen = screen;
        }
        let keys = bindings
            .effective(context)
            .into_iter()
            .filter(|b| b.target == super::keys::Target::Action(descriptor.action))
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" / ")
            .replace('|', "\\|");
        table.push_str(&format!(
            "| {} | `{keys}` | {} |\n",
            scope(&descriptor.scope),
            descriptor.label
        ));
    }

    // Windows checkouts may convert the docs to CRLF line endings.
    let docs = include_str!("../../docs/commands.md").replace("\r\n", "\n");
    let start = "<!-- ui-keys:start -->\n";
    let documented = docs
        .split_once(start)
        .and_then(|(_, rest)| rest.split_once("<!-- ui-keys:end -->"))
        .map(|(table, _)| table);
    assert_eq!(
        documented,
        Some(table.as_str()),
        "docs/commands.md key table drifted; expected:\n{start}{table}<!-- ui-keys:end -->"
    );
}
