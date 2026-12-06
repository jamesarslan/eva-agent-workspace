//! Deterministic archive writing (.tar.gz and .zip) and SHA-256 helpers.

use std::io::{Cursor, Write};

use flate2::write::GzEncoder;
use flate2::{Compression, GzBuilder};
use sha2::{Digest, Sha256};
use tar::{Builder as TarBuilder, EntryType, Header};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

/// Fixed Unix permission mode for binaries.
pub const MODE_EXECUTABLE: u32 = 0o755;

/// Fixed Unix permission mode for non-executable files.
pub const MODE_REGULAR: u32 = 0o644;

/// Supported bundle archive formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    TarGz,
    Zip,
}

impl ArchiveFormat {
    /// Archive format for the target operating system.
    pub fn for_os(os: &str) -> Self {
        if os.eq_ignore_ascii_case("windows") {
            Self::Zip
        } else {
            Self::TarGz
        }
    }

    /// File extension including leading dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::TarGz => ".tar.gz",
            Self::Zip => ".zip",
        }
    }

    /// Infer archive format from a file path or name.
    pub fn from_filename(name: &str) -> Option<Self> {
        if name.ends_with(".tar.gz") {
            Some(Self::TarGz)
        } else if name.ends_with(".zip") {
            Some(Self::Zip)
        } else {
            None
        }
    }
}

/// One file to place inside a release bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Relative POSIX path inside the archive (e.g. `bin/eva`, `README.txt`).
    pub path: String,
    /// Raw file bytes.
    pub data: Vec<u8>,
    /// True for binaries (`0o755`), false for text/metadata files (`0o644`).
    pub executable: bool,
}

impl ArchiveEntry {
    pub fn mode(&self) -> u32 {
        if self.executable {
            MODE_EXECUTABLE
        } else {
            MODE_REGULAR
        }
    }
}

/// Write a deterministic archive in the requested format.
pub fn write_archive(
    format: ArchiveFormat,
    entries: &[ArchiveEntry],
    mtime_unix: u64,
) -> Result<Vec<u8>, String> {
    match format {
        ArchiveFormat::TarGz => write_tar_gz(entries, mtime_unix),
        ArchiveFormat::Zip => write_zip(entries, mtime_unix),
    }
}

/// Pure function: serialize `entries` into a deterministic `.tar.gz` byte vector.
///
/// Entries are sorted by path, given fixed modes (`0o755` / `0o644`), uid/gid `0`,
/// empty owner/group names, and `mtime_unix`. The gzip header uses `mtime(0)` and
/// fixed OS byte `3` (Unix).
pub fn write_tar_gz(entries: &[ArchiveEntry], mtime_unix: u64) -> Result<Vec<u8>, String> {
    let mut sorted: Vec<&ArchiveEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));

    let gz: GzEncoder<Vec<u8>> = GzBuilder::new()
        .mtime(0)
        .operating_system(3)
        .write(Vec::new(), Compression::default());

    let mut tar = TarBuilder::new(gz);
    for entry in sorted {
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_size(entry.data.len() as u64);
        header.set_mode(entry.mode());
        header.set_uid(0);
        header.set_gid(0);
        let _ = header.set_username("");
        let _ = header.set_groupname("");
        header.set_mtime(mtime_unix);
        header.set_cksum();

        tar.append_data(&mut header, &entry.path, entry.data.as_slice())
            .map_err(|e| format!("failed to add `{}` to tar archive: {e}", entry.path))?;
    }

    let gz = tar
        .into_inner()
        .map_err(|e| format!("failed to finalize tar archive: {e}"))?;
    gz.finish()
        .map_err(|e| format!("failed to finish gzip stream: {e}"))
}

/// Pure function: serialize `entries` into a deterministic `.zip` byte vector.
///
/// Entries are sorted by path, compressed with deflate, given fixed Unix permissions
/// (`0o755` / `0o644`), and stamped with `mtime_unix` converted to a DOS timestamp.
pub fn write_zip(entries: &[ArchiveEntry], mtime_unix: u64) -> Result<Vec<u8>, String> {
    let mut sorted: Vec<&ArchiveEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));

    let dt = unix_to_zip_datetime(mtime_unix);
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        for entry in sorted {
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .system(zip::System::Unix)
                .unix_permissions(entry.mode())
                .last_modified_time(dt);
            zip.start_file(&entry.path, options)
                .map_err(|e| format!("failed to start zip entry `{}`: {e}", entry.path))?;
            zip.write_all(&entry.data)
                .map_err(|e| format!("failed to write zip entry `{}`: {e}", entry.path))?;
        }
        zip.finish()
            .map_err(|e| format!("failed to finish zip archive: {e}"))?;
    }
    Ok(cursor.into_inner())
}

/// Convert Unix epoch seconds to a `zip::DateTime` (clamped to DOS range 1980..=2107).
pub fn unix_to_zip_datetime(secs: u64) -> DateTime {
    // Civil date conversion from Howard Hinnant's algorithm (days since 1970-01-01).
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3_600) as u8;
    let minute = ((rem % 3_600) / 60) as u8;
    // DOS timestamps have 2-second resolution; round down to even second.
    let second = ((rem % 60) & !1) as u8;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    if year < 1980 {
        return DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).unwrap_or_default();
    }
    if year > 2107 {
        return DateTime::from_date_and_time(2107, 12, 31, 23, 59, 58).unwrap_or_default();
    }

    DateTime::from_date_and_time(year as u16, m as u8, d as u8, hour, minute, second)
        .unwrap_or_default()
}

/// Compute lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Format a `.sha256` file in the standard `sha256sum -c` format (`<hex>  <filename>\n`).
pub fn format_sha256_file(hex_digest: &str, filename: &str) -> String {
    format!("{hex_digest}  {filename}\n")
}

/// Format an in-bundle `SHA256SUMS` manifest for `entries` sorted by path (`<hex>  <path>\n`).
pub fn format_sha256sums(entries: &[ArchiveEntry]) -> String {
    let mut sorted: Vec<&ArchiveEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut out = String::new();
    for entry in sorted {
        let digest = sha256_hex(&entry.data);
        out.push_str(&format_sha256_file(&digest, &entry.path));
    }
    out
}
