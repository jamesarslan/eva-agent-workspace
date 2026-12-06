use std::fs::{self, File};
use std::io::{self, BufRead, Read};
use std::path::Path;

use ring::digest::{digest, SHA256};
use serde_json::{Map, Value};

/// Reads up to `limit` bytes from a regular file, transparently streaming `.zst` decompression.
pub fn head(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let file = File::open(path)?;
    let mut out = Vec::new();
    if path.extension().and_then(|e| e.to_str()) == Some("zst") {
        let decoder = zstd::stream::read::Decoder::new(file)?;
        decoder.take(limit as u64).read_to_end(&mut out)?;
    } else {
        file.take(limit as u64).read_to_end(&mut out)?;
    }
    Ok(out)
}

/// Reads a single line up to `cap` bytes (matching Python `stream.readline(cap)`).
pub(crate) fn read_bounded_line(reader: &mut impl BufRead, cap: usize) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(cap as u64).read_until(b'\n', &mut buf)?;
    Ok(buf)
}

/// Parses a JSON byte slice, returning `None` on malformed or deeply nested input.
pub fn parse(raw: &[u8]) -> Option<Value> {
    serde_json::from_slice(raw).ok()
}

/// Parses JSON object records from newline-delimited bytes, dropping an incomplete trailing line.
pub fn records(data: &[u8]) -> Vec<Map<String, Value>> {
    let pieces: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    let slice = if pieces.len() > 1 {
        &pieces[..pieces.len() - 1]
    } else {
        &pieces[..]
    };
    let mut out = Vec::new();
    for raw in slice {
        if raw.is_empty() {
            continue;
        }
        if let Some(Value::Object(map)) = parse(raw) {
            out.push(map);
        }
    }
    out
}

/// Returns the lowercase hexadecimal SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let sum = digest(&SHA256, bytes);
    let mut hex = String::with_capacity(64);
    for byte in sum.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
