//! Codecs behind `CompressionStream` and `DecompressionStream`
//! (https://compression.spec.whatwg.org/).
//!
//! Each stream owns one codec. Chunks are pushed as they arrive and the output
//! produced so far is returned right away, so a stream never holds more than
//! the codec's own window. Decompression follows Chromium's errors: corrupt
//! input, bytes after the end of the compressed data, and input that ends
//! before the compressed data does are all failures.

use std::io::Write;

use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use flate2::{Compression, Crc, Decompress, FlushDecompress, Status};

pub const UNSUPPORTED_FORMAT: &str = "Unsupported compression format";
pub const INVALID_DATA: &str = "The compressed data was not valid";
pub const TRAILING_DATA: &str = "Junk found after end of compressed data.";
pub const TRUNCATED: &str = "Compressed input was truncated.";

/// Output room added per inflate call. Large enough that ordinary chunks
/// inflate in one call, small enough not to over-allocate for tiny ones.
const INFLATE_STEP: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Deflate,
    DeflateRaw,
    Gzip,
}

impl Format {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "deflate" => Some(Self::Deflate),
            "deflate-raw" => Some(Self::DeflateRaw),
            "gzip" => Some(Self::Gzip),
            _ => None,
        }
    }
}

pub enum Codec {
    Zlib(ZlibEncoder<Vec<u8>>),
    Raw(DeflateEncoder<Vec<u8>>),
    Gzip(GzEncoder<Vec<u8>>),
    Inflate(Inflater),
    Gunzip(Gunzip),
}

impl Codec {
    pub fn new(format: Format, decompress: bool) -> Self {
        match (format, decompress) {
            (Format::Deflate, false) => {
                Self::Zlib(ZlibEncoder::new(Vec::new(), Compression::default()))
            }
            (Format::DeflateRaw, false) => {
                Self::Raw(DeflateEncoder::new(Vec::new(), Compression::default()))
            }
            (Format::Gzip, false) => Self::Gzip(GzEncoder::new(Vec::new(), Compression::default())),
            (Format::Deflate, true) => Self::Inflate(Inflater::new(true)),
            (Format::DeflateRaw, true) => Self::Inflate(Inflater::new(false)),
            (Format::Gzip, true) => Self::Gunzip(Gunzip::default()),
        }
    }

    /// Feeds one chunk and returns the output it made available.
    pub fn push(&mut self, input: &[u8]) -> Result<Vec<u8>, &'static str> {
        // An encoder writes whole deflate blocks into its Vec as they fill;
        // taking the Vec hands those bytes on and leaves the encoder going.
        macro_rules! deflate {
            ($encoder:expr) => {{
                $encoder.write_all(input).map_err(|_| INVALID_DATA)?;
                Ok(std::mem::take($encoder.get_mut()))
            }};
        }
        match self {
            Self::Zlib(encoder) => deflate!(encoder),
            Self::Raw(encoder) => deflate!(encoder),
            Self::Gzip(encoder) => deflate!(encoder),
            Self::Inflate(inflater) => {
                let mut out = Vec::new();
                let rest = inflater.push(input, &mut out)?;
                if !rest.is_empty() {
                    return Err(TRAILING_DATA);
                }
                Ok(out)
            }
            Self::Gunzip(gunzip) => {
                let mut out = Vec::new();
                gunzip.push(input, &mut out)?;
                Ok(out)
            }
        }
    }

    /// Ends the stream and returns the remaining output.
    pub fn finish(self) -> Result<Vec<u8>, &'static str> {
        match self {
            Self::Zlib(encoder) => encoder.finish().map_err(|_| INVALID_DATA),
            Self::Raw(encoder) => encoder.finish().map_err(|_| INVALID_DATA),
            Self::Gzip(encoder) => encoder.finish().map_err(|_| INVALID_DATA),
            Self::Inflate(inflater) => {
                if inflater.done {
                    Ok(Vec::new())
                } else {
                    Err(TRUNCATED)
                }
            }
            Self::Gunzip(gunzip) => {
                if gunzip.state == GunzipState::Done {
                    Ok(Vec::new())
                } else {
                    Err(TRUNCATED)
                }
            }
        }
    }
}

/// A zlib (`deflate`) or raw DEFLATE (`deflate-raw`) decoder.
pub struct Inflater {
    inner: Decompress,
    done: bool,
}

impl Inflater {
    fn new(zlib_header: bool) -> Self {
        Self {
            inner: Decompress::new(zlib_header),
            done: false,
        }
    }

    /// Inflates `input` into `out` and returns the bytes after the end of the
    /// compressed data, which is empty unless the stream ended in this chunk.
    fn push<'a>(
        &mut self,
        mut input: &'a [u8],
        out: &mut Vec<u8>,
    ) -> Result<&'a [u8], &'static str> {
        while !self.done {
            if out.capacity() - out.len() < INFLATE_STEP {
                out.reserve(INFLATE_STEP);
            }
            let room = out.capacity() - out.len();
            let (before_in, before_out) = (self.inner.total_in(), self.inner.total_out());
            let status = self
                .inner
                .decompress_vec(input, out, FlushDecompress::None)
                .map_err(|_| INVALID_DATA)?;
            let consumed = (self.inner.total_in() - before_in) as usize;
            let produced = (self.inner.total_out() - before_out) as usize;
            input = &input[consumed..];
            if status == Status::StreamEnd {
                self.done = true;
            } else if input.is_empty() && produced < room {
                // Everything was read and nothing is left waiting for room.
                break;
            } else if consumed == 0 && produced == 0 {
                return Err(INVALID_DATA);
            }
        }
        Ok(input)
    }
}

#[derive(Default, PartialEq, Eq)]
enum GunzipState {
    #[default]
    Header,
    Body,
    Trailer,
    Done,
}

/// A gzip (RFC 1952) decoder: the member header and trailer are parsed here
/// and the body goes through the raw inflater, so corrupt framing, a CRC or
/// length mismatch, and trailing bytes are all reported.
#[derive(Default)]
pub struct Gunzip {
    state: GunzipState,
    pending: Vec<u8>,
    body: Option<Inflater>,
    crc: Crc,
}

impl Gunzip {
    fn push(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Result<(), &'static str> {
        loop {
            match self.state {
                GunzipState::Header => {
                    self.pending.extend_from_slice(input);
                    let Some(len) = gzip_header_len(&self.pending)? else {
                        return Ok(());
                    };
                    let rest = self.pending.split_off(len);
                    self.pending.clear();
                    self.body = Some(Inflater::new(false));
                    self.state = GunzipState::Body;
                    if rest.is_empty() {
                        return Ok(());
                    }
                    // Continue with the bytes that followed the header.
                    return self.push(&rest, out);
                }
                GunzipState::Body => {
                    let start = out.len();
                    let body = self.body.as_mut().expect("gzip body inflater");
                    let rest = body.push(input, out)?;
                    self.crc.update(&out[start..]);
                    if !body.done {
                        return Ok(());
                    }
                    self.state = GunzipState::Trailer;
                    input = rest;
                }
                GunzipState::Trailer => {
                    let need = 8 - self.pending.len();
                    let take = need.min(input.len());
                    self.pending.extend_from_slice(&input[..take]);
                    input = &input[take..];
                    if self.pending.len() < 8 {
                        return Ok(());
                    }
                    let word = |at: usize| {
                        u32::from_le_bytes(self.pending[at..at + 4].try_into().unwrap())
                    };
                    if word(0) != self.crc.sum() || word(4) != self.crc.amount() {
                        return Err(INVALID_DATA);
                    }
                    self.state = GunzipState::Done;
                }
                GunzipState::Done => {
                    return if input.is_empty() {
                        Ok(())
                    } else {
                        Err(TRAILING_DATA)
                    };
                }
            }
        }
    }
}

/// Length of the gzip member header at the start of `bytes`, `None` while it
/// is still incomplete.
fn gzip_header_len(bytes: &[u8]) -> Result<Option<usize>, &'static str> {
    const FHCRC: u8 = 0x02;
    const FEXTRA: u8 = 0x04;
    const FNAME: u8 = 0x08;
    const FCOMMENT: u8 = 0x10;
    const RESERVED: u8 = 0xe0;

    for (at, expected) in [(0, 0x1f), (1, 0x8b), (2, 8)] {
        match bytes.get(at) {
            Some(&byte) if byte != expected => return Err(INVALID_DATA),
            None => return Ok(None),
            _ => {}
        }
    }
    let Some(&flags) = bytes.get(3) else {
        return Ok(None);
    };
    if flags & RESERVED != 0 {
        return Err(INVALID_DATA);
    }
    let mut len = 10;
    if flags & FEXTRA != 0 {
        let Some(extra) = bytes.get(len..len + 2) else {
            return Ok(None);
        };
        len += 2 + u16::from_le_bytes([extra[0], extra[1]]) as usize;
    }
    for flag in [FNAME, FCOMMENT] {
        if flags & flag != 0 {
            let Some(end) = bytes
                .get(len..)
                .and_then(|rest| rest.iter().position(|&b| b == 0))
            else {
                return Ok(None);
            };
            len += end + 1;
        }
    }
    if flags & FHCRC != 0 {
        let Some(stored) = bytes.get(len..len + 2) else {
            return Ok(None);
        };
        let mut crc = Crc::new();
        crc.update(&bytes[..len]);
        if u16::from_le_bytes([stored[0], stored[1]]) != crc.sum() as u16 {
            return Err(INVALID_DATA);
        }
        len += 2;
    }
    Ok((bytes.len() >= len).then_some(len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(format: Format, decompress: bool, chunks: &[&[u8]]) -> Result<Vec<u8>, &'static str> {
        let mut codec = Codec::new(format, decompress);
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(codec.push(chunk)?);
        }
        out.extend(codec.finish()?);
        Ok(out)
    }

    fn sample() -> Vec<u8> {
        (0..20_000u32)
            .flat_map(|i| format!("line {i} of the sample\n").into_bytes())
            .collect()
    }

    #[test]
    fn every_format_round_trips_through_byte_sized_chunks() {
        let data = sample();
        for format in [Format::Deflate, Format::DeflateRaw, Format::Gzip] {
            let packed = run(format, false, &[&data[..1000], &data[1000..]]).unwrap();
            assert!(packed.len() < data.len() / 4, "{format:?} did not compress");
            let bytes: Vec<&[u8]> = packed.chunks(1).collect();
            assert_eq!(run(format, true, &bytes).unwrap(), data, "{format:?}");
            assert_eq!(run(format, true, &[&packed]).unwrap(), data, "{format:?}");
        }
    }

    #[test]
    fn empty_input_still_makes_a_valid_stream() {
        for format in [Format::Deflate, Format::DeflateRaw, Format::Gzip] {
            let packed = run(format, false, &[]).unwrap();
            assert!(!packed.is_empty());
            assert_eq!(run(format, true, &[&packed]).unwrap(), b"");
        }
    }

    #[test]
    fn gzip_header_fields_are_skipped_and_the_header_crc_checked() {
        // A member with FEXTRA, FNAME, FCOMMENT and FHCRC, built by hand.
        let body = run(Format::DeflateRaw, false, &[b"hello"]).unwrap();
        let mut member = vec![0x1f, 0x8b, 8, 0x1e, 0, 0, 0, 0, 0, 3];
        member.extend([3, 0, b'x', b'y', b'z']);
        member.extend(b"name.txt\0comment\0");
        let mut header_crc = Crc::new();
        header_crc.update(&member);
        member.extend((header_crc.sum() as u16).to_le_bytes());
        member.extend(&body);
        let mut crc = Crc::new();
        crc.update(b"hello");
        member.extend(crc.sum().to_le_bytes());
        member.extend(5u32.to_le_bytes());
        let bytes: Vec<&[u8]> = member.chunks(1).collect();
        assert_eq!(run(Format::Gzip, true, &bytes).unwrap(), b"hello");

        let mut bad = member.clone();
        bad[27] ^= 1;
        assert_eq!(run(Format::Gzip, true, &[&bad]), Err(INVALID_DATA));
    }

    #[test]
    fn decompression_reports_corrupt_trailing_and_truncated_input() {
        let data = sample();
        for format in [Format::Deflate, Format::DeflateRaw, Format::Gzip] {
            let packed = run(format, false, &[&data]).unwrap();
            assert_eq!(
                run(format, true, &[&packed[..packed.len() - 1]]),
                Err(TRUNCATED),
                "{format:?}"
            );
            let mut junk = packed.clone();
            junk.push(0);
            assert_eq!(
                run(format, true, &[&junk]),
                Err(TRAILING_DATA),
                "{format:?}"
            );
            assert_eq!(
                run(format, true, &[&packed, b"x"]),
                Err(TRAILING_DATA),
                "{format:?}"
            );
        }
        assert_eq!(
            run(Format::Deflate, true, &[b"not zlib"]),
            Err(INVALID_DATA)
        );
        assert_eq!(
            run(Format::Gzip, true, &[b"\x1f\x8b\x07"]),
            Err(INVALID_DATA)
        );
        let mut gz = run(Format::Gzip, false, &[&data]).unwrap();
        let crc_at = gz.len() - 8;
        gz[crc_at] ^= 1;
        assert_eq!(run(Format::Gzip, true, &[&gz]), Err(INVALID_DATA));
    }

    #[test]
    fn formats_are_matched_exactly() {
        assert_eq!(Format::parse("gzip"), Some(Format::Gzip));
        assert_eq!(Format::parse("deflate-raw"), Some(Format::DeflateRaw));
        assert_eq!(Format::parse("GZIP"), None);
        assert_eq!(Format::parse("br"), None);
    }
}
