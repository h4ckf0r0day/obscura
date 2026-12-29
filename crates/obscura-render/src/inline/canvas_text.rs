//! Single-line Canvas glyphs. Measurement stays in CSS pixels. Only the ink
//! coverage is transformed to device coordinates for compositing.
use super::{Dimension, LayoutStyle, TextEngine, fitted_font_box_metrics};
use cosmic_text::ttf_parser::{Face, GlyphId, OutlineBuilder};
use std::borrow::Cow;
use tiny_skia::{FillRule, Mask, Path, PathBuilder, Stroke, Transform};

mod bundled;
pub use bundled::BundledCanvas;

#[derive(Default)]
pub struct GlyphRun {
    width: f32,
    ink: [f32; 4],
    ascent: f32,
    descent: f32,
    em_ascent: f32,
    em_descent: f32,
    path: Option<Path>,
}

pub struct Coverage {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

impl GlyphRun {
    fn include(&mut self, bounds: [f32; 4], has_ink: &mut bool) {
        self.ink = if *has_ink {
            let [l, t, r, b] = self.ink;
            [bounds[0].min(l), bounds[1].min(t), bounds[2].max(r), bounds[3].max(b)]
        } else {
            bounds
        };
        *has_ink = true;
    }

    /// Return the selected alignment point relative to the alphabetic origin.
    pub fn anchor(&self, align: f32, baseline: &str) -> (f32, f32) {
        let dy = match baseline {
            "top" => self.em_ascent,
            "hanging" => self.ascent * 0.8,
            "middle" => (self.em_ascent - self.em_descent) * 0.5,
            "ideographic" => -self.descent,
            "bottom" => -self.em_descent,
            _ => 0.0,
        };
        (self.width * align, dy)
    }

    /// Advance, four signed ink distances, the fitted font and em boxes,
    /// and hanging, alphabetic and ideographic baselines.
    pub fn metrics(&self, (dx, dy): (f32, f32)) -> [f32; 12] {
        let [left, top, right, bottom] = self.ink;
        [
            self.width,
            dx - left,
            right - dx,
            -top - dy,
            bottom + dy,
            self.ascent - dy,
            self.descent + dy,
            self.em_ascent - dy,
            self.em_descent + dy,
            self.ascent * 0.8 - dy,
            -dy,
            -self.descent - dy,
        ]
    }

    /// The transform already incorporates the draw point. Stroke in user
    /// space, then crop the transformed coverage to the destination bitmap.
    pub fn rasterize(
        self,
        (dx, dy): (f32, f32),
        matrix: [f32; 6],
        max_width: f32,
        stroke_width: f32,
        canvas: (u32, u32),
    ) -> Option<Coverage> {
        let mut path = self.path?;
        if max_width <= 0.0 || !matrix.iter().all(|n| n.is_finite()) {
            return None;
        }
        let fit = if self.width > max_width {
            max_width / self.width
        } else {
            1.0
        };
        let [a, b, c, d, e, f] = matrix;
        let transform = Transform::from_row(a * fit, b * fit, c, d, e, f).pre_translate(-dx, dy);
        if stroke_width > 0.0 {
            let stroke = Stroke {
                width: stroke_width,
                ..Stroke::default()
            };
            let scale = a.hypot(b).max(c.hypot(d)).clamp(1.0, 32.0);
            path = path.stroke(&stroke, scale)?;
        }
        let path = path.transform(transform)?;
        let bounds = path.bounds();
        let x = bounds.left().floor().max(0.0) as u32;
        let y = bounds.top().floor().max(0.0) as u32;
        let width = (bounds.right().ceil() as u32)
            .min(canvas.0)
            .checked_sub(x)?;
        let height = (bounds.bottom().ceil() as u32)
            .min(canvas.1)
            .checked_sub(y)?;
        if width > 32767 || height > 32767 || width * height > 67_108_864 {
            return None;
        }
        let mut mask = Mask::new(width, height)?;
        mask.fill_path(
            &path,
            FillRule::Winding,
            true,
            Transform::from_translate(-(x as f32), -(y as f32)),
        );
        Some(Coverage {
            x,
            y,
            width,
            height,
            alpha: mask.take(),
        })
    }
}

fn place_outline(
    path: &mut PathBuilder,
    outline: Cow<'_, Path>,
    x: f32,
    y: f32,
    draw: bool,
) -> Option<[f32; 4]> {
    let b = outline.bounds();
    if draw {
        let placed = outline.into_owned().transform(Transform::from_translate(x, y))?;
        path.push_path(&placed);
    }
    Some([
        x + b.left().floor(),
        y + b.top().floor(),
        x + b.right().ceil(),
        y + b.bottom().ceil(),
    ])
}

/// Preserve fractional glyph placement while converting upward font units
/// to downward Canvas coordinates.
struct Outline<'a> {
    path: &'a mut PathBuilder,
    x: f32,
    y: f32,
    scale: f32,
    skew: f32,
}

impl Outline<'_> {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.x + (x + y * self.skew) * self.scale,
            self.y - y * self.scale,
        )
    }
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x, y) = self.point(x, y);
        self.path.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x2, y2) = self.point(x2, y2);
        let (x, y) = self.point(x, y);
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

fn em_ascent(face: &Face<'_>, size: f32) -> f32 {
    let up = face
        .typographic_ascender()
        .unwrap_or_else(|| face.ascender())
        .max(0) as f32;
    let down = -(face
        .typographic_descender()
        .unwrap_or_else(|| face.descender())
        .min(0) as f32);
    (size * up / (up + down).max(1.0) * 64.0).round() / 64.0
}

impl TextEngine {
    /// Font-size ex and ch are relative to the element's inherited face,
    /// not the family in the shorthand being assigned.
    pub(crate) fn canvas_font_units(&mut self, inherited: &str) -> Option<(f32, f32)> {
        let mut style = LayoutStyle::default();
        crate::style::apply_font_shorthand(&mut style, inherited);
        let (buffer, _, _) = self.shape_direct_line("0x", [0; 4], 16.0, Some(&style), crate::WhiteSpace::PreWrap);
        let font_id = buffer.layout_runs().next()?.glyphs.first()?.font_id;
        let font = self.font_system.get_font(font_id)?;
        let face: &Face<'_> = font.rustybuzz().as_ref();
        let ex = face.x_height().filter(|h| *h > 0).or_else(|| {
            Some(face.glyph_bounding_box(face.glyph_index('x')?)?.y_max)
        })?;
        let ch = face.glyph_hor_advance(face.glyph_index('0')?)?;
        let em = f32::from(face.units_per_em());
        Some((f32::from(ex) / em, f32::from(ch) / em))
    }

    pub fn canvas_glyph_run(&mut self, font: &str, text: &str, draw: bool) -> GlyphRun {
        self.canvas_glyph_run_spaced(font, text, draw, [(0.0, 0); 2])
    }

    /// Letter and word spacing use pixels (0), em (1), ex (2) or ch (3).
    pub fn canvas_glyph_run_spaced(
        &mut self, font: &str, text: &str, draw: bool, spacing: [(f32, u8); 2],
    ) -> GlyphRun {
        let mut style = LayoutStyle::default();
        crate::style::apply_font_shorthand(&mut style, font);
        let size = style
            .font_size
            .or_else(
                || match style.font_size_raw?.resolve(16.0, 16.0, 0.0, 0.0) {
                    Dimension::Px(px) => Some(px),
                    Dimension::Percent(ratio) => Some(ratio * 16.0),
                    _ => None,
                },
            )
            .unwrap_or(10.0);
        if !size.is_finite() || size <= 0.0 {
            return GlyphRun::default();
        }
        // Fit the em once to the 26.6 grid used for outline scaling.
        // Keep the advance of each glyph fractional, even on long runs.
        let size = if (1.0 / 64.0..=4096.0).contains(&size) {
            (size * 64.0).floor() / 64.0
        } else {
            size
        };
        if spacing[0].0 != 0.0 || spacing[1].0 != 0.0 {
            let (ex, ch) = if spacing.iter().any(|&(_, unit)| unit >= 2) {
                self.canvas_font_units(font).unwrap_or((0.5, 0.5))
            } else {
                (0.5, 0.5)
            };
            let [letter, word] = spacing.map(|(amount, unit)| {
                let pixels = amount * match unit {
                    1 => size,
                    2 => ex * size,
                    3 => ch * size,
                    _ => 1.0,
                };
                if pixels.is_finite() { pixels } else { 0.0 }
            });
            style.letter_spacing = Some(letter);
            style.letter_spacing_non_normal = Some(letter != 0.0);
            style.word_spacing = Some(word);
        }
        // Canvas replaces each ASCII whitespace code point individually,
        // without collapsing runs or using paragraph tab stops.
        // A blank run selects the primary face even when the string is empty.
        let empty = text.is_empty();
        let text = if empty {
            Cow::Borrowed(" ")
        } else if text.contains(['\t', '\n', '\x0c', '\r']) {
            Cow::Owned(text.replace(['\t', '\n', '\x0c', '\r'], " "))
        } else {
            Cow::Borrowed(text)
        };
        // Split shaping at word boundaries so kerning cannot cross a space.
        // The buffer still uses Wrap::None and preserves each space.
        let (buffer, _, primary) = self.shape_direct_line(
            &text, [0; 4], size, Some(&style), crate::WhiteSpace::PreWrap,
        );
        let (ascent, descent) = fitted_font_box_metrics(size, primary.metrics);
        let mut output = GlyphRun {
            ascent,
            descent,
            ..GlyphRun::default()
        };
        let mut path = PathBuilder::new();
        let mut has_ink = false;
        let mut em = None;
        for run in buffer.layout_runs() {
            output.width = output.width.max(run.line_w);
            for glyph in run.glyphs {
                output.width = output.width.max(glyph.x + glyph.w);
                let Some(font) = self.font_system.get_font(glyph.font_id) else {
                    continue;
                };
                let face: &Face<'_> = font.rustybuzz().as_ref();
                em.get_or_insert_with(|| em_ascent(face, size));
                let id = GlyphId(glyph.glyph_id);
                let scale = glyph.font_size / f32::from(face.units_per_em());
                let x = glyph.x + glyph.font_size * glyph.x_offset;
                let y = glyph.y - glyph.font_size * glyph.y_offset;
                let skew = if glyph
                    .cache_key_flags
                    .contains(super::CacheKeyFlags::FAKE_ITALIC)
                {
                    14_f32.to_radians().tan()
                } else {
                    0.0
                };
                // Bound vector scratch space independently of the bitmap.
                if draw && path.len() > 1_000_000 {
                    return GlyphRun::default();
                }
                // Shaping supplies the advance and fractional origin. Fit the
                // outline only, sharing it between measurement and drawing.
                // Check only for glyph data here. A full glyph_bounding_box
                // call walks the entire outline, including on a cache hit.
                let hinted = if skew == 0.0
                    && face.tables().glyf.as_ref().is_some_and(|table| table.bbox(id).is_some())
                {
                    self.canvas_hints.path(&font, glyph.font_size, glyph.glyph_id)
                } else {
                    None
                };
                let [left, top, right, bottom] = if let Some(outline) = hinted {
                    let Some(bounds) = place_outline(&mut path, outline, x, y, draw) else {
                        return GlyphRun::default();
                    };
                    bounds
                } else {
                    let bbox = if draw {
                        face.outline_glyph(
                            id,
                            &mut Outline {
                                path: &mut path,
                                x,
                                y,
                                scale,
                                skew,
                            },
                        )
                    } else {
                        face.glyph_bounding_box(id)
                    };
                    let Some(bbox) = bbox else {
                        if !has_ink {
                            output.ink = [x, y, x, y];
                        }
                        continue;
                    };
                    [
                        x + ((bbox.x_min as f32 + skew * bbox.y_min as f32) * scale).floor(),
                        y - (bbox.y_max as f32 * scale).ceil(),
                        x + ((bbox.x_max as f32 + skew * bbox.y_max as f32) * scale).ceil(),
                        y - (bbox.y_min as f32 * scale).floor(),
                    ]
                };
                output.include([left, top, right, bottom], &mut has_ink);
            }
        }
        if empty {
            output.width = 0.0;
        }
        output.em_ascent = em.unwrap_or(ascent);
        output.em_descent = size - output.em_ascent;
        output.path = path.finish();
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONT: &str = "20px sans-serif";
    const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

    #[test]
    fn canvas_single_face_matches_full_shaping_and_outlines() {
        let mut full = TextEngine::new();
        for css in [
            FONT, "bold 17px Arial", "16.666px serif", "13px monospace",
            "19px system-ui", "24px Helvetica",
        ] {
            let mut cache = BundledCanvas::default();
            for text in ["AV To", "  a  b  ", "   ", "office 0173", "Agjp", "123456789"] {
                let expected = full.canvas_glyph_run(css, text, true);
                let anchor = expected.anchor(0.5, "middle");
                for draw in [false, true] {
                    let actual = cache.glyph_run(css, text, draw).unwrap();
                    assert_eq!(actual.metrics(anchor), expected.metrics(anchor), "{css} {text:?}");
                    assert_eq!(
                        actual.metrics((0.0, 0.0)).map(f32::to_bits),
                        expected.metrics((0.0, 0.0)).map(f32::to_bits),
                        "{css} {text:?}"
                    );
                    if draw {
                        assert!(actual.path == expected.path, "{css} {text:?}");
                    } else {
                        assert!(actual.path.is_none());
                    }
                }
            }
        }
        let mut cache = BundledCanvas::default();
        assert!(cache.glyph_run("20px Alias", "abc", true).is_none());
        assert!(cache.glyph_run("italic 20px serif", "abc", false).is_none());
        assert!(cache.glyph_run(FONT, "a\tb", false).is_none());
        assert!(cache.glyph_run(FONT, "café", false).is_none());
        assert!(cache.glyph_run(FONT, "A", false).is_some());
        assert!(cache.glyph_run("24px serif", "A", false).is_some());
        assert!(cache.glyph_run("18px monospace", "A", false).is_some());
        assert!(cache.glyph_run("14px system-ui", "A", false).is_some());
        assert!(cache.glyph_run("bold 18px Arial", "A", false).is_none());
        assert!(cache.glyph_run(FONT, "A", false).is_some());
    }

    #[test]
    fn canvas_scales_fractional_advances_from_a_single_fitted_em() {
        let mut engine = TextEngine::new();
        let text = "Agjp Agjp Agjp";
        let fitted = engine.canvas_glyph_run("16.65625px sans-serif", text, false);
        let painted = engine.canvas_glyph_run("16.666666px sans-serif", text, true);
        assert_eq!(painted.width, fitted.width);
        assert_eq!(painted.ink, fitted.ink);
        assert_ne!(painted.width.fract(), 0.0);
    }

    #[test]
    fn canvas_uses_the_same_fitted_ink_for_metrics_and_paint() {
        let mut engine = TextEngine::new();
        // The embedded Liberation Sans g descends four fitted CSS pixels
        // at 20px. Rounding its raw design coordinates outward gives five.
        let measured = engine.canvas_glyph_run(FONT, "g", false);
        assert_eq!(measured.ink, [0.0, -11.0, 10.0, 4.0]);
        let drawn = engine.canvas_glyph_run(FONT, "g", true);
        assert_eq!(drawn.ink, measured.ink);
        assert_eq!(drawn.width, measured.width);
        let bounds = drawn.path.unwrap().bounds();
        assert_eq!(bounds.bottom().ceil(), measured.ink[3]);
        assert_eq!(bounds.top().floor(), measured.ink[1]);

        // Reusing glyph IDs across faces or sizes cannot reuse their ink.
        let serif = engine.canvas_glyph_run("20px serif", "g", false);
        assert_eq!(serif.ink[3], 5.0);
        let small = engine.canvas_glyph_run("12.5px sans-serif", "g", false);
        assert_ne!(small.ink, measured.ink);
        assert_eq!(engine.canvas_glyph_run(FONT, "g", false).ink, measured.ink);
    }

    #[test]
    fn canvas_retains_unhinted_outlines_below_one_pixel() {
        let mut engine = TextEngine::new();
        let tiny = engine.canvas_glyph_run("0.25px sans-serif", "g", true);
        assert!(tiny.path.unwrap().bounds().height() < 1.0);
        assert!(tiny.width > 0.0 && tiny.width < 1.0);
    }

    #[test]
    fn canvas_shapes_kerning_pairs_within_words_only() {
        let mut engine = TextEngine::new();
        let mut width = |s: &str| engine.canvas_glyph_run(FONT, s, false).width;
        let separate = width("A") + width("V");
        let gap = width(" ");
        assert!(width("AV") < separate);
        for text in ["A V", "A\tV", "A\nV"] {
            assert!((width(text) - separate - gap).abs() < 0.001);
        }
        assert!((width(" AV ") - width("AV") - 2.0 * gap).abs() < 0.001);
    }

    #[test]
    fn canvas_relative_units_follow_the_parent_face() {
        let mut engine = TextEngine::new();
        let serif = engine.canvas_font_units("20px serif").unwrap();
        let sans = engine.canvas_font_units("20px sans-serif").unwrap();
        assert!(serif.0 < sans.0);
        for (font, ch) in [("20px serif", serif.1), ("20px sans-serif", sans.1)] {
            let zero = engine.canvas_glyph_run(font, "0", false);
            assert!((zero.width - 20.0 * ch).abs() < 0.001);
        }
    }

    #[test]
    fn canvas_uses_shaped_advance_and_keeps_spaces_out_of_ink() {
        let mut engine = TextEngine::new();
        let mut width = |s| engine.canvas_glyph_run(FONT, s, false).width;
        assert!(width("WWWW") > 3.0 * width("iiii"));
        assert!(width("AV") < width("A") + width("V"));
        assert_eq!(width("e\u{301}"), width("é"));
        assert_eq!(width("A\t\r\n\x0cV"), width("A    V"));
        assert!((width("  ") - 2.0 * width(" ")).abs() < 0.001);
        let empty = engine.canvas_glyph_run(FONT, "", true);
        assert_eq!(empty.width, 0.0);
        assert!(empty.ascent > 0.0 && empty.descent > 0.0);
        assert!(empty.path.is_none());
        let plain = engine.canvas_glyph_run(FONT, "Agjp", false);
        let padded = engine.canvas_glyph_run(FONT, " Agjp ", false);
        assert!(padded.width > plain.width);
        assert!((padded.ink[2] - padded.ink[0] - (plain.ink[2] - plain.ink[0])).abs() < 0.01);
        assert!(
            engine
                .canvas_glyph_run("bold 20px sans-serif", "Agjp", false)
                .width
                > plain.width
        );
        let small = engine.canvas_glyph_run("12.5px sans-serif", "Agjp", false);
        assert!((small.width - plain.width * 0.625).abs() < 0.01);
        let tiny = engine.canvas_glyph_run("0.25px sans-serif", "Agjp", false);
        assert!((tiny.width - plain.width / 80.0).abs() < 0.001);
    }

    #[test]
    fn canvas_signed_distances_follow_alignment_and_baseline() {
        let mut engine = TextEngine::new();
        let run = engine.canvas_glyph_run(FONT, "Agjp", false);
        let left = run.metrics(run.anchor(0.0, "alphabetic"));
        let right = run.metrics(run.anchor(1.0, "alphabetic"));
        let top = run.metrics(run.anchor(0.0, "top"));
        let bottom = run.metrics(run.anchor(0.0, "bottom"));
        assert!(left[3] > 0.0 && left[4] > 0.0);
        assert_eq!(left[0], right[0]);
        assert_eq!(left[1] + left[0], right[1]);
        assert_eq!(left[2] - left[0], right[2]);
        assert!(right[2] < 0.0);
        assert_eq!(top[7], 0.0);
        assert_eq!(bottom[8], 0.0);
        assert_eq!(bottom[10] - top[10], 20.0);
        assert_eq!(top[3] + top[4], bottom[3] + bottom[4]);
    }

    #[test]
    fn canvas_outline_masks_scale_clip_and_distinguish_stroke() {
        let mut engine = TextEngine::new();
        let mut draw = |x, scale, fit, stroke| {
            let run = engine.canvas_glyph_run("40px sans-serif", "O", true);
            let matrix = [scale, 0.0, 0.0, 1.0, x, 45.0];
            run.rasterize((0.0, 0.0), matrix, fit, stroke, (100, 60))
                .unwrap()
        };
        let mask = draw(0.0, 1.0, 100.0, 0.0);
        let center = (mask.width * (mask.height / 2) + mask.width / 2) as usize;
        assert_eq!(mask.alpha[center], 0);
        assert!(mask.alpha.contains(&255));
        assert!(mask.alpha.iter().any(|&a| a > 0 && a < 255));
        assert!(draw(0.0, 2.0, 100.0, 0.0).width > mask.width);
        assert!(draw(0.0, 1.0, 10.0, 0.0).width <= 10);
        let clipped = draw(-12.0, 1.0, 100.0, 0.0);
        assert_eq!(clipped.x, 0);
        assert!(clipped.width < mask.width);
        let stroked = draw(0.0, 1.0, 100.0, 2.0);
        assert!(stroked.width > mask.width);
        assert_ne!(stroked.alpha, mask.alpha);
        let blank = engine.canvas_glyph_run(FONT, "  ", true);
        assert!(
            blank
                .rasterize((0.0, 0.0), IDENTITY, 100.0, 0.0, (100, 60))
                .is_none()
        );
    }
}
