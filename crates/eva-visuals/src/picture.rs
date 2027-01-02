use super::layout::{width, Color, Item, Page, LEFT, WIDTH};
use super::{bounded, Face};
use serde::Deserialize;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

#[derive(Deserialize)]
pub(crate) struct Shape {
    x: f32,
    y: f32,
    color: String,
    #[serde(flatten)]
    kind: Kind,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Kind {
    Rect { w: f32, h: f32 },
    Circle { r: f32 },
    Line { x2: f32, y2: f32 },
    Text { text: String },
}

fn paint([r, g, b]: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    paint
}

struct Outline(PathBuilder);

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn label(
    pixels: &mut Pixmap,
    font: &Face,
    mut x: f32,
    y: f32,
    size: f32,
    text: &str,
    color: Color,
) -> Result<(), String> {
    let scale = size / f32::from(font.units_per_em());
    for ch in text.chars() {
        let id = font
            .glyph_index(ch)
            .ok_or("This font cannot show some of the characters. Use simpler text.")?;
        let mut path = Outline(PathBuilder::new());
        font.outline_glyph(id, &mut path);
        if let Some(path) = path.0.finish() {
            let at = Transform::from_row(scale, 0., 0., -scale, x, y);
            pixels.fill_path(&path, &paint(color), FillRule::Winding, at, None);
        }
        x += scale * f32::from(font.glyph_hor_advance(id).unwrap_or_default());
    }
    Ok(())
}

fn draw(pixels: &mut Pixmap, font: &Face, top: f32, shape: &Shape) -> Result<(), String> {
    let Shape { x, y, color, kind } = shape;
    let color = color
        .strip_prefix('#')
        .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .ok_or("Use #RRGGBB for each shape color.")?;
    let [_, r, g, b] = color.to_be_bytes();
    let ink = paint([r, g, b]);
    let at = Transform::from_translate(LEFT, top);
    let inside = |x: f32, y: f32| (0.0..=1000.).contains(&x) && (0.0..=700.).contains(&y);
    let (x, y) = (*x, *y);
    let error = "Keep all shapes inside the 1000 by 700 canvas.";
    if !inside(x, y) {
        return Err(error.into());
    }
    match *kind {
        Kind::Rect { w, h } if w >= 1. && h >= 1. && inside(x + w, y + h) => {
            pixels.fill_rect(Rect::from_xywh(x, y, w, h).ok_or(error)?, &ink, at, None);
        }
        Kind::Circle { r } if r >= 1. && inside(x - r, y - r) && inside(x + r, y + r) => {
            let path = PathBuilder::from_circle(x, y, r).ok_or(error)?;
            pixels.fill_path(&path, &ink, FillRule::Winding, at, None);
        }
        Kind::Line { x2, y2 } if inside(x2, y2) && (x != x2 || y != y2) => {
            let mut path = PathBuilder::new();
            path.move_to(x, y);
            path.line_to(x2, y2);
            let stroke = Stroke {
                width: 6.,
                ..Stroke::default()
            };
            pixels.stroke_path(&path.finish().ok_or(error)?, &ink, &stroke, at, None);
        }
        Kind::Text { ref text }
            if bounded(text, 80) && inside(x + width(font, text, 32.), y + 40.) =>
        {
            label(pixels, font, LEFT + x, top + y + 31., 32., text, [r, g, b])?;
        }
        _ => return Err(error.into()),
    }
    Ok(())
}

pub(crate) fn encode(font: &Face, page: &Page, shapes: &[Shape]) -> Result<Vec<u8>, String> {
    if page.art_top > 0. && !(1..=96).contains(&shapes.len()) {
        return Err("Use 1 to 96 shapes in a picture.".into());
    }
    let error = "Could not draw the picture.";
    let mut pixels = Pixmap::new(WIDTH as u32, page.y.ceil() as u32).ok_or(error)?;
    pixels.fill(tiny_skia::Color::WHITE);
    for item in &page.items {
        match *item {
            Item::Rect(x, y, w, h, color) => {
                let rect = Rect::from_xywh(x, y, w, h).ok_or(error)?;
                pixels.fill_rect(rect, &paint(color), Transform::identity(), None);
            }
            Item::Text(x, y, size, ref text, color) => {
                label(&mut pixels, font, x, y, size, text, color)?
            }
        }
    }
    for shape in shapes {
        draw(&mut pixels, font, page.art_top, shape)?;
    }

    let mut output = Vec::new();
    let mut encoder = png::Encoder::new(&mut output, pixels.width(), pixels.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| error)?;
    writer.write_image_data(pixels.data()).map_err(|_| error)?;
    writer.finish().map_err(|_| error)?;
    Ok(output)
}
