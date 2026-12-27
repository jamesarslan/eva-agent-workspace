//! The text of documents that are zip files with XML inside: Word, Excel, PowerPoint and
//! OpenDocument.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use crate::read::Shown;
use crate::xml::{Event, Reader, Tag};

mod prose;
mod sheets;

/// The most that one part of a document may hold once it is unpacked, and the most text of one
/// document. A small zip file can hold endless zeros, and name one part again and again.
const PART: u64 = 64 * 1024 * 1024;
const ALL_PARTS: u64 = 4 * PART;
const TEXT: usize = 8 * 1024 * 1024;

pub(crate) const REST: &str = "(The rest is left out: this document is too long.)\n";

/// The parts of one document.
pub(crate) struct Parts {
    zip: ZipArchive<File>,
    /// How much may still be unpacked.
    left: u64,
}

impl Parts {
    fn text(&mut self, name: &str) -> Option<String> {
        let mut bytes = Vec::new();
        self.zip.by_name(name.trim_start_matches('/')).ok()?.take(PART.min(self.left)).read_to_end(&mut bytes).ok()?;
        self.left -= bytes.len() as u64;
        let text = String::from_utf8_lossy(&bytes);
        Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
    }

    /// What the part `name` points to: ID, last word of the type, and place.
    fn links(&mut self, name: &str) -> Vec<Link> {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let Some(text) = self.text(&format!("{folder}/_rels/{file}.rels")) else { return Vec::new() };
        let tags = Reader::new(&text).filter_map(|event| match event {
            Event::Open(tag) if tag.name == "Relationship" => Some(tag),
            _ => None,
        });
        let link = |tag: Tag<'_>| {
            Some(Link {
                id: tag.get("Id")?.into_owned(),
                kind: tag.get("Type")?.rsplit('/').next()?.to_string(),
                part: place(folder, &tag.get("Target")?),
            })
        };
        tags.filter_map(link).collect()
    }

    fn pictures(&self) -> usize {
        self.zip.file_names().flatten().filter(|name| (name.contains("/media/") || name.starts_with("Pictures/")) && !name.ends_with('/')).count()
    }
}

struct Link {
    id: String,
    kind: String,
    part: String,
}

/// The part that `target` means, seen from `folder`.
fn place(folder: &str, target: &str) -> String {
    if let Some(whole) = target.strip_prefix('/') {
        return whole.into();
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in target.split('/') {
        match part {
            "." | "" => {}
            ".." => drop(parts.pop()),
            name => parts.push(name),
        }
    }
    parts.join("/")
}

/// The document at `path`, or `None` when it is another kind of zip file or none at all.
pub(crate) fn document(path: &Path) -> Option<Shown> {
    let mut parts = Parts { zip: ZipArchive::new(File::open(path).ok()?).ok()?, left: ALL_PARTS };
    let (what, mut text) = match parts.text("mimetype") {
        Some(mime) if mime.starts_with("application/vnd.oasis.opendocument.") => {
            let content = parts.text("content.xml")?;
            if mime.contains(".spreadsheet") { ("spreadsheet", sheets::open_document(&content)) } else { ("document", prose::open_document(&content)) }
        }
        _ => {
            let main = parts.links("").into_iter().find(|link| link.kind == "officeDocument")?.part;
            let body = parts.text(&main)?;
            let root = Reader::new(&body).find_map(|event| if let Event::Open(tag) = event { Some(tag.name.to_string()) } else { None })?;
            match root.as_str() {
                "document" => ("document", prose::word(&mut parts, &main, &body)),
                "presentation" => ("presentation", prose::slides(&mut parts, &main, &body)),
                "workbook" => ("spreadsheet", sheets::excel(&mut parts, &main, &body)),
                _ => return None,
            }
        }
    };
    if text.len() > TEXT {
        text.truncate(crate::first_lines(&text, TEXT).len());
        text.push_str(REST);
    }
    let note = match parts.pictures() {
        0 => String::new(),
        1 => "It also holds 1 picture, which is not shown; unzip takes it out.".into(),
        many => format!("It also holds {many} pictures, which are not shown; unzip takes them out."),
    };
    Some(Shown { what, text, note, ..Shown::default() })
}

/// The links by their ID.
fn by_id(links: Vec<Link>) -> HashMap<String, String> {
    links.into_iter().map(|link| (link.id, link.part)).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A zip file with these parts.
    pub(crate) fn zipped(dir: &Path, name: &str, parts: &[(&str, &str)]) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (part, text) in parts {
            zip.start_file(*part, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    pub(crate) fn root(kind: &str, part: &str) -> String {
        format!("<Relationships><Relationship Id=\"rId1\" Type=\"http://example.com/{kind}\" Target=\"{part}\"/></Relationships>")
    }

    #[test]
    fn another_zip_file_is_no_document_and_a_long_part_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        assert!(document(&zipped(dir.path(), "a.zip", &[("a.txt", "hello")])).is_none());
        std::fs::write(dir.path().join("b.docx"), "PK\u{3}\u{4} broken").unwrap();
        assert!(document(&dir.path().join("b.docx")).is_none());
        let long = format!("<document><body>{}</body></document>", "<p><r><t>word word word word</t></r></p>".repeat(500_000));
        let path = zipped(dir.path(), "c.docx", &[("_rels/.rels", &root("officeDocument", "word/document.xml")), ("word/document.xml", &long)]);
        let shown = document(&path).unwrap();
        assert!(shown.text.len() <= TEXT + REST.len() && shown.text.ends_with(REST));
    }

    #[test]
    fn a_small_file_that_unpacks_to_endless_text_ends_soon() {
        let dir = tempfile::tempdir().unwrap();
        let start = std::time::Instant::now();
        let short = |path: &Path| {
            let shown = document(path).unwrap();
            assert!(shown.text.len() <= TEXT + REST.len() && shown.text.ends_with(REST), "{} bytes", shown.text.len());
        };
        // One long cell, repeated in a row that is repeated.
        let long = "x".repeat(1024 * 1024);
        let sheet = format!("<c><table name=\"A\"><table-row number-rows-repeated=\"200\"><table-cell number-columns-repeated=\"200\"><p>{long}</p></table-cell></table-row></table></c>");
        short(&zipped(dir.path(), "a.ods", &[("mimetype", "application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", &sheet)]));
        // Many cells that all point to one long text.
        let sheet = format!("<worksheet><row r=\"1\">{}</row></worksheet>", "<c t=\"s\"><v>0</v></c>".repeat(20_000));
        short(&zipped(dir.path(), "a.xlsx", &[
            ("_rels/.rels", &root("officeDocument", "xl/workbook.xml")),
            ("xl/workbook.xml", "<workbook><sheet name=\"A\" r:id=\"r1\"/></workbook>"),
            ("xl/_rels/workbook.xml.rels", "<Relationships><Relationship Id=\"r1\" Type=\"x/worksheet\" Target=\"a.xml\"/><Relationship Id=\"r2\" Type=\"x/sharedStrings\" Target=\"b.xml\"/></Relationships>"),
            ("xl/a.xml", &sheet),
            ("xl/b.xml", &format!("<sst><si><t>{long}</t></si></sst>")),
        ]));
        // Many slides that are all the same one.
        let slides = format!("<presentation>{}</presentation>", "<sldId r:id=\"rId1\"/>".repeat(20_000));
        short(&zipped(dir.path(), "a.pptx", &[
            ("_rels/.rels", &root("officeDocument", "ppt/presentation.xml")),
            ("ppt/presentation.xml", &slides),
            ("ppt/_rels/presentation.xml.rels", &root("slide", "a.xml")),
            ("ppt/a.xml", &format!("<sld><p><r><t>{long}</t></r></p></sld>")),
        ]));
        // Tables in tables.
        let deep = 50_000;
        let body = format!("<document>{}<p><r><t>{long}</t></r></p>{}</document>", "<tr><tc>".repeat(deep), "</tc></tr>".repeat(deep));
        let shown = document(&zipped(dir.path(), "a.docx", &[("_rels/.rels", &root("officeDocument", "a.xml")), ("a.xml", &body)])).unwrap();
        assert!(shown.text.contains(&long) && shown.text.len() < 2 * long.len());
        assert!(start.elapsed() < std::time::Duration::from_secs(60), "{:?}", start.elapsed());
    }

    #[test]
    fn a_place_is_seen_from_the_part_that_names_it() {
        assert_eq!(place("ppt/slides", "../notesSlides/a.xml"), "ppt/notesSlides/a.xml");
        assert_eq!(place("xl", "worksheets/sheet1.xml"), "xl/worksheets/sheet1.xml");
        assert_eq!(place("xl", "/xl/a.xml"), "xl/a.xml");
        assert_eq!(place("", "../../a.xml"), "a.xml");
    }
}
