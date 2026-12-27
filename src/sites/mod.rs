//! Site adapters for statement HTML and versioned public REST assets.
//!
//! Parse the entire response with [`Document::parse`] (or its explicit legacy
//! opt-in for acmp) before recognizing a page
//! or selecting samples. A missing sample is an adapter pairing decision; an
//! existing empty sample is a successful zero-byte result.

pub mod aceptaelreto;
pub mod acmp;
mod adapter;
pub mod algotester;
pub mod aoj;
mod api;
pub mod atcoder;
pub mod boj;
pub mod codechef;
pub mod codeforces;
pub(crate) mod contest_list;
pub mod cses;
pub mod dmoj;
pub mod dom;
pub mod dotcpp;
pub mod ecnu;
pub mod eolymp;
pub mod hackerearth;
pub mod hackerrank;
pub mod husc;
pub mod infoarena;
pub mod informatics;
pub mod jutge;
pub mod kattis;
pub mod koistudy;
pub mod librarychecker;
pub mod loj;
pub mod luogu;
pub mod matcom;
pub mod nthu;
pub mod ntucpc;
pub mod nzoi;
pub mod ojuz;
pub mod poj;
pub mod projecteuler;
pub mod qoj;
pub mod quera;
pub(crate) mod recognized;
mod sample;
pub mod spoj;
pub mod szkopul;
pub mod timus;
pub mod tioj;
pub mod toph;
pub mod ucup;
pub mod uoj;
mod uoj_common;
pub mod usaco;
pub mod yukicoder;
pub mod zerojudge;
mod zip;

#[cfg(all(test, feature = "http-test-hooks"))]
pub(crate) use adapter::Page;
pub use adapter::{
    Availability, ContestRef, Fetched, Member, ParsedContest, Problem, ProblemRef, ProblemSet,
    Provenance, Resolved, SectionRef, SelectionFailure, fetch_contest, fetch_problem,
    fetch_section, resolve, saved_page_cap, select_members, supports_from_html,
};
pub(crate) use adapter::{provenance, saved_identity};
pub use dom::Document;
pub use sample::canonical_sample;

/// Classified failures of page decoding and canonical sample extraction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseFailure {
    /// The document contains malformed UTF-8, including outside samples.
    Utf8,
    /// An opted-in encoding cannot decode the response without replacement.
    Encoding,
    /// The declared charset is outside the adapter's accepted encodings.
    UnsupportedCharset,
    /// Canonical bytes, including the final LF, exceed the decoded body cap.
    SampleTooLarge,
}

impl ParseFailure {
    /// Failure class from the sites contract §8.3.
    pub const fn class(self) -> &'static str {
        match self {
            Self::UnsupportedCharset => "unsupported",
            Self::Utf8 | Self::Encoding | Self::SampleTooLarge => "parser_failure",
        }
    }

    /// Machine-readable reason within the failure class.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Encoding => "encoding",
            Self::UnsupportedCharset => "charset",
            Self::SampleTooLarge => "too_large_sample",
        }
    }
}

impl std::fmt::Display for ParseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{{{}}}", self.class(), self.reason())
    }
}

impl std::error::Error for ParseFailure {}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "http-test-hooks"))]
mod fixtures;
