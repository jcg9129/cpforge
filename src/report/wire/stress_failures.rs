use super::native::{native_bytes, nsum};
use super::value::*;
use crate::storage::stress_failures::Entry;

pub(crate) fn encode_stress_failures(
    platform: &str,
    problem: &str,
    entries: &[Entry],
    dropped: u32,
) -> Vec<u8> {
    encode(&obj([
        ("schema", n(1)),
        ("document", s("stress_failures")),
        ("platform", s(platform)),
        ("problem", s(problem)),
        (
            "entries",
            array(entries, |entry| {
                let f = entry.failure.as_deref();
                obj([
                    ("name", nsum(&native_bytes(&entry.name), 256)),
                    ("state", s(entry.state)),
                    ("detail", opt(entry.detail.as_deref(), text)),
                    ("id", opt(f, |f| s(&f.id))),
                    ("class", opt(f, |f| s(&f.class))),
                    ("role", opt(f, |f| s(&f.role))),
                    ("reason", opt(f, |f| s(&f.reason))),
                    ("iteration", opt(f, |f| u(f.iteration))),
                    ("seed", opt(f, |f| u(f.seed))),
                    ("shape", opt(f, |f| s(&f.shape))),
                    ("created_at", opt(f, |f| s(&f.created_at))),
                    ("binaries", opt(f, |f| s(f.binaries))),
                ])
            }),
        ),
        ("entries_dropped", n(dropped)),
    ]))
}
