use super::*;
use std::io::Write;

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn decode(wire: &[u8], chunk: usize) -> Result<Vec<u8>, BodyError> {
    let mut decoder = BodyDecoder::new(Encoding::Gzip, Some(wire.len() as u64))?;
    for bytes in wire.chunks(chunk) {
        decoder.push(bytes, || Ok(()))?;
    }
    decoder.finish()
}

fn with_fields(wire: &[u8], name: usize, comment: usize) -> Vec<u8> {
    let mut header = wire[..10].to_vec();
    header[3] = 4 | 8 | 16 | 2;
    header.extend_from_slice(&u16::MAX.to_le_bytes());
    header.resize(header.len() + usize::from(u16::MAX), b'e');
    header.resize(header.len() + name, b'n');
    header.push(0);
    header.resize(header.len() + comment, b'c');
    header.push(0);
    let mut crc = Crc::new();
    crc.update(&header);
    header.extend_from_slice(&(crc.sum() as u16).to_le_bytes());
    header.extend_from_slice(&wire[10..]);
    header
}

#[test]
fn encoding_is_single_gzip_or_identity_only() {
    assert_eq!(Encoding::parse([]).unwrap(), Encoding::Identity);
    for value in ["identity", " identity\t"] {
        assert_eq!(Encoding::parse([value]).unwrap(), Encoding::Identity);
    }
    for value in ["gzip", "x-gzip", "GZIP"] {
        assert_eq!(Encoding::parse([value]).unwrap(), Encoding::Gzip);
    }
    for value in ["br", "deflate", "zstd", "", "gzip, gzip", "identity, gzip"] {
        assert_eq!(Encoding::parse([value]), Err(BodyError::BadEncoding));
    }
    assert_eq!(
        Encoding::parse(["gzip", "gzip"]),
        Err(BodyError::BadEncoding)
    );
}

#[test]
fn identity_and_content_length_wire_cap_and_cap_plus_one() {
    assert_eq!(WIRE_CAP, 8_388_608);
    assert_eq!(DECODED_CAP, 8_388_608);
    assert!(matches!(
        BodyDecoder::new(Encoding::Identity, Some(WIRE_CAP as u64 + 1)),
        Err(BodyError::TooLargeWire)
    ));
    let bytes = vec![b'a'; WIRE_CAP];
    let mut decoder = BodyDecoder::new(Encoding::Identity, Some(WIRE_CAP as u64)).unwrap();
    decoder.push(&bytes, || Ok(())).unwrap();
    assert_eq!(decoder.read_limit(), 1);
    assert_eq!(decoder.finish().unwrap(), bytes);
    let mut decoder = BodyDecoder::new(Encoding::Identity, None).unwrap();
    decoder.push(&bytes, || Ok(())).unwrap();
    assert_eq!(decoder.push(b"!", || Ok(())), Err(BodyError::TooLargeWire));
    assert_eq!(decoder.wire_bytes(), WIRE_CAP + 1);
    assert!(decoder.finish().is_err());
}

#[test]
fn gzip_decoded_cap_and_cap_plus_one_bomb() {
    let mut plain = vec![b'x'; DECODED_CAP];
    let wire = gzip(&plain);
    assert_eq!(decode(&wire, 137).unwrap(), plain);
    plain.push(b'x');
    let bomb = gzip(&plain);
    assert!(bomb.len() < 64 * 1024);
    let mut decoder = BodyDecoder::new(Encoding::Gzip, None).unwrap();
    assert_eq!(
        decoder.push(&bomb, || Ok(())),
        Err(BodyError::TooLargeDecoded)
    );
    assert!(decoder.decoded_bytes() <= DECODED_CAP);
    assert!(decoder.finish().is_err());
}

// Construct RFC 1951 stored blocks so the wire size can be exactly the cap.
fn stored_member(length: usize) -> Vec<u8> {
    let mut wire = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
    let mut crc = Crc::new();
    let zeros = [0; 65_535];
    let mut remaining = length;
    while remaining != 0 {
        let count = remaining.min(zeros.len());
        remaining -= count;
        wire.push(u8::from(remaining == 0));
        wire.extend_from_slice(&(count as u16).to_le_bytes());
        wire.extend_from_slice(&(!(count as u16)).to_le_bytes());
        wire.extend_from_slice(&zeros[..count]);
        crc.update(&zeros[..count]);
    }
    wire.extend_from_slice(&crc.sum().to_le_bytes());
    wire.extend_from_slice(&(length as u32).to_le_bytes());
    wire
}

#[test]
fn gzip_wire_cap_and_cap_plus_one() {
    let length = WIRE_CAP - 18 - 5 * 128;
    let mut wire = stored_member(length);
    assert_eq!(wire.len(), WIRE_CAP);
    assert_eq!(decode(&wire, WIRE_STEP).unwrap(), vec![0; length]);
    wire.push(0);
    assert_eq!(decode(&wire, WIRE_STEP), Err(BodyError::TooLargeWire));
    // Exercise the streaming counter, independently of Content-Length.
    let mut decoder = BodyDecoder::new(Encoding::Gzip, None).unwrap();
    decoder.push(&wire[..WIRE_CAP], || Ok(())).unwrap();
    assert_eq!(
        decoder.push(&wire[WIRE_CAP..], || Ok(())),
        Err(BodyError::TooLargeWire)
    );
}

#[test]
fn maximal_optional_fields_and_multimember_work_across_byte_splits() {
    let mut wire = with_fields(&gzip(b"first"), TEXT_CAP, TEXT_CAP);
    wire.extend_from_slice(&gzip(b""));
    wire.extend_from_slice(&gzip(b"second"));
    for chunk in [1, 7, WIRE_STEP] {
        assert_eq!(decode(&wire, chunk).unwrap(), b"firstsecond");
    }
    for (name, comment) in [(TEXT_CAP + 1, 0), (0, TEXT_CAP + 1)] {
        assert_eq!(
            decode(&with_fields(&gzip(b"x"), name, comment), 37),
            Err(BodyError::BadEncoding)
        );
    }
}

#[test]
fn header_crc_payload_crc_size_method_flags_and_truncation_are_checked() {
    let wire = gzip(b"payload");
    for index in [2, 3, wire.len() - 8, wire.len() - 4] {
        let mut corrupt = wire.clone();
        corrupt[index] ^= 0x80;
        assert_eq!(decode(&corrupt, 1), Err(BodyError::BadEncoding));
    }
    let mut fields = with_fields(&wire, 1, 1);
    let header_crc = fields.len() - (wire.len() - 10) - 2;
    fields[header_crc] ^= 1;
    assert_eq!(decode(&fields, 1), Err(BodyError::BadEncoding));
    for end in 0..wire.len() {
        assert_eq!(decode(&wire[..end], 13), Err(BodyError::BadEncoding));
    }
    let mut trailing = wire.clone();
    trailing.extend_from_slice(b"trailing junk");
    assert_eq!(decode(&trailing, 3), Err(BodyError::BadEncoding));
    let mut invalid_deflate = wire;
    invalid_deflate[10] = 7; // Reserved block type.
    assert_eq!(decode(&invalid_deflate, 1), Err(BodyError::BadEncoding));
}

#[test]
fn deadlines_are_checked_during_headers_members_and_bombs() {
    let wires = [
        with_fields(&gzip(b""), TEXT_CAP, TEXT_CAP),
        gzip(b"").repeat(1000),
        gzip(&vec![b'x'; DECODED_CAP + 1]),
    ];
    for wire in wires {
        let mut checks = 0;
        let mut decoder = BodyDecoder::new(Encoding::Gzip, None).unwrap();
        assert_eq!(
            decoder.push(&wire, || {
                checks += 1;
                if checks == 15 {
                    Err(BodyError::Timeout)
                } else {
                    Ok(())
                }
            }),
            Err(BodyError::Timeout)
        );
        assert_eq!(checks, 15);
    }
}

#[test]
fn classification_prefix_drops_a_large_body_at_64_kib() {
    assert_eq!(ERROR_BODY_CAP, 65_536);
    let expanded = vec![b'x'; DECODED_CAP + 1];
    for (encoding, wire) in [
        (Encoding::Identity, expanded.clone()),
        (Encoding::Gzip, gzip(&expanded)),
    ] {
        let mut decoder = BodyDecoder::classification_prefix(encoding, None, WIRE_CAP).unwrap();
        assert_eq!(
            decoder.push(&wire, || Ok(())).unwrap(),
            BodyProgress::PrefixComplete
        );
        assert!(decoder.wire_bytes() <= WIRE_CAP);
        assert_eq!(decoder.finish().unwrap(), expanded[..ERROR_BODY_CAP]);
    }
    // A short prefix still needs complete, valid encoding.
    let wire = gzip(b"small");
    let mut decoder = BodyDecoder::classification_prefix(Encoding::Gzip, None, WIRE_CAP).unwrap();
    decoder.push(&wire[..wire.len() - 1], || Ok(())).unwrap();
    assert_eq!(decoder.finish(), Err(BodyError::BadEncoding));
}

#[test]
fn empty_members_cannot_evade_the_wire_cap() {
    let member = gzip(b"");
    let mut wire = member.repeat(WIRE_CAP / member.len() + 1);
    wire.truncate(WIRE_CAP + 1);
    let mut decoder = BodyDecoder::new(Encoding::Gzip, None).unwrap();
    for chunk in wire[..WIRE_CAP].chunks(WIRE_STEP) {
        decoder.push(chunk, || Ok(())).unwrap();
    }
    assert_eq!(decoder.decoded_bytes(), 0);
    assert_eq!(
        decoder.push(&wire[WIRE_CAP..], || Ok(())),
        Err(BodyError::TooLargeWire)
    );
}
