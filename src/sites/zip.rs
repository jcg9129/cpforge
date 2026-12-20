//! Bounded, in-memory ZIP sample reader. Entry names are never filesystem paths.
use super::adapter::fail;
use crate::{http::Failure, http::body::DECODED_CAP};
use flate2::{Crc, Decompress, FlushDecompress, Status};
use std::collections::BTreeMap;

pub(crate) type SamplePairs = Vec<[Vec<u8>; 2]>;

fn bad() -> Failure {
    fail("parser_failure", "attachment")
}
fn pairing() -> Failure {
    fail("parser_failure", "pairing")
}
fn too_large() -> Failure {
    fail("unsupported", "sample_too_large")
}
fn bytes(data: &[u8], at: usize, len: usize) -> Result<&[u8], Failure> {
    data.get(at..at.checked_add(len).ok_or_else(bad)?)
        .ok_or_else(bad)
}
fn u16_at(data: &[u8], at: usize) -> Result<u16, Failure> {
    Ok(u16::from_le_bytes(
        bytes(data, at, 2)?.try_into().map_err(|_| bad())?,
    ))
}
fn u32_at(data: &[u8], at: usize) -> Result<u32, Failure> {
    Ok(u32::from_le_bytes(
        bytes(data, at, 4)?.try_into().map_err(|_| bad())?,
    ))
}
fn extra(mut data: &[u8]) -> Result<(), Failure> {
    while !data.is_empty() {
        let kind = u16_at(data, 0)?;
        let len = usize::from(u16_at(data, 2)?);
        if kind == 1 {
            return Err(bad()); // ZIP64 is forbidden even without sentinel sizes.
        }
        data = data.get(4 + len..).ok_or_else(bad)?;
    }
    Ok(())
}
struct Entry<'a> {
    name: &'a str,
    method: u16,
    crc: u32,
    size: usize,
    compressed: &'a [u8],
}
fn entries(data: &[u8]) -> Result<Vec<Entry<'_>>, Failure> {
    if !(data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06")) || data.len() < 22 {
        return Err(bad());
    }
    let end = (data.len().saturating_sub(65535 + 22)..=data.len() - 22)
        .rev()
        .find(|&i| {
            data[i..].starts_with(b"PK\x05\x06")
                && u16_at(data, i + 20).is_ok_and(|n| i + 22 + usize::from(n) == data.len())
        })
        .ok_or_else(bad)?;
    if (end >= 20 && &data[end - 20..end - 16] == b"PK\x06\x07")
        || u16_at(data, end + 4)? != 0
        || u16_at(data, end + 6)? != 0
    {
        return Err(bad());
    }
    let count = usize::from(u16_at(data, end + 10)?);
    if count > 10_000 || usize::from(u16_at(data, end + 8)?) != count {
        return Err(bad());
    }
    let length = u32_at(data, end + 12)?;
    let offset = u32_at(data, end + 16)?;
    if length == u32::MAX || offset == u32::MAX {
        return Err(bad());
    }
    let central = offset as usize;
    if central.checked_add(length as usize) != Some(end) {
        return Err(bad());
    }
    let mut at = central;
    let mut result = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    for _ in 0..count {
        if bytes(data, at, 4)? != b"PK\x01\x02" {
            return Err(bad());
        }
        bytes(data, at, 46)?;
        let flags = u16_at(data, at + 8)?;
        let method = u16_at(data, at + 10)?;
        let crc = u32_at(data, at + 16)?;
        let compressed = u32_at(data, at + 20)?;
        let size = u32_at(data, at + 24)?;
        let name_len = usize::from(u16_at(data, at + 28)?);
        let extra_len = usize::from(u16_at(data, at + 30)?);
        let comment_len = usize::from(u16_at(data, at + 32)?);
        let local = u32_at(data, at + 42)?;
        if flags & 1 != 0
            || !matches!(method, 0 | 8)
            || u16_at(data, at + 34)? != 0
            || [compressed, size, local].contains(&u32::MAX)
        {
            return Err(bad());
        }
        let raw_name = bytes(data, at + 46, name_len)?;
        let name = std::str::from_utf8(raw_name).map_err(|_| bad())?;
        if flags & (1 << 11) == 0 && !raw_name.is_ascii() {
            return Err(bad());
        }
        extra(bytes(data, at + 46 + name_len, extra_len)?)?;
        at += 46 + name_len + extra_len + comment_len;
        if at > end {
            return Err(bad());
        }
        let local = local as usize;
        if bytes(data, local, 4)? != b"PK\x03\x04" {
            return Err(bad());
        }
        bytes(data, local, 30)?;
        let local_name = usize::from(u16_at(data, local + 26)?);
        let local_extra = usize::from(u16_at(data, local + 28)?);
        if u32_at(data, local + 18)? == u32::MAX || u32_at(data, local + 22)? == u32::MAX {
            return Err(bad());
        }
        if u16_at(data, local + 6)? != flags
            || u16_at(data, local + 8)? != method
            || bytes(data, local + 30, local_name)? != raw_name
            || (flags & 8 == 0
                && (u32_at(data, local + 14)? != crc
                    || u32_at(data, local + 18)? != compressed
                    || u32_at(data, local + 22)? != size))
        {
            return Err(bad());
        }
        extra(bytes(data, local + 30 + local_name, local_extra)?)?;
        let start = local + 30 + local_name + local_extra;
        let body = bytes(data, start, compressed as usize)?;
        let mut finish = start + compressed as usize;
        if flags & 8 != 0 {
            let descriptor_matches = |at| {
                bytes(data, at, 12).is_ok_and(|d| {
                    d[..4] == crc.to_le_bytes()
                        && d[4..8] == compressed.to_le_bytes()
                        && d[8..12] == size.to_le_bytes()
                })
            };
            if bytes(data, finish, 4)? == b"PK\x07\x08" && descriptor_matches(finish + 4) {
                finish += 16;
            } else if descriptor_matches(finish) {
                // An unsigned descriptor's CRC may itself equal the signature.
                finish += 12;
            } else {
                return Err(bad());
            }
        }
        if finish > central {
            return Err(bad());
        }
        ranges.push((local, finish));
        result.push(Entry {
            name,
            method,
            crc,
            size: size as usize,
            compressed: body,
        });
    }
    if at != end {
        return Err(bad());
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err(bad());
    }
    Ok(result)
}
fn inflate(entry: &Entry<'_>) -> Result<Vec<u8>, Failure> {
    let mut result = Vec::new();
    if entry.method == 0 {
        if entry.compressed.len() != entry.size {
            return Err(bad());
        }
        result.extend_from_slice(entry.compressed);
    } else {
        let mut inflater = Decompress::new(false);
        let mut scratch = [0; 32 * 1024];
        loop {
            let before_in = inflater.total_in();
            let before_out = inflater.total_out();
            let limit = scratch.len().min(entry.size + 1 - result.len());
            let status = inflater
                .decompress(
                    &entry.compressed[before_in as usize..],
                    &mut scratch[..limit],
                    FlushDecompress::None,
                )
                .map_err(|_| bad())?;
            let produced = (inflater.total_out() - before_out) as usize;
            if result.len() + produced > entry.size {
                return Err(bad());
            }
            result.extend_from_slice(&scratch[..produced]);
            if status == Status::StreamEnd {
                if inflater.total_in() as usize != entry.compressed.len() {
                    return Err(bad());
                }
                break;
            }
            if inflater.total_in() == before_in && produced == 0 {
                return Err(bad());
            }
        }
    }
    let mut crc = Crc::new();
    crc.update(&result);
    if result.len() != entry.size || crc.sum() != entry.crc {
        return Err(bad());
    }
    Ok(result)
}

/// Preserve the inflated sample bytes exactly, including CRs and absent final LFs.
pub(crate) fn samples(data: &[u8]) -> Result<SamplePairs, Failure> {
    let entries = entries(data)?;
    let mut names = BTreeMap::<&str, Vec<usize>>::new();
    for (i, entry) in entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.name.ends_with('/'))
    {
        names.entry(entry.name).or_default().push(i);
    }
    let mut group = None;
    let mut pairs = BTreeMap::new();
    let mut total = 0usize;
    for (i, entry) in entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.name.ends_with('/'))
    {
        let (directory, basename) = entry
            .name
            .rfind('/')
            .map_or(("", entry.name), |at| entry.name.split_at(at + 1));
        let Some(base) = basename.strip_suffix(".in") else {
            continue;
        };
        let digits = base
            .bytes()
            .rev()
            .take_while(u8::is_ascii_digit)
            .count()
            .min(4);
        if digits == 0 {
            continue;
        }
        let (stem, k) = base.split_at(base.len() - digits);
        if stem.contains('\n') {
            continue;
        }
        let current = (directory, stem);
        if group.is_some_and(|g| g != current) {
            return Err(pairing());
        }
        group = Some(current);
        let prefix = entry.name.strip_suffix(".in").ok_or_else(pairing)?;
        let partners: Vec<_> = ["ans", "out"]
            .into_iter()
            .flat_map(|ext| {
                names
                    .get(format!("{prefix}.{ext}").as_str())
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        if partners.len() != 1 {
            return Err(pairing());
        }
        let partner = partners[0];
        let number = k.parse::<u16>().map_err(|_| pairing())?;
        if pairs.insert(number, [i, partner]).is_some() || pairs.len() > 64 {
            return Err(pairing());
        }
        for index in [i, partner] {
            let size = entries[index].size;
            if size > DECODED_CAP {
                return Err(too_large());
            }
            total = total.checked_add(size).ok_or_else(too_large)?;
            if total > 64 * 1024 * 1024 {
                return Err(too_large());
            }
        }
    }
    pairs
        .into_values()
        .map(|[a, b]| Ok([inflate(&entries[a])?, inflate(&entries[b])?]))
        .collect()
}

/// oj.uz: grader packages never supply samples. Unpaired files are ignored.
/// None denotes a grader task; Some(empty) is a valid package without pairs.
pub(crate) fn plain_samples(data: &[u8]) -> Result<Option<SamplePairs>, Failure> {
    let entries = entries(data)?;
    // The archive is saved whole, so every file entry must inflate and match its
    // CRC before it is accepted, whether or not it supplies samples.
    let mut checked = 0usize;
    for entry in entries.iter().filter(|e| !e.name.ends_with('/')) {
        if entry.size > DECODED_CAP {
            return Err(too_large());
        }
        checked = checked.checked_add(entry.size).ok_or_else(too_large)?;
        if checked > 64 * 1024 * 1024 {
            return Err(too_large());
        }
        inflate(entry)?;
    }
    if entries.iter().any(|entry| {
        let base = entry
            .name
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        base.starts_with("grader.")
            || base.ends_with(".h")
            || base.starts_with("stub.")
            || base.starts_with("manager.")
    }) {
        return Ok(None);
    }
    let mut names = BTreeMap::<&str, Vec<usize>>::new();
    for (i, entry) in entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.name.ends_with('/'))
    {
        names.entry(entry.name).or_default().push(i);
    }
    let mut pairs = Vec::new();
    let mut total = 0usize;
    for (name, inputs) in &names {
        let Some(stem) = name
            .strip_suffix(".in")
            .filter(|s| !s.is_empty() && !s.ends_with('/'))
        else {
            continue;
        };
        let partners: Vec<_> = ["out", "ans"]
            .into_iter()
            .flat_map(|ext| {
                names
                    .get(format!("{stem}.{ext}").as_str())
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        if partners.is_empty() {
            continue;
        }
        if inputs.len() != 1 || partners.len() != 1 || pairs.len() == 64 {
            return Err(pairing());
        }
        let input = inputs[0];
        let answer = partners[0];
        for index in [input, answer] {
            if entries[index].size > DECODED_CAP {
                return Err(too_large());
            }
            total = total
                .checked_add(entries[index].size)
                .ok_or_else(too_large)?;
            if total > 64 * 1024 * 1024 {
                return Err(too_large());
            }
        }
        pairs.push((stem, [input, answer]));
    }
    pairs.sort_by(|(a, _), (b, _)| natural(a, b));
    pairs
        .into_iter()
        .map(|(_, [a, b])| {
            Ok([
                super::sample::canonical_text(&inflate(&entries[a])?)?,
                super::sample::canonical_text(&inflate(&entries[b])?)?,
            ])
        })
        .collect::<Result<Vec<_>, Failure>>()
        .map(Some)
}
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    while !x.is_empty() && !y.is_empty() {
        if x[0].is_ascii_digit() && y[0].is_ascii_digit() {
            let nx = x.iter().take_while(|c| c.is_ascii_digit()).count();
            let ny = y.iter().take_while(|c| c.is_ascii_digit()).count();
            let dx = x[..nx]
                .iter()
                .position(|&c| c != b'0')
                .map_or(&x[nx..nx], |i| &x[i..nx]);
            let dy = y[..ny]
                .iter()
                .position(|&c| c != b'0')
                .map_or(&y[ny..ny], |i| &y[i..ny]);
            let order = dx.len().cmp(&dy.len()).then_with(|| dx.cmp(dy));
            if order != Ordering::Equal {
                return order;
            }
            x = &x[nx..];
            y = &y[ny..];
        } else {
            let order = x[0].cmp(&y[0]);
            if order != Ordering::Equal {
                return order;
            }
            x = &x[1..];
            y = &y[1..];
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};

    #[test]
    fn synthetic_archives_match_their_declared_outcomes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("qoj");
        let mut checked = 0;
        for directory in fs::read_dir(root).unwrap() {
            let directory = directory.unwrap().path();
            let body = directory.join("body-2.bin");
            if !body.is_file() {
                continue;
            }
            let doc: toml_edit::DocumentMut = fs::read_to_string(directory.join("case.toml"))
                .unwrap()
                .parse()
                .unwrap();
            let expected = &doc["expect"];
            // HTTP-only refusal vectors do not describe a ZIP parser result.
            if matches!(
                expected.get("reason").and_then(toml_edit::Item::as_str),
                Some("redirect" | "attachment_too_large")
            ) || directory.file_name().unwrap() == "attachment-404"
            {
                continue;
            }
            let result = samples(&fs::read(body).unwrap());
            if let Some(class) = expected.get("failure") {
                let error = result.unwrap_err();
                assert_eq!(
                    error.class,
                    class.as_str().unwrap(),
                    "{}",
                    directory.display()
                );
                assert_eq!(
                    error.reason,
                    expected["reason"].as_str().unwrap(),
                    "{}",
                    directory.display()
                );
            } else {
                let result = result.unwrap();
                let expected = expected["samples"].as_array().unwrap();
                assert_eq!(result.len(), expected.len());
                for (actual, expected) in result.iter().zip(expected) {
                    let expected = expected.as_inline_table().unwrap();
                    for (side, key) in actual.iter().zip(["input", "answer"]) {
                        if let Some(value) = expected.get(key) {
                            assert_eq!(side, value.as_str().unwrap().as_bytes());
                        } else {
                            assert_eq!(
                                side.len(),
                                expected
                                    .get(&format!("{key}_len"))
                                    .unwrap()
                                    .as_integer()
                                    .unwrap() as usize
                            );
                            assert_eq!(
                                format!("{:x}", Sha256::digest(side)),
                                expected
                                    .get(&format!("{key}_sha256"))
                                    .unwrap()
                                    .as_str()
                                    .unwrap()
                            );
                        }
                    }
                }
            }
            checked += 1;
        }
        assert!(checked >= 35);
    }

    #[test]
    fn ojuz_plain_packages_match_normalized_samples_or_grader_warnings() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sites/ojuz");
        let mut checked = 0;
        for directory in fs::read_dir(root).unwrap() {
            let directory = directory.unwrap().path();
            let body = directory.join("body-1.bin");
            if !body.is_file() {
                continue;
            }
            let doc: toml_edit::DocumentMut = fs::read_to_string(directory.join("case.toml"))
                .unwrap()
                .parse()
                .unwrap();
            if doc["exchange"]
                .as_array_of_tables()
                .unwrap()
                .get(1)
                .unwrap()["status"]
                .as_integer()
                != Some(200)
            {
                continue;
            }
            let result = plain_samples(&fs::read(body).unwrap());
            let expected = &doc["expect"];
            if expected.get("attachment").is_none() {
                assert!(result.is_err(), "{}", directory.display());
            } else if expected["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str() == Some("grader_task"))
            {
                assert!(result.unwrap().is_none());
            } else {
                let actual = result.unwrap().unwrap();
                let pairs = expected["samples"].as_array().unwrap();
                assert_eq!(actual.len(), pairs.len(), "{}", directory.display());
                for (actual, expected) in actual.iter().zip(pairs) {
                    let expected = expected.as_inline_table().unwrap();
                    for (side, key) in actual.iter().zip(["input", "answer"]) {
                        assert_eq!(
                            side,
                            expected.get(key).unwrap().as_str().unwrap().as_bytes()
                        );
                    }
                }
            }
            checked += 1;
        }
        assert!(checked >= 12);
    }

    #[test]
    fn every_truncated_prefix_is_refused_without_panicking() {
        let bytes = include_bytes!("../../tests/fixtures/sites/qoj/descriptor/body-2.bin");
        for end in 0..bytes.len() {
            assert!(samples(&bytes[..end]).is_err());
        }
        assert_eq!(samples(bytes).unwrap(), [[b"6".to_vec(), b"36".to_vec()]]);
    }
}
