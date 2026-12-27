//! Tables of Excel and OpenDocument files: one line for each row, with its number, and a tab between
//! two cells.

use std::collections::HashMap;

use super::{by_id, Parts, TEXT};
use crate::xml::{Event, Reader};

/// More empty cells in a row than this are named instead of drawn.
const GAP: usize = 20;
/// The same row or cell again and again, as OpenDocument writes it down.
const AGAIN: usize = 200;
const FORMULA: usize = 120;
/// Excel lets a cell hold 32,767 letters.
const CELL: usize = 128 * 1024;

/// One row that is being read.
#[derive(Default)]
struct Row {
    text: String,
    /// The columns that are written so far.
    done: usize,
}

impl Row {
    fn put(&mut self, column: usize, value: &str) {
        if value.is_empty() || column < self.done || self.text.len() > TEXT {
            return;
        }
        let gap = column - self.done;
        if gap > GAP {
            self.text.push_str(&format!("[column {}] ", letters(column)));
        } else {
            self.text.push_str(&"\t".repeat(gap));
        }
        self.text.push_str(&value.replace(['\n', '\t', '\r'], " "));
        self.text.push('\t');
        self.done = column + 1;
    }

    fn end(&mut self, number: usize, out: &mut String) {
        if self.done > 0 {
            out.push_str(&format!("{number}\t{}\n", self.text.trim_end_matches('\t')));
        }
        *self = Self::default();
    }
}

/// `0` is column A, `26` is AA.
fn letters(column: usize) -> String {
    let mut name = Vec::new();
    let mut rest = column + 1;
    while rest > 0 {
        name.push(b'A' + ((rest - 1) % 26) as u8);
        rest = (rest - 1) / 26;
    }
    name.iter().rev().map(|letter| char::from(*letter)).collect()
}

/// The column of a place such as `AB12`.
fn column(place: &str) -> Option<usize> {
    let letters = place.bytes().take_while(u8::is_ascii_alphabetic);
    let number = letters.fold(0usize, |all, letter| all.saturating_mul(26).saturating_add(usize::from(letter.to_ascii_uppercase() - b'A') + 1));
    number.checked_sub(1).filter(|column| *column < 20_000)
}

fn with_formula(value: String, formula: &str) -> String {
    let formula = formula.trim();
    if formula.is_empty() {
        return value;
    }
    let short: String = formula.chars().take(FORMULA).collect();
    let more = if short.len() < formula.len() { "…" } else { "" };
    format!("{value} {{={}{more}}}", short.trim_start_matches('=')).trim_start().to_string()
}

/// What the format of a cell says about its number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Shape {
    day: bool,
    time: bool,
}

pub(super) fn excel(parts: &mut Parts, main: &str, book: &str) -> String {
    let links = parts.links(main);
    let mut other = |kind: &str| links.iter().find(|link| link.kind == kind).and_then(|link| parts.text(&link.part));
    let words = other("sharedStrings").map(|text| shared(&text)).unwrap_or_default();
    let shapes = other("styles").map(|text| shapes(&text)).unwrap_or_default();
    let places = by_id(links);
    let mut since_1904 = false;
    let mut out = String::new();
    for event in Reader::new(book) {
        let Event::Open(tag) = event else { continue };
        if tag.name == "workbookPr" {
            since_1904 = tag.get("date1904").is_some_and(|v| matches!(v.as_ref(), "1" | "true"));
        }
        if tag.name != "sheet" || out.len() > TEXT {
            continue;
        }
        let hidden = if tag.get("state").is_some_and(|state| state != "visible") { ", hidden" } else { "" };
        out.push_str(&format!("--- Sheet {}{hidden} ---\n", tag.get("name").unwrap_or_default()));
        let text = tag.prefixed("id").and_then(|id| places.get(id.as_ref()).cloned()).and_then(|part| parts.text(&part));
        if let Some(text) = text {
            sheet(&text, &words, &shapes, since_1904, &mut out);
        }
    }
    out
}

fn sheet(text: &str, words: &[String], shapes: &[Shape], since_1904: bool, out: &mut String) {
    let (mut row, mut number, mut at) = (Row::default(), 0, 0);
    let (mut kind, mut style) = (String::new(), 0);
    let (mut value, mut formula) = (String::new(), String::new());
    let mut into = "";
    for event in Reader::new(text) {
        match event {
            Event::Open(tag) => match tag.name {
                "row" => {
                    number = tag.number("r").unwrap_or(number + 1);
                    at = 0;
                }
                "c" => {
                    at = tag.get("r").and_then(|place| column(&place)).unwrap_or(at);
                    kind = tag.get("t").unwrap_or_default().into_owned();
                    style = tag.number("s").unwrap_or(0);
                }
                "v" | "f" | "t" => into = tag.name,
                _ => {}
            },
            Event::Text(text) if into == "f" => formula.push_str(&text),
            Event::Text(text) if !into.is_empty() => value.push_str(&text),
            Event::Text(_) => {}
            Event::Close(name) => match name {
                "v" | "f" | "t" => into = "",
                "c" => {
                    let raw = std::mem::take(&mut value);
                    let shown = match kind.as_str() {
                        "s" => raw.trim().parse().ok().and_then(|i: usize| words.get(i).cloned()).unwrap_or_default(),
                        "b" => if raw.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                        "str" | "inlineStr" | "e" | "d" => raw,
                        _ => figure(raw.trim(), shapes.get(style).copied().unwrap_or_default(), since_1904),
                    };
                    row.put(at, &with_formula(shown, &std::mem::take(&mut formula)));
                    at += 1;
                    if row.text.len() > TEXT {
                        return row.end(number, out);
                    }
                }
                "row" => {
                    row.end(number, out);
                    if out.len() > TEXT {
                        return;
                    }
                }
                _ => {}
            },
        }
    }
}

/// The texts that cells point to. How a word is spoken, which Japanese files write beside it, is
/// left out.
fn shared(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut word = String::new();
    let mut writing = false;
    let mut events = Reader::new(text);
    while let Some(event) = events.next() {
        match event {
            Event::Open(tag) if tag.name == "rPh" => events.pass("rPh"),
            Event::Open(tag) => writing = tag.name == "t",
            Event::Text(text) if writing => word.push_str(&text),
            Event::Text(_) => {}
            Event::Close("si") => {
                word.truncate(crate::first_lines(&word, CELL).len());
                found.push(std::mem::take(&mut word));
            }
            Event::Close(_) => writing = false,
        }
    }
    found
}

/// For every cell format whether it shows a day or a time.
fn shapes(styles: &str) -> Vec<Shape> {
    let mut own: HashMap<usize, Shape> = HashMap::new();
    let mut found = Vec::new();
    let mut cells = false;
    for event in Reader::new(styles) {
        match event {
            Event::Open(tag) => match tag.name {
                "numFmt" => own.extend(tag.number("numFmtId").zip(tag.get("formatCode").map(|code| shape(&code)))),
                "cellXfs" => cells = true,
                "xf" if cells => {
                    let id = tag.number("numFmtId").unwrap_or(0);
                    let built_in = Shape { day: matches!(id, 14..=17 | 22 | 27..=36 | 50..=58), time: matches!(id, 18..=22 | 45..=47) };
                    found.push(own.get(&id).copied().unwrap_or(built_in));
                }
                _ => {}
            },
            Event::Close("cellXfs") => cells = false,
            _ => {}
        }
    }
    found
}

/// What a format such as `yyyy\-mm\-dd` or `[$-409]h:mm "Uhr"` shows.
fn shape(code: &str) -> Shape {
    let mut plain = String::new();
    let mut signs = code.chars();
    while let Some(sign) = signs.next() {
        match sign {
            '"' => drop(signs.by_ref().find(|c| *c == '"')),
            '\\' | '_' | '*' => drop(signs.next()),
            '[' => {
                let inside: String = signs.by_ref().take_while(|c| *c != ']').collect();
                if matches!(inside.to_ascii_lowercase().as_str(), "h" | "hh" | "m" | "mm" | "s" | "ss") {
                    plain.push('h');
                }
            }
            sign => plain.push(sign.to_ascii_lowercase()),
        }
    }
    let first = plain.split(';').next().unwrap_or_default();
    if first.contains("general") {
        return Shape::default();
    }
    let time = first.contains(['h', 's']);
    Shape { day: first.contains(['y', 'd']) || first.contains('m') && !time, time }
}

/// A number as Excel shows it: with 15 digits at most, or as a day and a time.
fn figure(raw: &str, shape: Shape, since_1904: bool) -> String {
    let Ok(number) = raw.parse::<f64>() else { return raw.to_string() };
    if !number.is_finite() {
        return raw.to_string();
    }
    if (shape.day || shape.time) && (0.0..2_958_466.0).contains(&number) {
        return moment(number, shape, since_1904);
    }
    if raw.len() < 16 {
        return raw.to_string();
    }
    format!("{number:.14e}").parse::<f64>().map_or_else(|_| raw.to_string(), |n| n.to_string())
}

fn moment(number: f64, shape: Shape, since_1904: bool) -> String {
    let seconds = (number * 86_400.0).round() as i64;
    let (day, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    let clock = if second == 0 { format!("{hour:02}:{minute:02}") } else { format!("{hour:02}:{minute:02}:{second:02}") };
    if !shape.day {
        // A length of time can be more than a day.
        return if day > 0 { format!("{}{}", day * 24 + hour, &clock[2..]) } else { clock };
    }
    // Excel counts a 29 February 1900 that never was.
    let since = if since_1904 { day + 1462 } else if day < 60 { day + 1 } else { day };
    let (year, month, day) = date(since - 25_569);
    let day = format!("{year}-{month:02}-{day:02}");
    if shape.time { format!("{day} {clock}") } else { day }
}

/// The date `days` after 1 January 1970, after Howard Hinnant's `civil_from_days`.
fn date(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (month, day) = (if month < 10 { month + 3 } else { month - 9 }, day - (153 * month + 2) / 5 + 1);
    (year + era * 400 + i64::from(month <= 2), month, day)
}

pub(super) fn open_document(content: &str) -> String {
    let mut out = String::new();
    let (mut row, mut number, mut at) = (Row::default(), 0, 0);
    let (mut rows, mut cells) = (1, 1);
    let (mut value, mut formula) = (String::new(), String::new());
    let mut writing = false;
    let mut events = Reader::new(content);
    while let Some(event) = events.next() {
        match event {
            Event::Open(tag) if matches!(tag.name, "annotation" | "automatic-styles" | "tracked-changes") => events.pass(tag.name),
            Event::Open(tag) => match tag.name {
                "table" => {
                    out.push_str(&format!("--- Sheet {} ---\n", tag.get("name").unwrap_or_default()));
                    number = 0;
                }
                "table-row" => {
                    rows = tag.number("number-rows-repeated").unwrap_or(1).max(1);
                    at = 0;
                }
                "table-cell" | "covered-table-cell" => {
                    cells = tag.number("number-columns-repeated").unwrap_or(1).max(1);
                    formula = tag.get("formula").map(|f| f.trim_start_matches("of:").to_string()).unwrap_or_default();
                }
                "p" => {
                    writing = true;
                    if !value.is_empty() {
                        value.push(' ');
                    }
                }
                "s" => value.push(' '),
                _ => {}
            },
            Event::Text(text) if writing => value.push_str(&text),
            Event::Text(_) => {}
            Event::Close(name) => match name {
                "p" => writing = false,
                "table-cell" | "covered-table-cell" => {
                    let shown = with_formula(std::mem::take(&mut value), &std::mem::take(&mut formula));
                    if !shown.is_empty() {
                        (0..cells.min(AGAIN)).for_each(|next| row.put(at + next, &shown));
                    }
                    at += cells;
                }
                "table-row" => {
                    let same = std::mem::take(&mut row);
                    for next in 0..rows.min(AGAIN) {
                        Row { text: same.text.clone(), done: same.done }.end(number + next + 1, &mut out);
                        if out.len() > TEXT {
                            return out;
                        }
                    }
                    number += rows;
                }
                _ => {}
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::document;
    use crate::office::tests::{root, zipped};

    #[test]
    fn an_excel_file_shows_rows_numbers_days_and_formulas() {
        let dir = tempfile::tempdir().unwrap();
        let sheet = r#"<worksheet><sheetData>
            <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="D1" t="inlineStr"><is><t>Paid</t></is></c></row>
            <row r="3"><c r="A3" s="1"><v>45292.5</v></c><c r="B3"><v>0.30000000000000004</v></c><c r="D3" t="b"><v>1</v></c></row>
            <row r="4"><c r="A4" s="2"><v>45292</v></c><c r="B4"><f>SUM(B2:B3)</f><v>12.5</v></c><c r="AZ4" t="str"><v>far</v></c></row>
            </sheetData></worksheet>"#;
        let links = r#"<Relationships><Relationship Id="r1" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Type="x/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="r3" Type="x/styles" Target="styles.xml"/></Relationships>"#;
        let path = zipped(dir.path(), "a.xlsx", &[
            ("_rels/.rels", &root("officeDocument", "xl/workbook.xml")),
            ("xl/workbook.xml", r#"<workbook><sheets><sheet name="Door &amp; roof" sheetId="1" r:id="r1"/><sheet name="Old" sheetId="2" state="hidden" r:id="r9"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", links),
            ("xl/worksheets/sheet1.xml", sheet),
            ("xl/sharedStrings.xml", "<sst><si><t>Day</t></si><si><r><t>Am</t></r><r><t>ount</t></r><rPh><t>no</t></rPh></si></sst>"),
            ("xl/styles.xml", r#"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="yyyy\-mm\-dd\ hh:mm"/></numFmts><cellStyleXfs><xf numFmtId="0"/></cellStyleXfs><cellXfs><xf numFmtId="0"/><xf numFmtId="164"/><xf numFmtId="14"/></cellXfs></styleSheet>"#),
        ]);
        let shown = document(&path).unwrap();
        assert_eq!(
            shown.text,
            "--- Sheet Door & roof ---\n1\tDay\tAmount\t\tPaid\n3\t2024-01-01 12:00\t0.3\t\tTRUE\n4\t2024-01-01\t12.5 {=SUM(B2:B3)}\t[column AZ] far\n--- Sheet Old, hidden ---\n"
        );
        assert_eq!(shown.what, "spreadsheet");
    }

    #[test]
    fn an_open_document_table_is_read_without_its_endless_empty_rows() {
        let dir = tempfile::tempdir().unwrap();
        let content = r#"<c><table:table table:name="Budget"><table:table-row><table:table-cell><text:p>Item</text:p></table:table-cell><table:table-cell table:number-columns-repeated="2"/><table:table-cell table:formula="of:=SUM([.B2:.B3])"><text:p>7</text:p></table:table-cell></table:table-row>
            <table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="2"><text:p>x</text:p></table:table-cell></table:table-row>
            <table:table-row table:number-rows-repeated="1048573"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table></c>"#;
        let path = zipped(dir.path(), "a.ods", &[("mimetype", "application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", content)]);
        assert_eq!(document(&path).unwrap().text, "--- Sheet Budget ---\n1\tItem\t\t\t7 {=SUM([.B2:.B3])}\n2\tx\tx\n3\tx\tx\n");
    }

    #[test]
    fn formats_and_days_are_understood() {
        assert_eq!(shape("#,##0.00 \"days\""), Shape::default());
        assert_eq!(shape("[Red]0.0;[$-409]d"), Shape::default());
        assert_eq!(shape("mmm yy"), Shape { day: true, time: false });
        assert_eq!(shape("[h]:mm"), Shape { day: false, time: true });
        let day = Shape { day: true, time: false };
        assert_eq!(moment(1.0, day, false), "1900-01-01");
        assert_eq!(moment(61.0, day, false), "1900-03-01");
        assert_eq!(moment(0.0, day, true), "1904-01-01");
        assert_eq!(moment(1.5, Shape { day: false, time: true }, false), "36:00");
        assert_eq!((letters(0), letters(27), column("AB12")), ("A".into(), "AB".into(), Some(27)));
        assert_eq!(figure("12", Shape::default(), false), "12");
    }
}
