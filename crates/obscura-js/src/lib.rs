pub mod cdp_watchdog;
pub mod frame;
pub(crate) mod frame_modules;
mod import_map;
pub mod indexed_db;
pub mod markdown;
pub mod module_loader;
pub mod ops;
pub mod runtime;
pub mod v8_flags;
mod write_stream;

#[cfg(test)]
mod frame_modules_tests;
#[cfg(test)]
mod indexed_db_tests;
#[cfg(all(test, feature = "render"))]
mod namespaced_attribute_tests;
#[cfg(all(test, feature = "render"))]
mod inner_text_tests;
#[cfg(test)]
mod webcrypto_tests;

pub use markdown::HTML_TO_MARKDOWN_JS;
pub use v8_flags::set_v8_flags;

// Screenshot rasterization (PNG bytes and straight RGBA buffers) from the
// render layer. Available when the render feature (which enables
// obscura-render/paint) is compiled in.
#[cfg(feature = "render")]
pub use obscura_render::{
    configure_font_directories,
    paint_dom_scrolled_at_animation_time_with_surface_color_and_resources, pixmap_into_rgba,
    screenshot_png, screenshot_png_scrolled,
    screenshot_png_scrolled_at_animation_time,
    screenshot_png_scrolled_at_animation_time_with_surface_color,
    screenshot_png_scrolled_at_animation_time_with_surface_color_and_resources,
    validate_capture_region, AnimationSample, AnimationSampleMode, AnimationSampleTime,
    CaptureError, CaptureRegion, CssMediaType, ImageRequestProfile, RenderResourceCache,
    MAX_CAPTURE_DIMENSION, MAX_CAPTURE_PIXELS,
};

#[cfg(feature = "render")]
pub use obscura_render::dom::document_may_use_font_families;
