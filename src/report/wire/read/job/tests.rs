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

#[test]
fn cpu_and_pids_values_require_exact_installation_and_consistent_evidence() {
    let vectors: Json =
        serde_json::from_slice(include_bytes!("../../fixtures/resource_vectors.json")).unwrap();
    for limit in vectors.as_array().unwrap().iter().take(4) {
        INSTALLED_LIMIT.validate(limit).unwrap();
        for field in ["effective_soft", "effective_hard"] {
            let mut invalid = limit.clone();
            invalid.as_object_mut().unwrap().remove(field);
            assert!(INSTALLED_LIMIT.validate(&invalid).is_err());
        }
        for field in [
            "configured",
            "normalised",
            "installed",
            "effective_soft",
            "effective_hard",
        ] {
            let mut invalid = limit.clone();
            invalid[field] = serde_json::json!("9999999");
            assert!(
                INSTALLED_LIMIT.validate(&invalid).is_err(),
                "{field}: {invalid}"
            );
        }
    }
    let mut summary = reports().remove(0)["executions"][0]["summary"].clone();
    summary["limits"] = serde_json::json!([vectors[1].clone(), vectors[3].clone()]);
    summary["execution"]["status"] =
        serde_json::json!({"kind":"signalled","signal":24,"core_dumped":false});
    summary["cpu_limit"] = serde_json::json!({"signal":24,"cpu_us":"2000000"});
    summary["class"] = serde_json::json!({"kind":"cpu_time_limit"});
    summary["notes"] = serde_json::json!([vectors[6].clone()]);
    SUMMARY.validate(&summary).unwrap();
    for (signal, usage, valid) in [
        (24, "1899999", false),
        (24, "1900000", true),
        (24, "1999749", true),
        (9, "1999999", false),
        (9, "2000000", true),
    ] {
        let mut boundary = summary.clone();
        boundary["execution"]["status"]["signal"] = serde_json::json!(signal);
        boundary["cpu_limit"] = serde_json::json!({"signal":signal,"cpu_us":usage});
        assert_eq!(
            SUMMARY.validate(&boundary).is_ok(),
            valid,
            "signal={signal}, usage={usage}"
        );
    }
    let mut missing = summary.clone();
    missing.as_object_mut().unwrap().remove("cpu_limit");
    assert!(SUMMARY.validate(&missing).is_err());
    for (pointer, value) in [
        ("/cpu_limit", serde_json::json!(true)),
        ("/cpu_limit/cpu_us", serde_json::json!(2_000_000)),
        ("/cpu_limit/signal", serde_json::json!("24")),
        ("/cpu_limit/cpu_us", serde_json::json!("1899999")),
        ("/cpu_limit/signal", serde_json::json!(9)),
        (
            "/execution/stop_trigger",
            serde_json::json!({"kind":"wall_deadline"}),
        ),
        ("/limits", serde_json::json!([])),
        ("/notes/0/count", serde_json::json!("0")),
    ] {
        let mut invalid = summary.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(SUMMARY.validate(&invalid).is_err(), "{pointer}");
    }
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
            // Early schema-2 reports omit the persistent extensions (§4.17.1).
            let legacy_optional = path == "/sessions"
                || path == "/target/check/interactive/persistent"
                || path.ends_with("/session/persistent");
            let (parent, key) = path.rsplit_once('/').unwrap();
            let mut missing = original.clone();
            missing
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert_eq!(
                validate_source(&missing).is_ok(),
                legacy_optional,
                "missing {path}"
            );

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
fn finished_session_reports_require_format_on_every_transcript_status() {
    let mut original = reports().remove(1);
    let vectors: Json =
        serde_json::from_slice(include_bytes!("../../fixtures/session_size_vectors.json")).unwrap();
    for vector in vectors.as_array().unwrap() {
        let transcript = &vector["transcript"];
        original["target"]["check"]["interactive"]["mode"] = vector["mode"].clone();
        let session = &mut original["tests"][0]["session"];
        session["transcript"] = transcript.clone();
        session["mode"] = vector["mode"].clone();
        if transcript.get("dir").is_some() {
            session["transcript"]["dir"] = serde_json::json!("r00001/transcript");
        }
        validate_source(&original).unwrap();
        let mut missing = original.clone();
        missing["tests"][0]["session"]["transcript"]
            .as_object_mut()
            .unwrap()
            .remove("format");
        // Standalone legacy excerpts remain readable, but finished reports
        // require the explicit member emitted by the current writer.
        super::super::read_session(&missing["tests"][0]["session"]).unwrap();
        assert!(validate_source(&missing).is_err(), "{transcript}");
        for invalid in [serde_json::json!(false), serde_json::json!("2")] {
            let mut wrong_type = original.clone();
            wrong_type["tests"][0]["session"]["transcript"]["format"] = invalid;
            assert!(validate_source(&wrong_type).is_err(), "{transcript}");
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
        newer["schema"] = serde_json::json!(3);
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

#[test]
fn memory_sampling_and_swap_members_are_required_and_strict() {
    let value = serde_json::json!({"kind":"peak_memory", "value":"18446744073709551615", "unit":"bytes", "scope":"root", "aggregation":"max_of_processes", "completeness":"partial", "method":"sampled_phys_footprint", "reason":"sampled", "sampling":{"interval_us":"10000", "samples":"18446744073709551615", "incomplete_samples":"18446744073709551615"}});
    MEASUREMENT.validate(&value).unwrap();
    for (pointer, bad) in [
        ("/kind", serde_json::json!("peak_rss")),
        ("/scope", serde_json::json!("cgroup")),
        ("/sampling/interval_us", serde_json::json!(10000)),
        ("/sampling/interval_us", serde_json::json!("10001")),
        ("/sampling/samples", serde_json::json!("0")),
        (
            "/sampling/incomplete_samples",
            serde_json::json!("18446744073709551616"),
        ),
        (
            "/method",
            serde_json::json!("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
        ),
        ("/reason", Json::Null),
    ] {
        let mut invalid = value.clone();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        assert!(
            MEASUREMENT.validate(&invalid).is_err(),
            "{pointer}: {invalid}"
        );
    }
    let mut missing = value;
    missing.as_object_mut().unwrap().remove("sampling");
    assert!(MEASUREMENT.validate(&missing).is_err());
    let mut limit = serde_json::json!({"kind":"cgroup_memory", "configured":"4097", "normalised":"8192", "installed":"8192", "mechanism":"cgroup_memory_max", "effective_soft":null, "effective_hard":null, "swap":"not_limited", "outer":{"kind":"unknown"}, "inherited_soft":null, "inherited_hard":null});
    INSTALLED_LIMIT.validate(&limit).unwrap();
    limit["kind"] = serde_json::json!("sampled_memory");
    assert!(INSTALLED_LIMIT.validate(&limit).is_err());
    limit["swap"] = Json::Null;
    INSTALLED_LIMIT.validate(&limit).unwrap();
    limit.as_object_mut().unwrap().remove("swap");
    assert!(INSTALLED_LIMIT.validate(&limit).is_err());
}

#[test]
fn stress_pass_numbers_are_nullable_and_match_the_side_run_token() {
    for role in crate::jobs::engine::stress::BatchRole::TWO_PASS {
        let mut run = serde_json::json!({"role":role.token(), "class":null, "pass":role.pass(), "record":null});
        stress_run(&run).unwrap();
        for invalid in [
            serde_json::json!(0),
            serde_json::json!(3),
            serde_json::json!("1"),
        ] {
            run["pass"] = invalid;
            assert!(stress_run(&run).is_err());
        }
        run["pass"] = if role.pass().is_some() {
            Json::Null
        } else {
            serde_json::json!(1)
        };
        assert!(stress_run(&run).is_err());
    }
}
