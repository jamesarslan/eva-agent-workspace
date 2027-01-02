//! Shared layout in logical pixels, with line breaks measured in the embedded font.

use super::{bounded, Cell, Content, Face, Spec};

pub(crate) type Color = [u8; 3];
pub(crate) const WIDTH: f32 = 1080.;
pub(crate) const HEIGHT: f32 = 1528.;
pub(crate) const LEFT: f32 = 40.;
const BODY: f32 = WIDTH - 2. * LEFT;
const INK: Color = [19, 39, 61];
const TEAL: Color = [0, 123, 115];
const GREY: Color = [65, 87, 107];
const PALE: Color = [240, 246, 248];
const WHITE: Color = [255; 3];

pub(crate) enum Item {
    Rect(f32, f32, f32, f32, Color),
    Text(f32, f32, f32, String, Color),
}

use Item::{Rect, Text};

#[derive(Default)]
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub y: f32,
    pub art_top: f32,
}

pub(crate) fn width(font: &Face, text: &str, size: f32) -> f32 {
    let advances: u32 = text
        .chars()
        .filter_map(|ch| font.glyph_index(ch))
        .filter_map(|id| font.glyph_hor_advance(id))
        .map(u32::from)
        .sum();
    advances as f32 * size / f32::from(font.units_per_em())
}

fn wrap(font: &Face, text: &str, size: f32, limit: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let space = width(font, " ", size);
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut used = 0.;
        for word in paragraph.split_whitespace() {
            let length = width(font, word, size);
            if !line.is_empty() {
                if used + space + length <= limit {
                    line.push(' ');
                    used += space;
                } else {
                    lines.push(std::mem::take(&mut line));
                    used = 0.;
                }
            }
            if length > limit {
                // Very long words are split on character boundaries, never byte offsets.
                for ch in word.chars() {
                    let advance = width(font, ch.encode_utf8(&mut [0; 4]), size);
                    if used + advance > limit {
                        lines.push(std::mem::take(&mut line));
                        used = 0.;
                    }
                    used += advance;
                    line.push(ch);
                }
            } else {
                line.push_str(word);
                used += length;
            }
        }
        lines.push(line);
    }
    lines
}

struct Layout<'a> {
    font: &'a Face<'static>,
    title: &'a str,
    pdf: bool,
    pages: Vec<Page>,
    page: Page,
}

impl Layout<'_> {
    fn header(&mut self) {
        let page = &mut self.page;
        let size = if self.pdf { 38. } else { 46. };
        let lines = wrap(self.font, self.title, size, BODY);
        let height = 50. + lines.len() as f32 * size * 1.25;
        page.items.push(Rect(0., 0., WIDTH, height, INK));
        page.items.push(Rect(0., height, WIDTH, 7., [20, 189, 164]));
        for (i, line) in lines.into_iter().enumerate() {
            page.items.push(Text(
                LEFT,
                23. + size * (1. + 1.25 * i as f32),
                size,
                line,
                WHITE,
            ));
        }
        page.y = height + 40.;
    }

    /// Keep a full row together. A long document repeats the table headings after a break.
    fn reserve(&mut self, height: f32) -> Result<bool, String> {
        if !self.pdf {
            if self.page.y + height > 4000. {
                return Err("This picture is too tall. Use fewer rows or a PDF.".into());
            }
            return Ok(false);
        }
        if self.page.y + height <= HEIGHT - 80. {
            return Ok(false);
        }
        if self.pages.len() >= 15 {
            return Err("Use a shorter document. A PDF can have up to 16 pages.".into());
        }
        self.pages.push(std::mem::take(&mut self.page));
        self.header();
        if self.page.y + height > HEIGHT - 80. {
            return Err("One section is taller than a page. Use shorter text.".into());
        }
        Ok(true)
    }

    fn table(&mut self, columns: &[String], rows: &[Vec<Cell>]) -> Result<(), String> {
        let n = columns.len();
        if !(1..=8).contains(&n)
            || columns.iter().any(|s| !bounded(s, 64))
            || !(1..=if self.pdf { 160 } else { 40 }).contains(&rows.len())
            || rows.iter().any(|row| row.len() != n)
        {
            return Err("Use 1 to 8 headings and matching cells in each row. Limit tables to 40 rows in a picture or 160 in a PDF.".into());
        }
        let size = if self.pdf {
            21.
        } else if n >= 6 {
            24.
        } else {
            29.
        };
        let mut data = vec![columns.to_vec()];
        for row in rows {
            let mut cells = Vec::new();
            for cell in row {
                cells.push(match cell {
                    Cell::Text(text) if text.chars().count() <= 240 => text.clone(),
                    Cell::Number(value) => value.to_string(),
                    _ => return Err("Use at most 240 characters in each table cell.".into()),
                });
            }
            data.push(cells);
        }
        // Give every column enough space for a short label, then distribute the rest by need.
        let mut widths = vec![0f32; n];
        for row in &data {
            for (w, cell) in widths.iter_mut().zip(row) {
                *w = w.max(width(self.font, cell, size).min(BODY / 2.));
            }
        }
        let total: f32 = widths.iter().sum();
        for w in &mut widths {
            *w = 78. + (BODY - 78. * n as f32) * *w / total.max(1.);
        }
        let wrapped: Vec<_> = data
            .iter()
            .map(|row| {
                let cells: Vec<_> = row
                    .iter()
                    .zip(&widths)
                    .map(|(s, w)| wrap(self.font, s, size, w - 24.))
                    .collect();
                let lines = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
                (cells, 22. + lines as f32 * size * 1.3)
            })
            .collect();

        let draw = |page: &mut Page, i: usize| {
            let (cells, height) = &wrapped[i];
            let background = if i == 0 {
                TEAL
            } else if i % 2 == 1 {
                PALE
            } else {
                WHITE
            };
            page.items
                .push(Rect(LEFT, page.y, BODY, *height, background));
            let mut x = LEFT + 12.;
            for (lines, w) in cells.iter().zip(&widths) {
                let top = page.y + (*height - lines.len() as f32 * size * 1.3) / 2.;
                for (j, line) in lines.iter().enumerate() {
                    let y = top + size * (1. + j as f32 * 1.3);
                    page.items.push(Text(
                        x,
                        y,
                        size,
                        line.clone(),
                        if i == 0 { WHITE } else { INK },
                    ));
                }
                x += w;
            }
            page.y += height;
        };
        for i in 1..wrapped.len() {
            let height = wrapped[i].1;
            let header = wrapped[0].1;
            if self.reserve(height + if i == 1 { header } else { 0. })? || i == 1 {
                draw(&mut self.page, 0);
            }
            if self.pdf && self.page.y + height > HEIGHT - 80. {
                return Err("One table row is taller than a page. Use shorter cells.".into());
            }
            draw(&mut self.page, i);
        }
        Ok(())
    }

    fn chart(
        &mut self,
        labels: &[String],
        values: &[serde_json::Number],
        unit: &str,
    ) -> Result<(), String> {
        if !(1..=24).contains(&labels.len())
            || labels.len() != values.len()
            || labels.iter().any(|s| !bounded(s, 60))
            || unit.chars().count() > 16
        {
            return Err("Use 1 to 24 short chart labels, matching values and a short unit.".into());
        }
        let nums: Vec<_> = values
            .iter()
            .map(|n| n.as_f64().unwrap_or(f64::NAN))
            .collect();
        if nums.iter().any(|n| !n.is_finite() || n.abs() > 1e12) {
            return Err("Use chart values between minus and plus one trillion.".into());
        }
        let min = nums.iter().copied().fold(0., f64::min);
        let max = nums.iter().copied().fold(0., f64::max);
        let values: Vec<_> = values
            .iter()
            .map(|n| format!("{n} {}", unit.trim()).trim_end().to_owned())
            .collect();
        let size = if labels.len() > 14 { 26. } else { 31. };
        let longest = |v: &[String]| {
            v.iter()
                .map(|s| width(self.font, s, size))
                .fold(0., f32::max)
        };
        let plot = LEFT + longest(labels).min(300.) + 24.;
        let space = WIDTH - LEFT - longest(&values) - 24. - plot;
        if space < 250. {
            return Err("Shorten the chart values or unit.".into());
        }
        let position = |value: f64| {
            if min == max {
                plot
            } else {
                plot + ((value - min) / (max - min)) as f32 * space
            }
        };
        let zero = position(0.);
        for ((label, value), num) in labels.iter().zip(values).zip(nums) {
            let lines = wrap(self.font, label, size, 300.);
            let height = (lines.len() as f32 * 1.25 * size + 22.).max(size * 2.45);
            self.reserve(height)?;
            let y = self.page.y + height / 2.;
            let items = &mut self.page.items;
            items.push(Rect(plot, y - 14., space, 28., PALE));
            let end = position(num);
            if num != 0. {
                let color = if num > 0. { TEAL } else { [202, 78, 43] };
                items.push(Rect(
                    zero.min(end),
                    y - 14.,
                    (end - zero).abs().max(1.),
                    28.,
                    color,
                ));
            }
            items.push(Rect(zero - 1., y - 20., 2., 40., GREY));
            let mut top = y + size * (0.35 - (lines.len() as f32 - 1.) * 0.625);
            for line in lines {
                items.push(Text(LEFT, top, size, line, INK));
                top += size * 1.25;
            }
            items.push(Text(
                WIDTH - LEFT - width(self.font, &value, size),
                y + size * 0.35,
                size,
                value,
                INK,
            ));
            self.page.y += height;
        }
        Ok(())
    }
}

pub(crate) fn pages(font: &Face<'static>, spec: &Spec) -> Result<Vec<Page>, String> {
    let pdf = matches!(spec.content, Content::Pdf { .. });
    let mut doc = Layout {
        font,
        title: &spec.title,
        pdf,
        pages: Vec::new(),
        page: Page::default(),
    };
    doc.header();
    match &spec.content {
        Content::Chart {
            labels,
            values,
            unit,
        } => doc.chart(labels, values, unit)?,
        Content::Table { columns, rows } => doc.table(columns, rows)?,
        Content::Picture { .. } => {
            doc.page.art_top = doc.page.y;
            doc.page.y += 700.;
        }
        Content::Pdf {
            text,
            columns,
            rows,
        } => {
            if text.chars().count() > 16_000 || (text.trim().is_empty() && rows.is_empty()) {
                return Err("Use up to 16000 characters of text or a table for a PDF.".into());
            }
            for line in wrap(font, text, 23., BODY) {
                doc.reserve(34.)?;
                doc.page
                    .items
                    .push(Text(LEFT, doc.page.y + 23., 23., line, INK));
                doc.page.y += 34.;
            }
            if !columns.is_empty() || !rows.is_empty() {
                if !text.is_empty() {
                    doc.page.y += 24.;
                }
                doc.table(columns, rows)?;
            }
        }
    }
    if !spec.note.trim().is_empty() {
        let size = if pdf { 20. } else { 26. };
        let lines = wrap(font, &spec.note, size, BODY);
        doc.reserve(32. + lines.len() as f32 * size * 1.4)?;
        doc.page
            .items
            .push(Rect(LEFT, doc.page.y + 12., BODY, 2., [205, 221, 222]));
        doc.page.y += 32.;
        for line in lines {
            doc.page
                .items
                .push(Text(LEFT, doc.page.y + size, size, line, GREY));
            doc.page.y += size * 1.4;
        }
    }
    doc.page.y += LEFT;
    doc.pages.push(doc.page);
    if pdf {
        let total = doc.pages.len();
        for (i, page) in doc.pages.iter_mut().enumerate() {
            page.items.push(Text(
                LEFT,
                HEIGHT - 34.,
                18.,
                format!("{} / {}", i + 1, total),
                GREY,
            ));
        }
    }
    Ok(doc.pages)
}
