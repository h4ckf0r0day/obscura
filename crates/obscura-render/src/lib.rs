//! obscura-render: the optional scoped render layer for Obscura.
//!
//! Obscura's default build has no layout or paint engine, which is the source
//! of its speed and low memory. This crate adds a render layer behind a feature
//! flag: real CSS box geometry (so getBoundingClientRect, elementFromPoint, and
//! IntersectionObserver return true values) and, with the paint feature,
//! rasterized PNG screenshots.
//!
//! Phase 1 (this file): the layout core. A `LayoutNode` tree plus a viewport is
//! laid out with taffy and the resulting border-box geometry is returned per
//! node. Later phases build the `LayoutNode` tree from the live DOM + computed
//! styles, feed geometry back to JS, and add text + paint.

use taffy::prelude::*;

pub mod css;
pub use css::{CssMediaType, Stylesheet, StylesheetCache};

pub mod style;
pub use style::compute_style;

pub mod border;
pub use border::{
    BorderModel, BorderRadii, BorderStyle, CornerRadius, OutlineModel, RadiusValue,
    ResolvedBorderRadii, Sides,
};

mod collapsed;
#[cfg(feature = "paint")]
mod table_layers;
pub mod dom;
pub use dom::{
    layout_dom, layout_dom_with_images, layout_dom_with_resources, AttributeStyleMutation,
    DomLayout, RetainedStyleMutation, StickyLayout, TreeStyleMutation,
};

/// Whether an image MIME type names a format supported by the renderer build.
///
/// Compare the MIME essence case-insensitively and ignore parameters. HTML
/// allows a `<source type>` value to include parameters, and HTTP MIME types
/// are ASCII case-insensitive. Keep this list aligned with the `image` crate
/// features in `Cargo.toml` plus the SVG path in `paint.rs`.
pub(crate) fn source_type_supported(value: &str) -> bool {
    let essence = value
        .split_once(';')
        .map_or(value, |(essence, _)| essence)
        .trim();
    [
        "image/apng",
        "image/bmp",
        "image/gif",
        "image/jpeg",
        "image/jpg",
        "image/png",
        "image/svg+xml",
        "image/vnd.microsoft.icon",
        "image/webp",
        "image/x-icon",
    ]
    .iter()
    .any(|supported| essence.eq_ignore_ascii_case(supported))
}

#[cfg(test)]
mod image_capability_tests {
    use super::source_type_supported;

    #[test]
    fn image_mime_filter_uses_case_insensitive_essence_and_parameters() {
        for supported in [
            "image/apng",
            "image/bmp",
            "image/gif",
            "image/jpeg",
            "image/jpg",
            "image/png",
            "image/svg+xml",
            "image/vnd.microsoft.icon",
            "image/webp",
            "image/x-icon",
            " IMAGE/WEBP ; codecs=lossless ",
            "Image/Svg+Xml;charset=utf-8",
        ] {
            assert!(source_type_supported(supported), "{supported}");
        }
        for unsupported in [
            "",
            "image/avif",
            "image/jxl",
            "image/png,image/webp",
            "text/html",
            ";image/png",
        ] {
            assert!(!source_type_supported(unsupported), "{unsupported}");
        }
    }
}

#[cfg(feature = "paint")]
mod paint;
#[cfg(feature = "paint")]
mod table_viewport;
#[cfg(feature = "paint")]
mod block_viewport;
#[cfg(feature = "paint")]
pub use table_viewport::{
    try_paint_table_viewport, try_table_document_size, try_table_geometry, TableGeometry,
};
#[cfg(feature = "paint")]
pub use tiny_skia::Pixmap;
#[cfg(feature = "paint")]
pub use paint::{
    FontFaceCandidate, has_document_font_sources, selected_font_face_groups,
    image_intrinsic_dimensions, image_rgba8, paint_dom, paint_dom_scrolled,
    paint_dom_scrolled_at_animation_time,
    paint_dom_scrolled_at_animation_time_with_surface_color_and_resources,
    paint_dom_scrolled_at_animation_time_with_surface_color, paint_prepared,
    paint_prepared_region_with_scroll, paint_prepared_region_with_scroll_and_surface_color,
    paint_prepared_region_with_scroll_and_surface_color_and_canvas_surfaces,
    paint_prepared_with_scroll, paint_prepared_with_scroll_and_surface_color,
    paint_prepared_with_scroll_and_surface_color_and_canvas_surfaces,
    pixmap_into_png, pixmap_into_rgba,
    prepare_dom,
    prepare_dom_at_animation_time,
    prepare_dom_with_dynamic_fonts, prepare_dom_with_dynamic_fonts_at_animation_time,
    prepare_dom_with_dynamic_fonts_and_stylesheet_cache,
    prepare_dom_with_dynamic_fonts_and_stylesheet_cache_at_animation_time,
    prepare_dom_with_dynamic_fonts_and_stylesheet_cache_for_media_with_animation_state,
    prepare_dom_with_dynamic_fonts_and_stylesheet_cache_with_animation_state,
    screenshot_png, screenshot_png_scrolled, screenshot_png_scrolled_at_animation_time,
    screenshot_png_scrolled_at_animation_time_with_surface_color_and_resources,
    screenshot_png_scrolled_at_animation_time_with_surface_color,
    prepare_dom_with_retained_attribute_styles, prepare_dom_with_retained_styles,
    prepare_dom_with_retained_styles_at_animation_time,
    prepare_dom_with_retained_styles_with_animation_state,
    screenshot_prepared,
    screenshot_prepared_region_with_scroll,
    screenshot_prepared_region_with_scroll_and_surface_color,
    screenshot_prepared_region_with_scroll_and_surface_color_and_canvas_surfaces,
    screenshot_prepared_region_with_scroll_and_backgrounds,
    screenshot_prepared_region_with_scroll_and_backgrounds_and_canvas_surfaces,
    screenshot_prepared_with_scroll,
    screenshot_prepared_with_scroll_and_surface_color,
    screenshot_prepared_with_scroll_and_surface_color_and_canvas_surfaces,
    validate_capture_region, CaptureError, CaptureRegion, DynamicFontFace, ElementScrollMetrics, ExplicitFontSource,
    CanvasSurface, CanvasSurfaceSource, ImageRequestProfile, PreparedRender, RenderResourceCache, RenderResourceLoader,
    ResolvedScrollState, SelectedImage,
    MAX_CAPTURE_DIMENSION, MAX_CAPTURE_PIXELS,
};

// Real inline text layout (cosmic-text) lives behind the paint feature; the
// layout-only build keeps the lighter word-split geometry. The stub lets
// `dom.rs` name `inline::TextEngine` and call `try_build` unconditionally.
#[cfg(feature = "paint")]
pub mod inline;
#[cfg(feature = "paint")]
pub use inline::configure_font_directories;

#[cfg(not(feature = "paint"))]
pub mod inline {
    use obscura_dom::tree::{DomTree, NodeId};
    use std::collections::HashMap;

    #[derive(Clone)]
    pub(crate) struct WebFont {
        pub data: std::sync::Arc<Vec<u8>>,
        pub family: Option<String>,
        pub weight: Option<(u16, u16)>,
        pub italic: Option<bool>,
    }

    #[derive(Default)]
    pub struct TextEngine {
        controls: Vec<(taffy::Size<f32>, bool)>,
    }

    pub(crate) fn text_may_need_emoji_font(_text: &str) -> bool {
        false
    }

    impl TextEngine {
        pub fn new() -> Self {
            Self::default()
        }

        pub(crate) fn new_with_web_fonts(_fonts: &[WebFont]) -> Self {
            Self::default()
        }

        pub(crate) fn new_with_web_fonts_and_emoji(_fonts: &[WebFont], _load_emoji: bool) -> Self {
            Self::default()
        }

        pub(crate) fn register_independent_axes(
            &mut self, width: f32, height: f32, style: &crate::LayoutStyle,
        ) -> usize {
            let index = self.controls.len();
            let zero_min_content = matches!(style.width, crate::Dimension::Percent(_))
                || matches!(style.max_width, crate::Dimension::Percent(_))
                || [0, 4].into_iter().any(|index| style.size_expression(index)
                    .is_some_and(|expression| expression.contains('%')));
            self.controls.push((taffy::Size { width, height }, zero_min_content));
            (1usize << (usize::BITS - 1)) | index
        }

        pub fn measure_taffy(
            &mut self, index: usize, known: taffy::Size<Option<f32>>,
            available: taffy::Size<taffy::AvailableSpace>,
        ) -> taffy::Size<f32> {
            let bit = 1usize << (usize::BITS - 1);
            if index & bit == 0 { return taffy::Size::ZERO; }
            let (intrinsic, zero_min_content) = self.controls[index & !bit];
            taffy::Size {
                width: known.width.unwrap_or_else(|| {
                    if zero_min_content && matches!(available.width, taffy::AvailableSpace::MinContent) {
                        0.0
                    } else { intrinsic.width }
                }),
                height: known.height.unwrap_or(intrinsic.height),
            }
        }

        pub fn register_replaced(
            &mut self,
            _width: f32,
            _height: f32,
            _style: &crate::LayoutStyle,
        ) -> usize {
            0
        }

        pub(crate) fn register_replaced_intrinsic(
            &mut self,
            _intrinsic: crate::ReplacedIntrinsic,
            _style: &crate::LayoutStyle,
        ) -> usize {
            0
        }
        /// Layout-only builds have no shaper, so no container is ever treated
        /// as a cosmic-text inline formatting context: the word-split path
        /// handles text geometry for `getBoundingClientRect`.
        pub fn try_build(
            &mut self,
            _tree: &DomTree,
            _id: NodeId,
            _styles: &HashMap<NodeId, crate::LayoutStyle>,
        ) -> Option<usize> {
            None
        }
        /// See `try_build`: inline runs likewise fall back to word-split
        /// geometry in layout-only builds.
        pub fn try_build_run(
            &mut self,
            _tree: &DomTree,
            _parent: NodeId,
            _run: &[NodeId],
            _styles: &HashMap<NodeId, crate::LayoutStyle>,
        ) -> Option<usize> {
            None
        }

        /// Layout-only builds do not load page fonts. Preserve the same
        /// line-vs-fragment contract with deterministic bundled metrics.
        pub(crate) fn inline_font_box_height(&self, style: &crate::LayoutStyle) -> f32 {
            style.font_size.unwrap_or(16.0)
        }

        pub(crate) fn selected_line_height(&self, style: &crate::LayoutStyle) -> f32 {
            match style.line_height.unwrap_or(crate::LineHeight::Normal) {
                crate::LineHeight::Normal => style.font_size.unwrap_or(16.0) * 1.2,
                crate::LineHeight::Ratio(value) => style.font_size.unwrap_or(16.0) * value,
                crate::LineHeight::Px(value) => value,
                crate::LineHeight::Relative(crate::Dimension::Percent(value)) => {
                    style.font_size.unwrap_or(16.0) * value
                }
                crate::LineHeight::Relative(crate::Dimension::Px(value)) => value,
                crate::LineHeight::Relative(_) => style.font_size.unwrap_or(16.0),
            }
        }

        pub(crate) fn push_generated_text(
            &mut self,
            _text: &str,
            _style: &crate::LayoutStyle,
        ) -> Option<usize> {
            None
        }

        pub(crate) fn measure_word(&mut self, _idx: usize) -> (f32, f32) {
            (0.0, 0.0)
        }
    }

    pub(crate) fn control_line_height(style: &crate::LayoutStyle) -> f32 {
        (style.font_size.unwrap_or(13.333_333) * 1.125).round()
    }

    pub(crate) fn textarea_columns_width(style: &crate::LayoutStyle, columns: f32) -> f32 {
        let font_size = style.font_size.unwrap_or(13.333_333).max(1.0);
        (columns * font_size * 0.6).round() + 1.0
    }

    pub(crate) fn text_input_width(style: &crate::LayoutStyle, columns: f32) -> f32 {
        let font_size = style.font_size.unwrap_or(13.333_333).max(1.0);
        (font_size * (columns * 0.6 + 1.25)).round()
    }

    pub(crate) fn used_line_height(style: &crate::LayoutStyle) -> f32 {
        TextEngine::new().selected_line_height(style)
    }

    pub(crate) fn is_replaced(local: &str) -> bool {
        matches!(
            local,
            "img"
                | "svg"
                | "canvas"
                | "video"
                | "audio"
                | "iframe"
                | "embed"
                | "object"
                | "input"
                | "textarea"
                | "select"
                | "button"
                | "progress"
                | "meter"
        )
    }

    pub(crate) fn has_replaced_sizing(local: &str) -> bool {
        matches!(
            local,
            "img"
                | "canvas"
                | "video"
                | "audio"
                | "iframe"
                | "embed"
                | "object"
                | "progress"
                | "meter"
        )
    }

    pub(crate) fn default_replaced_intrinsic_size(
        local: &str,
        has_controls: bool,
        has_resource: bool,
    ) -> Option<(f32, f32)> {
        match local {
            "canvas" | "video" | "iframe" | "object" => Some((300.0, 150.0)),
            "embed" if has_resource => Some((300.0, 150.0)),
            "audio" if has_controls => Some((300.0, 54.0)),
            _ => None,
        }
    }

    pub(crate) fn constrained_auto_replaced_size(
        width: f32,
        height: f32,
        style: &crate::LayoutStyle,
    ) -> taffy::Size<f32> {
        let px = |dimension| match dimension {
            crate::Dimension::Px(value) => Some(value.max(0.0)),
            _ => None,
        };
        let ratio = style
            .aspect_ratio
            .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
            .unwrap_or_else(|| {
                if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
                    width / height
                } else {
                    2.0
                }
            });
        let preferred_width = px(style.width);
        let preferred_height = px(style.height);
        let min_width = px(style.min_width).unwrap_or(0.0);
        let min_height = px(style.min_height).unwrap_or(0.0);
        let max_width = px(style.max_width)
            .unwrap_or(f32::INFINITY)
            .max(min_width);
        let max_height = px(style.max_height)
            .unwrap_or(f32::INFINITY)
            .max(min_height);

        let (width, height) = match (preferred_width, preferred_height) {
            (Some(width), Some(height)) => (
                width.min(max_width).max(min_width),
                height.min(max_height).max(min_height),
            ),
            (Some(width), None) => {
                let width = width.min(max_width).max(min_width);
                (width, (width / ratio).min(max_height).max(min_height))
            }
            (None, Some(height)) => {
                let height = height.min(max_height).max(min_height);
                ((height * ratio).min(max_width).max(min_width), height)
            }
            (None, None) => {
                let height_at_max_width = (max_width / ratio).max(min_height);
                let height_at_min_width = (min_width / ratio).min(max_height);
                let width_at_max_height = (max_height * ratio).max(min_width);
                let width_at_min_height = (min_height * ratio).min(max_width);
                if width > max_width {
                    if height > max_height {
                        if max_width * height <= max_height * width {
                            (max_width, height_at_max_width)
                        } else {
                            (width_at_max_height, max_height)
                        }
                    } else {
                        (max_width, height_at_max_width)
                    }
                } else if width < min_width {
                    if height < min_height {
                        if min_width * height <= min_height * width {
                            (width_at_min_height, min_height)
                        } else {
                            (min_width, height_at_min_width)
                        }
                    } else {
                        (min_width, height_at_min_width)
                    }
                } else if height > max_height {
                    (width_at_max_height, max_height)
                } else if height < min_height {
                    (width_at_min_height, min_height)
                } else {
                    (width, height)
                }
            }
        };

        taffy::Size { width, height }
    }
}

/// An axis-aligned rectangle in CSS pixels, relative to the containing block.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One two-dimensional affine transform in CSS pixel coordinates.
///
/// The six components use the CSS `matrix(a,b,c,d,e,f)` convention:
/// `x' = a*x + c*y + e`, `y' = b*x + d*y + f`. Keeping this renderer-owned
/// type independent of the raster backend lets layout geometry, scrolling
/// overflow, CSSOM, and paint consume exactly the same resolved transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine2 {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for Affine2 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine2 {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    /// Compose `self(other(point))`.
    pub fn then(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    pub fn translate(x: f32, y: f32) -> Self {
        Self {
            e: x,
            f: y,
            ..Self::IDENTITY
        }
    }

    pub fn scale(x: f32, y: f32) -> Self {
        Self {
            a: x,
            d: y,
            ..Self::IDENTITY
        }
    }

    pub fn rotate(degrees: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            e: 0.0,
            f: 0.0,
        }
    }

    pub fn skew(x_degrees: f32, y_degrees: f32) -> Self {
        Self {
            a: 1.0,
            b: y_degrees.to_radians().tan(),
            c: x_degrees.to_radians().tan(),
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    pub fn around(self, origin: (f32, f32)) -> Self {
        Self::translate(origin.0, origin.1)
            .then(self)
            .then(Self::translate(-origin.0, -origin.1))
    }

    pub fn map_point(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub fn map_rect(self, rect: Rect) -> Rect {
        let points = [
            self.map_point(rect.x, rect.y),
            self.map_point(rect.x + rect.width, rect.y),
            self.map_point(rect.x, rect.y + rect.height),
            self.map_point(rect.x + rect.width, rect.y + rect.height),
        ];
        let left = points
            .iter()
            .map(|point| point.0)
            .fold(f32::INFINITY, f32::min);
        let top = points
            .iter()
            .map(|point| point.1)
            .fold(f32::INFINITY, f32::min);
        let right = points
            .iter()
            .map(|point| point.0)
            .fold(f32::NEG_INFINITY, f32::max);
        let bottom = points
            .iter()
            .map(|point| point.1)
            .fold(f32::NEG_INFINITY, f32::max);
        Rect {
            x: left,
            y: top,
            width: (right - left).max(0.0),
            height: (bottom - top).max(0.0),
        }
    }

    pub fn inverse(self) -> Option<Self> {
        let determinant = self.a * self.d - self.b * self.c;
        if !determinant.is_finite() || determinant.abs() < 1.0e-8 {
            return None;
        }
        let inverse = 1.0 / determinant;
        Some(Self {
            a: self.d * inverse,
            b: -self.b * inverse,
            c: -self.c * inverse,
            d: self.a * inverse,
            e: (self.c * self.f - self.d * self.e) * inverse,
            f: (self.b * self.e - self.a * self.f) * inverse,
        })
    }

    pub fn is_identity(self) -> bool {
        (self.a - 1.0).abs() < f32::EPSILON
            && self.b.abs() < f32::EPSILON
            && self.c.abs() < f32::EPSILON
            && (self.d - 1.0).abs() < f32::EPSILON
            && self.e.abs() < f32::EPSILON
            && self.f.abs() < f32::EPSILON
    }

    pub fn is_translation(self) -> bool {
        (self.a - 1.0).abs() < f32::EPSILON
            && self.b.abs() < f32::EPSILON
            && self.c.abs() < f32::EPSILON
            && (self.d - 1.0).abs() < f32::EPSILON
    }
}

#[derive(Clone, Debug)]
pub struct TransformLength {
    pub value: Dimension,
    pub expression: Option<String>,
}

impl TransformLength {
    pub fn px(value: f32) -> Self {
        Self {
            value: Dimension::Px(value),
            expression: None,
        }
    }
}

/// One authored operation in a `transform` function list. Source order is
/// significant and is intentionally retained until the final reference box
/// resolves percentage translations.
#[derive(Clone, Debug)]
pub enum TransformOp {
    Translate(TransformLength, TransformLength),
    Scale(f32, f32),
    Rotate(f32),
    Skew(f32, f32),
    Matrix(Affine2),
}

impl Rect {
    /// The overlap of two rects, or `None` if they do not intersect (or the
    /// overlap is degenerate). Used to accumulate an ancestor clip chain for
    /// `overflow: hidden`.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width).min(other.x + other.width);
        let y1 = (self.y + self.height).min(other.y + other.height);
        if x1 > x0 && y1 > y0 {
            Some(Rect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            })
        } else {
            None
        }
    }

    /// The smallest rect covering both. Used to derive a table row/section box
    /// from its cells, since `<tr>`/`<tbody>` are not laid out as taffy boxes.
    pub fn union(&self, other: &Rect) -> Rect {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (self.x + self.width).max(other.x + other.width);
        let y1 = (self.y + self.height).max(other.y + other.height);
        Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }
}

/// Snap a CSS scrolling value to the raster device-pixel grid.
///
/// Captures currently use one device pixel per CSS pixel, but keeping the
/// scale explicit makes the same rule usable when page-level device scale is
/// introduced. CSSOM integer extents and effective offsets must share this
/// quantization or a fractional range can move geometry without moving a
/// screenshot pixel.
#[doc(hidden)]
pub fn quantize_scroll_value(value: f32, device_scale_factor: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let scale = if device_scale_factor.is_finite() && device_scale_factor > 0.0 {
        device_scale_factor
    } else {
        1.0
    };
    (value * scale).round() / scale
}

pub(crate) fn quantized_scroll_range(content: f32, client: f32, device_scale_factor: f32) -> f32 {
    (quantize_scroll_value(content, device_scale_factor)
        - quantize_scroll_value(client, device_scale_factor))
    .max(0.0)
}

/// Per-edge box values (margin / padding / border) in CSS pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// The display modes obscura-render cares about for phase 1. Inline text layout
/// arrives with the text/paint phase and is folded in then.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Display {
    #[default]
    Block,
    Flex,
    Grid,
    Inline,
    #[allow(dead_code)]
    None,
}

/// Computed `container-type` value. Stage A carries it through the cascade;
/// the layout convergence stage will use it for query eligibility.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ContainerType {
    #[default]
    Normal,
    InlineSize,
    Size,
}

/// The intrinsic measurement requested by a non-fitting preferred width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntrinsicWidth {
    MinContent,
    MaxContent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Dimension {
    #[default]
    Auto,
    Px(f32),
    /// 0.0-1.0 fraction of the containing block.
    Percent(f32),
    /// Font-relative and viewport-relative units, kept unresolved at parse
    /// time (the element font-size and viewport are not known then) and
    /// resolved to `Px` during `dom::layout_dom`'s top-down pass via
    /// [`Dimension::resolve`]. Resolving font/viewport units against a
    /// hardcoded 16px at
    /// parse time (the old behavior) silently corrupted every relative length.
    Em(f32),
    Ex(f32),
    Rem(f32),
    Vw(f32),
    Vh(f32),
    Vmin(f32),
    Vmax(f32),
}

impl Dimension {
    /// Resolve font/viewport-relative units to `Px`. `em_px` is the element's
    /// own font-size, `rem_px` the root's, and `vw`/`vh` are one hundredth of
    /// the viewport width/height. `Px`, `Percent`, and `Auto` pass through
    /// (`Percent` stays for taffy to resolve against the containing block).
    pub fn resolve(self, em_px: f32, rem_px: f32, vw: f32, vh: f32) -> Dimension {
        match self {
            Dimension::Em(v) => Dimension::Px(v * em_px),
            // Liberation Sans is the deterministic generic sans face used by
            // the renderer. This is its x-height as a fraction of the em,
            // matching Chromium's generic sans face on the capture host.
            Dimension::Ex(v) => Dimension::Px(v * em_px * 0.528_320_3),
            Dimension::Rem(v) => Dimension::Px(v * rem_px),
            Dimension::Vw(v) => Dimension::Px(v * vw),
            Dimension::Vh(v) => Dimension::Px(v * vh),
            Dimension::Vmin(v) => Dimension::Px(v * vw.min(vh)),
            Dimension::Vmax(v) => Dimension::Px(v * vw.max(vh)),
            other => other,
        }
    }
}

/// Computed CSS `font-optical-sizing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontOpticalSizing {
    /// Let a variable font's `opsz` axis follow the computed font size.
    #[default]
    Auto,
    /// Leave the font's optical-size axis at its normal/default setting.
    None,
}

/// One canonical CSS `font-variation-settings` axis assignment.
///
/// The CSS parser guarantees a printable four-byte ASCII tag and a finite
/// value. Settings are stored in tag order with duplicate tags collapsed so
/// shaping and rasterization can consume one deterministic axis tuple.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontVariationSetting {
    pub tag: [u8; 4],
    pub value: f32,
}

/// One axis of a CSS `background-position`.
///
/// CSS positions combine an absolute offset with a percentage of the space
/// left after sizing the background image. Keeping both terms is necessary
/// for sprite sheets: `-24px` is an offset from the start edge, while
/// `right 10px` is equivalent to `100% - 10px`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BackgroundPositionAxis {
    length: f32,
    percentage: f32,
}

impl BackgroundPositionAxis {
    pub const fn pixels(length: f32) -> Self {
        Self {
            length,
            percentage: 0.0,
        }
    }

    pub const fn percentage(percentage: f32) -> Self {
        Self {
            length: 0.0,
            percentage,
        }
    }

    pub const fn length_percentage(length: f32, percentage: f32) -> Self {
        Self { length, percentage }
    }

    pub const fn from_end_offset(offset: Self) -> Self {
        Self {
            length: -offset.length,
            percentage: 1.0 - offset.percentage,
        }
    }

    pub fn resolve(self, leftover_space: f32) -> f32 {
        self.length + self.percentage * leftover_space
    }

    pub(crate) fn interpolate(self, other: Self, position: f32) -> Self {
        Self {
            length: self.length + (other.length - self.length) * position,
            percentage: self.percentage + (other.percentage - self.percentage) * position,
        }
    }
}

/// The two axes of CSS `background-position`.
///
/// The derived default is the CSS initial value `0% 0%`. A one-value
/// longhand such as `background-position: 0` is parsed as `0 center`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BackgroundPosition {
    pub x: BackgroundPositionAxis,
    pub y: BackgroundPositionAxis,
}

/// How a repeating axis fits the background positioning area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BackgroundTileFit {
    #[default]
    Natural,
    Space,
    Round,
}

/// Box used to establish a background layer's positioning area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BackgroundOrigin {
    BorderBox,
    #[default]
    PaddingBox,
    ContentBox,
}

/// Box (or glyph shape) that limits background painting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BackgroundClip {
    #[default]
    BorderBox,
    PaddingBox,
    ContentBox,
    Text,
}

impl BackgroundPosition {
    pub const fn new(x: BackgroundPositionAxis, y: BackgroundPositionAxis) -> Self {
        Self { x, y }
    }

    pub(crate) fn interpolate(self, other: Self, position: f32) -> Self {
        Self {
            x: self.x.interpolate(other.x, position),
            y: self.y.interpolate(other.y, position),
        }
    }
}

/// Fill rule for a CSS `clip-path: polygon(...)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClipPathFillRule {
    #[default]
    Nonzero,
    Evenodd,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ClipRadius {
    ClosestSide,
    FarthestSide,
    Length(Dimension),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BasicClipShape {
    Inset {
        offsets: Sides<Dimension>,
        radii: BorderRadii,
    },
    Oval {
        center: (Dimension, Dimension),
        rx: ClipRadius,
        /// A circle has one radius, measured against the normalized diagonal.
        ry: Option<ClipRadius>,
    },
}

/// A CSS polygon clip.
///
/// Coordinates retain their CSS length/percentage unit until paint, where
/// percentages resolve independently against the border box width and height.
/// This mirrors the reference-box resolution used by browser engines and
/// avoids baking responsive polygon geometry into computed style.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipPathPolygon {
    pub fill_rule: ClipPathFillRule,
    pub points: Vec<(Dimension, Dimension)>,
}

/// One CSS gradient from the ordered `background-image` layer list.
///
/// CSS paints the first authored layer closest to the user, so paint walks
/// this vector in reverse over the background color. Keeping the authored
/// order is essential when a hero combines a linear fade with several
/// partially transparent radial highlights.
#[derive(Debug, Clone, PartialEq)]
pub enum BackgroundGradientLayer {
    Linear {
        angle: f32,
        stops: Vec<([u8; 4], Option<f32>)>,
        /// Authored stop positions, retained until paint so absolute lengths
        /// can resolve against the final gradient-line length.
        stop_positions: Vec<Option<String>>,
        /// `repeating-linear-gradient()` repeats the interval from its first
        /// resolved stop through its last, independently of background tiling.
        repeating: bool,
    },
    Radial {
        center: (f32, f32),
        stops: Vec<([u8; 4], Option<f32>)>,
    },
    Conic {
        angle: f32,
        center: (f32, f32),
        stops: Vec<([u8; 4], Option<f32>)>,
    },
}

/// Geometry that depends on the final background tile, in layer order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GradientGeometry {
    LinearCorner,
    Radial(RadialGradientGeometry, Vec<Option<String>>),
}

impl GradientGeometry {
    fn radial(&self) -> Option<RadialGradientGeometry> {
        match self {
            Self::Radial(geometry, _) => Some(*geometry),
            Self::LinearCorner => None,
        }
    }
}

/// Parsed ending-shape geometry for one CSS radial gradient.
///
/// This is kept alongside `BackgroundGradientLayer` rather than adding fields
/// to its public `Radial` variant, preserving the existing construction API for
/// embedders while allowing authored circle/ellipse sizing to survive to paint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RadialGradientGeometry {
    pub shape: RadialGradientShape,
    pub size: RadialGradientSize,
}

impl Default for RadialGradientGeometry {
    fn default() -> Self {
        Self {
            shape: RadialGradientShape::Ellipse,
            size: RadialGradientSize::FarthestCorner,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RadialGradientShape {
    Circle,
    Ellipse,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RadialGradientSize {
    ClosestSide,
    ClosestCorner,
    FarthestSide,
    FarthestCorner,
    /// Horizontal and vertical radii. Percentages resolve against the
    /// corresponding axis of the gradient box, per CSS Images.
    Explicit(Dimension, Dimension),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableRowDisplay {
    Row,
    Group,
    Header,
    Footer,
}

/// One computed CSS counter operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterDirective {
    pub name: String,
    pub value: i32,
}

/// Counter styles supported in generated text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GeneratedCounterStyle {
    #[default]
    Decimal,
    DecimalLeadingZero,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

/// One item in a computed `content` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeneratedContentItem {
    Text(String),
    Counter {
        name: String,
        style: GeneratedCounterStyle,
    },
    Counters {
        name: String,
        separator: String,
        style: GeneratedCounterStyle,
    },
}

/// Sparse retained provenance for direct transform-only WAAPI sampling.
/// Kept behind one pointer so ordinary, non-animated elements do not pay for
/// another `Vec` in every `LayoutStyle`.
#[derive(Debug, Clone)]
pub(crate) struct WaapiSampleState {
    pub underlying_transform_ops: Vec<TransformOp>,
    pub underlying_opacity: Option<f32>,
    pub transform_fast_path: bool,
    pub opacity_fast_path: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) enum ContainedSize {
    #[default]
    None,
    Inherit,
    Fallback { length: Dimension, auto: bool },
}

/// Deferred CSS math expressions (`calc()`/`min()`/`max()`/`clamp()`) stored
/// behind one pointer on [`LayoutStyle`] so elements without functional math
/// expressions do not carry 25 inline `Option<String>` slots.
#[derive(Debug, Clone, Default)]
pub struct SizeExprs {
    pub size_expressions: [Option<String>; 6],
    pub margin_expressions: [Option<String>; 4],
    pub padding_expressions: [Option<String>; 4],
    pub inset_expressions: [Option<String>; 4],
    pub font_size_expression: Option<String>,
    pub letter_spacing_expression: Option<String>,
    pub line_height_expression: Option<String>,
    pub column_gap_expression: Option<String>,
    pub row_gap_expression: Option<String>,
    pub individual_translate_expressions: [Option<String>; 2],
}

/// Percentage/font/viewport-relative margin/padding lengths and positioned
/// box insets, boxed so static elements with pixel spacing stay compact.
#[derive(Debug, Clone, Default)]
pub struct RelativeSpacing {
    pub margin_percent: [Option<f32>; 4],
    pub margin_relative: [Option<Dimension>; 4],
    pub padding_percent: [Option<f32>; 4],
    pub padding_relative: [Option<Dimension>; 4],
    pub inset: [Option<Dimension>; 4],
}

/// CSS Grid container and item properties, boxed out of [`LayoutStyle`].
#[derive(Debug, Clone, Default)]
pub struct GridStyle {
    pub grid_template_columns: Vec<taffy::GridTemplateComponent<String>>,
    pub grid_template_rows: Vec<taffy::GridTemplateComponent<String>>,
    pub(crate) grid_calc_expressions:
        [Vec<std::sync::Arc<crate::style::GridCalcExpression>>; 4],
    pub grid_auto_columns: Vec<taffy::TrackSizingFunction>,
    pub grid_auto_rows: Vec<taffy::TrackSizingFunction>,
    pub(crate) grid_auto_columns_inherit: bool,
    pub(crate) grid_auto_rows_inherit: bool,
    pub grid_template_columns_subgrid: bool,
    pub grid_template_rows_subgrid: bool,
    pub grid_auto_flow: Option<taffy::GridAutoFlow>,
    pub grid_areas: Option<Vec<Vec<String>>>,
    pub grid_area_name: Option<String>,
    pub grid_column: Option<taffy::Line<taffy::GridPlacement>>,
    pub grid_row: Option<taffy::Line<taffy::GridPlacement>>,
    pub grid_col_line_names: Option<std::collections::HashMap<String, i16>>,
    pub grid_row_line_names: Option<std::collections::HashMap<String, i16>>,
    pub grid_column_raw: Option<String>,
    pub grid_row_raw: Option<String>,
}

/// Gradient, background-image, background sizing/positioning, and mask layers.
/// Plain solid `background_color` remains inline on [`LayoutStyle`].
#[derive(Debug, Clone, Default)]
pub struct BackgroundLayers {
    pub background_gradient: Option<(f32, Vec<([u8; 4], Option<f32>)>)>,
    pub background_radial_gradient: Option<((f32, f32), Vec<([u8; 4], Option<f32>)>)>,
    pub(crate) background_radial_gradient_geometry: Option<RadialGradientGeometry>,
    pub background_conic_gradient: Option<(f32, (f32, f32), Vec<([u8; 4], Option<f32>)>)>,
    pub background_gradient_layers: Vec<BackgroundGradientLayer>,
    pub(crate) background_gradient_layer_geometry: Vec<Option<GradientGeometry>>,
    pub background_image: Option<String>,
    pub background_size: Option<(f32, f32)>,
    pub background_size_expression: Option<String>,
    pub background_size_fit: Option<ObjectFit>,
    pub background_position: BackgroundPosition,
    pub background_repeat: Option<(bool, bool)>,
    pub background_tile_fit: [BackgroundTileFit; 2],
    pub background_origin: BackgroundOrigin,
    pub background_clip: BackgroundClip,
    pub background_clip_text: bool,
    pub mask_image: Option<String>,
    pub(crate) gradient_mask: Option<std::sync::Arc<style::GradientMask>>,
    pub mask_size: Option<(f32, f32)>,
    pub mask_repeat: Option<(bool, bool)>,
}

/// CSS animation properties, boxed out of [`LayoutStyle`].
#[derive(Debug, Clone, Default)]
pub struct AnimationStyle {
    pub animation_name: Option<String>,
    pub animation_timing: AnimationTiming,
    pub animation_has_render_effect: bool,
    pub(crate) animation_effect_impact: AnimationEffectImpact,
    pub animation_local_time_ms: f32,
}

/// Authored CSS transform list and individual `translate`/`rotate`/`scale` properties.
#[derive(Debug, Clone, Default)]
pub struct TransformStyle {
    pub transform_ops: Vec<TransformOp>,
    pub(crate) waapi_sample_state: Option<Box<WaapiSampleState>>,
    pub individual_translate: Option<(Dimension, Dimension)>,
    pub individual_rotate: Option<f32>,
    pub individual_scale: Option<(f32, f32)>,
    pub transform_origin: Option<(Dimension, Dimension)>,
}

/// Cold/rarely-set visual, pseudo-element, counter, SVG, replaced, and logical-border state.
#[derive(Debug, Clone, Default)]
pub struct StyleExtras {
    pub(crate) border_cascade_base: Option<BorderModel>,
    pub(crate) border_cascade_ops: Vec<BorderCascadeOp>,
    pub outline: OutlineModel,
    pub clip_path: Option<ClipPathPolygon>,
    pub(crate) basic_clip_shape: Option<Box<BasicClipShape>>,
    pub box_shadow: Option<BoxShadow>,
    pub(crate) additional_box_shadows: Option<std::sync::Arc<Vec<BoxShadow>>>,
    pub(crate) color_filters: Option<std::sync::Arc<style::ColorFilters>>,
    #[cfg(feature = "paint")]
    pub(crate) color_syntax: Option<Box<style::ColorSyntax>>,
    pub(crate) contain_intrinsic: Option<Box<[ContainedSize; 2]>>,
    pub container_names: Vec<String>,
    pub svg_fill: Option<String>,
    pub svg_stroke: Option<String>,
    pub svg_stroke_width: Option<String>,
    pub counter_reset: Vec<CounterDirective>,
    pub counter_increment: Vec<CounterDirective>,
    pub counter_set: Vec<CounterDirective>,
    pub content_image: Option<String>,
    pub before_content: Option<String>,
    pub after_content: Option<String>,
    pub generated_content: Option<Vec<GeneratedContentItem>>,
    pub before_pseudo: Option<Box<LayoutStyle>>,
    pub after_pseudo: Option<Box<LayoutStyle>>,
    pub placeholder_pseudo: Option<Box<LayoutStyle>>,
    pub intrinsic_size: Option<(f32, f32)>,
    pub(crate) replaced_intrinsic: Option<ReplacedIntrinsic>,
    pub(crate) ratio_only_available_width: Option<f32>,
    pub border_spacing: Option<(f32, f32)>,
    pub object_fit: ObjectFit,
    pub object_position: ObjectPosition,
}

/// The subset of CSS that influences box layout. Expanded in later phases.
///
/// Cold/rarely-set property groups (`size_exprs`, `relative_spacing`, `grid`,
/// `background_layers`, `animation`, `transforms`, `extras`, `border_model`)
/// are boxed behind `Option<Box<_>>` to keep the common element footprint compact.
#[derive(Debug, Clone, Default)]
pub struct LayoutStyle {
    pub display: Display,
    /// Computed inline base direction. `None` is the inherited specified
    /// state before the DOM top-down pass resolves it.
    pub direction: Option<taffy::Direction>,
    /// The specified `display` value was the CSS-wide `inherit` keyword.
    pub(crate) display_inherit: bool,
    /// Only MathML elements retain the math inner display type at computed-value time.
    pub(crate) is_mathml: bool,
    pub(crate) math_display: bool,
    /// Inline outer display before absolute-position blockification.
    pub(crate) static_position_inline: bool,
    /// Original legacy flexbox display provenance (`-webkit-box` / `-webkit-inline-box`).
    pub(crate) webkit_box_display: Option<bool>,
    /// Computed legacy box orientation.
    pub(crate) webkit_box_orient_vertical: bool,
    /// Computed CSS `container-type` (not inherited).
    pub container_type: ContainerType,
    /// The specified value was the CSS-wide `inherit` keyword.
    pub(crate) container_type_inherit: bool,
    /// Explicit `contain` flags, independent of size-query eligibility.
    pub(crate) containment: u8,
    /// The specified `container-name` value was CSS-wide `inherit`.
    pub(crate) container_names_inherit: bool,
    /// True when `display:flex` is only an internal stand-in for native HTML layout.
    pub internal_flex_container: bool,
    /// The computed inner display is `table`.
    pub(crate) is_table_box: bool,
    /// The computed `table-layout: fixed` value.
    pub(crate) table_layout_fixed: bool,
    /// The computed inner display is `table-cell`.
    pub(crate) is_table_cell_box: bool,
    /// Table row/group provenance, independent of the internal layout stand-in.
    pub(crate) table_row_display: Option<TableRowDisplay>,
    /// The HTML UA sheet's vendor `text-align` behavior for `<center>`.
    pub legacy_center: bool,
    pub width: Dimension,
    /// The preferred inline size is the intrinsic `fit-content` keyword.
    pub width_fit_content: bool,
    /// An exact intrinsic width uses a single measurement, independent of available space.
    pub width_intrinsic: Option<IntrinsicWidth>,
    /// Preferred, minimum and maximum block sizes that fill the margin box.
    pub(crate) block_stretch: [bool; 3],
    pub height: Dimension,
    /// Which box edge `width`/`height` and min/max sizes describe.
    pub box_sizing: BoxSizing,
    /// Whether `width`/`height` was set by an author rule.
    pub width_set: bool,
    pub height_set: bool,
    pub min_width: Dimension,
    pub min_height: Dimension,
    pub max_width: Dimension,
    pub max_height: Dimension,
    /// `aspect-ratio` as width/height, or an image's intrinsic ratio resolved at layout.
    pub aspect_ratio: Option<f32>,
    /// Whether the preferred ratio came from decoded intrinsic media.
    pub aspect_ratio_is_intrinsic: bool,
    /// The current ratio came from HTML width/height presentation hints.
    pub aspect_ratio_is_mapped: bool,
    /// Whether this element generates a replaced box.
    pub(crate) is_replaced_box: bool,
    /// Whether this element uses the intrinsic replaced-element sizing algorithm.
    pub(crate) has_replaced_sizing: bool,
    /// Direct media items use their intrinsic contribution for automatic minimum in row flex.
    pub(crate) row_flex_media: bool,
    pub margin: Edges,
    /// Which margin sides are `auto` (top, right, bottom, left).
    pub margin_auto: [bool; 4],
    pub padding: Edges,
    pub border: Edges,
    /// RGBA for the paint step. Parsed always (cheap), used only with `paint`.
    pub background_color: Option<[u8; 4]>,
    /// Foreground (text) color for the paint step.
    pub color: Option<[u8; 4]>,
    /// Compatibility mirror for uniform border colors.
    pub border_color: Option<[u8; 4]>,
    /// Used color scheme for CSS Color 5 `light-dark()`.
    pub color_scheme_dark: bool,
    pub font_size: Option<f32>,
    /// `font-size` given in a font/viewport-relative unit.
    pub font_size_raw: Option<Dimension>,
    /// Computed `letter-spacing` in CSS pixels.
    pub letter_spacing: Option<f32>,
    /// Non-pixel `letter-spacing` retained until the inheritance pass.
    pub letter_spacing_raw: Option<Dimension>,
    /// Whether the computed value came from a non-`normal` declaration.
    pub letter_spacing_non_normal: Option<bool>,
    /// Additional advance per word separator, resolved to CSS pixels before inheritance.
    pub word_spacing: Option<f32>,
    /// Relative length retained until the element's font size is resolved.
    pub word_spacing_raw: Option<Dimension>,
    /// Specified CSS font weight during cascade.
    pub font_weight: Option<String>,
    /// The computed `font-family` list, lowercased. Inherited.
    pub font_family: Option<String>,
    /// Computed inherited `font-optical-sizing`.
    pub font_optical_sizing: Option<FontOpticalSizing>,
    /// Computed inherited `font-variation-settings`.
    pub font_variation_settings: Option<Vec<FontVariationSetting>>,
    /// Inherited `text-align`.
    pub text_align: Option<taffy::AlignItems>,
    /// Computed inherited `text-indent`.
    pub text_indent: Option<Dimension>,
    pub align_items: Option<taffy::AlignItems>,
    pub justify_items: Option<taffy::JustifyItems>,
    pub align_self: Option<taffy::AlignSelf>,
    pub justify_self: Option<taffy::JustifySelf>,
    pub align_content: Option<taffy::AlignContent>,
    pub flex_direction: Option<taffy::FlexDirection>,
    pub flex_wrap: Option<taffy::FlexWrap>,
    pub justify_content: Option<taffy::JustifyContent>,
    pub flex_grow: Option<f32>,
    pub flex_shrink: Option<f32>,
    /// Flex/grid item order.
    pub order: i32,
    /// `flex-basis` (longhand, or the length in a `flex:` shorthand).
    pub flex_basis: Dimension,
    /// Owns a functional basis until the local Taffy tree is dropped.
    pub(crate) flex_basis_calc: Option<std::sync::Arc<crate::style::GridCalcExpression>>,
    pub column_gap: Option<f32>,
    pub row_gap: Option<f32>,
    // CSS Multi-column Layout.
    pub column_count: Option<u16>,
    pub(crate) column_span_all: bool,
    pub(crate) column_fill_auto: bool,
    pub(crate) column_break_before: bool,
    pub(crate) column_break_after: bool,
    pub break_inside_avoid: bool,
    /// Computed `border-collapse`.
    pub border_collapse: Option<bool>,
    /// Inherited CSS caption-side.
    pub(crate) caption_below: Option<bool>,
    /// Track inherited flow orientation.
    pub(crate) vertical_writing: Option<bool>,
    // Positioning.
    pub position: Option<taffy::Position>,
    pub position_fixed: bool,
    pub position_sticky: bool,
    // Overflow.
    pub overflow_hidden: bool,
    pub overflow_clip_x: bool,
    pub overflow_clip_y: bool,
    pub(crate) overflow_axes_set: bool,
    pub(crate) overflow_specified_x: u8,
    pub(crate) overflow_specified_y: u8,
    pub(crate) overflow_inherit_x: bool,
    pub(crate) overflow_inherit_y: bool,
    pub(crate) overflow_scroll_x: bool,
    pub(crate) overflow_scroll_y: bool,
    pub(crate) overflow_propagated_to_viewport: bool,
    pub overflow_scroll_container: bool,
    pub scrollbar_gutters: u8,
    pub(crate) control_scrollbar_width: Option<u8>,
    pub(crate) native_dropdown: Option<bool>,
    pub float: Option<Float>,
    pub visibility_hidden: Option<bool>,
    pub(crate) computed_visibility_hidden: bool,
    pub pointer_events_none: Option<bool>,
    /// `opacity`, own (non-inherited) value in 0.0-1.0. `None` means the
    /// default of 1.0.
    pub opacity: Option<f32>,
    pub vertical_align: Option<VerticalAlign>,
    pub z_index: Option<i32>,
    pub clear: Option<Clear>,
    pub effectively_invisible: bool,
    pub is_inline_block: bool,
    pub flow_root: bool,
    pub display_contents: bool,
    pub list_style: Option<ListStyle>,
    pub line_height: Option<LineHeight>,
    pub white_space: Option<WhiteSpace>,
    pub text_overflow: TextOverflow,
    pub webkit_line_clamp: Option<u32>,
    pub overflow_wrap: Option<OverflowWrap>,
    pub word_break: Option<WordBreak>,
    pub text_wrap_style: Option<TextWrapStyle>,
    pub text_transform: Option<TextTransform>,
    pub underline: Option<bool>,
    pub overline: Option<bool>,
    pub line_through: Option<bool>,
    pub font_style_italic: Option<bool>,
    pub containing_block_triggers: u16,
    // Boxed cold/rarely-set property groups.
    pub size_exprs: Option<Box<SizeExprs>>,
    pub relative_spacing: Option<Box<RelativeSpacing>>,
    pub grid: Option<Box<GridStyle>>,
    pub background_layers: Option<Box<BackgroundLayers>>,
    pub animation: Option<Box<AnimationStyle>>,
    pub transforms: Option<Box<TransformStyle>>,
    pub extras: Option<Box<StyleExtras>>,
    /// Specified border state (widths, styles, colors, radii). Boxed so the
    /// common borderless element does not carry 104 B inline.
    pub border_model: Option<Box<BorderModel>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BorderCascadeSide {
    Top,
    Right,
    Bottom,
    Left,
    Inline,
    InlineStart,
    InlineEnd,
    Block,
    BlockStart,
    BlockEnd,
    All,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BorderCascadeOp {
    pub side: BorderCascadeSide,
    pub width: Option<f32>,
    pub style: Option<BorderStyle>,
    /// Outer `None` means this operation leaves color unchanged; inner `None`
    /// is the valid computed `currentcolor` value.
    pub color: Option<Option<[u8; 4]>>,
}

/// Intrinsic metadata exposed by a decoded replaced resource.
///
/// Presence of this value means metadata is available; each dimension may
/// still be absent independently. This is required for SVG, whose root can
/// declare one dimension, both dimensions, or only a `viewBox` ratio.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ReplacedIntrinsic {
    pub(crate) width: Option<f32>,
    pub(crate) height: Option<f32>,
    pub(crate) ratio: Option<f32>,
}

impl ReplacedIntrinsic {
    pub fn from_dimensions(width: f32, height: f32) -> Self {
        Self {
            width: Some(width),
            height: Some(height),
            ratio: (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
                .then_some(width / height),
        }
    }

    /// Resolve the concrete natural size from CSS Images' 300x150 default
    /// object size. A definite authored layout axis still overrides this
    /// fallback and transfers through the intrinsic ratio.
    pub fn natural_size(self) -> Option<(f32, f32)> {
        let width = self.width.filter(|value| value.is_finite() && *value > 0.0);
        let height = self
            .height
            .filter(|value| value.is_finite() && *value > 0.0);
        let ratio = self.ratio.filter(|value| value.is_finite() && *value > 0.0);
        match (width, height, ratio) {
            (Some(width), Some(height), _) => Some((width, height)),
            (Some(width), None, Some(ratio)) => Some((width, width / ratio)),
            (None, Some(height), Some(ratio)) => Some((height * ratio, height)),
            (Some(width), None, None) => Some((width, 150.0)),
            (None, Some(height), None) => Some((300.0, height)),
            (None, None, Some(ratio)) if ratio >= 2.0 => Some((300.0, 300.0 / ratio)),
            (None, None, Some(ratio)) => Some((150.0 * ratio, 150.0)),
            (None, None, None) => Some((300.0, 150.0)),
        }
    }
}

/// Whether this box has an inline outer display and participates in an inline
/// formatting context. `display` retains the inner layout mode for
/// inline-flex/grid, so this cannot be inferred from `Display::Inline` alone.
pub(crate) fn is_inline_level_box(style: &LayoutStyle) -> bool {
    style.display == Display::Inline || style.is_inline_block
}

/// Apply CSS Display blockification while preserving the inner display mode.
/// Thus inline-flex becomes flex and inline-grid becomes grid, while
/// inline-block/plain inline become block.
pub(crate) fn blockify_outer_display(style: &mut LayoutStyle) {
    if style.display != Display::None && style.table_row_display.take().is_some() {
        style.display = Display::Block;
        style.internal_flex_container = false;
    }
    if !is_inline_level_box(style) {
        return;
    }
    if matches!(style.position, Some(taffy::Position::Absolute)) {
        style.static_position_inline = true;
    }
    if style.display == Display::Inline {
        style.display = Display::Block;
    }
    style.is_inline_block = false;
}

pub(crate) const CB_TRIGGER_TRANSFORM: u16 = 1 << 0;
pub(crate) const CONTAIN_SIZE: u8 = 1 << 0;
pub(crate) const CONTAIN_INLINE_SIZE: u8 = 1 << 1;
pub(crate) const CONTAIN_LAYOUT: u8 = 1 << 2;
pub(crate) const CONTAIN_STYLE: u8 = 1 << 3;
pub(crate) const CONTAIN_PAINT: u8 = 1 << 4;
pub(crate) const CONTAIN_INHERIT: u8 = 1 << 7;
pub(crate) const CB_TRIGGER_FILTER: u16 = 1 << 1;
pub(crate) const CB_TRIGGER_BACKDROP_FILTER: u16 = 1 << 2;
pub(crate) const CB_TRIGGER_PERSPECTIVE: u16 = 1 << 3;
pub(crate) const CB_TRIGGER_CONTAIN: u16 = 1 << 4;
pub(crate) const CB_TRIGGER_WILL_CHANGE: u16 = 1 << 5;
pub(crate) const CB_TRIGGER_CONTENT_VISIBILITY: u16 = 1 << 6;
pub(crate) const CB_TRIGGER_TRANSLATE: u16 = 1 << 7;
pub(crate) const CB_TRIGGER_ROTATE: u16 = 1 << 8;
pub(crate) const CB_TRIGGER_SCALE: u16 = 1 << 9;

impl LayoutStyle {
    #[inline]
    pub fn size_exprs(&self) -> Option<&SizeExprs> {
        self.size_exprs.as_deref()
    }
    #[inline]
    pub fn size_exprs_mut(&mut self) -> &mut SizeExprs {
        self.size_exprs.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn size_expression(&self, i: usize) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.size_expressions[i].as_deref())
    }
    #[inline]
    pub fn set_size_expression(&mut self, i: usize, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().size_expressions[i] = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.size_expressions[i] = None;
        }
    }
    #[inline]
    pub fn margin_expression(&self, i: usize) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.margin_expressions[i].as_deref())
    }
    #[inline]
    pub fn set_margin_expression(&mut self, i: usize, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().margin_expressions[i] = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.margin_expressions[i] = None;
        }
    }
    #[inline]
    pub fn padding_expression(&self, i: usize) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.padding_expressions[i].as_deref())
    }
    #[inline]
    pub fn set_padding_expression(&mut self, i: usize, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().padding_expressions[i] = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.padding_expressions[i] = None;
        }
    }
    #[inline]
    pub fn inset_expression(&self, i: usize) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.inset_expressions[i].as_deref())
    }
    #[inline]
    pub fn set_inset_expression(&mut self, i: usize, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().inset_expressions[i] = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.inset_expressions[i] = None;
        }
    }
    #[inline]
    pub fn font_size_expression(&self) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.font_size_expression.as_deref())
    }
    #[inline]
    pub fn set_font_size_expression(&mut self, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().font_size_expression = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.font_size_expression = None;
        }
    }
    #[inline]
    pub fn letter_spacing_expression(&self) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.letter_spacing_expression.as_deref())
    }
    #[inline]
    pub fn set_letter_spacing_expression(&mut self, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().letter_spacing_expression = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.letter_spacing_expression = None;
        }
    }
    #[inline]
    pub fn line_height_expression(&self) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.line_height_expression.as_deref())
    }
    #[inline]
    pub fn set_line_height_expression(&mut self, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().line_height_expression = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.line_height_expression = None;
        }
    }
    #[inline]
    pub fn column_gap_expression(&self) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.column_gap_expression.as_deref())
    }
    #[inline]
    pub fn set_column_gap_expression(&mut self, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().column_gap_expression = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.column_gap_expression = None;
        }
    }
    #[inline]
    pub fn row_gap_expression(&self) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.row_gap_expression.as_deref())
    }
    #[inline]
    pub fn set_row_gap_expression(&mut self, val: Option<String>) {
        if let Some(v) = val {
            self.size_exprs_mut().row_gap_expression = Some(v);
        } else if let Some(e) = self.size_exprs.as_deref_mut() {
            e.row_gap_expression = None;
        }
    }
    #[inline]
    pub fn individual_translate_expression(&self, i: usize) -> Option<&str> {
        self.size_exprs.as_deref().and_then(|e| e.individual_translate_expressions[i].as_deref())
    }

    #[inline]
    pub fn relative_spacing(&self) -> Option<&RelativeSpacing> {
        self.relative_spacing.as_deref()
    }
    #[inline]
    pub fn relative_spacing_mut(&mut self) -> &mut RelativeSpacing {
        self.relative_spacing.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn margin_percent(&self) -> [Option<f32>; 4] {
        self.relative_spacing.as_deref().map_or([None; 4], |r| r.margin_percent)
    }
    #[inline]
    pub fn set_margin_percent(&mut self, i: usize, val: Option<f32>) {
        if let Some(v) = val {
            self.relative_spacing_mut().margin_percent[i] = Some(v);
        } else if let Some(r) = self.relative_spacing.as_deref_mut() {
            r.margin_percent[i] = None;
        }
    }
    #[inline]
    pub fn margin_relative(&self) -> [Option<Dimension>; 4] {
        self.relative_spacing.as_deref().map_or([None; 4], |r| r.margin_relative)
    }
    #[inline]
    pub fn set_margin_relative(&mut self, i: usize, val: Option<Dimension>) {
        if let Some(v) = val {
            self.relative_spacing_mut().margin_relative[i] = Some(v);
        } else if let Some(r) = self.relative_spacing.as_deref_mut() {
            r.margin_relative[i] = None;
        }
    }
    #[inline]
    pub fn padding_percent(&self) -> [Option<f32>; 4] {
        self.relative_spacing.as_deref().map_or([None; 4], |r| r.padding_percent)
    }
    #[inline]
    pub fn set_padding_percent(&mut self, i: usize, val: Option<f32>) {
        if let Some(v) = val {
            self.relative_spacing_mut().padding_percent[i] = Some(v);
        } else if let Some(r) = self.relative_spacing.as_deref_mut() {
            r.padding_percent[i] = None;
        }
    }
    #[inline]
    pub fn padding_relative(&self) -> [Option<Dimension>; 4] {
        self.relative_spacing.as_deref().map_or([None; 4], |r| r.padding_relative)
    }
    #[inline]
    pub fn set_padding_relative(&mut self, i: usize, val: Option<Dimension>) {
        if let Some(v) = val {
            self.relative_spacing_mut().padding_relative[i] = Some(v);
        } else if let Some(r) = self.relative_spacing.as_deref_mut() {
            r.padding_relative[i] = None;
        }
    }
    #[inline]
    pub fn inset(&self) -> [Option<Dimension>; 4] {
        self.relative_spacing.as_deref().map_or([None; 4], |r| r.inset)
    }
    #[inline]
    pub fn set_inset(&mut self, i: usize, val: Option<Dimension>) {
        if let Some(v) = val {
            self.relative_spacing_mut().inset[i] = Some(v);
        } else if let Some(r) = self.relative_spacing.as_deref_mut() {
            r.inset[i] = None;
        }
    }

    #[inline]
    pub fn grid(&self) -> Option<&GridStyle> {
        self.grid.as_deref()
    }
    #[inline]
    pub fn grid_mut(&mut self) -> &mut GridStyle {
        self.grid.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn grid_template_columns(&self) -> &[taffy::GridTemplateComponent<String>] {
        self.grid.as_deref().map_or(&[], |g| &g.grid_template_columns)
    }
    #[inline]
    pub fn grid_template_rows(&self) -> &[taffy::GridTemplateComponent<String>] {
        self.grid.as_deref().map_or(&[], |g| &g.grid_template_rows)
    }
    #[inline]
    pub fn grid_auto_columns(&self) -> &[taffy::TrackSizingFunction] {
        self.grid.as_deref().map_or(&[], |g| &g.grid_auto_columns)
    }
    #[inline]
    pub fn grid_auto_rows(&self) -> &[taffy::TrackSizingFunction] {
        self.grid.as_deref().map_or(&[], |g| &g.grid_auto_rows)
    }
    #[inline]
    pub(crate) fn grid_auto_columns_inherit(&self) -> bool {
        self.grid.as_deref().is_some_and(|g| g.grid_auto_columns_inherit)
    }
    #[inline]
    pub(crate) fn grid_auto_rows_inherit(&self) -> bool {
        self.grid.as_deref().is_some_and(|g| g.grid_auto_rows_inherit)
    }
    #[inline]
    pub fn grid_template_columns_subgrid(&self) -> bool {
        self.grid.as_deref().is_some_and(|g| g.grid_template_columns_subgrid)
    }
    #[inline]
    pub fn grid_template_rows_subgrid(&self) -> bool {
        self.grid.as_deref().is_some_and(|g| g.grid_template_rows_subgrid)
    }
    #[inline]
    pub fn grid_auto_flow(&self) -> Option<taffy::GridAutoFlow> {
        self.grid.as_deref().and_then(|g| g.grid_auto_flow)
    }
    #[inline]
    pub fn grid_areas(&self) -> Option<&[Vec<String>]> {
        self.grid.as_deref().and_then(|g| g.grid_areas.as_deref())
    }
    #[inline]
    pub fn grid_area_name(&self) -> Option<&str> {
        self.grid.as_deref().and_then(|g| g.grid_area_name.as_deref())
    }
    #[inline]
    pub fn grid_column(&self) -> Option<&taffy::Line<taffy::GridPlacement>> {
        self.grid.as_deref().and_then(|g| g.grid_column.as_ref())
    }
    #[inline]
    pub fn grid_row(&self) -> Option<&taffy::Line<taffy::GridPlacement>> {
        self.grid.as_deref().and_then(|g| g.grid_row.as_ref())
    }
    #[inline]
    pub fn grid_col_line_names(&self) -> Option<&std::collections::HashMap<String, i16>> {
        self.grid.as_deref().and_then(|g| g.grid_col_line_names.as_ref())
    }
    #[inline]
    pub fn grid_row_line_names(&self) -> Option<&std::collections::HashMap<String, i16>> {
        self.grid.as_deref().and_then(|g| g.grid_row_line_names.as_ref())
    }
    #[inline]
    pub fn grid_column_raw(&self) -> Option<&str> {
        self.grid.as_deref().and_then(|g| g.grid_column_raw.as_deref())
    }
    #[inline]
    pub fn grid_row_raw(&self) -> Option<&str> {
        self.grid.as_deref().and_then(|g| g.grid_row_raw.as_deref())
    }

    #[inline]
    pub fn background_layers(&self) -> Option<&BackgroundLayers> {
        self.background_layers.as_deref()
    }
    #[inline]
    pub fn background_layers_mut(&mut self) -> &mut BackgroundLayers {
        self.background_layers.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn background_clip_text(&self) -> bool {
        self.background_layers.as_deref().is_some_and(|b| b.background_clip_text)
    }
    #[inline]
    pub fn background_gradient(&self) -> Option<&(f32, Vec<([u8; 4], Option<f32>)>)> {
        self.background_layers.as_deref().and_then(|b| b.background_gradient.as_ref())
    }
    #[inline]
    pub fn background_radial_gradient(&self) -> Option<&((f32, f32), Vec<([u8; 4], Option<f32>)>)> {
        self.background_layers.as_deref().and_then(|b| b.background_radial_gradient.as_ref())
    }
    #[inline]
    pub(crate) fn background_radial_gradient_geometry(&self) -> Option<RadialGradientGeometry> {
        self.background_layers.as_deref().and_then(|b| b.background_radial_gradient_geometry)
    }
    #[inline]
    pub fn background_conic_gradient(
        &self,
    ) -> Option<&(f32, (f32, f32), Vec<([u8; 4], Option<f32>)>)> {
        self.background_layers.as_deref().and_then(|b| b.background_conic_gradient.as_ref())
    }
    #[inline]
    pub(crate) fn background_gradient_layer_geometry(&self) -> &[Option<GradientGeometry>] {
        self.background_layers
            .as_deref()
            .map_or(&[], |b| &b.background_gradient_layer_geometry)
    }
    #[inline]
    pub fn background_image(&self) -> Option<&str> {
        self.background_layers.as_deref().and_then(|b| b.background_image.as_deref())
    }
    #[inline]
    pub fn background_size(&self) -> Option<(f32, f32)> {
        self.background_layers.as_deref().and_then(|b| b.background_size)
    }
    #[inline]
    pub fn background_size_expression(&self) -> Option<&str> {
        self.background_layers
            .as_deref()
            .and_then(|b| b.background_size_expression.as_deref())
    }
    #[inline]
    pub fn background_size_fit(&self) -> Option<ObjectFit> {
        self.background_layers.as_deref().and_then(|b| b.background_size_fit)
    }
    #[inline]
    pub fn background_position(&self) -> BackgroundPosition {
        self.background_layers
            .as_deref()
            .map_or_else(BackgroundPosition::default, |b| b.background_position)
    }
    #[inline]
    pub fn background_repeat(&self) -> Option<(bool, bool)> {
        self.background_layers.as_deref().and_then(|b| b.background_repeat)
    }
    #[inline]
    pub fn background_tile_fit(&self) -> [BackgroundTileFit; 2] {
        self.background_layers
            .as_deref()
            .map_or([BackgroundTileFit::default(); 2], |b| b.background_tile_fit)
    }
    #[inline]
    pub fn background_origin(&self) -> BackgroundOrigin {
        self.background_layers
            .as_deref()
            .map_or_else(BackgroundOrigin::default, |b| b.background_origin)
    }
    #[inline]
    pub fn background_clip(&self) -> BackgroundClip {
        self.background_layers
            .as_deref()
            .map_or_else(BackgroundClip::default, |b| b.background_clip)
    }
    #[inline]
    pub fn background_gradient_layers(&self) -> &[BackgroundGradientLayer] {
        self.background_layers.as_deref().map_or(&[], |b| &b.background_gradient_layers)
    }
    #[inline]
    pub fn mask_image(&self) -> Option<&str> {
        self.background_layers.as_deref().and_then(|b| b.mask_image.as_deref())
    }
    #[inline]
    pub fn mask_size(&self) -> Option<(f32, f32)> {
        self.background_layers.as_deref().and_then(|b| b.mask_size)
    }
    #[inline]
    pub fn mask_repeat(&self) -> Option<(bool, bool)> {
        self.background_layers.as_deref().and_then(|b| b.mask_repeat)
    }
    #[inline]
    pub(crate) fn gradient_mask(&self) -> Option<&std::sync::Arc<style::GradientMask>> {
        self.background_layers.as_deref().and_then(|b| b.gradient_mask.as_ref())
    }

    #[inline]
    pub fn animation(&self) -> Option<&AnimationStyle> {
        self.animation.as_deref()
    }
    #[inline]
    pub fn animation_mut(&mut self) -> &mut AnimationStyle {
        self.animation.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn animation_name(&self) -> Option<&str> {
        self.animation.as_deref().and_then(|a| a.animation_name.as_deref())
    }
    #[inline]
    pub fn animation_timing(&self) -> AnimationTiming {
        self.animation.as_deref().map_or_else(AnimationTiming::default, |a| a.animation_timing)
    }
    #[inline]
    pub fn animation_has_render_effect(&self) -> bool {
        self.animation.as_deref().is_some_and(|a| a.animation_has_render_effect)
    }
    #[inline]
    pub(crate) fn animation_effect_impact(&self) -> AnimationEffectImpact {
        self.animation.as_deref().map_or(AnimationEffectImpact::None, |a| a.animation_effect_impact)
    }
    #[inline]
    pub fn animation_local_time_ms(&self) -> f32 {
        self.animation.as_deref().map_or(0.0, |a| a.animation_local_time_ms)
    }

    #[inline]
    pub fn transforms(&self) -> Option<&TransformStyle> {
        self.transforms.as_deref()
    }
    #[inline]
    pub fn transforms_mut(&mut self) -> &mut TransformStyle {
        self.transforms.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn transform_ops(&self) -> &[TransformOp] {
        self.transforms.as_deref().map_or(&[], |t| &t.transform_ops)
    }
    #[inline]
    pub fn individual_translate(&self) -> Option<(Dimension, Dimension)> {
        self.transforms.as_deref().and_then(|t| t.individual_translate)
    }
    #[inline]
    pub fn individual_rotate(&self) -> Option<f32> {
        self.transforms.as_deref().and_then(|t| t.individual_rotate)
    }
    #[inline]
    pub fn individual_scale(&self) -> Option<(f32, f32)> {
        self.transforms.as_deref().and_then(|t| t.individual_scale)
    }
    #[inline]
    pub fn transform_origin(&self) -> Option<(Dimension, Dimension)> {
        self.transforms.as_deref().and_then(|t| t.transform_origin)
    }

    #[inline]
    pub fn extras(&self) -> Option<&StyleExtras> {
        self.extras.as_deref()
    }
    #[inline]
    pub fn extras_mut(&mut self) -> &mut StyleExtras {
        self.extras.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn border_model(&self) -> BorderModel {
        self.border_model.as_deref().copied().unwrap_or_default()
    }
    #[inline]
    pub fn border_model_ref(&self) -> Option<&BorderModel> {
        self.border_model.as_deref()
    }
    #[inline]
    pub fn border_model_mut(&mut self) -> &mut BorderModel {
        self.border_model.get_or_insert_with(Default::default)
    }
    #[inline]
    pub fn outline(&self) -> OutlineModel {
        self.extras.as_deref().map_or_else(OutlineModel::default, |e| e.outline)
    }
    #[inline]
    pub fn clip_path(&self) -> Option<&ClipPathPolygon> {
        self.extras.as_deref().and_then(|e| e.clip_path.as_ref())
    }
    #[inline]
    pub(crate) fn basic_clip_shape(&self) -> Option<&BasicClipShape> {
        self.extras.as_deref().and_then(|e| e.basic_clip_shape.as_deref())
    }
    #[inline]
    pub fn box_shadow(&self) -> Option<BoxShadow> {
        self.extras.as_deref().and_then(|e| e.box_shadow)
    }
    #[inline]
    pub(crate) fn color_filters(&self) -> Option<&std::sync::Arc<style::ColorFilters>> {
        self.extras.as_deref().and_then(|e| e.color_filters.as_ref())
    }
    #[cfg(feature = "paint")]
    #[inline]
    pub(crate) fn color_syntax(&self) -> Option<&style::ColorSyntax> {
        self.extras.as_deref().and_then(|e| e.color_syntax.as_deref())
    }
    #[inline]
    pub(crate) fn contain_intrinsic(&self) -> Option<&[ContainedSize; 2]> {
        self.extras.as_deref().and_then(|e| e.contain_intrinsic.as_deref())
    }
    #[inline]
    pub fn container_names(&self) -> &[String] {
        self.extras.as_deref().map_or(&[], |e| &e.container_names)
    }
    #[inline]
    pub fn svg_fill(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.svg_fill.as_deref())
    }
    #[inline]
    pub fn svg_stroke(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.svg_stroke.as_deref())
    }
    #[inline]
    pub fn svg_stroke_width(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.svg_stroke_width.as_deref())
    }
    #[inline]
    pub fn counter_reset(&self) -> &[CounterDirective] {
        self.extras.as_deref().map_or(&[], |e| &e.counter_reset)
    }
    #[inline]
    pub fn counter_increment(&self) -> &[CounterDirective] {
        self.extras.as_deref().map_or(&[], |e| &e.counter_increment)
    }
    #[inline]
    pub fn counter_set(&self) -> &[CounterDirective] {
        self.extras.as_deref().map_or(&[], |e| &e.counter_set)
    }
    #[inline]
    pub fn content_image(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.content_image.as_deref())
    }
    #[inline]
    pub fn before_content(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.before_content.as_deref())
    }
    #[inline]
    pub fn after_content(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.after_content.as_deref())
    }
    #[inline]
    pub fn generated_content(&self) -> Option<&[GeneratedContentItem]> {
        self.extras.as_deref().and_then(|e| e.generated_content.as_deref())
    }
    #[inline]
    pub fn before_pseudo(&self) -> Option<&LayoutStyle> {
        self.extras.as_deref().and_then(|e| e.before_pseudo.as_deref())
    }
    #[inline]
    pub fn after_pseudo(&self) -> Option<&LayoutStyle> {
        self.extras.as_deref().and_then(|e| e.after_pseudo.as_deref())
    }
    #[inline]
    pub fn placeholder_pseudo(&self) -> Option<&LayoutStyle> {
        self.extras.as_deref().and_then(|e| e.placeholder_pseudo.as_deref())
    }
    #[inline]
    pub fn intrinsic_size(&self) -> Option<(f32, f32)> {
        self.extras.as_deref().and_then(|e| e.intrinsic_size)
    }
    #[inline]
    pub(crate) fn replaced_intrinsic(&self) -> Option<ReplacedIntrinsic> {
        self.extras.as_deref().and_then(|e| e.replaced_intrinsic)
    }
    #[inline]
    pub(crate) fn ratio_only_available_width(&self) -> Option<f32> {
        self.extras.as_deref().and_then(|e| e.ratio_only_available_width)
    }
    #[inline]
    pub fn border_spacing(&self) -> Option<(f32, f32)> {
        self.extras.as_deref().and_then(|e| e.border_spacing)
    }
    #[inline]
    pub fn object_fit(&self) -> ObjectFit {
        self.extras.as_deref().map_or(ObjectFit::Fill, |e| e.object_fit)
    }
    #[inline]
    pub fn object_position(&self) -> ObjectPosition {
        self.extras.as_deref().map_or_else(ObjectPosition::default, |e| e.object_position)
    }

    /// The native label inset and disclosure gutter are inside the CSS content box.
    pub(crate) fn dropdown_insets(&self) -> Edges {
        if self.native_dropdown != Some(true) {
            return Edges::default();
        }
        let (left, right) = if self.direction == Some(taffy::Direction::Rtl) {
            (16.0, 4.0)
        } else {
            (4.0, 16.0)
        };
        Edges { left, right, top: 1.0, bottom: 1.0 }
    }

    /// Shadows in CSS declaration order, front to back within each paint phase.
    pub fn box_shadows(&self) -> impl DoubleEndedIterator<Item = &BoxShadow> {
        let first = self.extras.as_deref().and_then(|e| e.box_shadow.as_ref());
        let extra = self
            .extras
            .as_deref()
            .and_then(|e| e.additional_box_shadows.as_deref())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        first.into_iter().chain(extra.iter())
    }

    #[cfg(feature = "paint")]
    pub(crate) fn has_clip_path(&self) -> bool {
        self.extras
            .as_deref()
            .is_some_and(|e| e.clip_path.is_some() || e.basic_clip_shape.is_some())
    }


    /// Whether CSS box sizes compute normally but do not apply to this box's
    /// used geometry. The display value here is post-blockification, so roots,
    /// flex/grid items, floats, and out-of-flow boxes retain applicable sizes.
    pub(crate) fn ignores_used_box_sizes(&self) -> bool {
        self.display == Display::Inline && !self.is_inline_block && !self.is_replaced_box
    }

    /// Computed CSS position, including the fixed and sticky positioning flags.
    pub fn computed_position_name(&self) -> &'static str {
        if self.position_fixed {
            "fixed"
        } else if self.position_sticky {
            "sticky"
        } else {
            match self.position {
                Some(taffy::Position::Absolute) => "absolute",
                Some(taffy::Position::Relative) => "relative",
                _ => "static",
            }
        }
    }

    /// Computed CSS overflow keywords after the two axes are resolved together.
    pub fn computed_overflow_names(&self) -> (&'static str, &'static str) {
        let name = |axis| match axis {
            1 => "clip",
            2 => "hidden",
            3 => "scroll",
            4 => "auto",
            _ => "visible",
        };
        let (x, y) = style::computed_overflow_axes(self);
        (name(x), name(y))
    }

    /// Whether fixed and absolute descendants use this element as a containing block.
    pub fn establishes_positioning_containing_block(&self) -> bool {
        self.containing_block_triggers != 0
    }

    pub(crate) fn clips_overflow_x(&self) -> bool {
        if self.overflow_axes_set {
            self.overflow_clip_x
        } else {
            self.overflow_hidden
        }
    }

    pub(crate) fn clips_overflow_y(&self) -> bool {
        if self.overflow_axes_set {
            self.overflow_clip_y
        } else {
            self.overflow_hidden
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Float {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BoxSizing {
    #[default]
    ContentBox,
    BorderBox,
    /// A specified CSS-wide `inherit` value. The DOM's top-down computed-style
    /// pass resolves this to the parent's computed value before layout.
    Inherit,
}

/// One `box-shadow` layer. Offsets, blur, and spread are in CSS px; `color` is
/// the resolved RGBA (falling back to the element's text color, per CSS
/// `currentColor`, when the value omits a color); `inset` distinguishes an
/// inner shadow from the default outer (drop) shadow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: [u8; 4],
    pub inset: bool,
}

/// `object-fit` for replaced elements (`<img>`): how the image's intrinsic
/// content is scaled into its box when their aspect ratios differ. `Fill` (the
/// default) stretches to the whole box; the others preserve the image's aspect
/// ratio, either letterboxing inside the box (`Contain`), cropping to cover it
/// (`Cover`), or using the intrinsic size (`None`, or `ScaleDown` which is
/// `Contain` capped at the intrinsic size so it never upscales).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ObjectFit {
    #[default]
    Fill,
    Contain,
    Cover,
    ScaleDown,
    None,
}

/// `object-position` for replaced image content. It shares the same
/// length-percentage positioning model as backgrounds, but has a centered
/// initial value instead of `background-position`'s start-edge default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObjectPosition {
    pub x: BackgroundPositionAxis,
    pub y: BackgroundPositionAxis,
}

impl ObjectPosition {
    pub const fn new(x: BackgroundPositionAxis, y: BackgroundPositionAxis) -> Self {
        Self { x, y }
    }
}

impl Default for ObjectPosition {
    fn default() -> Self {
        Self {
            x: BackgroundPositionAxis::percentage(0.5),
            y: BackgroundPositionAxis::percentage(0.5),
        }
    }
}

/// `vertical-align` positions for table-cell content. `baseline` (and the
/// text-level values like sub/super, which do not apply to cells) map to
/// `Top` as an approximation: real per-row baseline alignment needs shared
/// ascent metrics across the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalAlign {
    Top,
    Middle,
    Bottom,
}

/// `clear`: which floated side(s) an element moves below. Ends the float
/// zone in `dom::build_children_with_float_zone` (the clearfix idiom).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clear {
    Left,
    Right,
    Both,
}

/// `line-height`: `normal` (a font-relative default), a unitless multiple of
/// font-size, or an absolute pixel length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    Normal,
    /// Unitless number. Unlike length/percentage values, this remains a ratio
    /// when inherited and therefore scales with each descendant's font size.
    Ratio(f32),
    Px(f32),
    /// A specified length or percentage awaiting computed-value resolution.
    /// It becomes `Px` on the declaring element before inheritance.
    Relative(Dimension),
}

/// The legacy `white-space` shorthand values needed by inline collection and
/// line breaking. `BreakSpaces` currently shares pre-wrap's wrapping model;
/// its finer trailing-space opportunity rules can be added independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WhiteSpace {
    #[default]
    Normal,
    NoWrap,
    Pre,
    PreWrap,
    PreLine,
    BreakSpaces,
}

/// Single-value CSS `text-overflow` behavior supported by Chromium's default
/// feature set. The marker is generated by the inline formatter and never
/// inserted into DOM text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextOverflow {
    #[default]
    Clip,
    Ellipsis,
}

/// Emergency wrapping behavior for otherwise-unbreakable text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverflowWrap {
    #[default]
    Normal,
    BreakWord,
    Anywhere,
}

/// The supported `word-break` values. `BreakWord` is the legacy compatibility
/// value whose effective behavior is `word-break: normal` plus
/// `overflow-wrap: anywhere`, matching Blink and Gecko.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WordBreak {
    #[default]
    Normal,
    BreakAll,
    KeepAll,
    BreakWord,
}

/// CSS animation sample time relative to the document timeline origin.
/// Live capture uses elapsed document time, while deterministic comparison
/// harnesses can request an exact instant such as T=0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AnimationSampleTime {
    pub milliseconds: f32,
}

/// Which clock an animation sample represents.
///
/// Live rendering subtracts each element's animation-instance start epoch
/// from document time. Deterministic comparison instead assigns one local
/// time to every animation, matching Web Animations `currentTime` rather than
/// pretending all dynamically-created animations began at navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationSampleMode {
    #[default]
    DocumentTime,
    LocalOverride,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AnimationSample {
    pub time: AnimationSampleTime,
    pub mode: AnimationSampleMode,
}

/// Strongest renderer-visible consequence of an animation effect.
///
/// Ordering is intentional: aggregating with `max` keeps unknown or
/// geometry-affecting tracks conservative while still distinguishing
/// compositor/paint-only effects from an inactive animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum AnimationEffectImpact {
    #[default]
    None,
    Paint,
    Geometry,
}

impl AnimationSample {
    pub fn document(milliseconds: f32) -> Self {
        Self {
            time: AnimationSampleTime { milliseconds },
            mode: AnimationSampleMode::DocumentTime,
        }
    }

    pub fn local_override(milliseconds: f32) -> Self {
        Self {
            time: AnimationSampleTime { milliseconds },
            mode: AnimationSampleMode::LocalOverride,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationDirection {
    #[default]
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationFillMode {
    #[default]
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationPlayState {
    #[default]
    Running,
    Paused,
}

/// Timing fields for the first CSS animation. Milliseconds are used
/// internally so `s`, `ms`, negative delays, and calculated stagger values
/// share one unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationTiming {
    pub duration_ms: f32,
    pub delay_ms: f32,
    /// A finite non-negative count, or positive infinity for `infinite`.
    pub iteration_count: f32,
    pub direction: AnimationDirection,
    pub fill_mode: AnimationFillMode,
    pub play_state: AnimationPlayState,
}

impl Default for AnimationTiming {
    fn default() -> Self {
        Self {
            duration_ms: 0.0,
            delay_ms: 0.0,
            iteration_count: 1.0,
            direction: AnimationDirection::Normal,
            fill_mode: AnimationFillMode::None,
            play_state: AnimationPlayState::Running,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AnimationInstanceKey {
    pub name: String,
}

#[derive(Debug, Clone)]
struct AnimationInstance {
    key: AnimationInstanceKey,
    start_ms: f32,
    hold_time_ms: Option<f32>,
    was_paused: bool,
}

/// A normalized property keyframe supplied through the Web Animations API.
/// Values stay in specified form until cascade time because transforms may
/// contain relative units whose meaning depends on the animated element.
#[derive(Debug, Clone)]
pub struct WaapiKeyframe {
    pub offset: f32,
    pub opacity: Option<f32>,
    pub transform: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaapiPlayState {
    Running,
    Paused,
    Finished,
}

/// Renderer-owned WAAPI effect. JavaScript keeps the wrapper object identity,
/// while this document-scoped record is the source of truth for cascade and
/// paint. It deliberately does not rewrite the element's inline style.
#[derive(Debug, Clone)]
pub struct WaapiAnimation {
    pub id: u64,
    pub node: obscura_dom::tree::NodeId,
    pub keyframes: Vec<WaapiKeyframe>,
    pub timing: AnimationTiming,
    /// Cubic Bezier timing function control points. `None` is linear.
    pub easing: Option<[f32; 4]>,
    /// CSS `linear()` output samples at evenly distributed input positions.
    pub linear_easing: Option<Vec<f32>>,
    pub start_time_ms: f32,
    pub hold_time_ms: Option<f32>,
    pub play_state: WaapiPlayState,
}

// Elements and their text children can be created in separate batches.
// Keep two short-gap runs, never extending across a large hole in arena IDs.
#[derive(Debug, Clone, Default)]
struct AnimationRun {
    base: usize,
    slots: Vec<Option<f32>>,
}

impl AnimationRun {
    fn offset(&self, id: obscura_dom::tree::NodeId) -> usize {
        id.index().checked_sub(self.base).unwrap_or(usize::MAX)
    }
}

#[derive(Debug, Clone, Default)]
struct AnimationStarts {
    runs: [AnimationRun; 2],
    live: usize,
    sparse: std::collections::HashMap<obscura_dom::tree::NodeId, f32>,
}

impl AnimationStarts {
    #[inline]
    fn record(&mut self, id: obscura_dom::tree::NodeId, time: f32, overwrite: bool) {
        // Existing slots take precedence if two runs grow into each other.
        // A formerly distant ID also stays in the map until removed.
        let [first, second] = &mut self.runs;
        let run = if first.slots.is_empty() || first.slots.get(first.offset(id)).is_some_and(Option::is_some) {
            Some(first)
        } else if second.offset(id) < second.slots.len() {
            Some(second)
        } else if first.offset(id) <= first.slots.len() + 4 {
            Some(first)
        } else if second.slots.is_empty() || second.offset(id) <= second.slots.len() + 4 {
            Some(second)
        } else {
            None
        };
        let Some(run) = run.filter(|_| self.sparse.is_empty() || !self.sparse.contains_key(&id)) else {
            if overwrite {
                self.sparse.insert(id, time);
            } else {
                self.sparse.entry(id).or_insert(time);
            }
            return;
        };
        if run.slots.is_empty() { run.base = id.index(); }
        let offset = run.offset(id);
        if offset >= run.slots.len() { run.slots.resize(offset + 1, None); }
        let slot = &mut run.slots[offset];
        if slot.is_none() {
            self.live += 1;
        } else if !overwrite {
            return;
        }
        *slot = Some(time);
    }

    fn remove(&mut self, id: &obscura_dom::tree::NodeId) -> Option<f32> {
        for run in &mut self.runs {
            let offset = run.offset(*id);
            if let Some(time) = run.slots.get_mut(offset).and_then(Option::take) {
                self.live -= 1;
                return Some(time);
            }
        }
        self.sparse.remove(id)
    }

    fn retain(&mut self, keep: &mut impl FnMut(obscura_dom::tree::NodeId) -> bool) {
        for run in &mut self.runs {
            for (offset, slot) in run.slots.iter_mut().enumerate() {
                if slot.is_some() && !keep(obscura_dom::tree::NodeId::new((run.base + offset) as u32)) {
                    *slot = None;
                    self.live -= 1;
                }
            }
        }
        self.sparse.retain(|id, _| keep(*id));
    }

    fn is_empty(&self) -> bool { self.live == 0 && self.sparse.is_empty() }

    fn clear(&mut self) {
        for run in &mut self.runs { run.slots.clear(); }
        self.live = 0;
        self.sparse.clear();
    }
}

/// Page-owned CSS animation instance history retained across layout rebuilds.
/// Node ids are document-scoped, so navigation must replace this value.
#[derive(Debug, Clone, Default)]
pub struct AnimationTimelineState {
    display_suppressed: std::collections::HashSet<obscura_dom::tree::NodeId>,
    instances: std::collections::HashMap<obscura_dom::tree::NodeId, AnimationInstance>,
    start_candidates: AnimationStarts,
    last_subtree_start: Option<(obscura_dom::tree::NodeId, f32)>,
    subtree_start_candidates: std::collections::HashMap<obscura_dom::tree::NodeId, f32>,
    waapi: std::collections::BTreeMap<u64, WaapiAnimation>,
}

impl AnimationTimelineState {
    pub fn note_start_candidate(
        &mut self,
        node: obscura_dom::tree::NodeId,
        document_time_ms: f32,
    ) {
        if document_time_ms.is_finite() && document_time_ms >= 0.0 {
            self.start_candidates.record(node, document_time_ms, true);
        }
    }

    /// Defer expansion until the next style flush. This is needed for DOM
    /// string APIs whose imported descendants do not exist until after the
    /// mutation op has completed.
    pub fn note_subtree_start_candidate(
        &mut self,
        root: obscura_dom::tree::NodeId,
        document_time_ms: f32,
    ) {
        if document_time_ms.is_finite() && document_time_ms >= 0.0 {
            // Repeated appends to one parent replace only its scope time.
            // Each inserted descendant keeps its individual birth epoch.
            if self.last_subtree_start.is_some_and(|(previous, _)| previous != root) {
                self.flush_subtree_start();
            }
            self.last_subtree_start = Some((root, document_time_ms));
        }
    }

    fn flush_subtree_start(&mut self) {
        if let Some((root, time)) = self.last_subtree_start.take() {
            self.subtree_start_candidates.insert(root, time);
        }
    }

    pub fn materialize_start_candidates(&mut self, tree: &obscura_dom::DomTree) {
        self.flush_subtree_start();
        for (root, start_ms) in std::mem::take(&mut self.subtree_start_candidates) {
            if tree.with_node(root, |_| ()).is_none() {
                continue;
            }
            self.start_candidates.record(root, start_ms, true);
            for node in tree.descendants_iter(root) {
                self.start_candidates.record(node, start_ms, false);
            }
        }
    }

    pub fn remove_subtree<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = &'a obscura_dom::tree::NodeId>,
    ) {
        self.flush_subtree_start();
        for node in nodes {
            self.instances.remove(node);
            self.display_suppressed.remove(node);
            self.start_candidates.remove(node);
            self.subtree_start_candidates.remove(node);
            self.waapi.retain(|_, animation| animation.node != *node);
        }
    }

    pub fn register_waapi(&mut self, animation: WaapiAnimation) {
        self.waapi.insert(animation.id, animation);
    }

    /// Target node for a registered Web Animation. Control operations use
    /// this before mutating/removing the record so retained style damage can
    /// stay scoped to the affected element.
    pub fn waapi_node(&self, id: u64) -> Option<obscura_dom::tree::NodeId> {
        self.waapi.get(&id).map(|animation| animation.node)
    }

    /// Exact set of nodes currently targeted by registered Web Animations.
    /// The render preparation boundary additionally filters disconnected
    /// targets against the current DOM before producing restyle damage.
    pub fn waapi_nodes(
        &self,
    ) -> std::collections::HashSet<obscura_dom::tree::NodeId> {
        self.waapi.values().map(|animation| animation.node).collect()
    }

    /// New animation instance epochs must reach a style flush. Retained
    /// mutation planning cascades the affected nodes while clean branches keep
    /// their existing instances.
    pub fn has_pending_start_candidates(&self) -> bool {
        self.last_subtree_start.is_some() || !self.start_candidates.is_empty()
            || !self.subtree_start_candidates.is_empty()
    }

    pub fn cancel_waapi(&mut self, id: u64) -> bool {
        self.waapi.remove(&id).is_some()
    }

    pub fn set_waapi_current_time(&mut self, id: u64, document_time_ms: f32, local_time_ms: f32) -> bool {
        let Some(animation) = self.waapi.get_mut(&id) else { return false; };
        let local = local_time_ms.max(0.0);
        animation.hold_time_ms = Some(local);
        animation.start_time_ms = document_time_ms - local;
        true
    }

    pub fn set_waapi_play_state(
        &mut self,
        id: u64,
        state: WaapiPlayState,
        document_time_ms: f32,
    ) -> bool {
        let Some(animation) = self.waapi.get_mut(&id) else { return false; };
        let current = animation
            .hold_time_ms
            .unwrap_or_else(|| (document_time_ms - animation.start_time_ms).max(0.0));
        match state {
            WaapiPlayState::Running => {
                animation.start_time_ms = document_time_ms - current;
                animation.hold_time_ms = None;
            }
            WaapiPlayState::Paused | WaapiPlayState::Finished => {
                animation.hold_time_ms = Some(current);
            }
        }
        animation.play_state = state;
        true
    }

    pub fn finish_waapi(&mut self, id: u64) -> bool {
        let Some(animation) = self.waapi.get_mut(&id) else { return false; };
        let end = animation.timing.delay_ms
            + animation.timing.duration_ms * animation.timing.iteration_count.max(0.0);
        animation.hold_time_ms = Some(end.max(0.0));
        animation.play_state = WaapiPlayState::Finished;
        true
    }

    pub(crate) fn waapi_for_node(
        &self,
        node: obscura_dom::tree::NodeId,
        document_time: AnimationSampleTime,
    ) -> impl Iterator<Item = (&WaapiAnimation, AnimationSampleTime)> {
        self.waapi.values().filter_map(move |animation| {
            if animation.node != node {
                return None;
            }
            let local = animation.hold_time_ms.unwrap_or_else(|| {
                (document_time.milliseconds - animation.start_time_ms).max(0.0)
            });
            Some((animation, AnimationSampleTime { milliseconds: local }))
        })
    }

    pub(crate) fn has_active_waapi(&self, document_time: AnimationSampleTime) -> bool {
        self.waapi
            .values()
            .any(|animation| waapi_is_active(animation, document_time))
    }

    pub(crate) fn active_waapi_effect_impact(
        &self,
        document_time: AnimationSampleTime,
    ) -> AnimationEffectImpact {
        self.waapi
            .values()
            .filter(|animation| waapi_is_active(animation, document_time))
            .map(|animation| {
                if animation
                    .keyframes
                    .iter()
                    .any(|frame| frame.transform.is_some())
                {
                    // A specified WAAPI transform remains geometry-affecting
                    // even when this renderer cannot parse its value.
                    AnimationEffectImpact::Geometry
                } else if animation
                    .keyframes
                    .iter()
                    .any(|frame| frame.opacity.is_some())
                {
                    AnimationEffectImpact::Paint
                } else {
                    AnimationEffectImpact::None
                }
            })
            .max()
            .unwrap_or_default()
    }

    pub(crate) fn sample_for(
        &mut self,
        node: obscura_dom::tree::NodeId,
        key: AnimationInstanceKey,
        play_state: AnimationPlayState,
        sample: AnimationSample,
    ) -> AnimationSampleTime {
        if sample.mode == AnimationSampleMode::LocalOverride {
            return sample.time;
        }
        let document_time_ms = sample.time.milliseconds;
        let was_suppressed = self.display_suppressed.remove(&node);
        let transition_time_ms = self.start_candidates.remove(&node);
        let retained = self
            .instances
            .get_mut(&node)
            .filter(|instance| instance.key == key);
        let instance = match retained {
            Some(instance) => instance,
            None => {
                let candidate = transition_time_ms.unwrap_or(if was_suppressed {
                    document_time_ms
                } else {
                    0.0
                });
                let paused = play_state == AnimationPlayState::Paused;
                self.instances.insert(
                    node,
                    AnimationInstance {
                        key,
                        start_ms: if paused { document_time_ms } else { candidate },
                        hold_time_ms: paused.then_some(0.0),
                        was_paused: paused,
                    },
                );
                self.instances.get_mut(&node).expect("inserted animation instance")
            }
        };

        let paused = play_state == AnimationPlayState::Paused;
        if paused && !instance.was_paused {
            let paused_at = transition_time_ms.unwrap_or(document_time_ms);
            instance.hold_time_ms = Some((paused_at - instance.start_ms).max(0.0));
        } else if !paused && instance.was_paused {
            let held = instance.hold_time_ms.take().unwrap_or(0.0);
            let resumed_at = transition_time_ms.unwrap_or(document_time_ms);
            instance.start_ms = resumed_at - held;
        }
        instance.was_paused = paused;
        AnimationSampleTime {
            milliseconds: instance
                .hold_time_ms
                .unwrap_or_else(|| (document_time_ms - instance.start_ms).max(0.0)),
        }
    }

    pub(crate) fn clear_animation(&mut self, node: obscura_dom::tree::NodeId, sample: AnimationSample) {
        if sample.mode == AnimationSampleMode::DocumentTime {
            self.instances.remove(&node);
            self.display_suppressed.remove(&node);
        }
    }

    /// CSS animations terminate below display:none. Remember the suppression
    /// so revealing an ancestor starts a new instance at the next style flush.
    pub(crate) fn suppress_css_animation(&mut self, node: obscura_dom::tree::NodeId, sample: AnimationSample) {
        if sample.mode == AnimationSampleMode::DocumentTime {
            self.instances.remove(&node);
            self.display_suppressed.insert(node);
        }
    }

    pub fn retain_nodes(
        &mut self,
        mut keep: impl FnMut(obscura_dom::tree::NodeId) -> bool,
    ) {
        self.display_suppressed.retain(|node| keep(*node));
        self.instances.retain(|node, _| keep(*node));
        self.start_candidates.retain(&mut keep);
        self.flush_subtree_start();
        self.subtree_start_candidates.retain(|node, _| keep(*node));
        self.waapi.retain(|_, animation| keep(animation.node));
    }

    pub fn clear_start_candidates(&mut self) {
        self.start_candidates.clear();
        self.last_subtree_start = None;
        self.subtree_start_candidates.clear();
    }
}

fn waapi_is_active(animation: &WaapiAnimation, document_time: AnimationSampleTime) -> bool {
    if animation.play_state != WaapiPlayState::Running
        || animation.timing.duration_ms <= 0.0
        || animation.timing.iteration_count <= 0.0
    {
        return false;
    }
    let local = animation.hold_time_ms.unwrap_or_else(|| {
        (document_time.milliseconds - animation.start_time_ms).max(0.0)
    });
    let end = animation.timing.delay_ms
        + animation.timing.duration_ms * animation.timing.iteration_count;
    local < end.max(0.0)
}

/// The implemented `text-wrap-style` values. Other line-breaking strategies
/// such as `pretty` remain unsupported until their distinct scoring model is
/// available; treating them as `auto` would make `@supports` lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextWrapStyle {
    #[default]
    Auto,
    Balance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// `list-style-type` values we render a marker for. `Decimal` numbers the
/// item by its position among sibling list items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListStyle {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
}

/// A node in the input layout tree. `text` is carried for the paint phase; it
/// does not affect layout in phase 1 (inline/text layout comes later).
#[derive(Debug, Clone)]
pub struct LayoutNode {
    pub style: LayoutStyle,
    #[allow(dead_code)]
    pub text: Option<String>,
    pub children: Vec<LayoutNode>,
}

impl LayoutNode {
    pub fn leaf(style: LayoutStyle) -> Self {
        LayoutNode {
            style,
            text: None,
            children: Vec::new(),
        }
    }
}

/// Computed geometry for one node and its subtree.
#[derive(Debug, Clone, Default)]
pub struct NodeRect {
    /// Border box, in viewport coordinates.
    pub border_box: Rect,
    pub children: Vec<NodeRect>,
}

/// Lay out `root` within a `viewport` (width, height) in CSS pixels and return
/// the border-box geometry per node, mirroring the input tree.
pub fn layout(root: &LayoutNode, viewport: (f32, f32)) -> NodeRect {
    let root_font_size = root.style.font_size.unwrap_or(16.0);
    initialize_grid_calc_contexts(
        root,
        root_font_size,
        root_font_size,
        viewport.0 / 100.0,
        viewport.1 / 100.0,
    );
    let mut tree: TaffyTree = new_taffy_tree();
    let root_id = build_node(&mut tree, root);
    let _ = tree.compute_layout(
        root_id,
        taffy::Size {
            width: taffy::AvailableSpace::Definite(viewport.0),
            height: taffy::AvailableSpace::Definite(viewport.1),
        },
    );
    read_node(&tree, root_id)
}

fn initialize_grid_calc_contexts(
    node: &LayoutNode,
    inherited_font_size: f32,
    root_font_size: f32,
    vw: f32,
    vh: f32,
) {
    let font_size = node.style.font_size.unwrap_or(inherited_font_size);
    crate::style::set_grid_calc_context(&node.style, font_size, root_font_size, vw, vh);
    for child in &node.children {
        initialize_grid_calc_contexts(child, font_size, root_font_size, vw, vh);
    }
}

pub(crate) fn new_taffy_tree<NodeContext>() -> TaffyTree<NodeContext> {
    new_taffy_tree_with_capacity(0)
}

pub(crate) fn new_taffy_tree_with_capacity<NodeContext>(
    capacity: usize,
) -> TaffyTree<NodeContext> {
    let mut tree = if capacity > 0 {
        TaffyTree::with_capacity(capacity)
    } else {
        TaffyTree::new()
    };
    // Every opaque handle is backed by an Arc retained in the LayoutStyle
    // map/input tree, which outlives all computations on `tree`.
    tree.set_calc_resolver(crate::style::resolve_grid_calc);
    tree
}

fn build_node(tree: &mut TaffyTree, node: &LayoutNode) -> NodeId {
    let style = to_taffy_style(&node.style);
    if node.children.is_empty() {
        tree.new_leaf(style).expect("taffy new_leaf")
    } else {
        let child_ids: Vec<NodeId> = node.children.iter().map(|c| build_node(tree, c)).collect();
        tree.new_with_children(style, &child_ids)
            .expect("taffy new_with_children")
    }
}

fn read_node(tree: &TaffyTree, id: NodeId) -> NodeRect {
    let layout = tree.layout(id).expect("taffy layout");
    NodeRect {
        border_box: Rect {
            x: layout.location.x,
            y: layout.location.y,
            width: layout.size.width,
            height: layout.size.height,
        },
        children: tree
            .children(id)
            .unwrap_or_default()
            .iter()
            .map(|&cid| read_node(tree, cid))
            .collect(),
    }
}

pub(crate) fn to_taffy_style(style: &LayoutStyle) -> Style {
    let mut s = Style::DEFAULT;
    s.direction = style.direction.unwrap_or(taffy::Direction::Ltr);
    s.item_is_flow_root = style.flow_root;
    s.item_is_replaced = style.has_replaced_sizing;
    s.item_aspect_ratio_is_intrinsic = style.aspect_ratio_is_intrinsic;
    s.box_sizing = match style.box_sizing {
        BoxSizing::ContentBox => taffy::BoxSizing::ContentBox,
        BoxSizing::BorderBox => taffy::BoxSizing::BorderBox,
        // Programmatic LayoutStyle users do not have a DOM inheritance pass;
        // fall back to the property's CSS initial value in that case.
        BoxSizing::Inherit => taffy::BoxSizing::ContentBox,
    };

    // A block box with centered/right inline content needs a flex-column
    // stand-in because taffy's native block algorithm has no line alignment.
    // `text_align` is separate from real flex/grid `align-items`, so a
    // text-align declaration never changes how flex children are sized.
    let promote_for_alignment = style.display == Display::Block
        && matches!(
            style.text_align,
            Some(taffy::AlignItems::CENTER) | Some(taffy::AlignItems::FLEX_END)
        );

    s.display = match style.display {
        Display::Block if promote_for_alignment => taffy::style::Display::Flex,
        Display::Block => taffy::style::Display::Block,
        Display::Flex => taffy::style::Display::Flex,
        Display::Grid => taffy::style::Display::Grid,
        Display::Inline => taffy::style::Display::Flex,
        Display::None => taffy::style::Display::None,
    };
    if promote_for_alignment {
        s.flex_direction = taffy::FlexDirection::Column;
        s.align_items = style.text_align;
    }
    if let Some(fd) = style.flex_direction {
        s.flex_direction = fd;
    }
    if let Some(fw) = style.flex_wrap {
        s.flex_wrap = fw;
    } else if style.display == Display::Inline {
        s.flex_direction = taffy::FlexDirection::Row;
        s.flex_wrap = taffy::FlexWrap::Wrap;
    } else {
        s.flex_wrap = taffy::FlexWrap::NoWrap;
    }
    s.size = taffy::Size {
        width: dimension(style.width),
        height: dimension(style.height),
    };
    // Tell taffy's layout algorithm about computed overflow, not just our
    // paint-time clips: a flex/grid automatic minimum depends on the relevant
    // axis. Overflow propagated from html/body belongs to the viewport and
    // must leave the source element's own layout overflow visible.
    if style.overflow_hidden && !style.overflow_propagated_to_viewport {
        s.overflow = taffy::Point {
            x: if style.overflow_scroll_x {
                taffy::style::Overflow::Hidden
            } else if style.clips_overflow_x() {
                taffy::style::Overflow::Clip
            } else {
                taffy::style::Overflow::Visible
            },
            y: if style.overflow_scroll_y {
                taffy::style::Overflow::Hidden
            } else if style.clips_overflow_y() {
                taffy::style::Overflow::Clip
            } else {
                taffy::style::Overflow::Visible
            },
        };
    }
    s.min_size = taffy::Size {
        width: dimension(style.min_width),
        height: dimension(style.min_height),
    };
    s.max_size = taffy::Size {
        width: dimension(style.max_width),
        height: dimension(style.max_height),
    };
    // Two definite replaced axes size independently of the preferred ratio.
    // Keep the decoded ratio in LayoutStyle for object fitting, but do not let
    // Taffy transfer min/max constraints to the other authored axis. Percentage
    // and calc axes must retain their ratio until their basis is resolved.
    let definite_replaced_axes = style.has_replaced_sizing
        && matches!(style.width, Dimension::Px(_))
        && matches!(style.height, Dimension::Px(_))
        && style.size_expression(0).is_none()
        && style.size_expression(1).is_none();
    if !definite_replaced_axes {
        if let Some(ar) = style.aspect_ratio {
            if ar.is_finite() && ar > 0.0 {
                s.aspect_ratio = Some(ar);
            }
        }
    }
    if style.ignores_used_box_sizes() {
        s.size = taffy::Size {
            width: taffy::Dimension::auto(),
            height: taffy::Dimension::auto(),
        };
        s.min_size = taffy::Size {
            width: taffy::Dimension::auto(),
            height: taffy::Dimension::auto(),
        };
        s.max_size = taffy::Size {
            width: taffy::Dimension::auto(),
            height: taffy::Dimension::auto(),
        };
        s.aspect_ratio = None;
    }
    if style.display != Display::Block {
        if let Some(ai) = style.align_items {
            s.align_items = Some(ai);
        }
    } else if !promote_for_alignment {
        // `align-items` has no effect on a block formatting context.
        s.align_items = None;
    }
    s.justify_items = style.justify_items;
    s.align_self = style.align_self;
    s.justify_self = style.justify_self;
    s.align_content = style.align_content;
    if let Some(jc) = style.justify_content {
        s.justify_content = Some(jc);
    } else if style.is_inline_block {
        // Taffy's inline-box stand-in is a wrapping flex row. `text-align`
        // aligns each line of an inline-block's internal formatting context;
        // map that inherited value onto the row axis without affecting how
        // the atomic box itself participates in its parent's inline flow.
        s.justify_content = match style.text_align {
            Some(taffy::AlignItems::CENTER) => Some(taffy::JustifyContent::CENTER),
            Some(taffy::AlignItems::FLEX_END) => Some(taffy::JustifyContent::FLEX_END),
            _ => None,
        };
    }
    if let Some(fg) = style.flex_grow {
        s.flex_grow = fg;
    }
    if let Some(fs) = style.flex_shrink {
        s.flex_shrink = fs;
    }
    if let Some(calc) = &style.flex_basis_calc {
        s.flex_basis = calc.flex_basis_dimension();
    } else if style.flex_basis != Dimension::Auto {
        s.flex_basis = dimension(style.flex_basis);
    }

    // Grid container tracks and gaps. Numeric repeat() values are expanded
    // during parsing, while auto-fill/auto-fit remain native taffy repetition
    // components so their count can use the final container size. The 0.7-era
    // fr->Auto row workaround (which stopped `minmax(0,1fr)` image rows from
    // collapsing to a sliver) is gone: taffy 0.12 treats an in-flow child's
    // vertical available space as indefinite, so fr rows of an auto-height grid
    // size to their content the way real CSS does.
    if style.display == Display::Grid {
        if let Some(grid) = style.grid() {
            if !grid.grid_template_columns.is_empty() {
                s.grid_template_columns = grid.grid_template_columns.clone();
            }
            if !grid.grid_template_rows.is_empty() {
                s.grid_template_rows = grid.grid_template_rows.clone();
            }
            if !grid.grid_auto_columns.is_empty() {
                s.grid_auto_columns = grid.grid_auto_columns.clone();
            }
            if !grid.grid_auto_rows.is_empty() {
                s.grid_auto_rows = grid.grid_auto_rows.clone();
            }
            if let Some(flow) = grid.grid_auto_flow {
                s.grid_auto_flow = flow;
            }
        }
    }
    let cg = style.column_gap.unwrap_or(0.0);
    let rg = style.row_gap.unwrap_or(0.0);
    s.gap = taffy::Size {
        width: taffy::style::LengthPercentage::length(cg),
        height: taffy::style::LengthPercentage::length(rg),
    };

    // Grid item placement (resolved from grid-area names or explicit lines).
    // `GridPlacement` is no longer `Copy` in taffy 0.12 (it can carry a named
    // line), so clone out of the borrowed style.
    if let Some(grid) = style.grid() {
        if let Some(gc) = &grid.grid_column {
            s.grid_column = gc.clone();
        }
        if let Some(gr) = &grid.grid_row {
            s.grid_row = gr.clone();
        }
    }

    // Positioning. Absolute/fixed take the box out of flow.
    if let Some(pos) = style.position {
        s.position = pos;
        if !style.position_sticky {
            let inset = style.inset();
            s.inset = taffy::Rect {
                top: inset_lpa(inset[0]),
                right: inset_lpa(inset[1]),
                bottom: inset_lpa(inset[2]),
                left: inset_lpa(inset[3]),
            };
        }
    }

    s.margin = rect_auto(style.margin, style.margin_auto);
    s.padding = rect_lp_percent(style.padding, style.padding_percent());
    s.border = rect_lp(style.border);
    if style.ignores_used_box_sizes() {
        // Block-axis margins on an ordinary non-replaced inline neither move
        // nor size its fragment. Padding and border do paint around the raw
        // font box, but they protrude outside the CSS line-height rather than
        // increasing line advance. Keep them in LayoutStyle for fragment
        // synthesis/paint and remove them only from this Taffy line surrogate.
        s.margin.top = taffy::LengthPercentageAuto::length(0.0);
        s.margin.bottom = taffy::LengthPercentageAuto::length(0.0);
        s.padding.top = taffy::LengthPercentage::length(0.0);
        s.padding.bottom = taffy::LengthPercentage::length(0.0);
        s.border.top = taffy::LengthPercentage::length(0.0);
        s.border.bottom = taffy::LengthPercentage::length(0.0);
    }
    s
}

fn inset_lpa(v: Option<Dimension>) -> taffy::style::LengthPercentageAuto {
    match v {
        Some(Dimension::Px(px)) => taffy::style::LengthPercentageAuto::length(px),
        Some(Dimension::Percent(p)) => taffy::style::LengthPercentageAuto::percent(p),
        // Relative units are resolved to Px before layout; unresolved leftovers
        // and `auto`/absent both map to Auto.
        _ => taffy::style::LengthPercentageAuto::auto(),
    }
}

fn dimension(v: Dimension) -> taffy::style::Dimension {
    match v {
        Dimension::Px(px) => taffy::style::Dimension::length(px),
        Dimension::Percent(p) => taffy::style::Dimension::percent(p),
        Dimension::Auto => taffy::style::Dimension::auto(),
        // Relative units are resolved to Px before layout; if one slips
        // through unresolved, fall back to its raw magnitude (em/rem ~16px)
        // rather than panicking.
        Dimension::Em(v) | Dimension::Rem(v) => taffy::style::Dimension::length(v * 16.0),
        Dimension::Ex(v) => taffy::style::Dimension::length(v * 16.0 * 0.528_320_3),
        Dimension::Vw(v) | Dimension::Vh(v) | Dimension::Vmin(v) | Dimension::Vmax(v) => {
            taffy::style::Dimension::length(v)
        }
    }
}

fn rect_lp(e: Edges) -> taffy::Rect<taffy::style::LengthPercentage> {
    taffy::Rect {
        top: taffy::style::LengthPercentage::length(e.top),
        right: taffy::style::LengthPercentage::length(e.right),
        bottom: taffy::style::LengthPercentage::length(e.bottom),
        left: taffy::style::LengthPercentage::length(e.left),
    }
}

fn rect_lp_percent(
    e: Edges,
    percent: [Option<f32>; 4],
) -> taffy::Rect<taffy::style::LengthPercentage> {
    let side = |value, percent| match percent {
        Some(percent) => taffy::style::LengthPercentage::percent(percent),
        None => taffy::style::LengthPercentage::length(value),
    };
    taffy::Rect {
        top: side(e.top, percent[0]),
        right: side(e.right, percent[1]),
        bottom: side(e.bottom, percent[2]),
        left: side(e.left, percent[3]),
    }
}

fn rect_auto(e: Edges, auto: [bool; 4]) -> taffy::Rect<taffy::style::LengthPercentageAuto> {
    let side = |value, is_auto| {
        if is_auto {
            taffy::style::LengthPercentageAuto::auto()
        } else {
            taffy::style::LengthPercentageAuto::length(value)
        }
    };
    taffy::Rect {
        top: side(e.top, auto[0]),
        right: side(e.right, auto[1]),
        bottom: side(e.bottom, auto[2]),
        left: side(e.left, auto[3]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_starts_preserve_overlapping_runs_and_sparse_ids() {
        use obscura_dom::tree::NodeId;
        let mut starts = AnimationStarts::default();
        for i in 0..128 {
            starts.record(NodeId::new(i), 1., true);
            starts.record(NodeId::new(i + 140), 2., true);
        }
        assert!(starts.sparse.is_empty());
        starts.record(NodeId::new(135), 3., true);
        for i in (128..280).step_by(4) {
            starts.record(NodeId::new(i), 4., false);
        }
        assert_eq!(starts.remove(&NodeId::new(135)), Some(3.));
        assert_eq!(starts.remove(&NodeId::new(140)), Some(2.));
        starts.record(NodeId::new(140), 5., true);
        assert_eq!(starts.remove(&NodeId::new(140)), Some(5.));
        assert_eq!(starts.remove(&NodeId::new(140)), None);
    }

    #[test]
    fn animation_scope_coalescing_preserves_birth_times_and_cleanup() {
        let tree = obscura_dom::parse_html("<div id=root><b id=first></b><i id=last></i></div>");
        let root = tree.get_element_by_id("root").unwrap();
        let first = tree.get_element_by_id("first").unwrap();
        let last = tree.get_element_by_id("last").unwrap();
        let mut state = AnimationTimelineState::default();
        state.note_subtree_start_candidate(root, 1.);
        state.note_start_candidate(first, 1.);
        state.note_subtree_start_candidate(root, 2.);
        state.note_subtree_start_candidate(root, f32::NAN);
        state.materialize_start_candidates(&tree);
        assert_eq!(state.start_candidates.remove(&first), Some(1.));
        assert_eq!(state.start_candidates.remove(&last), Some(2.));
        assert_eq!(state.start_candidates.remove(&root), Some(2.));
        assert!(!state.has_pending_start_candidates());
        state.note_subtree_start_candidate(first, 3.);
        state.note_subtree_start_candidate(root, 4.);
        state.retain_nodes(|id| id == first);
        state.remove_subtree([&first]);
        assert!(!state.has_pending_start_candidates());
        state.note_subtree_start_candidate(root, 5.);
        assert!(state.has_pending_start_candidates());
        state.clear_start_candidates();
        assert!(!state.has_pending_start_candidates());
    }

    #[test]
    fn animation_starts_keep_direct_epochs_across_sparse_edits_and_reuse() {
        use obscura_dom::tree::NodeId;
        let mut starts = AnimationStarts::default();
        let distant = NodeId::new(u32::MAX);
        starts.record(NodeId::new(10), 1., true);
        starts.record(distant, 2., true);
        starts.record(NodeId::new(18), 3., true);
        assert_eq!(starts.runs[0].slots.len(), 1);
        for i in 10..=20 { starts.record(NodeId::new(i), 4., false); }
        assert_eq!(starts.remove(&NodeId::new(10)), Some(1.));
        assert_eq!(starts.remove(&NodeId::new(18)), Some(3.));
        assert_eq!(starts.remove(&NodeId::new(18)), None);
        starts.record(NodeId::new(11), 5., true);
        starts.retain(&mut |id| id == distant || id == NodeId::new(11));
        assert_eq!(starts.remove(&distant), Some(2.));
        assert_eq!(starts.remove(&NodeId::new(11)), Some(5.));
        assert!(starts.is_empty());
        starts.record(NodeId::new(2), 6., true);
        starts.clear();
        assert!(starts.is_empty());
        starts.record(distant, 7., true);
        starts.record(NodeId::new(0), 8., true);
        assert_eq!(starts.runs[0].slots.len(), 1);
        assert_eq!(starts.remove(&distant), Some(7.));
        assert_eq!(starts.remove(&NodeId::new(0)), Some(8.));
    }

    fn make_box(display: Display, w: f32, h: f32) -> LayoutStyle {
        LayoutStyle {
            display,
            width: Dimension::Px(w),
            height: Dimension::Px(h),
            ..Default::default()
        }
    }

    #[test]
    fn block_children_stack_vertically() {
        // A 1000px-wide viewport, two fixed-size block children: they should
        // stack top-to-bottom at the expected y offsets.
        let root = LayoutNode {
            style: make_box(Display::Block, 1000.0, 800.0),
            text: None,
            children: vec![
                LayoutNode::leaf(make_box(Display::Block, 1000.0, 50.0)),
                LayoutNode::leaf(make_box(Display::Block, 1000.0, 30.0)),
            ],
        };
        let out = layout(&root, (1000.0, 800.0));
        assert_eq!(out.border_box.width, 1000.0);
        assert_eq!(out.children.len(), 2);
        assert_eq!(out.children[0].border_box.height, 50.0);
        assert_eq!(out.children[1].border_box.height, 30.0);
        // Second block begins where the first ended.
        assert!(
            (out.children[1].border_box.y - out.children[0].border_box.y).abs()
                >= out.children[0].border_box.height - 0.01,
            "blocks should stack: c0.y={} c1.y={}",
            out.children[0].border_box.y,
            out.children[1].border_box.y
        );
    }

    #[test]
    fn grid_calc_tracks_resolve_against_container_width() {
        let grid = crate::style::compute_style(
            "div",
            Some(
                "display:grid;width:1440px;height:20px;\
                 grid-template-columns:\
                 minmax(0,calc((100% - (50rem + 20vw))/2)) 1fr \
                 minmax(0,calc((100% - (50rem + 20vw))/2))",
            ),
        );
        let child = || {
            LayoutNode::leaf(crate::style::compute_style(
                "div",
                Some("display:block;height:10px"),
            ))
        };
        let output = layout(
            &LayoutNode {
                style: grid.clone(),
                text: None,
                children: vec![child(), child(), child()],
            },
            (1440.0, 100.0),
        );

        assert!((output.children[0].border_box.width - 176.0).abs() < 0.01);
        assert!((output.children[1].border_box.x - 176.0).abs() < 0.01);
        assert!((output.children[1].border_box.width - 1088.0).abs() < 0.01);

        let resized = layout(
            &LayoutNode {
                style: grid,
                text: None,
                children: vec![child(), child(), child()],
            },
            (1000.0, 100.0),
        );
        assert!((resized.children[0].border_box.width - 220.0).abs() < 0.01);
        assert!((resized.children[1].border_box.x - 220.0).abs() < 0.01);
        assert!((resized.children[1].border_box.width - 1000.0).abs() < 0.01);
    }

    #[test]
    fn block_auto_margins_absorb_horizontal_free_space() {
        let centered = LayoutStyle {
            display: Display::Block,
            width: Dimension::Px(300.0),
            height: Dimension::Px(40.0),
            margin_auto: [false, true, false, true],
            ..Default::default()
        };
        let pushed_end = LayoutStyle {
            display: Display::Block,
            width: Dimension::Px(200.0),
            height: Dimension::Px(40.0),
            margin: Edges {
                right: 50.0,
                ..Default::default()
            },
            margin_auto: [false, false, false, true],
            ..Default::default()
        };
        let root = LayoutNode {
            style: make_box(Display::Block, 900.0, 200.0),
            text: None,
            children: vec![LayoutNode::leaf(centered), LayoutNode::leaf(pushed_end)],
        };
        let out = layout(&root, (900.0, 200.0));
        assert!((out.children[0].border_box.x - 300.0).abs() < 0.01);
        assert!((out.children[1].border_box.x - 650.0).abs() < 0.01);
    }

    #[test]
    fn negative_flex_margin_overlays_without_shifting_items() {
        let main = make_box(Display::Block, 900.0, 200.0);
        let sidebar = LayoutStyle {
            display: Display::Flex,
            width: Dimension::Px(225.0),
            height: Dimension::Px(180.0),
            margin: Edges {
                left: -900.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let root = LayoutNode {
            style: make_box(Display::Flex, 900.0, 220.0),
            text: None,
            children: vec![LayoutNode::leaf(main), LayoutNode::leaf(sidebar)],
        };
        let out = layout(&root, (900.0, 220.0));
        assert!(
            out.children[0].border_box.x.abs() < 0.01,
            "main shifted to {:?}",
            out.children[0].border_box
        );
        assert!(
            out.children[1].border_box.x.abs() < 0.01,
            "overlay shifted to {:?}",
            out.children[1].border_box
        );
    }

    #[test]
    fn flex_row_lays_out_horizontally() {
        let root = LayoutNode {
            style: LayoutStyle {
                display: Display::Flex,
                width: Dimension::Px(600.0),
                height: Dimension::Px(100.0),
                ..Default::default()
            },
            text: None,
            children: vec![
                LayoutNode::leaf(make_box(Display::Block, 200.0, 100.0)),
                LayoutNode::leaf(make_box(Display::Block, 200.0, 100.0)),
            ],
        };
        let out = layout(&root, (600.0, 400.0));
        assert_eq!(out.border_box.width, 600.0);
        assert_eq!(out.children.len(), 2);
        // In a row the second child is to the right of the first.
        assert!(
            out.children[1].border_box.x > out.children[0].border_box.x,
            "flex row should place children horizontally: c0.x={} c1.x={}",
            out.children[0].border_box.x,
            out.children[1].border_box.x
        );
    }

    #[test]
    fn padding_expands_content_box_but_not_border_box() {
        let content_box = LayoutNode {
            style: LayoutStyle {
                display: Display::Block,
                width: Dimension::Px(100.0),
                height: Dimension::Px(100.0),
                padding: Edges {
                    top: 10.0,
                    right: 10.0,
                    bottom: 10.0,
                    left: 10.0,
                },
                ..Default::default()
            },
            text: None,
            children: vec![],
        };
        let content_out = layout(&content_box, (1000.0, 800.0));
        assert_eq!(content_out.border_box.width, 120.0);

        let mut border_box = content_box;
        border_box.style.box_sizing = BoxSizing::BorderBox;
        let border_out = layout(&border_box, (1000.0, 800.0));
        assert_eq!(border_out.border_box.width, 100.0);
    }
}
