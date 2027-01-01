//! Guided command models. Clap owns value grammars and cross-field constraints.
use super::actions::Action;
use clap::{Arg, ArgAction, Command as ClapCommand, CommandFactory, Parser};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::{documents as doc, palette, theme::Theme};

pub const COMMANDS: &[&str] = &[
    "test",
    "stress",
    "fetch",
    "archive",
    "submit-prep",
    "add",
    "tag",
    "mark",
    "contests",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Choice(Vec<String>),
    Flag,
    Duration,
    List,
}
impl Kind {
    fn label(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Choice(_) => "choice",
            Self::Flag => "toggle",
            Self::Duration => "duration",
            Self::List => "list",
        }
    }
}
#[derive(Debug)]
pub struct Field {
    pub arg: Arg,
    pub kind: Kind,
    pub value: String,
    pub present: bool,
    pub help: String,
    pub constraints: String,
    pub error: Option<String>,
}
#[derive(Debug)]
pub struct Form {
    pub command: String,
    pub fields: Vec<Field>,
    pub selected: usize,
    pub reviewing: bool,
    pub scroll: usize,
    pub error: String,
}

fn definition(name: &str) -> doc::Result<ClapCommand> {
    let mut root = crate::cli::Cli::command();
    root.build();
    root.get_subcommands()
        .find(|sub| sub.get_name() == name)
        .cloned()
        .ok_or_else(|| format!("No guided form for {name}"))
}
fn order(name: &str) -> &[&str] {
    match name {
        "test" => &["problem", "cases", "profile", "deadline", "rerun"],
        "stress" => &[
            "problem",
            "seed",
            "iterations",
            "time",
            "profile",
            "deadline",
            "shrink",
            "shrink_attempts",
            "shrink_time",
            "keep_going",
        ],
        "fetch" => &[
            "reference",
            "only",
            "all_in_section",
            "offline",
            "disable_removed",
        ],
        "archive" => &["target", "to", "keep_profile", "cleanup", "on_existing"],
        "submit-prep" => &["problem", "profile", "judge", "no_test", "copy", "no_copy"],
        "add" => &["name", "contest", "label", "language"],
        "tag" => &["target", "tags"],
        "mark" => &["target", "status"],
        "contests" => &["site", "upcoming", "running", "past", "gym", "offline"],
        _ => &[],
    }
}
fn excluded(name: &str, id: &str) -> bool {
    matches!(
        id,
        "help" | "version" | "color" | "config" | "json" | "events"
    ) || (name == "contests" && matches!(id, "switch" | "no_switch"))
        || (matches!(name, "fetch" | "archive" | "tag" | "mark" | "contests") && id == "problem")
        || (name == "test" && id == "watch")
        || (name == "archive" && matches!(id, "apply" | "plan" | "resume" | "close"))
}
impl Form {
    pub fn new(name: &str) -> doc::Result<Self> {
        let name = if name == "submit" {
            "submit-prep"
        } else {
            name
        };
        if !COMMANDS.contains(&name) {
            return Err(format!("No guided form for {name}"));
        }
        let command = definition(name)?;
        let mut fields = Vec::new();
        for arg in command.get_arguments() {
            let id = arg.get_id().as_str();
            if excluded(name, id) || arg.is_hide_set() {
                continue;
            }
            let choices = arg.get_value_parser().possible_values().map(|values| {
                values
                    .map(|value| value.get_name().to_owned())
                    .collect::<Vec<_>>()
            });
            let kind = if name == "contests" && id == "site" {
                Kind::Choice(vec!["codeforces".into(), "atcoder".into()])
            } else if matches!(arg.get_action(), ArgAction::SetTrue | ArgAction::SetFalse) {
                Kind::Flag
            } else if let Some(choices) = choices {
                Kind::Choice(choices)
            } else if matches!(arg.get_action(), ArgAction::Append)
                || arg.get_num_args().is_some_and(|n| n.max_values() > 1)
            {
                Kind::List
            } else if arg
                .get_value_names()
                .is_some_and(|names| names.iter().any(|n| n == "DURATION"))
            {
                Kind::Duration
            } else {
                Kind::Text
            };
            let mut constraints = Vec::new();
            if arg.is_required_set() {
                constraints.push("Required".to_owned());
            }
            let conflicts = command.get_arg_conflicts_with(arg);
            if !conflicts.is_empty() {
                constraints.push(format!(
                    "Conflicts: {}",
                    conflicts
                        .iter()
                        .map(|a| a.get_id().as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            for group in command.get_groups() {
                if group.get_args().any(|member| member == arg.get_id()) {
                    constraints.push(format!("Group: {}", group.get_id()));
                }
            }
            fields.push(Field {
                arg: arg.clone(),
                kind,
                value: if name == "contests" && id == "site" {
                    "codeforces".into()
                } else {
                    String::new()
                },
                present: name == "contests" && id == "site",
                help: arg.get_help().map(ToString::to_string).unwrap_or_default(),
                constraints: constraints.join(" | "),
                error: None,
            });
        }
        fields.sort_by_key(|field| {
            order(name)
                .iter()
                .position(|id| *id == field.arg.get_id().as_str())
                .unwrap_or(100)
        });
        Ok(Self {
            command: name.into(),
            fields,
            selected: 0,
            reviewing: false,
            scroll: 0,
            error: String::new(),
        })
    }

    /// Import literal palette tokens without dropping unsupported options.
    /// Unsupported nested commands remain in the palette with a useful error.
    pub fn from_input(input: &str) -> doc::Result<Self> {
        let words = palette::split(input)?;
        let mut command_index = 0;
        while let Some(word) = words.get(command_index) {
            if matches!(word.as_str(), "--problem" | "--config" | "--color") {
                command_index += 2;
            } else if ["--problem=", "--config=", "--color="]
                .iter()
                .any(|prefix| word.starts_with(*prefix))
            {
                command_index += 1;
            } else {
                break;
            }
        }
        if !words
            .get(command_index)
            .is_some_and(|word| COMMANDS.contains(&word.as_str()) || word == "submit")
        {
            return Err("No guided form for this command".into());
        }
        let mut form = Self::new(&words[command_index])?;
        let tokens = words
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != command_index)
            .map(|(_, w)| w);
        let mut tokens = tokens.peekable();
        let mut positional = 1;
        let mut output = None;
        while let Some(token) = tokens.next() {
            let (name, inline) = token
                .split_once('=')
                .map_or((token.as_str(), None), |(a, b)| (a, Some(b)));
            if matches!(name, "--events" | "--json") && inline.is_none() {
                if output.replace(name).is_some() {
                    return Err("Only one output mode is allowed".into());
                }
                continue;
            }
            if name == "--color" {
                let value = inline.or_else(|| tokens.next().map(String::as_str));
                if value != Some("never") {
                    return Err("Guided commands use --color never".into());
                }
                continue;
            }
            let index = if name.starts_with('-') {
                form.fields.iter().position(|f| {
                    f.arg
                        .get_long()
                        .is_some_and(|long| name.strip_prefix("--") == Some(long))
                        || f.arg
                            .get_short()
                            .is_some_and(|short| name == format!("-{short}"))
                })
            } else {
                form.fields
                    .iter()
                    .position(|f| f.arg.get_index() == Some(positional))
            }
            .ok_or_else(|| format!("This form cannot import {token}; use the palette directly"))?;
            let field = &mut form.fields[index];
            if field.kind != Kind::List && !field.value.is_empty() {
                return Err(format!(
                    "Repeated argument {name}; use the palette directly"
                ));
            }
            let value = if field.kind == Kind::Flag {
                if inline.is_some() {
                    return Err(format!("Flag {name} takes no value"));
                }
                "true".to_owned()
            } else if name.starts_with('-')
                && inline.is_none()
                && field
                    .arg
                    .get_num_args()
                    .is_some_and(|n| n.min_values() == 0)
                && tokens.peek().is_none_or(|next| next.starts_with('-'))
            {
                field.present = true;
                String::new()
            } else if name.starts_with('-') {
                inline
                    .map(str::to_owned)
                    .or_else(|| tokens.next().cloned())
                    .ok_or_else(|| format!("Missing value for {name}"))?
            } else {
                if field.kind != Kind::List {
                    positional += 1;
                }
                token.clone()
            };
            if field.kind == Kind::List {
                if !field.value.is_empty() {
                    field.value.push(' ');
                }
                field.value.push_str(&quote(&value));
            } else {
                field.value = value;
            }
        }
        if let Some(output) = output {
            if !form.raw_argv()?.iter().any(|arg| arg == output) {
                return Err("This output mode is unavailable in the guided form".into());
            }
        }
        Ok(form)
    }

    fn raw_argv(&self) -> doc::Result<Vec<String>> {
        let mut argv = vec![self.command.clone()];
        // Positional order is independent of the hand-designed display order.
        let mut fields = self.fields.iter().collect::<Vec<_>>();
        fields.sort_by_key(|f| f.arg.get_index().unwrap_or(usize::MAX));
        for field in fields {
            if field.value.is_empty() && !field.present {
                continue;
            }
            let values = field.values()?;
            if let Some(long) = field.arg.get_long() {
                if field.kind == Kind::Flag || (field.present && field.value.is_empty()) {
                    argv.push(format!("--{long}"));
                } else {
                    for value in values {
                        // Equals prevents a value that starts with '-' from becoming an option.
                        argv.push(format!("--{long}={value}"));
                    }
                }
            } else {
                argv.extend(values);
            }
        }
        match self.command.as_str() {
            "test" | "stress" => argv.push("--events".into()),
            "submit-prep" => {
                let source = self
                    .fields
                    .iter()
                    .any(|f| f.arg.get_id() == "source_copy" && !f.value.is_empty());
                argv.push(if source { "--json" } else { "--events" }.into());
            }
            "fetch" => {
                if !self
                    .fields
                    .iter()
                    .any(|f| f.arg.get_id() == "history" && !f.value.is_empty())
                {
                    argv.push("--json".into());
                }
            }
            "archive" => argv.push("--json".into()),
            _ => {}
        }
        Ok(argv)
    }
    pub fn argv(&mut self) -> doc::Result<Vec<String>> {
        self.error.clear();
        for field in &mut self.fields {
            field.error = field.validate().err();
        }
        if self.fields.iter().any(|f| f.error.is_some()) {
            return Err("Correct the labelled field errors".into());
        }
        let result = self.raw_argv().and_then(|argv| {
            let cli = crate::cli::Cli::try_parse_from(
                std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
            )
            .map_err(|e| e.to_string())?;
            cli.validate_surfaces().map_err(|e| e.to_string())?;
            if let Some(crate::cli::Command::Stress(args)) = &cli.command {
                args.validate_playback().map_err(|e| e.to_string())?;
            }
            Ok(argv)
        });
        if let Err(error) = &result {
            self.error.clone_from(error);
        }
        result
    }
    pub fn input(&mut self, key: KeyEvent) {
        if !self.reviewing {
            let field = &mut self.fields[self.selected];
            match key.code {
                KeyCode::Backspace => {
                    if field.kind == Kind::Flag {
                        field.value.clear();
                    } else {
                        field.value.pop();
                    }
                    field.error = field.validate().err();
                    self.error.clear();
                    return;
                }
                KeyCode::Char(' ')
                    if field.kind == Kind::Flag
                        || field
                            .arg
                            .get_num_args()
                            .is_some_and(|n| n.min_values() == 0) =>
                {
                    self.apply(Action::ToggleValue);
                    return;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if field.kind != Kind::Flag && field.value.len() < 8192 {
                        field.value.push(c);
                    }
                    field.error = field.validate().err();
                    self.error.clear();
                    return;
                }
                _ => {}
            }
        }
        if !self.reviewing {
            self.validate_focused();
        }
    }
    pub fn validate_focused(&mut self) {
        let field = &mut self.fields[self.selected];
        field.error = field.validate().err();
        self.error.clear();
    }
    pub fn apply(&mut self, action: Action) {
        if self.reviewing {
            match action {
                Action::Page { down: true } | Action::Move { down: true } => {
                    self.scroll = self.scroll.saturating_add(8)
                }
                Action::Page { down: false } | Action::Move { down: false } => {
                    self.scroll = self.scroll.saturating_sub(8)
                }
                _ => {}
            }
            return;
        }
        match action {
            Action::Page { down: true } => self.scroll = self.scroll.saturating_add(8),
            Action::Page { down: false } => self.scroll = self.scroll.saturating_sub(8),
            Action::Field { previous: false } => {
                self.selected = (self.selected + 1) % self.fields.len()
            }
            Action::Field { previous: true } => {
                self.selected = (self.selected + self.fields.len() - 1) % self.fields.len()
            }
            _ => {
                let field = &mut self.fields[self.selected];
                match (&field.kind, action) {
                    (_, Action::ToggleValue)
                        if field
                            .arg
                            .get_num_args()
                            .is_some_and(|n| n.min_values() == 0)
                            && field.kind != Kind::Flag =>
                    {
                        field.present = !field.present;
                        if !field.present {
                            field.value.clear();
                        }
                    }
                    (Kind::Flag, Action::ToggleValue) => {
                        field.value = if field.value.is_empty() {
                            "true".into()
                        } else {
                            String::new()
                        };
                    }
                    (Kind::Choice(choices), Action::ChooseValue { next }) => {
                        let current = choices
                            .iter()
                            .position(|v| v == &field.value)
                            .map_or(0, |i| i + 1);
                        let index = if next {
                            (current + 1) % (choices.len() + 1)
                        } else {
                            (current + choices.len()) % (choices.len() + 1)
                        };
                        field.value = index
                            .checked_sub(1)
                            .map(|i| choices[i].clone())
                            .unwrap_or_default();
                    }
                    (_, Action::ToggleValue)
                        if field.kind != Kind::Flag && field.value.len() < 8192 =>
                    {
                        field.value.push(' ')
                    }
                    _ => {}
                }
                field.error = field.validate().err();
                self.error.clear();
            }
        }
    }
}
impl Field {
    fn values(&self) -> doc::Result<Vec<String>> {
        if self.kind == Kind::List {
            palette::split(&self.value)
        } else {
            Ok(vec![self.value.clone()])
        }
    }
    fn validate(&self) -> doc::Result<()> {
        if self.value.is_empty() {
            return if self.arg.is_required_set() {
                Err("Required".into())
            } else {
                Ok(())
            };
        }
        if self.kind == Kind::Flag {
            return Ok(());
        }
        let values = self.values()?;
        for value in values {
            // Reuse the exact parser attached to the clap definition, including
            // custom duration/tag/status/id parsers, without cloning constraints
            // whose references belong to the full command's argument graph.
            ClapCommand::new("value")
                .disable_help_flag(true)
                .arg(
                    Arg::new("value")
                        .required(true)
                        .allow_hyphen_values(true)
                        .value_parser(self.arg.get_value_parser().clone()),
                )
                .try_get_matches_from(["value", value.as_str()])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
pub fn command_line(argv: &[String]) -> String {
    argv.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
}
pub fn preview(argv: &[String], config: Option<&std::path::Path>) -> String {
    let mut text = "cpf --color never ".to_owned();
    if let Some(config) = config {
        text.push_str(&format!("--config {:?} ", config.as_os_str()));
    }
    text.push_str(&command_line(argv));
    doc::clean(&text)
}

/// Width-aware wrapping shared by form, flow and inspection screens. Scrolling
/// counts rendered lines, so every byte of a long argv remains reviewable.
pub fn lines(text: &str, width: u16) -> Vec<String> {
    let width = usize::from(width).max(1);
    let mut result = Vec::new();
    for line in text.split('\n') {
        let mut current = String::new();
        let mut used = 0;
        for c in line.chars() {
            let mut encoded = [0; 4];
            let character: &str = c.encode_utf8(&mut encoded);
            let cells = Span::raw(character).width();
            if used + cells > width && !current.is_empty() {
                result.push(std::mem::take(&mut current));
                used = 0;
            }
            if cells <= width {
                current.push(c);
                used += cells;
            }
        }
        result.push(current);
    }
    result
}
pub fn view(
    form: &Form,
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    config: Option<&std::path::Path>,
    hits: &super::mouse::Hits,
) {
    let field = &form.fields[form.selected];
    let mut text = format!(
        "{} | field {}/{}\n",
        form.command,
        form.selected + 1,
        form.fields.len()
    );
    if !form.reviewing {
        text.push_str(&format!(
            "{} ({}): {}{}\n{}\n{}\n",
            field.arg.get_id(),
            field.kind.label(),
            doc::clean(&field.value),
            if field.present && field.value.is_empty() {
                "[enabled without value]"
            } else {
                ""
            },
            doc::clean(&field.help),
            field.constraints
        ));
        if let Some(error) = &field.error {
            text.push_str(&format!("ERROR: {}\n", doc::clean(error)));
        }
        text.push_str("Tab/Up/Down fields | Space flag | <-/-> choice | Backspace edit\n");
    }
    if !form.error.is_empty() {
        text.push_str(&format!("{}\n", doc::clean(&form.error)));
    }
    text.push_str("Final argv (Enter reviews, then Enter runs):\n");
    match form.raw_argv() {
        Ok(argv) => text.push_str(&preview(&argv, config)),
        Err(error) => text.push_str(&doc::clean(&error)),
    }
    let wrapped = lines(&text, area.width.saturating_sub(2));
    hits.scroll(
        area,
        super::mouse::Target::Guided,
        wrapped
            .len()
            .saturating_sub(usize::from(area.height.saturating_sub(2))),
    );
    let scroll = form.scroll.min(
        wrapped
            .len()
            .saturating_sub(usize::from(area.height.saturating_sub(2))),
    );
    frame.render_widget(
        Paragraph::new(
            wrapped
                .into_iter()
                .skip(scroll)
                .map(Line::from)
                .collect::<Vec<_>>(),
        )
        .block(
            Block::default()
                .title(" Guided form | Enter review/run | PgUp/PgDn argv | Esc back ")
                .title_style(theme.accent())
                .borders(Borders::ALL)
                .border_set(theme.borders()),
        )
        .style(theme.text()),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    fn set(form: &mut Form, id: &str, value: &str) {
        form.fields
            .iter_mut()
            .find(|f| f.arg.get_id() == id)
            .unwrap()
            .value = value.into();
    }
    /// R-P03: clap exposes placeholder approval as a form toggle.
    #[test]
    fn fetch_form_has_create_on_failure_toggle() {
        let form = Form::new("fetch").unwrap();
        let field = form
            .fields
            .iter()
            .find(|f| f.arg.get_long() == Some("create-on-failure"))
            .unwrap();
        assert_eq!(field.kind, Kind::Flag);
    }

    #[test]
    fn every_form_round_trips_representative_values_through_cli() {
        for (name, inputs) in [
            ("test", vec![("cases", "'a b' c"), ("deadline", "500ms")]),
            (
                "stress",
                vec![("seed", "17"), ("iterations", "100"), ("time", "2s")],
            ),
            (
                "fetch",
                vec![
                    ("reference", "https://atcoder.jp/contests/abc100"),
                    ("only", "A B"),
                    ("offline", "true"),
                ],
            ),
            (
                "archive",
                vec![
                    ("target", "local:p"),
                    ("cleanup", "quarantine"),
                    ("on_existing", "reuse-identical"),
                ],
            ),
            (
                "submit-prep",
                vec![
                    ("profile", "release"),
                    ("judge", "local"),
                    ("no_copy", "true"),
                ],
            ),
            (
                "add",
                vec![("name", "p"), ("contest", "round"), ("label", "A")],
            ),
            ("tag", vec![("target", "."), ("tags", "dp graph")]),
            ("mark", vec![("target", "."), ("status", "solved")]),
        ] {
            let mut form = Form::new(name).unwrap();
            for (id, value) in inputs {
                set(&mut form, id, value);
            }
            let argv = form.argv().unwrap_or_else(|e| panic!("{name}: {e}"));
            crate::cli::Cli::try_parse_from(
                std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
            )
            .unwrap();
            assert!(form.fields.iter().all(|f| !f.help.is_empty()));
        }
    }
    #[test]
    fn clap_parser_errors_are_attached_to_fields_and_constraints_block_execution() {
        for (name, id, value) in [
            ("stress", "time", "forever"),
            ("stress", "iterations", "0"),
            ("tag", "tags", "BAD!"),
            ("mark", "status", "BAD!"),
        ] {
            let mut form = Form::new(name).unwrap();
            set(&mut form, id, value);
            assert!(form.argv().is_err());
            let field = form.fields.iter().find(|f| f.arg.get_id() == id).unwrap();
            assert!(
                field
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("invalid value"))
            );
        }
        let mut form = Form::new("add").unwrap();
        set(&mut form, "name", "p");
        set(&mut form, "label", "A");
        assert!(form.argv().is_err());
        assert!(form.error.contains("--contest"));
        let mut form = Form::new("submit-prep").unwrap();
        set(&mut form, "copy", "true");
        set(&mut form, "no_copy", "true");
        assert!(form.argv().is_err());
        assert!(form.error.contains("cannot be used"));
    }
    #[test]
    fn palette_import_preserves_quoted_lists_and_global_selection() {
        let mut form =
            Form::from_input("--problem local:p test --case 'a b' --case=c --deadline 2s").unwrap();
        assert!(form.argv().unwrap().contains(&"--case=a b".into()));
        assert!(Form::from_input("test add a").is_err());
        assert!(Form::from_input("test --watch").is_err());
        let mut source = Form::from_input("submit --source-copy").unwrap();
        assert!(source.argv().unwrap().contains(&"--json".into()));
        let mut form = Form::from_input("--problem test stress --iterations 10 --events").unwrap();
        assert!(form.argv().unwrap().contains(&"--problem=test".into()));
        let mut replay = Form::from_input(
            "stress --replay-transcript f-0123456789abcdef0123456789abcdef-0-0 --replay-binaries",
        )
        .unwrap();
        assert!(replay.argv().unwrap().contains(&"--replay-binaries".into()));
    }
    #[test]
    fn all_forms_render_at_supported_sizes_with_monochrome_focus() {
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            for name in COMMANDS {
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
                let form = Form::new(name).unwrap();
                terminal
                    .draw(|f| {
                        view(
                            &form,
                            f,
                            f.area(),
                            Theme::new(true),
                            None,
                            &Default::default(),
                        )
                    })
                    .unwrap();
                let text = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                assert!(text.contains("Final argv"));
                assert!(text.contains("--color never"));
                assert!(!text.contains("Choice(["), "{text}");
            }
            let mut invalid = Form::new("stress").unwrap();
            set(&mut invalid, "time", "forever");
            assert!(invalid.argv().is_err());
            invalid.selected = invalid
                .fields
                .iter()
                .position(|f| f.arg.get_id() == "time")
                .unwrap();
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| {
                    view(
                        &invalid,
                        f,
                        f.area(),
                        Theme::new(true),
                        None,
                        &Default::default(),
                    )
                })
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("ERROR:"));
            assert!(text.contains("invalid value"));
        }
    }
}
