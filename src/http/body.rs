//! Streaming content decoding with independent wire and decoded byte limits.
//!
//! Gzip headers are parsed here, rather than by an allocating wrapper. The
//! locked flate2 1.1.11 / miniz_oxide 0.9.1 raw inflater retains one roughly
//! 43 KiB state allocation, reused between members. Optional fields are skipped
//! without allocation. Output capacity grows within its fixed decoded limit.

use flate2::{Crc, Decompress, FlushDecompress, Status};
use std::fmt;

pub const WIRE_CAP: usize = 8 * 1024 * 1024;
pub const DECODED_CAP: usize = 8 * 1024 * 1024;
pub const WIRE_STEP: usize = 64 * 1024;
pub const ERROR_BODY_CAP: usize = 64 * 1024;
const OUTPUT_STEP: usize = 32 * 1024;
const TEXT_CAP: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyError {
    TooLargeWire,
    TooLargeDecoded,
    BadEncoding,
    Timeout,
}

impl fmt::Display for BodyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLargeWire => "too_large_wire",
            Self::TooLargeDecoded => "too_large_decoded",
            Self::BadEncoding => "bad_encoding",
            Self::Timeout => "timeout",
        })
    }
}

impl std::error::Error for BodyError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoding {
    Identity,
    Gzip,
}

impl Encoding {
    /// Supply every Content-Encoding field value, including repeated fields.
    /// An absent field means identity; lists and empty fields are invalid.
    pub fn parse<'a>(values: impl IntoIterator<Item = &'a str>) -> Result<Self, BodyError> {
        let mut values = values.into_iter();
        let Some(value) = values.next() else {
            return Ok(Self::Identity);
        };
        if values.next().is_some() {
            return Err(BodyError::BadEncoding);
        }
        match value.trim() {
            v if v.eq_ignore_ascii_case("identity") => Ok(Self::Identity),
            v if v.eq_ignore_ascii_case("gzip") || v.eq_ignore_ascii_case("x-gzip") => {
                Ok(Self::Gzip)
            }
            _ => Err(BodyError::BadEncoding),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyProgress {
    NeedMore,
    /// A non-200 classification prefix is complete; drop the connection.
    PrefixComplete,
}

#[derive(Debug)]
pub struct BodyDecoder {
    gzip: Option<Box<Gzip>>,
    wire_bytes: usize,
    decoded: Vec<u8>,
    failed: bool,
    decoded_limit: usize,
    wire_limit: usize,
    prefix: bool,
}

impl BodyDecoder {
    /// Reject an oversized Content-Length before accepting body bytes.
    pub fn new(encoding: Encoding, content_length: Option<u64>) -> Result<Self, BodyError> {
        Self::with_limits(encoding, content_length, WIRE_CAP, DECODED_CAP)
    }

    /// Decode a non-200 response only up to its classification prefix. A full
    /// prefix is intentionally incomplete: the caller drops the connection.
    /// The request's wire limit still applies independently of the output cap.
    pub fn classification_prefix(
        encoding: Encoding,
        content_length: Option<u64>,
        wire_limit: usize,
    ) -> Result<Self, BodyError> {
        Self::bounded(encoding, content_length, wire_limit, ERROR_BODY_CAP, true)
    }

    pub fn with_limits(
        encoding: Encoding,
        content_length: Option<u64>,
        wire_limit: usize,
        decoded_limit: usize,
    ) -> Result<Self, BodyError> {
        Self::bounded(encoding, content_length, wire_limit, decoded_limit, false)
    }

    fn bounded(
        encoding: Encoding,
        content_length: Option<u64>,
        wire_limit: usize,
        decoded_limit: usize,
        prefix: bool,
    ) -> Result<Self, BodyError> {
        if content_length.is_some_and(|length| length > wire_limit as u64) {
            return Err(BodyError::TooLargeWire);
        }
        Ok(Self {
            gzip: (encoding == Encoding::Gzip).then(|| Box::new(Gzip::new())),
            wire_bytes: 0,
            decoded: Vec::new(),
            failed: false,
            decoded_limit,
            wire_limit,
            prefix,
        })
    }

    pub fn wire_bytes(&self) -> usize {
        self.wire_bytes
    }

    pub fn decoded_bytes(&self) -> usize {
        self.decoded.len()
    }

    /// The caller reads at most min(WIRE_STEP, remaining wire allowance + 1)
    /// bytes from the transport. Check the attempt deadline between all steps,
    /// including header-only steps and empty members.
    pub fn push(
        &mut self,
        input: &[u8],
        mut check_deadline: impl FnMut() -> Result<(), BodyError>,
    ) -> Result<BodyProgress, BodyError> {
        if self.failed {
            return Err(BodyError::BadEncoding);
        }
        let result = self.push_inner(input, &mut check_deadline);
        self.failed = result.is_err();
        result
    }

    /// Maximum next transport read, including the single overflow probe byte.
    pub fn read_limit(&self) -> usize {
        WIRE_STEP.min(self.wire_limit.saturating_sub(self.wire_bytes) + 1)
    }

    fn push_inner(
        &mut self,
        input: &[u8],
        check_deadline: &mut impl FnMut() -> Result<(), BodyError>,
    ) -> Result<BodyProgress, BodyError> {
        if self.prefix && self.decoded.len() == self.decoded_limit {
            return Ok(BodyProgress::PrefixComplete);
        }
        let mut output = [0; OUTPUT_STEP];
        for mut input in input.chunks(WIRE_STEP) {
            check_deadline()?;
            if input.len() > self.wire_limit - self.wire_bytes {
                self.wire_bytes = self.wire_limit + 1;
                return Err(BodyError::TooLargeWire);
            }
            self.wire_bytes += input.len();
            if let Some(gzip) = &mut self.gzip {
                // Drain buffered inflate output even if the last input byte was
                // consumed. Otherwise the final push could hide a cap overflow.
                loop {
                    check_deadline()?;
                    let remaining = self.decoded_limit - self.decoded.len();
                    let output_limit = output.len().min(remaining + usize::from(!self.prefix));
                    let before_stage = gzip.stage;
                    let (consumed, produced) = gzip.step(input, &mut output[..output_limit])?;
                    if produced > self.decoded_limit - self.decoded.len() {
                        return Err(BodyError::TooLargeDecoded);
                    }
                    append(&mut self.decoded, &output[..produced], self.decoded_limit);
                    if self.prefix && self.decoded.len() == self.decoded_limit {
                        return Ok(BodyProgress::PrefixComplete);
                    }
                    input = &input[consumed..];
                    if input.is_empty() && produced < output_limit {
                        break;
                    }
                    if consumed == 0 && produced == 0 && gzip.stage == before_stage {
                        return Err(BodyError::BadEncoding);
                    }
                }
            } else {
                let remaining = self.decoded_limit - self.decoded.len();
                if !self.prefix && input.len() > remaining {
                    return Err(BodyError::TooLargeDecoded);
                }
                let count = input.len().min(remaining);
                append(&mut self.decoded, &input[..count], self.decoded_limit);
                if self.prefix && self.decoded.len() == self.decoded_limit {
                    return Ok(BodyProgress::PrefixComplete);
                }
            }
        }
        Ok(BodyProgress::NeedMore)
    }

    /// Call only after the complete wire body, so truncation is distinguishable
    /// from a member split across transport chunks.
    pub fn finish(self) -> Result<Vec<u8>, BodyError> {
        let full_prefix = self.prefix && self.decoded.len() == self.decoded_limit;
        if self.failed || (!full_prefix && self.gzip.as_ref().is_some_and(|gzip| !gzip.complete()))
        {
            return Err(BodyError::BadEncoding);
        }
        Ok(self.decoded)
    }
}

fn append(body: &mut Vec<u8>, bytes: &[u8], limit: usize) {
    let required = body.len() + bytes.len();
    if required > body.capacity() {
        // Vec's usual growth policy is not itself a contract. Bound requested
        // capacity explicitly, and keep small bodies small for large headers.
        let capacity = required.next_power_of_two().min(limit);
        body.reserve_exact(capacity - body.len());
    }
    body.extend_from_slice(bytes);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Fixed,
    ExtraLength,
    Extra,
    Name,
    Comment,
    HeaderCrc,
    Deflate,
    Trailer,
}

#[derive(Debug)]
struct Gzip {
    stage: Stage,
    scratch: [u8; 10],
    position: usize,
    flags: u8,
    remaining: usize,
    text_bytes: usize,
    members: usize,
    header_crc: Crc,
    data_crc: Crc,
    inflate: Decompress,
}

impl Gzip {
    fn new() -> Self {
        Self {
            stage: Stage::Fixed,
            scratch: [0; 10],
            position: 0,
            flags: 0,
            remaining: 0,
            text_bytes: 0,
            members: 0,
            header_crc: Crc::new(),
            data_crc: Crc::new(),
            inflate: Decompress::new(false),
        }
    }

    fn complete(&self) -> bool {
        self.members != 0 && self.stage == Stage::Fixed && self.position == 0
    }

    fn next_field(&mut self) {
        self.position = 0;
        self.text_bytes = 0;
        self.stage = if self.flags & 4 != 0 {
            self.flags &= !4;
            Stage::ExtraLength
        } else if self.flags & 8 != 0 {
            self.flags &= !8;
            Stage::Name
        } else if self.flags & 16 != 0 {
            self.flags &= !16;
            Stage::Comment
        } else if self.flags & 2 != 0 {
            self.flags &= !2;
            Stage::HeaderCrc
        } else {
            Stage::Deflate
        };
    }

    fn step(&mut self, input: &[u8], output: &mut [u8]) -> Result<(usize, usize), BodyError> {
        if self.stage == Stage::Deflate {
            let before_in = self.inflate.total_in();
            let before_out = self.inflate.total_out();
            let status = self
                .inflate
                .decompress(input, output, FlushDecompress::None)
                .map_err(|_| BodyError::BadEncoding)?;
            let consumed = (self.inflate.total_in() - before_in) as usize;
            let produced = (self.inflate.total_out() - before_out) as usize;
            self.data_crc.update(&output[..produced]);
            if status == Status::StreamEnd {
                self.stage = Stage::Trailer;
                self.position = 0;
            }
            return Ok((consumed, produced));
        }
        let Some(&byte) = input.first() else {
            return Ok((0, 0));
        };
        if !matches!(self.stage, Stage::HeaderCrc | Stage::Trailer) {
            self.header_crc.update(&[byte]);
        }
        match self.stage {
            Stage::Fixed => {
                self.scratch[self.position] = byte;
                self.position += 1;
                if self.position == 10 {
                    if self.scratch[..3] != [0x1f, 0x8b, 8] || self.scratch[3] & 0xe0 != 0 {
                        return Err(BodyError::BadEncoding);
                    }
                    self.flags = self.scratch[3];
                    self.next_field();
                }
            }
            Stage::ExtraLength => {
                self.scratch[self.position] = byte;
                self.position += 1;
                if self.position == 2 {
                    self.remaining = u16::from_le_bytes([self.scratch[0], byte]) as usize;
                    if self.remaining == 0 {
                        self.next_field();
                    } else {
                        self.stage = Stage::Extra;
                    }
                }
            }
            Stage::Extra => {
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.next_field();
                }
            }
            Stage::Name | Stage::Comment => {
                if byte == 0 {
                    self.next_field();
                } else {
                    self.text_bytes += 1;
                    if self.text_bytes > TEXT_CAP {
                        return Err(BodyError::BadEncoding);
                    }
                }
            }
            Stage::HeaderCrc => {
                self.scratch[self.position] = byte;
                self.position += 1;
                if self.position == 2 {
                    let expected = u16::from_le_bytes([self.scratch[0], byte]);
                    if expected != self.header_crc.sum() as u16 {
                        return Err(BodyError::BadEncoding);
                    }
                    self.next_field();
                }
            }
            Stage::Trailer => {
                self.scratch[self.position] = byte;
                self.position += 1;
                if self.position == 8 {
                    let crc = u32::from_le_bytes(self.scratch[..4].try_into().unwrap());
                    let size = u32::from_le_bytes(self.scratch[4..8].try_into().unwrap());
                    if crc != self.data_crc.sum() || size != self.data_crc.amount() {
                        return Err(BodyError::BadEncoding);
                    }
                    self.members += 1;
                    self.inflate.reset(false);
                    self.data_crc.reset();
                    self.header_crc.reset();
                    self.stage = Stage::Fixed;
                    self.position = 0;
                }
            }
            Stage::Deflate => unreachable!("handled before header parsing"),
        }
        Ok((1, 0))
    }
}

#[cfg(test)]
mod tests;
