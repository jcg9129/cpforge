//! Solution-only policy for the site's published limits.
use super::{EffectiveNode, MergedConfig};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Off,
    #[default]
    Warn,
    Enforce,
}
impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Enforce => "enforce",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::Args)]
pub struct Overrides {
    /// Set both published judge limit policies (off, warn, enforce).
    #[arg(long, value_enum)]
    pub judge_limits: Option<Mode>,
    /// Override the judge time policy for this run.
    #[arg(long, value_enum)]
    pub judge_time: Option<Mode>,
    /// Override the judge memory policy for this run.
    #[arg(long, value_enum)]
    pub judge_memory: Option<Mode>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub mode: Mode,
    pub source: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub time: Setting,
    pub memory: Setting,
    pub time_ms: Option<u64>,
    #[serde(with = "optional_quantity")]
    pub memory_bytes: Option<u64>,
    pub debug: bool,
    pub local_deadline_ms: Option<u64>,
    pub enforced_deadline_ms: Option<u64>,
    #[serde(with = "optional_quantity")]
    pub enforced_memory_bytes: Option<u64>,
    #[serde(with = "optional_quantity")]
    pub explicit_memory_bytes: Option<u64>,
    pub explicit_memory_source: Option<String>,
    pub memory_mechanism: Option<String>,
    pub memory_fallback: Option<String>,
    pub memory_measured: Option<bool>,
}
impl Policy {
    pub fn compose(merged: &MergedConfig, language: &str, profile: Option<&str>) -> Self {
        let setting = Setting {
            mode: Mode::Warn,
            source: "<built-in>".into(),
        };
        let mut policy = Self {
            time: setting.clone(),
            memory: setting,
            time_ms: None,
            memory_bytes: None,
            debug: false,
            local_deadline_ms: None,
            enforced_deadline_ms: None,
            enforced_memory_bytes: None,
            explicit_memory_bytes: None,
            explicit_memory_source: None,
            memory_mechanism: None,
            memory_fallback: None,
            memory_measured: None,
        };
        for row in rows(merged, language, profile).into_iter().flatten() {
            for (key, setting) in [("time", &mut policy.time), ("memory", &mut policy.memory)] {
                if let Some(node) = row.get(key) {
                    setting.mode = match node.string() {
                        Some("off") => Mode::Off,
                        Some("enforce") => Mode::Enforce,
                        _ => Mode::Warn,
                    };
                    setting.source = bounded_source(format!(
                        "{}:{}",
                        node.origin.file.display(),
                        node.origin.key_path
                    ));
                }
            }
        }
        policy
    }
    pub fn override_modes(&mut self, overrides: Overrides) {
        for (specific, flag, setting) in [
            (overrides.judge_time, "--judge-time", &mut self.time),
            (overrides.judge_memory, "--judge-memory", &mut self.memory),
        ] {
            if let Some(mode) = specific.or(overrides.judge_limits) {
                setting.mode = mode;
                setting.source = if specific.is_some() {
                    flag
                } else {
                    "--judge-limits"
                }
                .into();
            }
        }
    }
}

/// Keep both the supplying path and key visible within the report header budget.
pub(crate) fn bounded_source(source: String) -> String {
    if source.len() <= 512 {
        return source;
    }
    let mut head = 128;
    while !source.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = source.len() - 381;
    while !source.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}…{}", &source[..head], &source[tail..])
}

#[cfg(test)]
mod tests {
    #[test]
    fn judge_sources_keep_both_ends_and_bound_multibyte_paths() {
        let source = format!(
            "debug profile (configured source: /{}/problem.toml:config.judge_limits.memory)",
            "é".repeat(5000)
        );
        let bounded = super::bounded_source(source);
        assert!(bounded.len() <= 512);
        assert!(bounded.starts_with("debug profile (configured source: /"));
        assert!(bounded.ends_with("problem.toml:config.judge_limits.memory)"));
        assert!(bounded.contains('…'));
    }
}

fn rows<'a>(
    merged: &'a MergedConfig,
    language: &str,
    profile: Option<&str>,
) -> Vec<Option<&'a EffectiveNode>> {
    let site = merged.matched_site.as_ref().and_then(EffectiveNode::string);
    let mut rows = vec![
        merged.at(&["judge_limits"]),
        merged.at(&["languages", language, "judge_limits"]),
    ];
    rows.push(site.and_then(|s| merged.at(&["sites", s, "languages", language, "judge_limits"])));
    rows.push(
        profile.and_then(|p| merged.at(&["languages", language, "profiles", p, "judge_limits"])),
    );
    rows.push(site.zip(profile).and_then(|(s, p)| {
        merged.at(&[
            "sites",
            s,
            "languages",
            language,
            "profiles",
            p,
            "judge_limits",
        ])
    }));
    rows.push(merged.at(&["config", "judge_limits"]));
    rows
}

pub(super) fn effective_node(
    merged: &MergedConfig,
    language: &str,
    profile: Option<&str>,
) -> EffectiveNode {
    let mut values = std::collections::BTreeMap::new();
    for key in ["time", "memory"] {
        values.insert(
            key.to_owned(),
            EffectiveNode::new(
                key,
                super::NodeKind::Other,
                super::EffectiveValue::Scalar(super::RawValue::String("warn".into())),
                None,
                super::Provenance::BuiltIn,
                super::stages::origin(&format!("judge_limits.{key}"), "<built-in>"),
            ),
        );
    }
    for row in rows(merged, language, profile).into_iter().flatten() {
        for key in ["time", "memory"] {
            if let Some(node) = row.get(key) {
                values.insert(key.to_owned(), node.clone());
            }
        }
    }
    EffectiveNode::new(
        "judge_limits",
        super::NodeKind::Other,
        super::EffectiveValue::Table(values),
        None,
        super::Provenance::BuiltIn,
        super::stages::origin("judge_limits", "<built-in>"),
    )
}

mod optional_quantity {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => serializer.serialize_some(&value.to_string()),
            None => serializer.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        let value = Option::<String>::deserialize(deserializer)?;
        value
            .map(|s| {
                if s.is_empty()
                    || s.len() > 20
                    || (s.len() > 1 && s.starts_with('0'))
                    || !s.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(serde::de::Error::custom(
                        "expected canonical unsigned decimal",
                    ));
                }
                s.parse().map_err(serde::de::Error::custom)
            })
            .transpose()
    }
}
