//! Only the bundled bridge's direct image event may supply a photo.
//! Bind it to this one turn and remove the bridge copy as soon as it is read.
#[derive(Clone)]
pub(crate) struct Photo {
    file: std::sync::Arc<tempfile::NamedTempFile>,
    mime: &'static str,
}

impl Photo {
    pub(super) fn image(&self) -> eva_harness::ImageRef {
        eva_harness::ImageRef {
            path: self.file.path().to_owned(),
            name: "Photo".into(),
            mime: self.mime.into(),
            pages: None,
        }
    }
    #[cfg(unix)]
    pub(super) fn take(dir: &std::path::Path, event: &serde_json::Value) -> Option<Self> {
        use std::{
            io::{Read, Write},
            os::unix::fs::{MetadataExt, OpenOptionsExt},
            path::Path,
        };
        let [one] = event["mediaUrls"].as_array()?.as_slice() else {
            return None;
        };
        let path = Path::new(one.as_str()?);
        if path.parent() != Some(dir)
            || !path
                .file_stem()?
                .to_str()?
                .strip_prefix("img_")
                .is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return None;
        }
        let input = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let meta = input.metadata().ok()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return None;
        }
        std::fs::remove_file(path).ok()?;
        const LIMIT: u64 = 8 * 1024 * 1024;
        if meta.len() > LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        input.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != meta.len() {
            return None;
        }
        let mime = eva_files::image_type(&bytes)?;
        if !matches!(mime, "image/png" | "image/jpeg" | "image/webp") {
            return None;
        }
        let mut file = tempfile::NamedTempFile::new().ok()?;
        file.write_all(&bytes).ok()?;
        Some(Self {
            file: std::sync::Arc::new(file),
            mime,
        })
    }
}
