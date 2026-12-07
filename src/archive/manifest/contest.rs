//! Contest member references are validated before any root-relative join.
use super::*;
use crate::names::{ProblemIdentity, collision_key};

pub(super) fn members(value: &Value) -> Result<(), &'static str> {
    let items = array(value, "members")?;
    if items.len() > 256 {
        return Err("member_limit");
    }
    let mut dirs = BTreeSet::new();
    let mut labels = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for member in items {
        let identity = text(member, "identity")?;
        let parsed = ProblemIdentity::parse(identity).map_err(|_| "invalid_member_identity")?;
        let dir = text(member, "dir")?;
        if identity.len() > 256
            || parsed.name().as_str() != dir
            || !dirs.insert(collision_key(dir))
            || !identities.insert(identity)
        {
            return Err("invalid_member_binding");
        }
        let label = member.get("label").ok_or("missing_member_label")?;
        if !label.is_null() {
            let label = label.as_str().ok_or("invalid_member_label")?;
            if label.is_empty()
                || label.len() > 16
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || !labels.insert(label)
            {
                return Err("invalid_member_label");
            }
        }
        let sid = text(member, "snapshot")?;
        if !sid.starts_with("p-") || !snapshot_id(sid) || !digest(&member["manifest_sha256"]) {
            return Err("invalid_member_snapshot");
        }
        let path = text(member, "path")?;
        if path.len() > payload::PATH_BYTES + 39
            || path.split('/').count() > payload::LAYOUT_COMPONENTS + 1
            || path
                .split('/')
                .any(|c| c.starts_with('.') || PortableComponent::new(c).is_err())
            || path.rsplit('/').next() != Some(sid)
        {
            return Err("invalid_member_path");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const SID: &str = "c-20261123T101500123Z-0123456789abcdef";
    fn fixture() -> Value {
        let mut v: Value =
            serde_json::from_slice(include_bytes!("../fixtures/manifest.json")).unwrap();
        v["snapshot"] = json!(SID);
        v["kind"] = json!("contest");
        v["document"] = json!("archive_contest_manifest");
        v["entries"][0]["tree"] = json!("contest");
        v["entries"][0]["path"] = json!("contest.toml");
        v["entries"][0]["source_sha256"] = Value::Null;
        v["layout"] = json!({"template":"{site}/contests/{contest_id}",
            "values":[{"name":"site","value":"local"},{"name":"contest_id","value":"p"}],
            "path":"local/contests/p"});
        v["members"] = json!([{
            "label": "A", "identity": "local:a", "dir": "a",
            "snapshot": "p-20261123T101500123Z-0123456789abcdef",
            "path": "local/a/p-20261123T101500123Z-0123456789abcdef",
            "manifest_sha256": "a".repeat(64)
        }]);
        v
    }
    fn distinct_members(count: usize) -> Value {
        let mut v = fixture();
        let template = v["members"][0].clone();
        v["members"] = Value::Array(
            (0..count)
                .map(|index| {
                    let mut member = template.clone();
                    member["identity"] = json!(format!("local:m{index}"));
                    member["dir"] = json!(format!("m{index}"));
                    member["label"] = json!(format!("L{index}"));
                    member["path"] = json!(format!(
                        "local/m{index}/p-20261123T101500123Z-0123456789abcdef"
                    ));
                    member
                })
                .collect(),
        );
        v
    }
    #[test]
    fn maximum_member_count_preserves_record_order() {
        let v = distinct_members(256);
        let encoded = encode(&v).unwrap();
        assert_eq!(decode(encoded.as_slice(), SID).unwrap(), v);
    }

    #[test]
    fn contest_manifest_round_trip_and_hostile_member_references() {
        let v = fixture();
        let bytes = encode(&v).unwrap();
        assert_eq!(decode(bytes.as_slice(), SID).unwrap(), v);
        for (pointer, replacement) in [
            ("/members/0/path", json!("../outside")),
            ("/members/0/path", json!("C:\\outside")),
            ("/members/0/dir", json!("b")),
            ("/members/0/label", json!("A/B")),
            ("/members/0/snapshot", json!(SID)),
            ("/members/0/manifest_sha256", json!("A".repeat(64))),
            ("/entries/0/tree", json!("problem")),
        ] {
            let mut invalid = v.clone();
            *invalid.pointer_mut(pointer).unwrap() = replacement;
            assert!(encode(&invalid).is_err(), "{pointer}");
        }
        let mut duplicate = v.clone();
        duplicate["members"]
            .as_array_mut()
            .unwrap()
            .push(v["members"][0].clone());
        assert!(encode(&duplicate).is_err());
        let too_many = distinct_members(257);
        // Each entry is valid on its own, so only the count can refuse this set.
        for member in too_many["members"].as_array().unwrap() {
            let mut single = v.clone();
            single["members"] = json!([member]);
            encode(&single).unwrap();
        }
        assert_eq!(encode(&too_many), Err("member_limit"));
    }
}
