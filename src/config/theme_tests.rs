//! Theme validation follows the same phase-one location rules as UI keys.
use super::*;

fn layer(text: &str, kind: LayerKind) -> RawLayer {
    parse(
        text.as_bytes(),
        &LayerSource {
            kind,
            file: "/user/config.toml".into(),
        },
        &Environment::default(),
        Platform::Linux,
    )
}

#[test]
fn theme_diagnostics_have_exact_locations() {
    for (text, path, message) in [
        (
            "[ui.theme]\npreset='wat'",
            "ui.theme.preset",
            "unknown theme preset",
        ),
        ("[ui.theme]\npreset=5", "ui.theme.preset", "preset string"),
        ("[ui]\ntheme=5", "ui.theme", "theme table"),
        (
            "[ui.theme]\nstyles='red'",
            "ui.theme.styles",
            "styles table",
        ),
        (
            "[ui.theme]\nother=true",
            "ui.theme.other",
            "unknown UI theme setting",
        ),
        (
            "[ui.theme.styles]\nacccent='red'",
            "ui.theme.styles.acccent",
            "did you mean \"accent\"",
        ),
        (
            "[ui.theme.styles]\ntext=42",
            "ui.theme.styles.text",
            "style string",
        ),
        (
            "[ui.theme.styles]\ntext=[]",
            "ui.theme.styles.text",
            "style string",
        ),
        (
            "[ui.theme.styles]\ntext={fg='red'}",
            "ui.theme.styles.text",
            "style string",
        ),
        (
            "[ui.theme.styles]\ntext=''",
            "ui.theme.styles.text",
            "empty style",
        ),
        (
            "[ui.theme.styles]\ntext='blink'",
            "ui.theme.styles.text",
            "invalid color",
        ),
        (
            "[ui.theme.styles]\ntext='bg:wat'",
            "ui.theme.styles.text",
            "invalid color",
        ),
        (
            "[ui.theme.styles]\ntext='#12'",
            "ui.theme.styles.text",
            "invalid RGB",
        ),
        (
            "[ui.theme.styles]\ntext='256'",
            "ui.theme.styles.text",
            "0..=255",
        ),
        (
            "[ui.theme.styles]\ntext='red blue'",
            "ui.theme.styles.text",
            "duplicate foreground",
        ),
        (
            "[ui.theme.styles]\ntext='bg:red bg:blue'",
            "ui.theme.styles.text",
            "duplicate background",
        ),
        (
            "[ui.theme.styles]\ntext='dim dim'",
            "ui.theme.styles.text",
            "duplicate modifier",
        ),
        (
            "[ui.theme.styles]\ntext='none bold'",
            "ui.theme.styles.text",
            "stand alone",
        ),
    ] {
        let l = layer(text, LayerKind::DefaultUser);
        assert!(
            l.diagnostics.iter().any(|d| d.severity == Severity::Error
                && d.origin.key_path == path
                && d.origin.line.is_some()
                && d.origin.col.is_some()
                && d.message.contains(message)),
            "{text}: {:?}",
            l.diagnostics
        );
    }
}

#[test]
fn theme_is_user_only_and_config_override_is_supported() {
    for (kind, text) in [
        (LayerKind::Workspace, "[ui.theme]\npreset='light'"),
        (
            LayerKind::Problem,
            "[problem]\nid='local:sum'\n[config.ui.theme]\npreset='light'",
        ),
    ] {
        let l = layer(text, kind);
        assert!(
            l.diagnostics
                .iter()
                .any(|d| d.message == "ui.keys is a user setting"),
            "{:?}",
            l.diagnostics
        );
    }
    for kind in [LayerKind::DefaultUser, LayerKind::OverrideUser] {
        let l = layer(
            "[ui.theme]\npreset='light'\n[ui.theme.styles]\nfailed='none'",
            kind,
        );
        assert!(l.diagnostics.is_empty(), "{:?}", l.diagnostics);
        let merged = compose(&[l], Platform::Linux);
        let user = theme::effective(&merged);
        assert_eq!(user.preset, theme::Preset::Light);
        assert_eq!(
            user.resolve(true, false)[theme::Role::Failed as usize],
            theme::Style::default()
        );
        assert!(user.origin(theme::Role::Failed).is_some());
        assert!(user.origin(theme::Role::Accent).is_none());
    }
}
