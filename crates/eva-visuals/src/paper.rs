//! A4 pages with selectable text and an embedded TrueType font.

use super::layout::{Item, Page, HEIGHT, WIDTH};
use super::{Face, ROBOTO_REGULAR};
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use std::collections::BTreeMap;

const FONT: Name = Name(b"F1");

pub(crate) fn encode(font: &Face, pages: &[Page]) -> Result<Vec<u8>, String> {
    let mut pdf = Pdf::new();
    let mut id = Ref::new(1);
    let catalog = id.bump();
    let tree = id.bump();
    let type0 = id.bump();
    let mut glyphs = BTreeMap::new();
    let mut kids = Vec::new();
    pdf.catalog(catalog).pages(tree);
    for page in pages {
        let leaf = id.bump();
        let data = id.bump();
        kids.push(leaf);
        pdf.page(leaf)
            .parent(tree)
            .media_box(Rect::new(0., 0., 595., 842.))
            .contents(data)
            .resources()
            .fonts()
            .pair(FONT, type0);
        let mut content = Content::new();
        content.transform([595. / WIDTH, 0., 0., 842. / HEIGHT, 0., 0.]);
        for item in &page.items {
            let (Item::Rect(_, _, _, _, rgb) | Item::Text(_, _, _, _, rgb)) = item;
            let [r, g, b] = rgb.map(|c| f32::from(c) / 255.);
            content.set_fill_rgb(r, g, b);
            match *item {
                Item::Rect(x, y, w, h, _) => {
                    content.rect(x, HEIGHT - y - h, w, h).fill_nonzero();
                }
                Item::Text(x, y, size, ref text, _) => {
                    let mut encoded = Vec::with_capacity(text.len() * 2);
                    for ch in text.chars() {
                        let glyph = font.glyph_index(ch).ok_or(
                            "This font cannot show some of the characters. Use simpler text.",
                        )?;
                        glyphs.insert(glyph.0, ch);
                        encoded.extend_from_slice(&glyph.0.to_be_bytes());
                    }
                    content
                        .begin_text()
                        .set_font(FONT, size)
                        .next_line(x, HEIGHT - y)
                        .show(Str(&encoded))
                        .end_text();
                }
            }
        }
        pdf.stream(data, &content.finish());
    }
    pdf.pages(tree).count(kids.len() as i32).kids(kids);
    let cid = id.bump();
    let descriptor = id.bump();
    let file = id.bump();
    let cmap = id.bump();
    let name = Name(b"Roboto-Regular");
    pdf.type0_font(type0)
        .base_font(name)
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid)
        .to_unicode(cmap);
    let mut descendant = pdf.cid_font(cid);
    descendant
        .subtype(CidFontType::Type2)
        .base_font(name)
        .system_info(SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"Identity"),
            supplement: 0,
        })
        .font_descriptor(descriptor)
        .cid_to_gid_map_predefined(Name(b"Identity"));
    let mut unicode = UnicodeCmap::new(
        Name(b"Text"),
        SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"UCS"),
            supplement: 0,
        },
    );
    let scale = 1000. / f32::from(font.units_per_em());
    let mut widths = descendant.widths();
    for (glyph, ch) in glyphs {
        unicode.pair(glyph, ch);
        let advance = font
            .glyph_hor_advance(ttf_parser::GlyphId(glyph))
            .unwrap_or_default();
        widths.same(glyph, glyph, scale * f32::from(advance));
    }
    widths.finish();
    descendant.finish();
    pdf.stream(cmap, &unicode.finish());
    let size = |v: i16| f32::from(v) * scale;
    let bbox = font.global_bounding_box();
    pdf.font_descriptor(descriptor)
        .name(name)
        .flags(FontFlags::SYMBOLIC)
        .bbox(Rect::new(
            size(bbox.x_min),
            size(bbox.y_min),
            size(bbox.x_max),
            size(bbox.y_max),
        ))
        .ascent(size(font.ascender()))
        .descent(size(font.descender()))
        .cap_height(size(font.capital_height().unwrap_or(font.ascender())))
        .italic_angle(0.)
        .stem_v(80.)
        .font_file2(file);
    pdf.stream(file, ROBOTO_REGULAR)
        .pair(Name(b"Length1"), ROBOTO_REGULAR.len() as i32);
    Ok(pdf.finish())
}
