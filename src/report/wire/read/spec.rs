//! Reconstruct E §2's binary digest from a bounded persisted spec, including
//! legacy specs without host evidence. JSON bytes are not the digest input.
use super::{Error, Result, member, read_u64, string};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(Error("invalid spec array"))
}
fn blob(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}
fn text(hash: &mut Sha256, value: &Value) -> Result<()> {
    blob(hash, string(value)?.as_bytes());
    Ok(())
}
fn native(hash: &mut Sha256, value: &Value) -> Result<()> {
    let encoded = serde_json::to_vec(value).map_err(|_| Error("invalid spec native value"))?;
    let native = super::super::decode_native(&encoded)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let bytes: Vec<_> = native.encode_wide().flat_map(u16::to_le_bytes).collect();
        blob(hash, &bytes);
    }
    #[cfg(not(windows))]
    blob(hash, &super::super::native_bytes(&native));
    Ok(())
}

pub(crate) fn spec_digest(spec: &Value) -> Result<[u8; 32]> {
    let schema = member(spec, "schema")?.as_u64();
    if !matches!(schema, Some(1 | 2))
        || string(member(spec, "platform")?)? != if cfg!(windows) { "windows" } else { "unix" }
    {
        return Err(Error("invalid spec envelope"));
    }
    match (schema, spec.get("configuration_origins")) {
        (Some(1), None) => {}
        (Some(2), Some(origins)) => {
            for origin in array(origins)? {
                let file = member(origin, "file")?;
                let encoded = serde_json::to_vec(file).map_err(|_| Error("invalid origin file"))?;
                super::super::decode_native(&encoded)?;
                string(member(origin, "key")?)?;
                for field in ["line", "col"] {
                    let value = member(origin, field)?;
                    if !value.is_null()
                        && value
                            .as_u64()
                            .is_none_or(|value| value == 0 || value > u64::from(u32::MAX))
                    {
                        return Err(Error("invalid configuration origin position"));
                    }
                }
            }
        }
        _ => return Err(Error("invalid spec configuration origins")),
    }
    let mut hash = Sha256::new();
    text(&mut hash, member(spec, "stage")?)?;
    native(&mut hash, member(spec, "program")?)?;
    let args = array(member(spec, "args")?)?;
    hash.update((args.len() as u64).to_le_bytes());
    for arg in args {
        native(&mut hash, arg)?;
    }
    native(&mut hash, member(spec, "cwd")?)?;
    let env = array(member(spec, "env")?)?;
    hash.update((env.len() as u64).to_le_bytes());
    for pair in env {
        native(&mut hash, member(pair, "name")?)?;
        native(&mut hash, member(pair, "value")?)?;
    }
    let stdin = member(spec, "stdin")?;
    text(&mut hash, member(stdin, "kind")?)?;
    match string(member(stdin, "kind")?)? {
        "file" => native(&mut hash, member(stdin, "path")?)?,
        "connected" => text(&mut hash, member(stdin, "peer")?)?,
        "null" | "forward" | "playback" => {}
        _ => return Err(Error("invalid spec stdin")),
    }
    for name in ["stdout", "stderr"] {
        let stream = member(spec, name)?;
        let sink = member(stream, "sink")?;
        text(&mut hash, member(sink, "kind")?)?;
        match string(member(sink, "kind")?)? {
            "file" => native(&mut hash, member(sink, "path")?)?,
            "forward" => text(&mut hash, member(sink, "stream")?)?,
            "connected" => text(&mut hash, member(sink, "peer")?)?,
            "discard" => {}
            _ => return Err(Error("invalid spec sink")),
        }
        hash.update(read_u64(member(stream, "budget")?)?.to_le_bytes());
        text(&mut hash, member(stream, "on_exceed")?)?;
        hash.update([u8::from(
            member(stream, "events")?
                .as_bool()
                .ok_or(Error("invalid spec events"))?,
        )]);
    }
    hash.update(read_u64(member(spec, "wall_deadline_us")?)?.to_le_bytes());
    let group = member(spec, "deadline_group")?;
    if group.is_null() {
        blob(&mut hash, b"none");
    } else {
        blob(&mut hash, b"some");
        text(&mut hash, group)?;
    }
    let limits = array(member(spec, "limits")?)?;
    hash.update((limits.len() as u64).to_le_bytes());
    for limit in limits {
        text(&mut hash, member(limit, "kind")?)?;
        hash.update(read_u64(member(limit, "bytes")?)?.to_le_bytes());
    }
    let metrics = array(member(spec, "measure")?)?;
    hash.update((metrics.len() as u64).to_le_bytes());
    for metric in metrics {
        text(&mut hash, metric)?;
    }
    let input = member(spec, "stage_input")?;
    if input.is_null() {
        blob(&mut hash, b"none");
    } else {
        blob(&mut hash, b"some");
        native(&mut hash, member(input, "name")?)?;
        native(&mut hash, member(input, "source")?)?;
    }
    let output = member(spec, "output_file")?;
    if output.is_null() {
        blob(&mut hash, b"none");
    } else {
        blob(&mut hash, b"some");
        native(&mut hash, member(output, "name")?)?;
        hash.update(read_u64(member(output, "budget")?)?.to_le_bytes());
    }
    match (spec.get("os"), spec.get("arch")) {
        (Some(os), Some(arch)) => {
            text(&mut hash, os)?;
            text(&mut hash, arch)?;
        }
        (None, None) => {}
        _ => return Err(Error("incomplete spec host evidence")),
    }
    Ok(hash.finalize().into())
}
