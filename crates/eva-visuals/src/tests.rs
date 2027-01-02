use super::*;
use std::io::Cursor;

fn png_pixels(file: &Rendered) -> Vec<u8> {
    assert_eq!(file.mime, "image/png");
    let mut reader = png::Decoder::new(Cursor::new(&file.bytes))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.width, 1080);
    assert!((1..=4096).contains(&info.height));
    pixels
}

#[test]
fn chart_correction_changes_the_bars_and_preserves_zero() {
    let mut spec = json!({"kind":"chart","title":"Weekly change","labels":["A","B","C"],"values":[-3,0,6],"unit":"h"});
    let file = render(&spec).unwrap();
    assert_eq!(file.filename, "chart.png");
    let pixels = png_pixels(&file);
    assert!(pixels.as_chunks::<4>().0.contains(&[202, 78, 43, 255]));
    assert!(pixels.as_chunks::<4>().0.contains(&[0, 123, 115, 255]));
    spec["values"] = json!([0, 0, 0]);
    let revised = png_pixels(&render(&spec).unwrap());
    assert!(!revised.as_chunks::<4>().0.contains(&[0, 123, 115, 255]));
}

#[test]
fn schedule_handles_turkish_labels_and_numeric_cells() {
    let file = render(&json!({
        "kind":"table", "title":"Vardiya çizelgesi • Öğrenim",
        "columns":["Gün","Süre"],"rows":[["Çarşamba",8],["Perşembe",4.5]],
        "note":"İzin günü değişti."
    }))
    .unwrap();
    assert_eq!(file.filename, "table.png");
    let pixels = png_pixels(&file);
    assert!(pixels.as_chunks::<4>().0.contains(&[0, 123, 115, 255]));
}

#[test]
fn picture_layers_shapes_in_order() {
    let file = render(&json!({
        "kind":"picture", "title":"Sun",
        "shapes":[
            {"type":"rect","x":0,"y":0,"w":1000,"h":700,"color":"#9bccd2"},
            {"type":"circle","x":500,"y":350,"r":170,"color":"#ffe792"},
            {"type":"line","x":200,"y":550,"x2":800,"y2":550,"color":"#002255"},
            {"type":"text","x":200,"y":600,"text":"Evening light","color":"#222233"}
        ]
    }))
    .unwrap();
    assert_eq!(file.filename, "picture.png");
    let pixels = png_pixels(&file);
    let center = 4 * (500 * 1080 + 540);
    assert_eq!(pixels[center..center + 4], [255, 231, 146, 255]);
}

#[test]
fn pdf_repeats_table_headings_and_maps_unicode_text() {
    let spec = json!({
        "kind":"pdf", "title":"İş günü", "text":"Bir gün.\n\nÖğle.",
        "columns":["Gün","Saat"], "rows":vec![json!(["Perşembe",8]);72]
    });
    let font = Face::parse(ROBOTO_REGULAR, 0).unwrap();
    let pages = layout::pages(&font, &Spec::deserialize(&spec).unwrap()).unwrap();
    assert!(pages.len() >= 3);
    for page in &pages {
        assert!(page
            .items
            .iter()
            .any(|item| matches!(item,layout::Item::Text(_,_,_,s,_) if s=="Saat")));
        for item in &page.items {
            if let layout::Item::Text(_, y, _, _, _) = item {
                assert!(*y < layout::HEIGHT);
            }
        }
    }
    let file = render(&spec).unwrap();
    assert_eq!(file.mime, "application/pdf");
    assert_eq!(file.filename, "document.pdf");
    assert!(file.bytes.starts_with(b"%PDF-"));
    let pdf = String::from_utf8_lossy(&file.bytes);
    assert!(pdf.contains("/ToUnicode") && pdf.contains("/FontFile2"));
    assert!(pdf.trim_end().ends_with("%%EOF"));
    assert!(pdf.contains(&format!("/Count {}", pages.len())));
}

#[test]
fn rejects_unknown_fields_and_unchecked_content() {
    for spec in [
        json!({"kind":"table","title":"A","columns":["Day"],"rows":[["Mon","Tue"]]}),
        json!({"kind":"chart","title":"A","labels":["A"],"values":[]}),
        json!({"kind":"chart","title":"A","labels":["A"],"values":[1e90]}),
        json!({"kind":"chart","title":"A","labels":["A"],"values":[5],"recipient":"B"}),
        json!({"kind":"pdf","title":"A","text":"body","path":"document.pdf"}),
        json!({"kind":"chart","title":"A","labels":["A"],"values":[5],"rows":[]}),
        json!({"kind":"picture","title":"A","shapes":[{"type":"rect","x":0,"y":0,"w":2,"h":2,"color":"#113355","src":"picture.png"}]}),
        json!({"kind":"picture","title":"A","shapes":[{"type":"circle","x":10,"y":10,"r":1000,"color":"#ff0022"}]}),
        json!({"kind":"picture","title":"A","shapes":[{"type":"circle","x":10,"y":10,"r":2,"color":"#abcdefg"}]}),
        json!({"kind":"pdf","title":"A","text":"\u{10ffff}"}),
    ] {
        assert!(render(&spec).is_err(), "{spec}");
    }
}

#[test]
fn rejects_oversized_input_and_layout_without_truncating_it() {
    for spec in [
        json!({"kind":"pdf","title":"A","text":"a".repeat(16_001)}),
        json!({"kind":"pdf","title":"A","text":"a".repeat(65_536)}),
        json!({"kind":"pdf","title":"A","text":"a\n".repeat(2_000)}),
        json!({"kind":"pdf","title":"A","text":"body","note":"n\n".repeat(80)}),
        json!({"kind":"table","title":"A","columns":["A"],"rows":vec![json!(["B"]);41]}),
        json!({"kind":"table","title":"A","columns":["A"],"rows":[["W\n".repeat(110)]]}),
        json!({"kind":"picture","title":"A","shapes":vec![json!({"type":"circle","x":10,"y":10,"r":2,"color":"#ff9922"});97]}),
    ] {
        assert!(render(&spec).is_err());
    }
}
