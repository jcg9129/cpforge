use super::*;
use crate::report::wire::{encode_native_summary, value::*};
use std::ffi::OsStr;

const SID: &str = "p-20261123T101500000Z-0123456789abcdef";
const TXN: &str = "20261123101500123-0123456789abcdef";

fn snapshot(contest: bool) -> Value {
    let id = if contest {
        format!("c{}", &SID[1..])
    } else {
        SID.into()
    };
    obj([
        ("id", s(&id)),
        ("kind", s(if contest { "contest" } else { "problem" })),
        ("root", obj([("utf8", s("/archive"))])),
        (
            "path",
            s(format!("local/{}/{id}", if contest { "c" } else { "p" })),
        ),
        ("complete", b(true)),
    ])
}
fn omission() -> Value {
    obj([("what", s("runs")), ("count", n(1)), ("bytes", u(7))])
}
fn external() -> Value {
    obj([
        ("kind", s("program")),
        (
            "value",
            Value::Verbatim(encode_native_summary(OsStr::new("/bin/checker"), 512)),
        ),
        ("key", s("checker.program")),
    ])
}
fn optional_list(full: bool, value: Value) -> Value {
    Value::Array(if full { vec![value] } else { vec![] })
}
fn problem(full: bool) -> Value {
    obj([
        ("problem", s("local:p")),
        ("dir", s("p")),
        ("decision", s(if full { "snapshot_only" } else { "export" })),
        (
            "reason",
            if full {
                s("member_of_active_contest")
            } else {
                Value::Null
            },
        ),
        (
            "destination",
            obj([
                ("root", obj([("utf8", s("/archive"))])),
                ("path", s("local/p")),
            ]),
        ),
        ("cleanup", s(if full { "delete" } else { "keep" })),
        (
            "classes",
            array(super::super::CLASSES, |class| {
                let present = matches!(class, "metadata" | "sources")
                    || (full && matches!(class, "notes" | "other"));
                obj([
                    ("class", s(class)),
                    ("files", n(u32::from(present))),
                    ("bytes", u(if present { 7 } else { 0 })),
                    ("kept", b(class != "submit" && !(full && class == "notes"))),
                ])
            }),
        ),
        ("other_files", optional_list(full, s("other.txt"))),
        (
            "omissions",
            optional_list(
                full,
                obj([("what", s("notes")), ("count", n(1)), ("bytes", u(7))]),
            ),
        ),
        ("externals", optional_list(full, external())),
        ("selection", b(full)),
        ("contests", optional_list(full, s("c"))),
        (
            "delete_warning",
            if full {
                s(super::super::DELETE_WARNING)
            } else {
                Value::Null
            },
        ),
    ])
}
fn outcome(full: bool) -> Value {
    obj([
        ("problem", s("local:p")),
        ("snapshot", snapshot(false)),
        ("reused", b(full)),
        ("retirement", s(if full { "retired" } else { "exported" })),
        ("reason", Value::Null),
        ("txn", if full { s(TXN) } else { Value::Null }),
        ("selection_cleared", b(full)),
        (
            "cleanup",
            if full {
                obj([
                    ("state", s("incomplete")),
                    ("trashed", n(1)),
                    ("quarantined", n(1)),
                    ("deleted", n(1)),
                    ("snapshot_only", n(1)),
                    ("quarantine", s(TXN)),
                    (
                        "unsettled",
                        Value::Array(vec![obj([
                            ("path", s("other.txt")),
                            ("reason", s("replaced")),
                        ])]),
                    ),
                    ("unsettled_dropped", n(u32::MAX)),
                ])
            } else {
                Value::Null
            },
        ),
    ])
}

#[test]
fn complete_archive_document_pairs_match_independent_goldens() {
    let mut plans = Vec::new();
    let mut archives = Vec::new();
    let mut restores = Vec::new();
    for full in [false, true] {
        plans.push(
            plan(
                "unix",
                s("f".repeat(64)),
                obj([
                    ("kind", s("problem")),
                    ("identity", s("local:p")),
                    ("dir", s("p")),
                ]),
                Value::Array(vec![problem(full)]),
                Value::Array(if full {
                    vec![s("network_root"), s("root_not_in_roots")]
                } else {
                    vec![]
                }),
            )
            .unwrap(),
        );
        archives.push(
            archive(
                "unix",
                s("f".repeat(64)),
                Value::Array(vec![outcome(full)]),
                if full {
                    obj([
                        ("contest", s("c")),
                        ("snapshot", snapshot(true)),
                        ("complete", b(true)),
                        ("retired", b(true)),
                    ])
                } else {
                    Value::Null
                },
                optional_list(full, outcome(full)),
            )
            .unwrap(),
        );
        let mut external = external();
        if let Value::Object(fields) = &mut external {
            fields.push(("exists", Value::Null));
        }
        restores.push(
            restore(
                "unix",
                snapshot(full),
                Value::Array(vec![obj([
                    ("problem", s("local:p")),
                    ("dir", s("p")),
                    ("origin", if full { s("cses:1") } else { Value::Null }),
                    ("history", s(if full { "restored" } else { "not_restored" })),
                ])]),
                if full { s("c") } else { Value::Null },
                optional_list(full, omission()),
                optional_list(full, external),
                Value::Array(if full {
                    vec![s("dangling_references"), s("submit_not_restored")]
                } else {
                    vec![]
                }),
            )
            .unwrap(),
        );
    }
    for (values, golden) in [
        (
            plans,
            include_bytes!("../report/wire/fixtures/archive_plan_documents.json").as_slice(),
        ),
        (
            archives,
            include_bytes!("../report/wire/fixtures/archive_documents.json").as_slice(),
        ),
        (
            restores,
            include_bytes!("../report/wire/fixtures/restore_documents.json").as_slice(),
        ),
    ] {
        assert_eq!(encode(&Value::Array(values)), golden);
    }
}
