//! Independent oracle for the binary execution-spec digest (E §2).
use cpforge::report::wire;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn published_spec_digest(spec: &Value) -> String {
    fn bytes(hash: &mut Sha256, value: &[u8]) {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    fn native(hash: &mut Sha256, value: &Value) {
        let value = wire::decode_native(&serde_json::to_vec(value).unwrap()).unwrap();
        bytes(hash, &wire::native_bytes(&value));
    }
    let mut hash = Sha256::new();
    bytes(&mut hash, spec["stage"].as_str().unwrap().as_bytes());
    native(&mut hash, &spec["program"]);
    let args = spec["args"].as_array().unwrap();
    hash.update((args.len() as u64).to_le_bytes());
    for arg in args {
        native(&mut hash, arg);
    }
    native(&mut hash, &spec["cwd"]);
    let environment = spec["env"].as_array().unwrap();
    hash.update((environment.len() as u64).to_le_bytes());
    for pair in environment {
        native(&mut hash, &pair["name"]);
        native(&mut hash, &pair["value"]);
    }
    let stdin = &spec["stdin"];
    let kind = stdin["kind"].as_str().unwrap();
    bytes(&mut hash, kind.as_bytes());
    match kind {
        "file" => native(&mut hash, &stdin["path"]),
        "connected" => bytes(&mut hash, stdin["peer"].as_str().unwrap().as_bytes()),
        _ => {}
    }
    for name in ["stdout", "stderr"] {
        let stream = &spec[name];
        let sink = &stream["sink"];
        let kind = sink["kind"].as_str().unwrap();
        bytes(&mut hash, kind.as_bytes());
        match kind {
            "file" => native(&mut hash, &sink["path"]),
            "forward" => bytes(&mut hash, sink["stream"].as_str().unwrap().as_bytes()),
            "discard" => {}
            // Session pairs (E §2.1): the peer run id names the other end.
            "connected" => bytes(&mut hash, sink["peer"].as_str().unwrap().as_bytes()),
            other => panic!("invalid persisted sink {other}"),
        }
        hash.update(
            wire::read::read_u64(&stream["budget"])
                .unwrap()
                .to_le_bytes(),
        );
        bytes(&mut hash, stream["on_exceed"].as_str().unwrap().as_bytes());
        hash.update([u8::from(stream["events"].as_bool().unwrap())]);
    }
    hash.update(
        wire::read::read_u64(&spec["wall_deadline_us"])
            .unwrap()
            .to_le_bytes(),
    );
    match spec["deadline_group"].as_str() {
        Some(group) => {
            bytes(&mut hash, b"some");
            bytes(&mut hash, group.as_bytes());
        }
        None => {
            assert!(spec["deadline_group"].is_null());
            bytes(&mut hash, b"none");
        }
    }
    let limits = spec["limits"].as_array().unwrap();
    hash.update((limits.len() as u64).to_le_bytes());
    for limit in limits {
        bytes(&mut hash, limit["kind"].as_str().unwrap().as_bytes());
        hash.update(wire::read::read_u64(&limit["bytes"]).unwrap().to_le_bytes());
    }
    let measures = spec["measure"].as_array().unwrap();
    hash.update((measures.len() as u64).to_le_bytes());
    for metric in measures {
        bytes(&mut hash, metric.as_str().unwrap().as_bytes());
    }
    let input = &spec["stage_input"];
    if input.is_null() {
        bytes(&mut hash, b"none");
    } else {
        bytes(&mut hash, b"some");
        native(&mut hash, &input["name"]);
        native(&mut hash, &input["source"]);
    }
    let output = &spec["output_file"];
    if output.is_null() {
        bytes(&mut hash, b"none");
    } else {
        bytes(&mut hash, b"some");
        native(&mut hash, &output["name"]);
        hash.update(
            wire::read::read_u64(&output["budget"])
                .unwrap()
                .to_le_bytes(),
        );
    }
    if let (Some(os), Some(arch)) = (spec["os"].as_str(), spec["arch"].as_str()) {
        bytes(&mut hash, os.as_bytes());
        bytes(&mut hash, arch.as_bytes());
    }
    format!("{:x}", hash.finalize())
}
