//! HTTP building blocks. The dispatcher owns requests, deadlines and retries.
//!
//! Used by problem and selection fetching.

pub mod body;
pub mod cache;
pub mod client;
#[cfg(all(test, feature = "http-test-hooks"))]
mod conformance;
pub mod dispatcher;
mod log;
mod outcome;
pub mod permit;
#[cfg(all(test, feature = "http-test-hooks"))]
mod server;
#[cfg(feature = "http-test-hooks")]
pub mod test_hooks;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Failure {
    pub class: &'static str,
    pub reason: &'static str,
    pub retry_at_ms: Option<u64>,
    pub http_status: Option<u16>,
}
impl Failure {
    pub(crate) fn network(reason: &'static str) -> Self {
        Self {
            class: "network",
            reason,
            retry_at_ms: None,
            http_status: None,
        }
    }
    pub(crate) fn classified(class: &'static str) -> Self {
        Self {
            class,
            reason: "",
            retry_at_ms: None,
            http_status: None,
        }
    }
    pub(crate) fn rate(retry_at_ms: u64) -> Self {
        Self {
            class: "rate_limited",
            reason: "",
            retry_at_ms: Some(retry_at_ms),
            http_status: None,
        }
    }
    pub(crate) fn cancelled() -> Self {
        Self::classified("cancelled")
    }
    /// Human context for a problem failure; machine class/reason stay unchanged.
    pub(crate) fn for_problem(&self, identity: &str) -> String {
        let mut message = self.human();
        if self.class == "unsupported" && self.reason == "no_parser" {
            let site = identity.split_once(':').map_or(identity, |(site, _)| site);
            message.push_str(&format!(" (cpf cannot read {site} pages yet)"));
        }
        message
    }
    pub fn human(&self) -> String {
        if self.class == "offline_miss" {
            return crate::human::human(self.class);
        }
        if self.class == "unsupported" && self.reason == "url" {
            return "cpf cannot fetch this URL; see `cpf fetch --help` for supported sites".into();
        }
        if self.reason.is_empty() {
            crate::human::human(self.class)
        } else {
            format!(
                "{}: {}",
                crate::human::human(self.class),
                crate::human::human(self.reason)
            )
        }
    }
    pub fn into_error(self) -> crate::error::Error {
        let mut message = self.human();
        if self.class == "unsupported" && self.reason == "collection" {
            message.push_str(
                "; open one of its numbered contests instead, e.g. https://cses.fi/<c>/list/",
            );
        }
        if self.class == "unsupported" && self.reason == "statement_attachment" {
            message.push_str(
                "; the statement is only an attachment; add the tests manually (cpf test add)",
            );
        }
        if self.class == "unsupported" && self.reason == "attachment_too_large" {
            message.push_str(
                "; the samples archive is too large; add the tests manually (cpf test add)",
            );
        }
        if self.class == "unsupported" && self.reason == "sample_too_large" {
            message.push_str(
                "; a sample in the archive is too large; add the tests manually (cpf test add)",
            );
        }
        if self.class == "cancelled" {
            crate::error::Error::Cancelled(message)
        } else {
            crate::error::Error::Site(message)
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.reason.is_empty() {
            f.write_str(self.class)
        } else {
            write!(f, "{}: {}", self.class, self.reason)
        }
    }
}
impl std::error::Error for Failure {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Warning {
    DurabilityUncertain {
        host: &'static str,
    },
    CooldownNotPersisted {
        host: &'static str,
        retry_at_ms: u64,
    },
}
