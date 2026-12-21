//! Keep a handle while a folder is in use, and compare the filesystem's
//! identity for it when a caller returns to the same path.
use std::fs::File;
use std::path::Path;

#[derive(Debug)]
pub(crate) struct Directory {
    _handle: File,
    id: String,
}

impl Directory {
    pub(crate) fn key(&self) -> &str {
        &self.id
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        Self::open(path).is_some_and(|other| other.id == self.id)
    }

    pub(crate) fn open(path: &Path) -> Option<Self> {
        Self::try_open(path).ok()
    }

    #[cfg(unix)]
    pub(crate) fn try_open(path: &Path) -> std::io::Result<Self> {
        if !path.symlink_metadata()?.is_dir() {
            return Err(std::io::ErrorKind::NotADirectory.into());
        }
        Self::from_open(File::open(path)?).ok_or_else(|| std::io::ErrorKind::NotADirectory.into())
    }

    #[cfg(unix)]
    pub(crate) fn from_open(file: File) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().ok()?;
        let birth = m
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        m.is_dir().then(|| Self {
            _handle: file,
            id: format!("{}:{}:{birth}", m.dev(), m.ino()),
        })
    }

    #[cfg(windows)]
    pub(crate) fn try_open(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Self::from_open(file).ok_or_else(|| std::io::ErrorKind::NotADirectory.into())
    }

    #[cfg(windows)]
    pub(crate) fn from_open(file: File) -> Option<Self> {
        use std::os::windows::fs::MetadataExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_INFO,
        };
        let meta = file.metadata().ok()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the live directory handle and output buffer match FileIdInfo.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        (ok != 0 && info.FileId.Identifier != [0; 16]).then_some(Self {
            _handle: file,
            id: format!(
                "{}:{:02x?}",
                info.VolumeSerialNumber, info.FileId.Identifier
            ),
        })
    }
}
