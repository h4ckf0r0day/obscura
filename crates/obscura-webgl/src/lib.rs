//! Experimental Linux WebGL backend with partial WebGL 2 support.
//!
//! The native-webgl Cargo feature compiles the JavaScript binding. Runtime use
//! also requires OBSCURA_WEBGL_ENABLE=1, OBSCURA_WEBGL_HELPER pointing to the
//! obscura-webgl-helper executable, and OBSCURA_WEBGL_RUNTIME_DIR containing
//! the five ANGLE/SwiftShader runtime files. The helper needs bubblewrap and
//! Linux user namespaces. Ordinary pages do not start it or load graphics
//! libraries; each WebGL context starts a separate sandboxed helper on demand.
//!
//! OBSCURA_WEBGL_BACKEND defaults to software. On Linux, auto tries a
//! sandboxed AMD RADV session first. radv requires it and disables fallback.
//! The browser never switches the device of an existing context.
//!
//! The backend caps context count, memory, command sizes and helper CPU time.
//! It retains at most four contexts per document; removing a canvas does not
//! free its context while the document is alive.
//! Software sessions request a single allowed CPU before starting the driver.
//! The five-second CPU budget is cumulative for each helper, so long-running
//! graphics pages can lose their context. WebGL 2 starts an ES 3 context
//! with GLSL ES 3.00, vertex array objects and instanced drawing. 3D
//! textures and video texture sources remain unsupported. The JavaScript binding
//! exposes only capabilities and extensions backed by the native runtime.
//!
//! Session is the bounded command API used by the browser binding; probe
//! validates a runtime directory without creating a browser page.

#[cfg(target_os = "linux")]
mod process;
#[cfg(target_os = "linux")]
pub use process::probe;
pub mod protocol;
#[cfg(target_os = "linux")]
pub use process::render;
#[cfg(target_os = "linux")]
pub use process::{BatchResult, CommandError, Session, WebGlAttributes};
