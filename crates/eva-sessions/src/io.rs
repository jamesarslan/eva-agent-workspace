use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use ring::digest::{digest, SHA256};
use serde_json::{Map, Value};

/// Opens a regular file, transparently streaming `.zst` decompression.
fn open(path: &Path) -> io::Result<Box<dyn Read>> {
    let meta = fs::metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let file = File::open(path)?;
    if path.extension().and_then(|e| e.to_str()) == Some("zst") {
        Ok(Box::new(zstd::stream::read::Decoder::new(file)?))
    } else {
        Ok(Box::new(file))
    }
}

/// Reads up to `limit` bytes from a regular file, transparently streaming `.zst` decompression.
pub fn head(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    open(path)?.take(limit as u64).read_to_end(&mut out)?;
    Ok(out)
}

/// The lines of a file, one after the other in the same buffer.
pub(crate) struct Lines {
    reader: BufReader<io::Take<Box<dyn Read>>>,
    line: Vec<u8>,
}

/// Longest line that is read whole. A longer one arrives in pieces, which are no records.
const LONGEST_LINE: u64 = 32 * 1024 * 1024;

impl Lines {
    /// Those within the first `limit` bytes.
    pub fn open(path: &Path, limit: u64) -> io::Result<Self> {
        let reader = BufReader::with_capacity(64 * 1024, open(path)?.take(limit));
        Ok(Self { reader, line: Vec::new() })
    }

    pub fn next(&mut self) -> Option<&[u8]> {
        self.line.clear();
        let read = (&mut self.reader).take(LONGEST_LINE).read_until(b'\n', &mut self.line).ok()?;
        (read > 0).then_some(self.line.as_slice())
    }
}

/// Parses a JSON byte slice, returning `None` on malformed or deeply nested input.
pub fn parse(raw: &[u8]) -> Option<Value> {
    serde_json::from_slice(raw).ok()
}

/// Parses one line of a file whose lines are JSON objects.
pub(crate) fn record(line: &[u8]) -> Option<Map<String, Value>> {
    match parse(line) {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    }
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
