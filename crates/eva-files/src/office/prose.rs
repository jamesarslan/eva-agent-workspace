//! Paragraphs, headings, lists and tables of Word, PowerPoint and OpenDocument files.

use std::collections::HashMap;

use super::{by_id, Parts, TEXT};
use crate::xml::{Event, Reader, Tag};

/// Text as it is written down: a paragraph is a line, and a row of a table is one line too.
#[derive(Default)]
struct Page {
    out: String,
    line: String,
    /// What stands before the line that is being written.
    mark: String,
    /// The rows that are open, the innermost last. A cell can hold a table of its own.
    rows: Vec<Row>,
    /// Rows inside so many others that their cells are read as text.
    deeper: usize,
}

/// Every table around a text copies it once more.
const DEEPEST: usize = 20;

#[derive(Default)]
struct Row {
    cells: Vec<String>,
    cell: String,
}

impl Page {
    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        let mark = std::mem::take(&mut self.mark);
        let line = line.trim_end();
        if line.trim().is_empty() {
            return;
        }
        match self.rows.last_mut() {
            Some(row) => {
                if !row.cell.is_empty() {
                    row.cell.push_str(" / ");
                }
                row.cell.push_str(&line.replace('\n', " / "));
            }
            None => {
                self.out.push_str(&mark);
                self.out.push_str(line);
                self.out.push('\n');
            }
        }
    }

    /// Whether there is more text than anybody reads.
    fn full(&self) -> bool {
        self.out.len() + self.line.len() > TEXT
    }

    fn start_row(&mut self) {
        if self.rows.len() < DEEPEST {
            self.rows.push(Row::default());
        } else {
            self.deeper += 1;
        }
    }

    fn end_cell(&mut self) {
        if self.deeper > 0 {
            return;
        }
        if let Some(row) = self.rows.last_mut() {
            let cell = std::mem::take(&mut row.cell);
            row.cells.push(cell);
        }
    }

    fn end_row(&mut self) {
        if self.deeper > 0 {
            self.deeper -= 1;
            return;
        }
        let Some(row) = self.rows.pop() else { return };
        if row.cells.iter().all(|cell| cell.trim().is_empty()) {
            return;
        }
        self.line = format!("| {} |", row.cells.join(" | "));
        self.end_line();
    }
}

/// Word: `levels` says which style is a heading.
fn office(text: &str, levels: &HashMap<String, usize>) -> String {
    let mut page = Page::default();
    let mut events = Reader::new(text);
    // Only what stands in a run is text. A tab stop outside of one is a setting.
    let (mut runs, mut writing) = (0usize, false);
    while let Some(event) = events.next().filter(|_| !page.full()) {
        match event {
            // The same text again for older programs, and what was deleted or moved away.
            Event::Open(tag) if matches!(tag.name, "Fallback" | "del" | "moveFrom" | "instrText") => events.pass(tag.name),
            // The number of the slide itself.
            Event::Open(tag) if tag.name == "fld" && tag.get("type").is_some_and(|t| t == "slidenum") => events.pass("fld"),
            Event::Open(tag) => match tag.name {
                "r" | "fld" => runs += 1,
                "t" => writing = true,
                "tab" if runs > 0 => page.line.push('\t'),
                "br" | "cr" => page.line.push('\n'),
                "noBreakHyphen" => page.line.push('-'),
                "footnoteReference" => page.line.push_str(&format!("[^{}]", tag.get("id").unwrap_or_default())),
                "tr" => page.start_row(),
                "pStyle" => {
                    if let Some(level) = tag.get("val").and_then(|style| levels.get(style.as_ref())) {
                        page.mark = format!("{} ", "#".repeat(*level));
                    }
                }
                "numPr" if page.mark.is_empty() => page.mark = "- ".into(),
                _ => {}
            },
            Event::Text(text) if writing => page.line.push_str(&text),
            Event::Text(_) => {}
            Event::Close(name) => match name {
                "r" | "fld" => runs = runs.saturating_sub(1),
                "t" => writing = false,
                "p" => page.end_line(),
                "tc" => page.end_cell(),
                "tr" => page.end_row(),
                _ => {}
            },
        }
    }
    page.end_line();
    page.out
}

pub(super) fn word(parts: &mut Parts, main: &str, body: &str) -> String {
    let links = parts.links(main);
    let mut other = |kind: &str| links.iter().find(|link| link.kind == kind).and_then(|link| parts.text(&link.part));
    let levels = other("styles").map(|text| headings(&text)).unwrap_or_default();
    let mut out = office(body, &levels);
    for (kind, name) in [("footnotes", "footnote"), ("comments", "comment")] {
        let Some(text) = other(kind) else { continue };
        for (tag, inside) in items(&text, name) {
            let said = office(inside, &levels);
            let said = said.trim().replace('\n', " / ");
            if said.is_empty() {
                continue;
            }
            match tag.get("author") {
                Some(author) => out.push_str(&format!("[Comment by {author}: {said}]\n")),
                None => out.push_str(&format!("[^{}]: {said}\n", tag.get("id").unwrap_or_default())),
            }
        }
    }
    out
}

/// Every `<name …>…</name>` of a part, with what stands in it.
fn items<'a>(text: &'a str, name: &str) -> Vec<(Tag<'a>, &'a str)> {
    let mut found = Vec::new();
    let mut events = Reader::new(text);
    while let Some(event) = events.next() {
        let Event::Open(tag) = event else { continue };
        if tag.name == name {
            let from = events.rest();
            events.pass(name);
            found.push((tag, &from[..from.len() - events.rest().len()]));
        }
    }
    found
}

/// The heading level of every style that is one. Their names are English in every language.
fn headings(styles: &str) -> HashMap<String, usize> {
    let mut found = HashMap::new();
    let mut style = String::new();
    for event in Reader::new(styles) {
        let Event::Open(tag) = event else { continue };
        match tag.name {
            "style" => style = tag.get("styleId").unwrap_or_default().into_owned(),
            "name" => {
                let name = tag.get("val").unwrap_or_default().to_ascii_lowercase();
                let level = if name == "title" { Some(1) } else { name.strip_prefix("heading ").and_then(|n| n.parse().ok()) };
                if let Some(level) = level.filter(|level| (1..=6).contains(level)) {
                    found.insert(std::mem::take(&mut style), level);
                }
            }
            _ => {}
        }
    }
    found
}

pub(super) fn slides(parts: &mut Parts, main: &str, body: &str) -> String {
    let places = by_id(parts.links(main));
    let order = Reader::new(body).filter_map(|event| match event {
        Event::Open(tag) if tag.name == "sldId" => places.get(tag.prefixed("id")?.as_ref()).cloned(),
        _ => None,
    });
    let mut out = String::new();
    for (at, part) in order.collect::<Vec<_>>().iter().enumerate() {
        if out.len() > TEXT {
            break;
        }
        let none = HashMap::new();
        let said = parts.text(part).map(|text| office(&text, &none)).unwrap_or_default();
        out.push_str(&format!("--- Slide {} ---\n{said}", at + 1));
        let notes = parts.links(part).into_iter().find(|link| link.kind == "notesSlide");
        let notes = notes.and_then(|link| parts.text(&link.part)).map(|text| office(&text, &none)).unwrap_or_default();
        if !notes.trim().is_empty() {
            out.push_str(&format!("Notes: {}\n", notes.trim()));
        }
    }
    out
}

pub(super) fn open_document(content: &str) -> String {
    let mut page = Page::default();
    let mut events = Reader::new(content);
    let (mut paragraphs, mut slides) = (0usize, 0usize);
    while let Some(event) = events.next().filter(|_| !page.full()) {
        match event {
            Event::Open(tag) if matches!(tag.name, "tracked-changes" | "annotation" | "automatic-styles" | "page-number") => events.pass(tag.name),
            Event::Open(tag) => match tag.name {
                "p" | "h" => {
                    paragraphs += 1;
                    if tag.name == "h" {
                        page.mark = format!("{} ", "#".repeat(tag.number("outline-level").unwrap_or(1).clamp(1, 6)));
                    }
                }
                "list-item" => page.mark = "- ".into(),
                "tab" => page.line.push('\t'),
                "line-break" => page.line.push('\n'),
                "s" => page.line.extend(std::iter::repeat_n(' ', tag.number("c").unwrap_or(1).min(200))),
                "note" => page.line.push_str(" ("),
                "notes" => page.out.push_str("Notes:\n"),
                "table-row" => page.start_row(),
                "page" => {
                    slides += 1;
                    page.out.push_str(&format!("--- Slide {slides} ---\n"));
                }
                _ => {}
            },
            Event::Text(text) if paragraphs > 0 => page.line.push_str(&text),
            Event::Text(_) => {}
            Event::Close(name) => match name {
                "p" | "h" => {
                    paragraphs = paragraphs.saturating_sub(1);
                    if paragraphs == 0 {
                        page.end_line();
                    }
                }
                "note-citation" => page.line.push_str(": "),
                "note" => page.line.push(')'),
                "table-cell" | "covered-table-cell" => page.end_cell(),
                "table-row" => page.end_row(),
                _ => {}
            },
        }
    }
    page.end_line();
    page.out
}

#[cfg(test)]
mod tests {
    use crate::office::document;
    use crate::office::tests::{root, zipped};

    #[test]
    fn a_word_file_keeps_headings_lists_tables_notes_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"<w:document><w:body>
            <w:p><w:pPr><w:pStyle w:val="Rubrik1"/><w:tabs><w:tab w:val="left"/></w:tabs></w:pPr><w:r><w:t>The plan</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">Fish </w:t></w:r><w:r><w:t>&amp; chips</w:t><w:footnoteReference w:id="2"/></w:r><w:del><w:r><w:delText>old</w:delText></w:r></w:del></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr><w:r><w:t>First</w:t><w:tab/><w:t>one</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Price</w:t></w:r></w:p></w:tc></w:tr>
            <w:tr><w:tc><w:p><w:r><w:t>Door</w:t></w:r></w:p><w:p><w:r><w:t>blue</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>
            <mc:AlternateContent><mc:Choice><w:p><w:r><w:t>Box</w:t></w:r></w:p></mc:Choice><mc:Fallback><w:p><w:r><w:t>Box</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent>
            </w:body></w:document>"#;
        let links = r#"<Relationships><Relationship Id="a" Type="x/styles" Target="styles.xml"/><Relationship Id="b" Type="x/footnotes" Target="footnotes.xml"/><Relationship Id="c" Type="x/comments" Target="comments.xml"/></Relationships>"#;
        let path = zipped(dir.path(), "plan.docx", &[
            ("_rels/.rels", &root("officeDocument", "word/document.xml")),
            ("word/document.xml", body),
            ("word/_rels/document.xml.rels", links),
            ("word/styles.xml", r#"<w:styles><w:style w:styleId="Rubrik1"><w:name w:val="heading 1"/></w:style></w:styles>"#),
            ("word/footnotes.xml", r#"<w:footnotes><w:footnote w:id="2"><w:p><w:r><w:t>With salt</w:t></w:r></w:p></w:footnote></w:footnotes>"#),
            ("word/comments.xml", r#"<w:comments><w:comment w:id="1" w:author="Sam"><w:p><w:r><w:t>Why?</w:t></w:r></w:p></w:comment></w:comments>"#),
            ("word/media/image1.png", "x"),
        ]);
        let shown = document(&path).unwrap();
        assert_eq!(
            shown.text,
            "# The plan\nFish & chips[^2]\n- First\tone\n| Item | Price |\n| Door / blue |  |\nBox\n[^2]: With salt\n[Comment by Sam: Why?]\n"
        );
        assert_eq!(shown.what, "document");
        assert!(shown.note.contains("1 picture"));
    }

    #[test]
    fn slides_come_in_the_order_they_are_shown_with_their_notes() {
        let dir = tempfile::tempdir().unwrap();
        let slide = |text: &str| format!("<p:sld><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r><a:br/><a:r><a:t>more</a:t></a:r></a:p></p:txBody></p:sld>");
        let path = zipped(dir.path(), "talk.pptx", &[
            ("_rels/.rels", &root("officeDocument", "/ppt/presentation.xml")),
            ("ppt/presentation.xml", r#"<p:presentation><p:sldIdLst><p:sldId id="256" r:id="r2"/><p:sldId id="257" r:id="r1"/></p:sldIdLst></p:presentation>"#),
            ("ppt/_rels/presentation.xml.rels", r#"<Relationships><Relationship Id="r1" Type="x/slide" Target="slides/slide1.xml"/><Relationship Id="r2" Type="x/slide" Target="slides/slide2.xml"/></Relationships>"#),
            ("ppt/slides/slide1.xml", &slide("One")),
            ("ppt/slides/slide2.xml", &slide("Two")),
            ("ppt/slides/_rels/slide2.xml.rels", &root("notesSlide", "../notesSlides/n.xml")),
            ("ppt/notesSlides/n.xml", r#"<p:notes><a:p><a:r><a:t>Say hello</a:t></a:r></a:p><a:p><a:fld type="slidenum"><a:t>2</a:t></a:fld></a:p></p:notes>"#),
        ]);
        let shown = document(&path).unwrap();
        assert_eq!(shown.text, "--- Slide 1 ---\nTwo\nmore\nNotes: Say hello\n--- Slide 2 ---\nOne\nmore\n");
    }

    #[test]
    fn an_open_document_text_is_read_the_same_way() {
        let dir = tempfile::tempdir().unwrap();
        let content = r#"<office:document-content><office:automatic-styles><x>no</x></office:automatic-styles><office:body><office:text>
            <text:h text:outline-level="2">Plan</text:h>
            <text:p>A<text:s text:c="2"/>b<text:span>c</text:span><text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>why</text:p></text:note-body></text:note></text:p>
            <text:list><text:list-item><text:p>First</text:p></text:list-item></text:list>
            <table:table><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell><table:table-cell><text:p>y</text:p></table:table-cell></table:table-row></table:table>
            </office:text></office:body></office:document-content>"#;
        let path = zipped(dir.path(), "plan.odt", &[("mimetype", "application/vnd.oasis.opendocument.text"), ("content.xml", content)]);
        assert_eq!(document(&path).unwrap().text, "## Plan\nA  bc (1: why)\n- First\n| x | y |\n");
    }
}
