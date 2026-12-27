//! What Chat and Work share about the files a person sends: what a file is, how large it may be, how
//! it arrives and is kept, what a model reads of it and how the page gets it back.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use eva_files::{
    is_pdf, pdf_text_path, LARGE_FILE, LARGE_IMAGE, LARGE_OTHER, LARGE_PDF, LARGE_VIDEO, LONG_CHAT_TEXT, LONG_WORK_TEXT,
    EMPTY, NO_PDF, OTHER_BYTES, PDF_BYTES, VIDEO_BYTES, WORK_TEXT_BYTES,
};
pub(crate) use eva_files::{clean_name, image_type, Place, CHAT_TEXT_BYTES, IMAGE_BYTES, NO_VIDEO, PER_MESSAGE, WRONG_KIND};
use eva_harness::{ImageRef, PDF};
use eva_video::{Kind, Machine, ThisComputer};
use futures_util::StreamExt;
use rusqlite::{Connection, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncWriteExt;

use crate::db::EvaDb;

pub(crate) const GONE: &str = "An attached file is no longer available. Attach it again.";
pub(crate) const NOT_SAVED: &str = "This file is no longer saved.";

/// The preview of a video lies beside it, under the ID of the file with this ending.
const PREVIEW: &str = "preview";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentFile {
    pub id: String,
    pub name: String,
    /// "image", "video", "pdf", "text", or "file" for everything else.
    pub kind: String,
    pub mime: String,
    pub size: i64,
    /// The length of a video, when the file says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<i64>,
    /// The length of a PDF, when this computer can read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<i64>,
    /// Something in it looks like a key. Models read it without that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guarded: bool,
}

impl SentFile {
    /// Whether a program that only takes text can do nothing with it.
    pub(crate) fn needs_a_model_that_sees(&self) -> bool {
        self.kind == "image" || self.kind == "pdf" && self.pages.is_none()
    }
}

/// The columns that say what a file is, in the order `row` reads them.
pub(crate) const COLUMNS: &str = "id, name, kind, mime, size, seconds, pages, guarded";

pub(crate) fn row(r: &Row<'_>) -> rusqlite::Result<SentFile> {
    Ok(SentFile {
        id: r.get(0)?,
        name: r.get(1)?,
        kind: r.get(2)?,
        mime: r.get(3)?,
        size: r.get(4)?,
        seconds: r.get(5)?,
        pages: r.get(6)?,
        guarded: r.get::<_, Option<bool>>(7)?.unwrap_or(false),
    })
}

/// Add the newer columns to a table of an older Eva. A column that is already there is no error.
pub(crate) fn add_columns(conn: &Connection, table: &str) {
    for column in ["seconds INTEGER", "pages INTEGER", "guarded INTEGER"] {
        let _ = conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column}"), []);
    }
}

pub(crate) fn refuse(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into(), "code": "chat_file" }))).into_response()
}

/// Make a folder that only the owner of this computer can open.
pub(crate) fn private_folder(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::io::Write::write_all(&mut private_file(path)?, bytes)
}

/// Remove a file with all that was made from it.
pub(crate) fn remove(dir: &Path, id: &str) {
    if let Some(name) = Path::new(id).file_name() {
        let path = dir.join(name);
        let _ = std::fs::remove_file(path.with_extension(PREVIEW));
        let _ = std::fs::remove_file(pdf_text_path(&path));
        eva_files::forget_copies(&path);
        let _ = std::fs::remove_file(path);
    }
}

/// A second copy with an ID of its own.
pub(crate) fn duplicate(from: &Path, old: &str, to: &Path, new: &str) -> std::io::Result<()> {
    private_folder(to)?;
    std::io::copy(&mut std::fs::File::open(from.join(old))?, &mut private_file(&to.join(new))?)?;
    if let Ok(text) = std::fs::read(pdf_text_path(&from.join(old))) {
        write_private(&pdf_text_path(&to.join(new)), &text)?;
    }
    Ok(())
}

/// A file that lies in its folder and has no row yet. It is removed when it does not get one.
pub(crate) struct Arrived {
    pub file: SentFile,
    dir: PathBuf,
    kept: bool,
}

impl Arrived {
    pub(crate) fn keep(mut self, save: impl FnOnce(&mut SentFile) -> Result<(), String>) -> Result<SentFile, String> {
        save(&mut self.file)?;
        self.kept = true;
        Ok(std::mem::take(&mut self.file))
    }
}

impl Drop for Arrived {
    fn drop(&mut self) {
        if !self.kept {
            remove(&self.dir, &self.file.id);
        }
    }
}

/// The same protection as typed text: secrets never reach a model or the disk. Says whether there
/// was one.
fn protected(db: &EvaDb, body: &str) -> (String, bool) {
    let safe = db.secrets_vault.obfuscate_file_if_enabled(db, body);
    let safe = db.secrets_vault.scrub_output(&safe);
    let guarded = safe != body;
    (safe, guarded)
}

/// Keep a file whose bytes are all here: an image or a text, and in Work any other small file.
pub(crate) fn keep_bytes(db: &EvaDb, dir: &Path, name: &str, place: Place, bytes: &[u8]) -> Result<Arrived, String> {
    let mut file = SentFile {
        id: uuid::Uuid::new_v4().simple().to_string(),
        name: clean_name(&crate::secrets::without_locks(&db.secrets_vault.scrub_output(name))),
        ..Default::default()
    };
    let text = std::str::from_utf8(bytes).ok().filter(|body| !body.contains('\0'));
    let safe;
    let bytes = match (image_type(bytes), text) {
        (Some(_), _) if bytes.len() > IMAGE_BYTES => return Err(LARGE_IMAGE.into()),
        (Some(mime), _) => {
            (file.kind, file.mime) = ("image".into(), mime.into());
            bytes
        }
        (None, Some(body)) => {
            match place {
                Place::Chat if body.len() > CHAT_TEXT_BYTES => {
                    return Err(LONG_CHAT_TEXT.into())
                }
                Place::Work if body.len() > WORK_TEXT_BYTES => return Err(LONG_WORK_TEXT.into()),
                _ => {}
            }
            (safe, file.guarded) = protected(db, body);
            (file.kind, file.mime) = ("text".into(), "text/plain".into());
            safe.as_bytes()
        }
        (None, None) if place == Place::Chat => return Err(WRONG_KIND.into()),
        (None, None) => {
            (file.kind, file.mime) = ("file".into(), "application/octet-stream".into());
            bytes
        }
    };
    file.size = bytes.len() as i64;
    private_folder(dir)
        .and_then(|()| write_private(&dir.join(&file.id), bytes))
        .map_err(|e| format!("Could not save the file: {e}"))?;
    Ok(Arrived { file, dir: dir.into(), kept: false })
}

/// Find out what a file is that already lies complete in `dir` under its ID.
pub(crate) fn keep_file(db: &EvaDb, dir: &Path, name: &str, place: Place, id: &str, machine: &dyn Machine) -> Result<Arrived, String> {
    let path = dir.join(id);
    let mut arrived = Arrived {
        file: SentFile {
            id: id.into(),
            name: clean_name(&crate::secrets::without_locks(&db.secrets_vault.scrub_output(name))),
            size: std::fs::metadata(&path).map_or(0, |m| m.len() as i64),
            ..Default::default()
        },
        dir: dir.into(),
        kept: false,
    };
    let file = &mut arrived.file;
    let mut head = [0; 5];
    let known = std::fs::File::open(&path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
    if known.is_ok() && is_pdf(&head) {
        (file.kind, file.mime) = ("pdf".into(), PDF.into());
        if let Some(text) = pdf_text(machine, &path)? {
            let (safe, guarded) = protected(db, &text.0);
            write_private(&pdf_text_path(&path), safe.as_bytes()).map_err(|e| format!("Could not save the file: {e}"))?;
            (file.pages, file.guarded) = (Some(text.1), guarded);
        }
    } else if let Some(kind) = Kind::of_file(&path).ok().flatten() {
        let facts = eva_video::facts(&path).ok_or(NO_VIDEO)?;
        (file.kind, file.mime) = ("video".into(), kind.mime().into());
        file.seconds = facts.seconds.map(|s| s.round() as i64);
    } else if place == Place::Chat {
        return Err(WRONG_KIND.into());
    } else {
        (file.kind, file.mime) = ("file".into(), "application/octet-stream".into());
    }
    Ok(arrived)
}

/// The text of a PDF and how many pages it has.
fn pdf_text(machine: &dyn Machine, pdf: &Path) -> Result<Option<(String, i64)>, String> {
    eva_files::pdf_text(machine, pdf, &AtomicBool::new(false)).map_err(|_| NO_PDF.into())
}

/// Take in the bytes of an upload. The first ones say what it is and how long it may get. Text stays
/// in memory until the secrets are out of it.
pub(crate) async fn receive(db: &EvaDb, dir: &Path, name: String, place: Place, body: Body) -> Result<Arrived, Response> {
    const BROKEN: &str = "The file did not arrive completely. Send it again.";
    let too_large = |message: &str| refuse(StatusCode::PAYLOAD_TOO_LARGE, message);
    let mut body = body.into_data_stream();
    let mut bytes = Vec::new();
    while bytes.len() < 64 {
        match body.next().await {
            Some(Ok(piece)) => bytes.extend_from_slice(&piece),
            Some(Err(_)) => return Err(refuse(StatusCode::BAD_REQUEST, BROKEN)),
            None => break,
        }
    }
    if bytes.is_empty() {
        return Err(refuse(StatusCode::BAD_REQUEST, EMPTY));
    }
    let (most, message) = if Kind::of(&bytes).is_some() {
        (VIDEO_BYTES, LARGE_VIDEO)
    } else if is_pdf(&bytes) {
        (PDF_BYTES, LARGE_PDF)
    } else {
        let in_memory = if place == Place::Chat || image_type(&bytes).is_some() { IMAGE_BYTES } else { WORK_TEXT_BYTES };
        let mut whole = false;
        while bytes.len() <= in_memory {
            match body.next().await {
                Some(Ok(piece)) => bytes.extend_from_slice(&piece),
                Some(Err(_)) => return Err(refuse(StatusCode::BAD_REQUEST, BROKEN)),
                None => {
                    whole = true;
                    break;
                }
            }
        }
        if whole {
            let (db, dir) = (db.clone(), dir.to_path_buf());
            return answered(tokio::task::spawn_blocking(move || keep_bytes(&db, &dir, &name, place, &bytes)).await);
        }
        if in_memory == IMAGE_BYTES {
            return Err(too_large(LARGE_FILE));
        }
        // The last letter may be cut in two.
        let text = std::str::from_utf8(&bytes).map_or_else(|e| e.error_len().is_none(), |_| true);
        if text && !bytes.contains(&0) {
            return Err(too_large(LONG_WORK_TEXT));
        }
        (OTHER_BYTES, LARGE_OTHER)
    };
    // A large file goes to the disk piece by piece.
    let mut arriving = Arrived {
        file: SentFile { id: uuid::Uuid::new_v4().simple().to_string(), ..Default::default() },
        dir: dir.into(),
        kept: false,
    };
    let id = arriving.file.id.clone();
    let full = || refuse(StatusCode::INSUFFICIENT_STORAGE, "Eva could not save the file. Check the free space on this computer.");
    let Ok(file) = private_folder(dir).and_then(|()| private_file(&dir.join(&id))) else { return Err(full()) };
    let mut file = tokio::fs::File::from_std(file);
    let mut size = bytes.len() as u64;
    if file.write_all(&bytes).await.is_err() {
        return Err(full());
    }
    drop(bytes);
    while let Some(piece) = body.next().await {
        let Ok(piece) = piece else { return Err(refuse(StatusCode::BAD_REQUEST, BROKEN)) };
        size += piece.len() as u64;
        if size > most {
            return Err(too_large(message));
        }
        if file.write_all(&piece).await.is_err() {
            return Err(full());
        }
    }
    if file.flush().await.is_err() {
        return Err(full());
    }
    drop(file);
    arriving.kept = true;
    let (db, dir) = (db.clone(), dir.to_path_buf());
    let reads = ThisComputer { limit: Duration::from_secs(60) };
    answered(tokio::task::spawn_blocking(move || keep_file(&db, &dir, &name, place, &id, &reads)).await)
}

fn answered<T>(done: Result<Result<T, String>, tokio::task::JoinError>) -> Result<T, Response> {
    match done {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(refuse(StatusCode::UNPROCESSABLE_ENTITY, e)),
        Err(_) => Err(refuse(StatusCode::INTERNAL_SERVER_ERROR, "Could not save the file. Try again.")),
    }
}

/// The answer to an upload: the row of the file, or why there is none.
pub(crate) fn saved(done: Result<SentFile, String>) -> Response {
    match done {
        Ok(file) => Json(json!({ "file": file })).into_response(),
        Err(e) => refuse(StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

/// What a model reads of a text file or of the text of a PDF. `most` cuts it at a whole line, and
/// `rest` says how to read on.
pub(crate) fn quoted(dir: &Path, file: &SentFile, most: usize, rest: impl Fn(usize) -> String) -> String {
    let path = dir.join(&file.id);
    let body = std::fs::read_to_string(if file.kind == "pdf" { pdf_text_path(&path) } else { path });
    let body = body.map(|body| eva_files::lines_of(&file.name, body));
    eva_files::quoted(body.as_deref().unwrap_or("(This file is no longer saved.)"), most, rest)
}

/// The files that go to the model as they are: the images, and every PDF without a key in it.
pub(crate) fn as_they_are(dir: &Path, files: &[SentFile], in_front: &str) -> Vec<ImageRef> {
    let goes = |f: &&SentFile| f.kind == "image" || f.kind == "pdf" && !f.guarded;
    let one = |f: &SentFile| ImageRef {
        path: dir.join(&f.id),
        mime: f.mime.clone(),
        name: format!("{in_front}{}", f.name),
        pages: f.pages.and_then(|pages| pages.try_into().ok()),
    };
    files.iter().filter(goes).map(one).collect()
}

/// "2 pages" or "07:17" behind the name of a file, for the model.
pub(crate) fn length(file: &SentFile) -> String {
    match (file.seconds, file.pages) {
        (Some(seconds), _) => format!(", {}", crate::video::clock(seconds as f64)),
        (_, Some(1)) => ", 1 page".into(),
        (_, Some(pages)) => format!(", {pages} pages"),
        _ => String::new(),
    }
}

/// A file on its way to the browser, piece by piece.
fn streamed(reader: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Body {
    use tokio::io::AsyncReadExt;
    Body::from_stream(futures_util::stream::unfold(reader, |mut r| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), r))
            }
            Err(e) => Some((Err(e), r)),
        }
    }))
}

/// Send a file to the page. Nothing in it can run there, whatever it holds.
pub(crate) async fn served(path: &Path, kind: &str, mime: &str) -> Response {
    let Ok(file) = tokio::fs::File::open(path).await else { return refuse(StatusCode::NOT_FOUND, NOT_SAVED) };
    let size = file.metadata().await.map(|m| m.len());
    let mut out = Response::new(streamed(file));
    let set = out.headers_mut();
    if let Ok(size) = size {
        set.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    }
    if let Ok(mime) = HeaderValue::from_str(if kind == "text" { "text/plain; charset=utf-8" } else { mime }) {
        set.insert(header::CONTENT_TYPE, mime);
    }
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "private, no-store"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox"),
    ] {
        set.insert(name, HeaderValue::from_static(value));
    }
    if kind == "file" {
        set.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
    }
    out
}

/// One picture of a video, made when somebody looks at it for the first time.
pub(crate) async fn preview(dir: &Path, file: Option<SentFile>) -> Response {
    let Some(file) = file.filter(|f| f.kind == "video") else {
        return refuse(StatusCode::NOT_FOUND, NOT_SAVED);
    };
    let path = dir.join(format!("{}.{PREVIEW}", file.id));
    if !path.is_file() {
        let (video, to) = (dir.join(&file.id), path.clone());
        let at = file.seconds.map_or(0.0, |s| (s as f64 / 10.0).min(1.0));
        let made = tokio::task::spawn_blocking(move || crate::video::picture(&video, at, &to)).await;
        if !made.unwrap_or(false) {
            return refuse(StatusCode::NOT_FOUND, "This computer could not make a preview of the video.");
        }
    }
    let png = std::fs::File::open(&path).ok().and_then(|mut f| {
        let mut head = [0u8; 8];
        std::io::Read::read_exact(&mut f, &mut head).ok().map(|()| image_type(&head) == Some("image/png"))
    });
    served(&path, "image", if png == Some(true) { "image/png" } else { "image/jpeg" }).await
}

/// Refuse too many files, or too much, in one message.
pub(crate) fn check_together(files: &[SentFile]) -> Result<(), String> {
    eva_files::check_together(files.iter().map(|f| f.size))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::ffi::OsString;
    use eva_video::Failed;

    /// A computer on which nothing is installed.
    pub(crate) struct NoPrograms;
    impl Machine for NoPrograms {
        fn program(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn run(&self, _: &Path, _: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
            unreachable!()
        }
    }

    /// A computer whose pdftotext says this, or cannot read the file.
    pub(crate) struct Says(pub Option<&'static str>);
    impl Machine for Says {
        fn program(&self, name: &str) -> Option<PathBuf> {
            (name == "pdftotext").then(|| "/demo/pdftotext".into())
        }
        fn run(&self, _: &Path, args: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
            assert!(args.last().unwrap() == "-", "the text never becomes a file of its own");
            self.0.map(|text| text.as_bytes().to_vec()).ok_or(Failed::NotDone("no".into()))
        }
    }

    fn db() -> EvaDb {
        EvaDb::for_test()
    }

    #[test]
    fn a_pdf_is_read_when_it_arrives_and_a_locked_one_is_refused() {
        let db = db();
        let dir = db.data_dir().join("files");
        private_folder(&dir).unwrap();
        let keep = |id: &str, machine: &dyn Machine| {
            std::fs::write(dir.join(id), b"%PDF-1.7\n\xff").unwrap();
            keep_file(&db, &dir, "a/plan.txt", Place::Chat, id, machine).and_then(|arrived| arrived.keep(|_| Ok(())))
        };
        let read = keep("a", &Says(Some("Blue door\n\u{c}Red roof\n\u{c}"))).unwrap();
        assert_eq!((read.kind.as_str(), read.mime.as_str(), read.pages, read.guarded), ("pdf", PDF, Some(2), false));
        let text = quoted(&dir, &read, usize::MAX, |_| String::new());
        assert_eq!(text, "```\n--- Page 1 ---\nBlue door\n--- Page 2 ---\nRed roof\n```");
        assert_eq!(as_they_are(&dir, std::slice::from_ref(&read), "")[0].pages, Some(2));

        // Without the program it goes as it is, and nobody says how long it is.
        let blind = keep("b", &NoPrograms).unwrap();
        assert!(blind.pages.is_none() && blind.needs_a_model_that_sees() && !read.needs_a_model_that_sees());
        assert_eq!(keep("c", &Says(None)).unwrap_err(), NO_PDF);
        assert!(!dir.join("c").exists());

        // A key in it goes nowhere: the model reads the text without it, never the file.
        let secret: &'static str = ["key ghp_", "0123456789abcdefghijABCDEFGHIJ012345\n\u{c}"].concat().leak();
        let guarded = keep("d", &Says(Some(secret))).unwrap();
        assert!(guarded.guarded && as_they_are(&dir, std::slice::from_ref(&guarded), "").is_empty());
        assert!(!quoted(&dir, &guarded, usize::MAX, |_| String::new()).contains("ghp_"));
        remove(&dir, "a");
        assert!(!dir.join("a").exists() && !dir.join("a.text").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&dir.join("d.text"))), (0o700, 0o600));
        }
        let _ = std::fs::remove_dir_all(db.data_dir());
    }

    #[test]
    fn a_long_text_shows_its_start_and_says_how_to_read_on() {
        let db = db();
        let dir = db.data_dir().join("files");
        let body = "name,amount\n".repeat(100_000);
        assert!(keep_bytes(&db, &dir, "a.csv", Place::Chat, body.as_bytes()).err().unwrap().contains("256 KB"));
        let file = keep_bytes(&db, &dir, "a.csv", Place::Work, body.as_bytes()).unwrap().keep(|_| Ok(())).unwrap();
        let shown = quoted(&dir, &file, 1_000, |line| format!("from {line}"));
        assert!(shown.ends_with("name,amount\n```\nfrom 84"), "{shown}");
        assert_eq!(keep_bytes(&db, &dir, "a.zip", Place::Work, b"PK\x03\x04\0").unwrap().file.kind, "file");
        let _ = std::fs::remove_dir_all(db.data_dir());
    }

    #[test]
    fn one_message_carries_only_so_much() {
        let file = |size| SentFile { size, ..Default::default() };
        assert!(check_together(&vec![file(1); PER_MESSAGE]).is_ok());
        assert!(check_together(&vec![file(1); PER_MESSAGE + 1]).unwrap_err().contains("8 files"));
        assert!(check_together(&[file(eva_files::MESSAGE_BYTES), file(1)]).unwrap_err().contains("500 MB together"));
    }
}
