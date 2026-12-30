//! Short single-script labels do not require a paragraph, line breaking or
//! fallback search when their one bundled face is known. Shape each word with
//! the same rustybuzz features as the full line, including pair positioning.
use super::super::{FaceMetrics, bundled_font_bytes, canvas_hints::Hints, uses_custom_font_directories};
use super::{Face, GlyphRun, LayoutStyle, PathBuilder, em_ascent, fitted_font_box_metrics, place_outline};
use cosmic_text::{Font, fontdb};
use rustybuzz::{Direction, ShapePlan, UnicodeBuffer};
use std::sync::Arc;

#[derive(Default)]
pub struct BundledCanvas {
    faces: Vec<Selection>,
    styles: Vec<(String, usize, f32)>,
}

struct Selection {
    font: Font,
    plans: [Option<ShapePlan>; 2],
    buffer: UnicodeBuffer,
    hints: Hints,
    words: WordCache,
}

// ASCII letters, digits and spaces contain no NUL, so a zero-padded key is
// unambiguous. Keep the complete positioned glyph sequence, never a summed
// advance or a translated outline. Fractional origins then round identically
// on a cache hit, and drawing and measurement can share an entry.
const WORD_LIMIT: usize = 16;
type Key = [u8; WORD_LIMIT];

#[derive(Default)]
struct Word {
    key: Key,
    count: u8,
    infos: [rustybuzz::GlyphInfo; WORD_LIMIT],
    positions: [rustybuzz::GlyphPosition; WORD_LIMIT],
}

#[derive(Default)]
struct WordCache {
    recent: [Key; 4],
    next_probe: usize,
    next_slot: usize,
    entries: Option<Box<[Word; 4]>>,
}

impl WordCache {
    fn find(&self, key: Key) -> Option<&Word> {
        self.entries.as_ref()?.iter().find(|entry| entry.key == key)
    }

    fn observe(&mut self, key: Key, glyphs: &rustybuzz::GlyphBuffer) {
        let count = glyphs.len();
        if count > WORD_LIMIT {
            return;
        }
        // One-off labels only update the inline history. They neither allocate
        // a glyph cache nor evict frequently reused labels or separators.
        if !self.recent.contains(&key) {
            self.recent[self.next_probe] = key;
            self.next_probe = (self.next_probe + 1) % self.recent.len();
            return;
        }
        let entries = self.entries.get_or_insert_with(Default::default);
        let entry = &mut entries[self.next_slot];
        self.next_slot = (self.next_slot + 1) % 4;
        entry.key = key;
        entry.count = count as u8;
        entry.infos[..count].copy_from_slice(glyphs.glyph_infos());
        entry.positions[..count].copy_from_slice(glyphs.glyph_positions());
    }
}

// Four entries plus admission history per physical face, up to four per canvas
// engine. This includes the box pointer and excludes allocator bookkeeping.
const _: () = assert!(
    std::mem::size_of::<WordCache>() + std::mem::size_of::<[Word; 4]>() <= 2_800
);

impl BundledCanvas {
    /// Use only in the absence of document font sources and custom spacing.
    /// Any missing glyph, unusual spacing or unsupported face goes back to
    /// the document engine before any pixels are written.
    pub fn glyph_run(&mut self, css: &str, text: &str, draw: bool) -> Option<GlyphRun> {
        if text.is_empty() || text.len() > 256 || css.len() > 128
            || !text.bytes().all(|b| b == b' ' || b.is_ascii_alphanumeric())
            || uses_custom_font_directories()
        {
            return None;
        }
        let (index, size) = self.resolve(css)?;
        self.faces[index].shape(text, size, draw)
    }

    // Shaping uses design units for these static fonts. CSS sizes and aliases
    // can reuse the face, plans and words. Fitted outlines remain size-keyed.
    fn resolve(&mut self, css: &str) -> Option<(usize, f32)> {
        if let Some((_, index, size)) = self.styles.iter().find(|(key, _, _)| key == css) {
            return Some((*index, *size));
        }
        let mut style = LayoutStyle::default();
        crate::style::apply_font_shorthand(&mut style, css);
        let family = style.font_family.as_deref()?;
        let size = style.font_size?;
        let weight = crate::style::used_font_weight(&style);
        if !matches!(family, "sans-serif" | "arial" | "helvetica" | "serif" | "monospace" | "system-ui")
            || !matches!(weight, 400 | 700)
            || style.font_style_italic == Some(true)
            || !(1.0..=4096.0).contains(&size)
        {
            return None;
        }
        let data = bundled_font_bytes(Some(family), weight == 700);
        // Each supported face is one immutable embedded slice. Standalone
        // font databases may assign the same fontdb ID to different faces.
        let index = match self.faces.iter().position(|f| std::ptr::eq(f.font.data(), data)) {
            Some(index) => index,
            None if self.faces.len() < Hints::FACES => {
                let index = self.faces.len();
                self.faces.push(Selection::new(data)?);
                for face in &mut self.faces {
                    face.hints.set_bundled_faces(index + 1);
                }
                index
            }
            None => return None,
        };
        let size = (size * 64.0).floor() / 64.0;
        // Evicting a spelling never invalidates the stable face indices.
        if self.styles.len() == 8 {
            self.styles.remove(0);
        }
        self.styles.push((css.to_owned(), index, size));
        Some((index, size))
    }
}

impl Selection {
    fn new(data: &'static [u8]) -> Option<Self> {
        let mut db = fontdb::Database::new();
        let ids = db.load_font_source(fontdb::Source::Binary(Arc::new(data)));
        Some(Self {
            font: Font::new(&db, *ids.first()?)?,
            plans: [None, None],
            buffer: UnicodeBuffer::new(),
            hints: Hints::default(),
            words: WordCache::default(),
        })
    }

    fn shape(&mut self, mut text: &str, size: f32, draw: bool) -> Option<GlyphRun> {
        let face: &Face<'_> = self.font.rustybuzz().as_ref();
        let units = f32::from(face.units_per_em());
        let metrics = FaceMetrics {
            ascent: face.ascender().max(0) as f32,
            descent: -(face.descender().min(0) as f32),
            line_gap: face.line_gap().max(0) as f32,
            units_per_em: units,
        };
        let (ascent, descent) = fitted_font_box_metrics(size, metrics);
        let em_ascent = em_ascent(face, size);
        let mut run = GlyphRun {
            ascent,
            descent,
            em_ascent,
            em_descent: size - em_ascent,
            ..GlyphRun::default()
        };
        let mut pen = 0.0;
        let mut has_ink = false;
        let mut path = PathBuilder::new();
        // Skip the lookup and admission work entirely for a single word.
        let mut multiple = false;
        while !text.is_empty() {
            let len = text.find(' ').unwrap_or(text.len()).max(1);
            let (word, rest) = text.split_at(len);
            text = rest;
            multiple |= !rest.is_empty();
            let key = (multiple && len <= WORD_LIMIT).then(|| {
                let mut key = Key::default();
                key[..len].copy_from_slice(word.as_bytes());
                key
            });
            let mut fresh = None;
            let (infos, positions) = if let Some(hit) = key.and_then(|k| self.words.find(k)) {
                let count = usize::from(hit.count);
                (&hit.infos[..count], &hit.positions[..count])
            } else {
                let mut buffer = std::mem::take(&mut self.buffer);
                buffer.set_direction(Direction::LeftToRight);
                buffer.push_str(word);
                buffer.guess_segment_properties();
                let script = buffer.script();
                let index = match script {
                    rustybuzz::script::LATIN => 0,
                    rustybuzz::script::UNKNOWN => 1,
                    _ => return None,
                };
                let plan = self.plans[index].get_or_insert_with(|| {
                    ShapePlan::new(self.font.rustybuzz(), buffer.direction(), Some(script), None, &[])
                });
                let glyphs = fresh.insert(rustybuzz::shape_with_plan(
                    self.font.rustybuzz(), plan, buffer,
                ));
                (glyphs.glyph_infos(), glyphs.glyph_positions())
            };
            // The layout engine accumulates word widths and the glyph pen
            // separately. Match their rounding at fractional font sizes.
            let mut width = 0.0;
            for (info, pos) in infos.iter().zip(positions) {
                if info.glyph_id == 0 || pos.y_advance != 0 {
                    return None;
                }
                let advance = size * (pos.x_advance as f32 / units);
                let x = pen + size * (pos.x_offset as f32 / units);
                // Match layout's baseline minus offset, including the sign
                // of zero exposed by all-space actualBoundingBoxAscent.
                let y = 0.0 - size * (pos.y_offset as f32 / units);
                width += advance;
                pen += advance;
                if word == " " {
                    if !has_ink {
                        run.ink = [x, y, x, y];
                    }
                    continue;
                }
                let outline = self.hints.bundled_path(&self.font, size, info.glyph_id as u16)?;
                let bounds = place_outline(&mut path, outline, x, y, draw)?;
                run.include(bounds, &mut has_ink);
            }
            run.width += width;
            if let Some(glyphs) = fresh {
                if let Some(key) = key {
                    self.words.observe(key, &glyphs);
                }
                self.buffer = glyphs.clear();
            }
        }
        run.width = run.width.max(pen);
        run.path = path.finish();
        Some(run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inline::TextEngine;

    #[test]
    fn canvas_cached_words_match_fresh_positions_and_paths() {
        let mut direct = BundledCanvas::default();
        let mut full = TextEngine::new();
        for css in ["16.666px serif", "bold 19px sans-serif"] {
            for i in 0..12 {
                let label = format!("{i}  AV  To AV  {i}");
                let expected = full.canvas_glyph_run(css, &label, true);
                for draw in [false, true] {
                    let result = direct.glyph_run(css, &label, draw).unwrap();
                    let anchor = expected.anchor(0.5, "middle");
                    assert_eq!(result.metrics(anchor), expected.metrics(anchor));
                    if draw {
                        assert!(result.path == expected.path);
                    } else {
                        assert!(result.path.is_none());
                    }
                }
                if i == 0 {
                    let mut key = Key::default();
                    key[..2].copy_from_slice(b"AV");
                    assert!(direct.faces.last().unwrap().words.find(key).is_some());
                }
            }
        }
    }

    #[test]
    fn bundled_sizes_share_the_outline_budget_until_another_face_is_used() {
        let mut canvas = BundledCanvas::default();
        let text = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        for size in [15, 17, 19] {
            canvas.glyph_run(&format!("{size}px Arial"), text, true).unwrap();
        }
        let usage = canvas.faces[0].hints.bundled_usage();
        assert_eq!(usage.1, 3 * text.len());
        for style in ["bold 17px Arial", "16px serif", "19px monospace"] {
            canvas.glyph_run(style, text, true).unwrap();
            let count = canvas.faces.len();
            for face in &canvas.faces {
                let (segments, paths) = face.hints.bundled_usage();
                assert!(segments <= 16_384 / count && paths <= 512 / count);
            }
        }
        assert_eq!(canvas.faces.len(), Hints::FACES);
    }

    #[test]
    fn canvas_sizes_and_aliases_share_faces_but_keep_fitted_ink() {
        let mut direct = BundledCanvas::default();
        let mut full = TextEngine::new();
        for round in 0..3 {
            for css in [
                "16px Arial", "18px serif", "19px system-ui", "19px Arial",
                "bold 14px monospace", "21.666px Helvetica", "16px sans-serif",
            ] {
                let text = format!("To AV {round}");
                let expected = full.canvas_glyph_run(css, &text, true);
                for draw in [false, true] {
                    let run = direct.glyph_run(css, &text, draw).unwrap();
                    let origin = (0.0, 0.0);
                    assert_eq!(
                        run.metrics(origin).map(f32::to_bits),
                        expected.metrics(origin).map(f32::to_bits),
                        "{css}"
                    );
                    if draw {
                        assert!(run.path == expected.path, "{css}");
                    }
                }
            }
        }
        assert_eq!(direct.faces.len(), 4);
        for i in 12..48 {
            let css = format!("{i}px Arial");
            assert!(direct.glyph_run(&css, "AV", false).is_some());
        }
        assert_eq!(direct.styles.len(), 8);
        assert_eq!(direct.faces.len(), 4);
        assert!(direct.glyph_run("bold 16px Arial", "AV", false).is_none());
        assert!(direct.glyph_run("18px serif", "AV", false).is_some());
    }

    #[test]
    fn canvas_word_cache_skips_one_off_and_oversized_input() {
        let css = "20px sans-serif";
        let mut direct = BundledCanvas::default();
        for word in ["A", "A", "one", "two", "left right"] {
            assert!(direct.glyph_run(css, word, false).is_some());
        }
        assert!(direct.faces[0].words.entries.is_none());
        let long = "W".repeat(127);
        let label = format!("{long} {long}");
        let mut full = TextEngine::new();
        let expected = full.canvas_glyph_run(css, &label, false);
        for _ in 0..3 {
            let result = direct.glyph_run(css, &label, false).unwrap();
            assert_eq!(result.metrics((0.0, 0.0)), expected.metrics((0.0, 0.0)));
        }
        let entries = direct.faces[0].words.entries.as_ref().unwrap();
        assert_eq!(entries.iter().filter(|word| word.count > 0).count(), 1);
        assert!(direct.glyph_run(css, &"W".repeat(257), false).is_none());
    }
}
