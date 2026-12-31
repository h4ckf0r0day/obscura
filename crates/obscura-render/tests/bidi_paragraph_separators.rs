#![cfg(feature = "paint")]

use cosmic_text::{Attrs, AttrsList, Buffer, Family, FontSystem, Metrics, ShapeLine, Shaping};
use obscura_dom::parse_html;
use obscura_render::layout_dom;

const SEPARATORS: &[char] = &[
    '\r',
    '\n',
    '\u{000B}',
    '\u{000C}',
    '\u{001C}',
    '\u{001D}',
    '\u{001E}',
    '\u{0085}',
    '\u{2028}',
    '\u{2029}',
];

fn font_system() -> FontSystem {
    let mut db = cosmic_text::fontdb::Database::new();
    db.load_font_data(include_bytes!("../assets/liberation-sans.ttf").to_vec());
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

#[test]
fn shape_line_and_buffer_set_text_handle_mixed_direction_bidi_separators_without_panic() {
    let mut fonts = font_system();
    let attrs = Attrs::new().family(Family::Name("Liberation Sans"));
    let attrs_list = AttrsList::new(&attrs);

    for &sep in SEPARATORS {
        for sample in [
            format!("Hello world{sep}\u{0645}\u{0631}\u{062D}\u{0628}\u{0627}"),
            format!("\u{05E9}\u{05DC}\u{05D5}\u{05DD}{sep}Hello world"),
            format!("LTR{sep}\u{0645}\u{0631}\u{062D}\u{0628}\u{0627}{sep}LTR again"),
        ] {
            let shaped = ShapeLine::new(&mut fonts, &sample, &attrs_list, Shaping::Advanced, 8);
            assert!(
                !shaped.spans.is_empty(),
                "expected shaped spans for separator U+{:04X}",
                sep as u32
            );

            let mut buffer = Buffer::new_empty(Metrics::new(16.0, 20.0));
            buffer.set_text(&mut fonts, &sample, &attrs, Shaping::Advanced);
            buffer.set_size(&mut fonts, Some(300.0), None);
            buffer.shape_until_scroll(&mut fonts, false);
            assert!(
                buffer.layout_runs().next().is_some(),
                "expected layout run for separator U+{:04X}",
                sep as u32
            );
        }
    }
}

#[test]
fn layout_dom_handles_mixed_rtl_ltr_unicode_paragraph_separators() {
    let mut body = String::new();
    for (idx, &sep) in SEPARATORS.iter().enumerate() {
        let rtl_then_ltr = format!("\u{05E9}\u{05DC}\u{05D5}\u{05DD}{sep}Hello {idx}");
        let ltr_then_rtl = format!("Hello {idx}{sep}\u{0645}\u{0631}\u{062D}\u{0628}\u{0627}");
        body.push_str(&format!(
            "<p id=\"n{idx}\">{rtl_then_ltr}</p><pre id=\"p{idx}\">{ltr_then_rtl}</pre>"
        ));
    }
    let html = format!(
        "<!doctype html><html><head><style>body {{ margin: 0; font-size: 16px; }}</style></head><body>{body}</body></html>"
    );

    let tree = parse_html(&html);
    let layout = layout_dom(&tree, (600.0, 800.0));
    for idx in 0..SEPARATORS.len() {
        let normal_id = tree
            .get_element_by_id(&format!("n{idx}"))
            .expect("normal paragraph exists");
        let pre_id = tree
            .get_element_by_id(&format!("p{idx}"))
            .expect("pre block exists");
        let normal_rect = layout.rects.get(&normal_id).expect("normal rect laid out");
        let pre_rect = layout.rects.get(&pre_id).expect("pre rect laid out");
        assert!(
            normal_rect.width > 0.0 && normal_rect.height > 0.0,
            "normal block {idx} must have non-zero geometry: {normal_rect:?}"
        );
        assert!(
            pre_rect.width > 0.0 && pre_rect.height > 0.0,
            "pre block {idx} must have non-zero geometry: {pre_rect:?}"
        );
    }
}
