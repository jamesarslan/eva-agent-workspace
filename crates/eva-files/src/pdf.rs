//! The text of a PDF, through the program `pdftotext` when this computer has it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eva_video::{Failed, Machine};

/// The text of a PDF that Eva keeps lies beside it, under its name with this ending.
const TEXT: &str = "text";

/// Where the text of the PDF at `file` is kept.
pub fn pdf_text_path(file: &Path) -> PathBuf {
    file.with_extension(TEXT)
}

/// The text of a PDF page by page and how many pages there are, or `None` when this computer has no
/// program for that.
pub fn pdf_text(machine: &dyn Machine, pdf: &Path, stop: &AtomicBool) -> Result<Option<(String, i64)>, Failed> {
    let Some(program) = machine.program("pdftotext") else { return Ok(None) };
    let args: Vec<OsString> = ["-q", "-layout", "-enc", "UTF-8"].iter().map(OsString::from).chain([pdf.into(), "-".into()]).collect();
    let said = machine.run(&program, &args, stop)?;
    Ok(Some(pages(&String::from_utf8_lossy(&said))))
}

/// What `pdftotext` printed, with a line above each page. Every page ends with a form feed.
pub fn pages(said: &str) -> (String, i64) {
    let pages: Vec<&str> = said.strip_suffix('\u{c}').unwrap_or(said).split('\u{c}').collect();
    let text = pages.iter().enumerate().map(|(at, page)| format!("--- Page {} ---\n{}\n", at + 1, page.trim_end())).collect();
    (text, pages.len() as i64)
}
