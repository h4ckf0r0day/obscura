use cosmic_text::{Font, fontdb};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{
        DrawSettings, Engine, GlyphStyles, HintingInstance, HintingOptions, OutlinePen, SmoothMode,
    },
};
use std::{borrow::Cow, collections::HashMap};
use tiny_skia::{Path, PathBuilder};

/// Per TextEngine, so font IDs never outlive their database. Cache the
/// expensive per-face classification across sizes, but cap retained outlines.
#[derive(Default)]
pub(super) struct Hints {
    faces: Vec<HintFace>,
    bundled_limits: Option<(usize, usize)>,
}

struct HintFace {
    id: fontdb::ID,
    styles: GlyphStyles,
    instance: Option<(f32, HintingInstance)>,
    paths: HashMap<(u32, u16), Path>,
    segments: usize,
}

impl Hints {
    pub(super) const FACES: usize = 4;
    const SEGMENTS: usize = 8192;

    pub(super) fn path(&mut self, font: &Font, size: f32, glyph: u16) -> Option<Cow<'_, Path>> {
        self.path_with_limits(font, size, glyph, Self::SEGMENTS, 256)
    }

    // A new physical face is rare. Rebalance only then, so using several
    // sizes of one face does not reserve space for three unused fonts.
    pub(super) fn set_bundled_faces(&mut self, count: usize) {
        debug_assert!((1..=Self::FACES).contains(&count));
        let (segments, paths) = (16_384 / count, 512 / count);
        self.bundled_limits = Some((segments, paths));
        for face in &mut self.faces {
            if face.segments > segments || face.paths.len() > paths {
                let mut kept = 0;
                let mut used = 0;
                face.paths.retain(|_, path| {
                    if kept == paths || used + path.len() > segments {
                        return false;
                    }
                    kept += 1;
                    used += path.len();
                    true
                });
                face.segments = used;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn bundled_usage(&self) -> (usize, usize) {
        self.faces.iter().fold((0, 0), |(segments, paths), face| {
            (segments + face.segments, paths + face.paths.len())
        })
    }

    pub(super) fn bundled_path(
        &mut self, font: &Font, size: f32, glyph: u16,
    ) -> Option<Cow<'_, Path>> {
        let (segments, paths) = self.bundled_limits?;
        self.path_with_limits(font, size, glyph, segments, paths)
    }

    fn path_with_limits(
        &mut self, font: &Font, size: f32, glyph: u16, segments: usize, paths: usize,
    ) -> Option<Cow<'_, Path>> {
        // Avoid quantizing subpixel text or overflowing fixed-point scalers.
        // Preserve the original path for variable, collection and CFF fonts.
        let face: &cosmic_text::ttf_parser::Face<'_> = font.rustybuzz().as_ref();
        if !(1.0..=4096.0).contains(&size) || face.is_variable() || face.tables().glyf.is_none() {
            return None;
        }
        let key = (size.to_bits(), glyph);
        let entry = if let Some(i) = self.faces.iter().position(|f| f.id == font.id()) {
            self.faces.swap(0, i);
            &mut self.faces[0]
        } else {
            let outlines = FontRef::new(font.data()).ok()?.outline_glyphs();
            let styles = GlyphStyles::new(&outlines);
            if self.faces.len() == Self::FACES {
                self.faces.pop();
            }
            self.faces.insert(
                0,
                HintFace {
                    id: font.id(),
                    styles,
                    instance: None,
                    paths: HashMap::new(),
                    segments: 0,
                },
            );
            &mut self.faces[0]
        };
        if entry.paths.contains_key(&key) {
            return entry.paths.get(&key).map(Cow::Borrowed);
        }
        let outlines = FontRef::new(font.data()).ok()?.outline_glyphs();
        if entry.instance.as_ref().map(|v| v.0) != Some(size) {
            let options = HintingOptions {
                engine: Engine::Auto(Some(entry.styles.clone())),
                target: SmoothMode::Light.into(),
            };
            let hinter =
                HintingInstance::new(&outlines, Size::new(size), LocationRef::default(), options)
                    .ok()?;
            entry.instance = Some((size, hinter));
        }
        let settings = DrawSettings::hinted(&entry.instance.as_ref()?.1, false);
        let mut pen = Pen(PathBuilder::new());
        outlines
            .get(GlyphId::new(u32::from(glyph)))?
            .draw(settings, &mut pen)
            .ok()?;
        let path = pen.0.finish()?;
        if path.len() > segments {
            return Some(Cow::Owned(path));
        }
        if entry.segments + path.len() > segments || entry.paths.len() >= paths {
            entry.paths.clear();
            entry.segments = 0;
        }
        entry.segments += path.len();
        Some(Cow::Borrowed(entry.paths.entry(key).or_insert(path)))
    }
}

/// The hinter emits scaled CSS pixel coordinates. Keep the glyph origin at
/// zero so rounding the control box never rounds the shaped pen position.
struct Pen(PathBuilder);
impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, -y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, -y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, -cy, x, -y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, -b, c, -d, x, -y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

#[cfg(test)]
#[test]
fn canvas_hints_follow_only_the_same_recycled_font_database() {
    use super::{TextEngine, WebFont};
    let mut engine = TextEngine::new();
    let _ = engine.canvas_glyph_run("20px sans-serif", "g", false);
    assert_eq!(engine.canvas_hints.faces.len(), 1);
    let same = TextEngine::new_with_recycled_text(&[], false, Some(engine.into_recycled()));
    assert_eq!(same.canvas_hints.faces[0].paths.len(), 1);

    let face = WebFont {
        data: std::sync::Arc::new(super::SERIF_R.to_vec()),
        family: Some("Added".into()),
        weight: None,
        italic: None,
    };
    let changed = TextEngine::new_with_recycled_text(&[face], false, Some(same.into_recycled()));
    assert!(changed.canvas_hints.faces.is_empty());
}
