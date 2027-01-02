//! Declarative action schema. The same catalogue is checked against the reference.
use super::key_action::{Action, Playback};
use crate::config::{RawNode, RawValue};

#[derive(Clone, Copy)]
pub struct Spec {
    pub action: Action,
    pub parameter: Option<(&'static str, &'static str)>,
}
impl Spec {
    #[cfg(test)]
    pub fn parameters(self) -> String {
        self.parameter
            .map_or_else(|| "—".into(), |(name, kind)| format!("{name}: {kind}"))
    }
}

pub const ACTIONS: &[Spec] = &[
    Spec {
        action: Action::AddTest,
        parameter: None,
    },
    Spec {
        action: Action::RunOptions,
        parameter: None,
    },
    Spec {
        action: Action::ChooseTests,
        parameter: None,
    },
    Spec {
        action: Action::GoProblem,
        parameter: None,
    },
    Spec {
        action: Action::FindTest,
        parameter: None,
    },
    Spec {
        action: Action::FindFailure,
        parameter: None,
    },
    Spec {
        action: Action::Actions,
        parameter: None,
    },
    Spec {
        action: Action::Unfold,
        parameter: None,
    },
    Spec {
        action: Action::Add,
        parameter: None,
    },
    Spec {
        action: Action::Contests,
        parameter: None,
    },
    Spec {
        action: Action::SetStatus,
        parameter: None,
    },
    Spec {
        action: Action::Tags,
        parameter: None,
    },
    Spec {
        action: Action::Notes,
        parameter: None,
    },
    Spec {
        action: Action::Switch,
        parameter: None,
    },
    Spec {
        action: Action::TabNext,
        parameter: None,
    },
    Spec {
        action: Action::TabPrev,
        parameter: None,
    },
    Spec {
        action: Action::TabGo { n: 1 },
        parameter: Some(("n", "1..9")),
    },
    Spec {
        action: Action::TabAdd,
        parameter: None,
    },
    Spec {
        action: Action::TabClose,
        parameter: None,
    },
    Spec {
        action: Action::TabMoveLeft,
        parameter: None,
    },
    Spec {
        action: Action::TabMoveRight,
        parameter: None,
    },
    Spec {
        action: Action::SelectAll,
        parameter: None,
    },
    Spec {
        action: Action::SelectNone,
        parameter: None,
    },
    Spec {
        action: Action::Palette,
        parameter: None,
    },
    Spec {
        action: Action::GuidedForm,
        parameter: None,
    },
    Spec {
        action: Action::Move { down: false },
        parameter: Some(("down", "bool")),
    },
    Spec {
        action: Action::SelectTest { down: false },
        parameter: Some(("down", "bool")),
    },
    Spec {
        action: Action::Workspace,
        parameter: None,
    },
    Spec {
        action: Action::LastStderr,
        parameter: None,
    },
    Spec {
        action: Action::Help,
        parameter: None,
    },
    Spec {
        action: Action::Quit,
        parameter: None,
    },
    Spec {
        action: Action::Interrupt,
        parameter: None,
    },
    Spec {
        action: Action::Complete,
        parameter: None,
    },
    Spec {
        action: Action::Recall { previous: false },
        parameter: Some(("previous", "bool")),
    },
    Spec {
        action: Action::Accept,
        parameter: None,
    },
    Spec {
        action: Action::Back,
        parameter: None,
    },
    Spec {
        action: Action::Watch,
        parameter: None,
    },
    Spec {
        action: Action::CancelOnChange,
        parameter: None,
    },
    Spec {
        action: Action::Fetch,
        parameter: None,
    },
    Spec {
        action: Action::Archive,
        parameter: None,
    },
    Spec {
        action: Action::Doctor,
        parameter: None,
    },
    Spec {
        action: Action::History,
        parameter: None,
    },
    Spec {
        action: Action::OpenUrl,
        parameter: None,
    },
    Spec {
        action: Action::Open,
        parameter: None,
    },
    Spec {
        action: Action::Fold,
        parameter: None,
    },
    Spec {
        action: Action::Debugger,
        parameter: None,
    },
    Spec {
        action: Action::DebuggerSubmission,
        parameter: None,
    },
    Spec {
        action: Action::DebuggerFailure,
        parameter: None,
    },
    Spec {
        action: Action::DebugTests,
        parameter: None,
    },
    Spec {
        action: Action::RunTests { failed: false },
        parameter: Some(("failed", "bool")),
    },
    Spec {
        action: Action::Filter,
        parameter: None,
    },
    Spec {
        action: Action::Edit,
        parameter: None,
    },
    Spec {
        action: Action::Refresh,
        parameter: None,
    },
    Spec {
        action: Action::StageSubmit,
        parameter: None,
    },
    Spec {
        action: Action::SubmitForm,
        parameter: None,
    },
    Spec {
        action: Action::DebugSubmission,
        parameter: None,
    },
    Spec {
        action: Action::OpenSubmission,
        parameter: None,
    },
    Spec {
        action: Action::Stress,
        parameter: None,
    },
    Spec {
        action: Action::Timeline,
        parameter: None,
    },
    Spec {
        action: Action::RunSelectedTest,
        parameter: None,
    },
    Spec {
        action: Action::Rerun,
        parameter: None,
    },
    Spec {
        action: Action::CopySource,
        parameter: None,
    },
    Spec {
        action: Action::Focus,
        parameter: None,
    },
    Spec {
        action: Action::DetailTab { next: true },
        parameter: Some(("next", "bool")),
    },
    Spec {
        action: Action::Horizontal { columns: 1 },
        parameter: Some(("columns", "i32")),
    },
    Spec {
        action: Action::LeftEdge,
        parameter: None,
    },
    Spec {
        action: Action::Diff,
        parameter: None,
    },
    Spec {
        action: Action::Whitespace,
        parameter: None,
    },
    Spec {
        action: Action::Page { down: false },
        parameter: Some(("down", "bool")),
    },
    Spec {
        action: Action::CancelJob,
        parameter: None,
    },
    Spec {
        action: Action::Mark,
        parameter: None,
    },
    Spec {
        action: Action::Compare,
        parameter: None,
    },
    Spec {
        action: Action::NewSearch,
        parameter: None,
    },
    Spec {
        action: Action::Replay { preserved: false },
        parameter: Some(("preserved", "bool")),
    },
    Spec {
        action: Action::Promote,
        parameter: None,
    },
    Spec {
        action: Action::OpenInput,
        parameter: None,
    },
    Spec {
        action: Action::Field { previous: false },
        parameter: Some(("previous", "bool")),
    },
    Spec {
        action: Action::ToggleValue,
        parameter: None,
    },
    Spec {
        action: Action::ChooseValue { next: true },
        parameter: Some(("next", "bool")),
    },
    Spec {
        action: Action::Direction,
        parameter: None,
    },
    Spec {
        action: Action::Boundary { last: false },
        parameter: Some(("last", "bool")),
    },
    Spec {
        action: Action::Marker { previous: false },
        parameter: Some(("previous", "bool")),
    },
    Spec {
        action: Action::Playback {
            mode: Playback::Current,
        },
        parameter: Some(("mode", "current | preserved | eager")),
    },
    Spec {
        action: Action::Divergence,
        parameter: None,
    },
];

pub const ALIASES: &[(&str, Action)] = &[
    ("move_up", Action::Move { down: false }),
    ("move_down", Action::Move { down: true }),
    ("page_up", Action::Page { down: false }),
    ("page_down", Action::Page { down: true }),
    ("prev_tab", Action::DetailTab { next: false }),
    ("next_tab", Action::DetailTab { next: true }),
    ("scroll_left", Action::Horizontal { columns: -1 }),
    ("scroll_right", Action::Horizontal { columns: 1 }),
    ("first", Action::Boundary { last: false }),
    ("last", Action::Boundary { last: true }),
    ("prev_marker", Action::Marker { previous: true }),
    ("next_marker", Action::Marker { previous: false }),
    ("prev_field", Action::Field { previous: true }),
    ("next_field", Action::Field { previous: false }),
    ("run_failed_tests", Action::RunTests { failed: true }),
    ("recall_previous", Action::Recall { previous: true }),
    ("recall_next", Action::Recall { previous: false }),
];

/// Errors carry the offending field; absent parameters use a synthetic child path.
pub fn parse(name: &str, table: Option<&RawNode>) -> Result<Action, (String, String)> {
    let alias = ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, action)| *action);
    let spec = ACTIONS.iter().find(|spec| spec.action.name() == name);
    let mut action = alias
        .or_else(|| spec.map(|spec| spec.action))
        .ok_or_else(|| ("action".into(), format!("unknown action {name:?}")))?;
    let Some(table) = table else {
        return Ok(action);
    };
    let entries = table.table().expect("binding table");
    let parameter = if alias.is_some() {
        None
    } else {
        spec.and_then(|spec| spec.parameter)
    };
    for key in entries.keys() {
        if key != "action" && parameter.is_none_or(|(param, _)| key != param) {
            return Err((key.clone(), "unexpected action parameter".into()));
        }
    }
    if let Some((param, kind)) = parameter {
        let value = entries
            .get(param)
            .ok_or_else(|| (param.into(), "missing action parameter".into()))?;
        let invalid = || (param.into(), format!("expected {kind}"));
        if param == "n" {
            let RawValue::Integer(n) = value.value else {
                return Err(invalid());
            };
            if !(1..=9).contains(&n) {
                return Err(invalid());
            }
            action = Action::TabGo { n: n as u8 };
        } else if param == "columns" {
            let RawValue::Integer(columns) = value.value else {
                return Err(invalid());
            };
            action = Action::Horizontal {
                columns: i32::try_from(columns).map_err(|_| invalid())?,
            };
        } else if param == "mode" {
            let mode = match value.string() {
                Some("current") => Playback::Current,
                Some("preserved") => Playback::Preserved,
                Some("eager") => Playback::Eager,
                _ => return Err(invalid()),
            };
            action = Action::Playback { mode };
        } else {
            let RawValue::Boolean(flag) = value.value else {
                return Err(invalid());
            };
            match &mut action {
                Action::Move { down } | Action::SelectTest { down } | Action::Page { down } => {
                    *down = flag
                }
                Action::Recall { previous }
                | Action::Field { previous }
                | Action::Marker { previous } => *previous = flag,
                Action::RunTests { failed } => *failed = flag,
                Action::DetailTab { next } | Action::ChooseValue { next } => *next = flag,
                Action::Replay { preserved } => *preserved = flag,
                Action::Boundary { last } => *last = flag,
                _ => unreachable!("catalogue parameter"),
            }
        }
    }
    Ok(action)
}

pub fn text(action: Action) -> String {
    let value = match action {
        Action::TabGo { n } => Some(("n", n.to_string())),
        Action::Move { down } | Action::SelectTest { down } | Action::Page { down } => {
            Some(("down", down.to_string()))
        }
        Action::Recall { previous } | Action::Field { previous } | Action::Marker { previous } => {
            Some(("previous", previous.to_string()))
        }
        Action::RunTests { failed } => Some(("failed", failed.to_string())),
        Action::DetailTab { next } | Action::ChooseValue { next } => {
            Some(("next", next.to_string()))
        }
        Action::Horizontal { columns } => Some(("columns", columns.to_string())),
        Action::Replay { preserved } => Some(("preserved", preserved.to_string())),
        Action::Boundary { last } => Some(("last", last.to_string())),
        Action::Playback { mode } => Some((
            "mode",
            format!(
                "{:?}",
                match mode {
                    Playback::Current => "current",
                    Playback::Preserved => "preserved",
                    Playback::Eager => "eager",
                }
            ),
        )),
        _ => None,
    };
    let name = action.name();
    value.map_or_else(
        || format!("{name:?}"),
        |(param, value)| format!("{{ action = {name:?}, {param} = {value} }}"),
    )
}
