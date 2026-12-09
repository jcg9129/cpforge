use super::*;

fn reports() -> Vec<Json> {
    [
        include_bytes!("../../fixtures/passing.json").as_slice(),
        include_bytes!("../../fixtures/interactive_report.json").as_slice(),
        include_bytes!("../../fixtures/file_io_report.json").as_slice(),
        include_bytes!("../../fixtures/batch_scored_report.json").as_slice(),
    ]
    .into_iter()
    .map(|bytes| {
        let mut value = super::super::read_json(bytes).unwrap();
        value.as_object_mut().unwrap().remove("persistence");
        value
    })
    .collect()
}

fn validate_source(value: &Json) -> Result<()> {
    let bytes = serde_json::to_vec(value).unwrap();
    super::super::validate_job_source(value, bytes.len())
}

fn members(value: &Json, path: &str, out: &mut Vec<String>) {
    match value {
        Json::Object(fields) => {
            for (key, value) in fields {
                let path = format!("{path}/{key}");
                out.push(path.clone());
                members(value, &path, out);
            }
        }
        Json::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                members(value, &format!("{path}/{index}"), out);
            }
        }
        _ => {}
    }
}

#[test]
fn complete_finished_report_vectors_require_every_nested_member_and_type() {
    for original in reports() {
        validate_source(&original).unwrap();
        let mut paths = Vec::new();
        members(&original, "", &mut paths);
        for path in paths {
            let (parent, key) = path.rsplit_once('/').unwrap();
            let mut missing = original.clone();
            missing
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(validate_source(&missing).is_err(), "missing {path}");

            let mut wrong_type = original.clone();
            let value = wrong_type.pointer_mut(&path).unwrap();
            if !value.is_null() {
                *value = if value.is_string() {
                    serde_json::json!(false)
                } else {
                    serde_json::json!("wrong-type")
                };
                assert!(validate_source(&wrong_type).is_err(), "wrong type {path}");
            }
        }
    }
}

#[test]
fn complete_report_validation_keeps_unknown_members_and_nullable_fields() {
    fn extend(value: &mut Json) {
        match value {
            Json::Object(fields) => {
                for value in fields.values_mut() {
                    extend(value);
                }
                fields.insert("future_member".into(), serde_json::json!(true));
            }
            Json::Array(values) => values.iter_mut().for_each(extend),
            _ => {}
        }
    }
    for mut original in reports() {
        extend(&mut original);
        validate_source(&original).unwrap();
        original["workspace"] = Json::Null;
        validate_source(&original).unwrap();
    }
}

#[test]
fn complete_report_validation_rejects_null_required_values_and_new_schemas() {
    for original in reports() {
        for path in ["/cpf_version", "/timing", "/result", "/events", "/job"] {
            let mut invalid = original.clone();
            *invalid.pointer_mut(path).unwrap() = Json::Null;
            assert!(validate_source(&invalid).is_err(), "null {path}");
        }
        let mut newer = original;
        newer["schema"] = serde_json::json!(2);
        assert!(validate_source(&newer).is_err());
    }
}

#[test]
fn comparison_and_judged_unchecked_variants_keep_their_required_reasons() {
    for reason in ["no_answer", "checking_unverified", "checking_interrupted"] {
        let mut check = serde_json::json!({"kind": "unchecked", "reason": reason});
        CHECK.validate(&check).unwrap();
        check.as_object_mut().unwrap().remove("reason");
        assert!(CHECK.validate(&check).is_err());
    }
}
