use anyhow::{Context as _, Result, ensure};
use libloading::Library;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

type Handle = *mut c_void;
#[path = "native_queries.rs"]
mod queries;

type MatrixUpload = unsafe extern "C" fn(i32, i32, u8, *const f32);
const NONE: i32 = 0x3038;
const ROBUST_INIT: i32 = 0x3453;

#[derive(Debug)]
pub(crate) struct GlError(pub(crate) u32);
impl std::fmt::Display for GlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "graphics operation failed: GL {:#x}", self.0)
    }
}
impl std::error::Error for GlError {}

// The library outlives this guard, including cleanup after partial initialization.
struct Session {
    display: Handle,
    context: Handle,
    surface: Handle,
    make_current: unsafe extern "C" fn(Handle, Handle, Handle, Handle) -> u32,
    destroy_context: unsafe extern "C" fn(Handle, Handle) -> u32,
    destroy_surface: unsafe extern "C" fn(Handle, Handle) -> u32,
    terminate: unsafe extern "C" fn(Handle) -> u32,
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            (self.make_current)(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if !self.surface.is_null() {
                (self.destroy_surface)(self.display, self.surface);
            }
            if !self.context.is_null() {
                (self.destroy_context)(self.display, self.context);
            }
            (self.terminate)(self.display);
        }
    }
}

static CONTEXT_ACTIVE: AtomicBool = AtomicBool::new(false);
struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        CONTEXT_ACTIVE.store(false, Ordering::Release);
    }
}

/// One thread-bound context per helper. Raw handles never cross the process boundary.
pub(crate) struct Context {
    // Native resources must be destroyed before unloading any of their code.
    _session: Session,
    _gles: Library,
    _egl: Library,
    _vulkan: Library,
    _lease: Lease,
    pub(crate) get_proc: unsafe extern "C" fn(*const c_char) -> *const c_void,
    pub(crate) version: String,
    pub(crate) renderer: String,
    config: Handle,
    create_surface: unsafe extern "C" fn(Handle, Handle, *const i32) -> Handle,
    query_api: QueryApi,
    alpha: bool,
    stencil_drawing_buffer: Option<StencilDrawingBuffer>,
    color_write_mask: [bool; 4],
    width: u32,
    height: u32,
    byte_len: usize,
    clear_color: unsafe extern "C" fn(f32, f32, f32, f32),
    clear_buffer: unsafe extern "C" fn(u32),
    gl_flush: unsafe extern "C" fn(),
    gl_finish: unsafe extern "C" fn(),
    read: unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void),
    error: unsafe extern "C" fn() -> u32,
    shaders: HashMap<u32, Shader>,
    shader_source_bytes: usize,
    last_shader_id: u32,
    shader_api: ShaderApi,
    programs: HashMap<u32, Program>,
    last_program_id: u32,
    program_api: ProgramApi,
    current_program: u32,
    buffers: HashMap<u32, Buffer>,
    buffer_bytes: usize,
    last_buffer_id: u32,
    vertex_api: VertexApi,
    instancing: Option<Instancing>,
    uniform_blocks: Option<uniform_blocks::UniformBlocks>,
    feedback: Option<feedback::Feedback>,
    syncs: Option<sync::Syncs>,
    occlusion: Option<occlusion::OcclusionQueries>,
    vertex_arrays: Option<VertexArrays>,
    webgl2: bool,
    webgl2_tex: Option<WebGl2TextureApi>,
    webgl2_fb: Option<WebGl2FramebufferApi>,
    webgl2_attrib_i: Option<WebGl2VertexAttribI>,
    textures: HashMap<u32, ImageStorage>,
    texture_bytes: usize,
    last_texture_id: u32,
    texture_units: Vec<u32>,
    cube_units: Vec<u32>,
    texture_3d_units: Vec<u32>,
    texture_2d_array_units: Vec<u32>,
    texture_api: TextureApi,
    framebuffers: HashMap<u32, Framebuffer>,
    current_framebuffer: u32,
    current_read_framebuffer: u32,
    framebuffer_override: u32,
    last_framebuffer_id: u32,
    framebuffer_api: FramebufferApi,
    depth_buffers: HashMap<u32, ImageStorage>,
    depth_bytes: usize,
    last_depth_id: u32,
    depth_api: DepthApi,
    blend_api: BlendApi,
    raster_api: RasterApi,
    enable: unsafe extern "C" fn(u32),
    disable: unsafe extern "C" fn(u32),
}

struct StencilDrawingBuffer {
    framebuffer: u32,
    color: u32,
    stencil: u32,
}

struct ImageStorage {
    native: u32,
    bytes: usize,
    attachments: usize,
    deleted: bool,
    extent: [u32; 2],
    format: u32,
    mip_levels: Option<Box<[u32; 12]>>,
    cube_sizes: [u32; 6],
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorAttachment {
    None,
    Texture(u32),
    Renderbuffer(u32),
}
struct Framebuffer {
    native: u32,
    color: ColorAttachment,
    depth: u32,
    stencil: u32,
    depth_stencil: u32,
    status_override: u32,
}
struct DepthApi {
    parameter: unsafe extern "C" fn(u32, u32, *mut i32),
    create: unsafe extern "C" fn(i32, *mut u32),
    delete: unsafe extern "C" fn(i32, *const u32),
    bind: unsafe extern "C" fn(u32, u32),
    storage: unsafe extern "C" fn(u32, u32, i32, i32),
    function: unsafe extern "C" fn(u32),
    mask: unsafe extern "C" fn(u8),
    clear: unsafe extern "C" fn(f32),
}
struct BlendApi {
    function: unsafe extern "C" fn(u32, u32, u32, u32),
    equation: unsafe extern "C" fn(u32, u32),
    color: unsafe extern "C" fn(f32, f32, f32, f32),
}
struct RasterApi {
    depth_range: unsafe extern "C" fn(f32, f32),
    hint: unsafe extern "C" fn(u32, u32),
    line_width: unsafe extern "C" fn(f32),
    polygon_offset: unsafe extern "C" fn(f32, f32),
    sample_coverage: unsafe extern "C" fn(f32, u8),
    scissor: unsafe extern "C" fn(i32, i32, i32, i32),
    color_mask: unsafe extern "C" fn(u8, u8, u8, u8),
    cull_face: unsafe extern "C" fn(u32),
    front_face: unsafe extern "C" fn(u32),
}
struct FramebufferApi {
    attachment_parameter: unsafe extern "C" fn(u32, u32, u32, *mut i32),
    create: unsafe extern "C" fn(i32, *mut u32),
    delete: unsafe extern "C" fn(i32, *const u32),
    bind: unsafe extern "C" fn(u32, u32),
    texture: unsafe extern "C" fn(u32, u32, u32, u32, i32),
    status: unsafe extern "C" fn(u32) -> u32,
    renderbuffer: unsafe extern "C" fn(u32, u32, u32, u32),
}

struct TextureApi {
    create: unsafe extern "C" fn(i32, *mut u32),
    delete: unsafe extern "C" fn(i32, *const u32),
    active: unsafe extern "C" fn(u32),
    bind: unsafe extern "C" fn(u32, u32),
    copy: unsafe extern "C" fn(u32, i32, u32, i32, i32, i32, i32, i32),
    copy_sub: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, i32, i32),
    image: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    sub_image: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    parameter: unsafe extern "C" fn(u32, u32, i32),
    generate_mipmap: unsafe extern "C" fn(u32),
}

struct Shader {
    native: u32,
    source_bytes: usize,
    attachments: usize,
    deleted: bool,
}
struct Program {
    native: u32,
    shaders: Vec<u32>,
    deleted: bool,
}
struct Buffer {
    native: u32,
    bytes: usize,
    target: u32,
}
#[path = "uniform_blocks.rs"]
mod uniform_blocks;
#[path = "feedback.rs"]
mod feedback;
#[path = "native_sync.rs"]
mod sync;
#[path = "native_occlusion.rs"]
mod occlusion;
#[path = "vertex_arrays.rs"]
mod vertex_arrays;
use vertex_arrays::VertexArrays;

struct WebGl2TextureApi {
    tex_storage_2d: unsafe extern "C" fn(u32, i32, u32, i32, i32),
    tex_image_3d:
        unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    tex_sub_image_3d:
        unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
}

struct WebGl2FramebufferApi {
    blit: unsafe extern "C" fn(i32, i32, i32, i32, i32, i32, i32, i32, u32, u32),
    read_buffer: unsafe extern "C" fn(u32),
}

struct WebGl2VertexAttribI {
    i4iv: unsafe extern "C" fn(u32, *const i32),
    i4uiv: unsafe extern "C" fn(u32, *const u32),
}

struct Instancing {
    divisor: unsafe extern "C" fn(u32, u32),
    draw_arrays: unsafe extern "C" fn(u32, i32, i32, i32),
    draw_elements: unsafe extern "C" fn(u32, i32, u32, *const c_void, i32),
}
#[derive(Clone, Copy)]
struct BufferReadback {
    copy: unsafe extern "C" fn(u32, u32, isize, isize, isize),
    map_range: unsafe extern "C" fn(u32, isize, isize, u32) -> *mut c_void,
    unmap: unsafe extern "C" fn(u32) -> u8,
}
struct VertexApi {
    readback: Option<BufferReadback>,
    sub_data: unsafe extern "C" fn(u32, isize, isize, *const c_void),
    value: unsafe extern "C" fn(u32, *const f32),
    current_value: unsafe extern "C" fn(u32, u32, *mut f32),
    create: unsafe extern "C" fn(i32, *mut u32),
    delete: unsafe extern "C" fn(i32, *const u32),
    bind: unsafe extern "C" fn(u32, u32),
    data: unsafe extern "C" fn(u32, isize, *const c_void, u32),
    pointer: unsafe extern "C" fn(u32, i32, u32, u8, i32, *const c_void),
    enable: unsafe extern "C" fn(u32),
    disable: unsafe extern "C" fn(u32),
    draw: unsafe extern "C" fn(u32, i32, i32),
    draw_elements: unsafe extern "C" fn(u32, i32, u32, *const c_void),
    viewport: unsafe extern "C" fn(i32, i32, i32, i32),
}
struct ProgramApi {
    create: unsafe extern "C" fn() -> u32,
    attach: unsafe extern "C" fn(u32, u32),
    detach: unsafe extern "C" fn(u32, u32),
    validate: unsafe extern "C" fn(u32),
    link: unsafe extern "C" fn(u32),
    query: unsafe extern "C" fn(u32, u32, *mut i32),
    delete: unsafe extern "C" fn(u32),
    log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
    use_program: unsafe extern "C" fn(u32),
    bind_attrib: unsafe extern "C" fn(u32, u32, *const c_char),
    uniform_location: unsafe extern "C" fn(u32, *const c_char) -> i32,
    uniform1i: unsafe extern "C" fn(i32, i32),
    uniform4f: unsafe extern "C" fn(i32, f32, f32, f32, f32),
    uniform_matrix: [MatrixUpload; 3],
    webgl2_uniforms: Option<WebGl2Uniforms>,
}

struct WebGl2Uniforms {
    matrices: [[MatrixUpload; 3]; 3],
    unsigned: [unsafe extern "C" fn(i32, i32, *const u32); 4],
    get_unsigned: unsafe extern "C" fn(u32, i32, *mut u32),
}

struct QueryApi {
    integers: unsafe extern "C" fn(u32, *mut i32),
    floats: unsafe extern "C" fn(u32, *mut f32),
    booleans: unsafe extern "C" fn(u32, *mut u8),
    string: unsafe extern "C" fn(u32) -> *const u8,
    attrib_location: unsafe extern "C" fn(u32, *const c_char) -> i32,
    get_uniform_fv: unsafe extern "C" fn(u32, i32, *mut f32),
    get_uniform_iv: unsafe extern "C" fn(u32, i32, *mut i32),
    active_uniform: unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut i32, *mut u32, *mut c_char),
    active_attrib: unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut i32, *mut u32, *mut c_char),
    precision: unsafe extern "C" fn(u32, u32, *mut i32, *mut i32),
    uniform_float: [unsafe extern "C" fn(i32, i32, *const f32); 4],
    uniform_int: [unsafe extern "C" fn(i32, i32, *const i32); 4],
    clear_stencil: unsafe extern "C" fn(i32),
    stencil_mask: unsafe extern "C" fn(u32, u32),
    stencil_func: unsafe extern "C" fn(u32, u32, i32, u32),
    stencil_op: unsafe extern "C" fn(u32, u32, u32, u32),
}

struct ShaderApi {
    create: unsafe extern "C" fn(u32) -> u32,
    source: unsafe extern "C" fn(u32, i32, *const *const c_char, *const i32),
    compile: unsafe extern "C" fn(u32),
    query: unsafe extern "C" fn(u32, u32, *mut i32),
    delete: unsafe extern "C" fn(u32),
    log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
}

impl Context {
    pub(crate) fn new(directory: &Path, width: u32, height: u32) -> Result<Self> {
        Self::new_with_attributes(directory, width, height, true, false)
    }
    pub(crate) fn new_with_attributes(
        directory: &Path,
        width: u32,
        height: u32,
        alpha: bool,
        depth: bool,
    ) -> Result<Self> {
        Self::new_with_stencil(directory, width, height, alpha, depth, false)
    }
    pub(crate) fn new_with_stencil(
        directory: &Path, width: u32, height: u32, alpha: bool, depth: bool, stencil: bool,
    ) -> Result<Self> {
        Self::new_with_profile(directory, width, height, alpha, depth, stencil, false, false)
    }
    pub(crate) fn new_with_profile(
        directory: &Path, width: u32, height: u32, alpha: bool, depth: bool, stencil: bool, webgl2: bool,
        radv: bool,
    ) -> Result<Self> {
        ensure!(
            width > 0 && height > 0 && width <= 4096 && height <= 4096,
            "unsupported drawing-buffer dimensions"
        );
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .context("drawing-buffer dimensions overflow")?;
        ensure!(
            CONTEXT_ACTIVE
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok(),
            "this helper already owns a graphics context"
        );
        let lease = Lease;
        #[cfg(target_os = "linux")]
        crate::limits::apply()?;
        let directory = directory
            .canonicalize()
            .context("resolve runtime directory")?;
        for name in [
            "libEGL.so",
            "libGLESv2.so",
            "libvulkan.so.1",
            "libvk_swiftshader.so",
            "vk_swiftshader_icd.json",
        ] {
            ensure!(directory.join(name).is_file(), "runtime is missing {name}");
        }
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(directory.join("vk_swiftshader_icd.json"))?)
                .context("parse software driver manifest")?;
        ensure!(
            manifest["ICD"]["library_path"] == "./libvk_swiftshader.so",
            "unexpected software driver path"
        );
        // Set both loader generations before creating any thread or loading a driver.
        let driver = directory.join(if radv { "radv.json" } else { "vk_swiftshader_icd.json" });
        std::env::set_var("VK_DRIVER_FILES", &driver);
        std::env::set_var("VK_ICD_FILENAMES", &driver);
        std::env::remove_var("VK_INSTANCE_LAYERS");
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~all~");

        unsafe { Self::initialize(&directory, width, height, byte_len, lease, obscura_webgl::WebGlAttributes { alpha, depth, stencil }, webgl2, radv) }
    }

    unsafe fn initialize(
        directory: &Path,
        width: u32,
        height: u32,
        byte_len: usize,
        lease: Lease,
        attributes: obscura_webgl::WebGlAttributes,
        webgl2: bool,
        radv: bool,
    ) -> Result<Self> {
        let obscura_webgl::WebGlAttributes { alpha, depth, stencil } = attributes;
        let stencil_only = stencil && !depth;
        let surface_stencil = stencil && depth;
        let _vulkan =
            Library::new(directory.join("libvulkan.so.1")).context("load bundled Vulkan loader")?;
        let egl = Library::new(directory.join("libEGL.so")).context("load libEGL.so")?;
        let _gles = Library::new(directory.join("libGLESv2.so")).context("load libGLESv2.so")?;
        let get_proc = *egl
            .get::<unsafe extern "C" fn(*const c_char) -> *const c_void>(b"eglGetProcAddress\0")?;
        // Each signature below follows the EGL/GLES C ABI. All handles remain on
        // this thread and pixel output always points to a fixed, correctly sized buffer.
        macro_rules! proc {
            ($name:literal, $ty:ty) => {{
                let address = get_proc(concat!($name, "\0").as_ptr().cast());
                ensure!(!address.is_null(), "missing entry point {}", $name);
                std::mem::transmute::<*const c_void, $ty>(address)
            }};
        }
        let get_error = proc!("eglGetError", unsafe extern "C" fn() -> i32);
        macro_rules! egl_ok {
            ($value:expr, $operation:literal) => {
                ensure!($value != 0, "{} failed: EGL {:#x}", $operation, get_error())
            };
        }
        let platform = proc!(
            "eglGetPlatformDisplayEXT",
            unsafe extern "C" fn(u32, Handle, *const i32) -> Handle
        );
        let initialize = proc!(
            "eglInitialize",
            unsafe extern "C" fn(Handle, *mut i32, *mut i32) -> u32
        );
        let make_current = proc!(
            "eglMakeCurrent",
            unsafe extern "C" fn(Handle, Handle, Handle, Handle) -> u32
        );
        let destroy_context = proc!(
            "eglDestroyContext",
            unsafe extern "C" fn(Handle, Handle) -> u32
        );
        let destroy_surface = proc!(
            "eglDestroySurface",
            unsafe extern "C" fn(Handle, Handle) -> u32
        );
        let terminate = proc!("eglTerminate", unsafe extern "C" fn(Handle) -> u32);
        // Headless ANGLE Vulkan. Only request the SwiftShader device for
        // software sessions. RADV sees one render node and one system ICD.
        let attributes: &[i32] = if radv {
            &[0x3203, 0x3450, 0x348f, 0x34a5, NONE]
        } else {
            &[0x3203, 0x3450, 0x3209, 0x3487, 0x348f, 0x34a5, NONE]
        };
        let display = platform(0x3202, ptr::null_mut(), attributes.as_ptr());
        ensure!(
            !display.is_null(),
            "create ANGLE display failed: EGL {:#x}",
            get_error()
        );
        egl_ok!(
            initialize(display, ptr::null_mut(), ptr::null_mut()),
            "initialize"
        );
        let mut session = Session {
            display,
            context: ptr::null_mut(),
            surface: ptr::null_mut(),
            make_current,
            destroy_context,
            destroy_surface,
            terminate,
        };
        let query_string = proc!(
            "eglQueryString",
            unsafe extern "C" fn(Handle, i32) -> *const c_char
        );
        let extensions = query_string(display, 0x3055);
        ensure!(!extensions.is_null(), "missing EGL extensions");
        let extensions = CStr::from_ptr(extensions).to_str()?;
        for required in [
            "EGL_ANGLE_create_context_webgl_compatibility",
            "EGL_ANGLE_robust_resource_initialization",
            "EGL_ANGLE_create_context_client_arrays",
            "EGL_EXT_create_context_robustness",
        ] {
            ensure!(
                extensions
                    .split_ascii_whitespace()
                    .any(|extension| extension == required),
                "missing {required}"
            );
        }
        let bind_api = proc!("eglBindAPI", unsafe extern "C" fn(u32) -> u32);
        egl_ok!(bind_api(0x30a0), "bind GLES API");
        let choose_config = proc!(
            "eglChooseConfig",
            unsafe extern "C" fn(Handle, *const i32, *mut Handle, i32, *mut i32) -> u32
        );
        let mut config = ptr::null_mut();
        let mut count = 0;
        let config_attributes = [
            0x3033,
            1,
            0x3040,
            if webgl2 { 0x40 } else { 4 },
            0x3021,
            8,
            0x3024,
            8,
            0x3023,
            8,
            0x3022,
            8,
            0x3025,
            if depth { 16 } else { 0 },
            0x3026,
            if surface_stencil { 8 } else { 0 },
            NONE,
        ];
        egl_ok!(
            choose_config(
                display,
                config_attributes.as_ptr(),
                &mut config,
                1,
                &mut count
            ),
            "choose RGBA8 pbuffer"
        );
        ensure!(
            count == 1 && !config.is_null(),
            "no RGBA8 pbuffer configuration"
        );
        let config_attribute = proc!(
            "eglGetConfigAttrib",
            unsafe extern "C" fn(Handle, Handle, i32, *mut i32) -> u32
        );
        let accepts = |candidate| {
            [(0x3025, !depth), (0x3026, !surface_stencil), (0x3032, true)]
                .into_iter()
                .all(|(attribute, disabled)| {
                    if !disabled {
                        return true;
                    }
                    let mut value = 0;
                    config_attribute(display, candidate, attribute, &mut value) != 0 && value == 0
                })
        };
        if !accepts(config) {
            egl_ok!(
                choose_config(
                    display,
                    config_attributes.as_ptr(),
                    ptr::null_mut(),
                    0,
                    &mut count
                ),
                "count framebuffer configurations"
            );
            ensure!(
                (1..=256).contains(&count),
                "unsupported framebuffer configuration count"
            );
            let mut candidates = vec![ptr::null_mut(); count as usize];
            egl_ok!(
                choose_config(
                    display,
                    config_attributes.as_ptr(),
                    candidates.as_mut_ptr(),
                    count,
                    &mut count
                ),
                "choose framebuffer configuration"
            );
            config = candidates
                .into_iter()
                .take(count as usize)
                .find(|candidate| accepts(*candidate))
                .context("no exact framebuffer configuration")?;
        }
        let create_context = proc!(
            "eglCreateContext",
            unsafe extern "C" fn(Handle, Handle, Handle, *const i32) -> Handle
        );
        // Exact ES version, WebGL validation, initialized resources, no client arrays or version upgrade, robust access.
        let context_attributes = [
            0x3098,
            if webgl2 { 3 } else { 2 },
            0x33ac,
            1,
            ROBUST_INIT,
            1,
            0x3452,
            0,
            0x3483,
            0,
            0x30bf,
            1,
            NONE,
        ];
        session.context = create_context(
            display,
            config,
            ptr::null_mut(),
            context_attributes.as_ptr(),
        );
        ensure!(
            !session.context.is_null(),
            "create robust WebGL context failed: EGL {:#x}",
            get_error()
        );
        let create_surface = proc!(
            "eglCreatePbufferSurface",
            unsafe extern "C" fn(Handle, Handle, *const i32) -> Handle
        );
        session.surface = create_surface(
            display,
            config,
            [
                0x3057,
                if stencil_only { 1 } else { width as i32 },
                0x3056,
                if stencil_only { 1 } else { height as i32 },
                ROBUST_INIT,
                1,
                NONE,
            ]
            .as_ptr(),
        );
        ensure!(
            !session.surface.is_null(),
            "create initialized surface failed: EGL {:#x}",
            get_error()
        );
        egl_ok!(
            make_current(display, session.surface, session.surface, session.context),
            "make current"
        );
        let query_context = proc!(
            "eglQueryContext",
            unsafe extern "C" fn(Handle, Handle, i32, *mut i32) -> u32
        );
        let query_surface = proc!(
            "eglQuerySurface",
            unsafe extern "C" fn(Handle, Handle, i32, *mut i32) -> u32
        );
        let mut initialized = 0;
        egl_ok!(
            query_context(display, session.context, ROBUST_INIT, &mut initialized),
            "query context initialization"
        );
        ensure!(initialized == 1, "context initialization was not enabled");
        egl_ok!(
            query_surface(display, session.surface, ROBUST_INIT, &mut initialized),
            "query surface initialization"
        );
        ensure!(initialized == 1, "surface initialization was not enabled");
        let get_string = proc!("glGetString", unsafe extern "C" fn(u32) -> *const c_char);
        let version = get_string(0x1f02);
        let renderer = get_string(0x1f01);
        ensure!(
            !version.is_null() && !renderer.is_null(),
            "missing GL identity"
        );
        let version = CStr::from_ptr(version).to_str()?;
        let renderer = CStr::from_ptr(renderer).to_str()?;
        ensure!(
            version.starts_with(if webgl2 { "OpenGL ES 3.0 " } else { "OpenGL ES 2.0 " }),
            "unexpected GL version: {version}"
        );
        ensure!(
            if radv {
                renderer.contains("RADV") && renderer.contains("Vulkan")
            } else {
                renderer.contains("SwiftShader")
            },
            "unexpected renderer: {renderer}"
        );
        #[cfg(target_os = "linux")]
        if radv {
            crate::sandbox::restrict_radv_syscalls()?;
        } else {
            crate::sandbox::restrict_syscalls()?;
        }

        let clear_color = proc!("glClearColor", unsafe extern "C" fn(f32, f32, f32, f32));
        let clear_buffer = proc!("glClear", unsafe extern "C" fn(u32));
        let read = proc!(
            "glReadPixels",
            unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void)
        );
        let error = proc!("glGetError", unsafe extern "C" fn() -> u32);
        let shader_api = ShaderApi {
            create: proc!("glCreateShader", unsafe extern "C" fn(u32) -> u32),
            source: proc!(
                "glShaderSource",
                unsafe extern "C" fn(u32, i32, *const *const c_char, *const i32)
            ),
            compile: proc!("glCompileShader", unsafe extern "C" fn(u32)),
            query: proc!("glGetShaderiv", unsafe extern "C" fn(u32, u32, *mut i32)),
            delete: proc!("glDeleteShader", unsafe extern "C" fn(u32)),
            log: proc!(
                "glGetShaderInfoLog",
                unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char)
            ),
        };
        let program_api = ProgramApi {
            create: proc!("glCreateProgram", unsafe extern "C" fn() -> u32),
            attach: proc!("glAttachShader", unsafe extern "C" fn(u32, u32)),
            detach: proc!("glDetachShader", unsafe extern "C" fn(u32, u32)),
            validate: proc!("glValidateProgram", unsafe extern "C" fn(u32)),
            link: proc!("glLinkProgram", unsafe extern "C" fn(u32)),
            query: proc!("glGetProgramiv", unsafe extern "C" fn(u32, u32, *mut i32)),
            delete: proc!("glDeleteProgram", unsafe extern "C" fn(u32)),
            log: proc!(
                "glGetProgramInfoLog",
                unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char)
            ),
            use_program: proc!("glUseProgram", unsafe extern "C" fn(u32)),
            bind_attrib: proc!(
                "glBindAttribLocation",
                unsafe extern "C" fn(u32, u32, *const c_char)
            ),
            uniform_location: proc!(
                "glGetUniformLocation",
                unsafe extern "C" fn(u32, *const c_char) -> i32
            ),
            uniform1i: proc!("glUniform1i", unsafe extern "C" fn(i32, i32)),
            uniform4f: proc!("glUniform4f", unsafe extern "C" fn(i32, f32, f32, f32, f32)),
            uniform_matrix: [
                proc!("glUniformMatrix2fv", MatrixUpload),
                proc!("glUniformMatrix3fv", MatrixUpload),
                proc!("glUniformMatrix4fv", MatrixUpload),
            ],
            webgl2_uniforms: if webgl2 {
                Some(WebGl2Uniforms {
                    // First index selects columns, second selects rows.
                    matrices: [
                        [
                            proc!("glUniformMatrix2fv", MatrixUpload),
                            proc!("glUniformMatrix2x3fv", MatrixUpload),
                            proc!("glUniformMatrix2x4fv", MatrixUpload),
                        ],
                        [
                            proc!("glUniformMatrix3x2fv", MatrixUpload),
                            proc!("glUniformMatrix3fv", MatrixUpload),
                            proc!("glUniformMatrix3x4fv", MatrixUpload),
                        ],
                        [
                            proc!("glUniformMatrix4x2fv", MatrixUpload),
                            proc!("glUniformMatrix4x3fv", MatrixUpload),
                            proc!("glUniformMatrix4fv", MatrixUpload),
                        ],
                    ],
                    unsigned: [
                        proc!("glUniform1uiv", unsafe extern "C" fn(i32, i32, *const u32)),
                        proc!("glUniform2uiv", unsafe extern "C" fn(i32, i32, *const u32)),
                        proc!("glUniform3uiv", unsafe extern "C" fn(i32, i32, *const u32)),
                        proc!("glUniform4uiv", unsafe extern "C" fn(i32, i32, *const u32)),
                    ],
                    get_unsigned: proc!("glGetUniformuiv", unsafe extern "C" fn(u32, i32, *mut u32)),
                })
            } else {
                None
            },
        };
        let instancing = if webgl2 {
            Some(Instancing {
                divisor: proc!("glVertexAttribDivisor", unsafe extern "C" fn(u32, u32)),
                draw_arrays: proc!("glDrawArraysInstanced", unsafe extern "C" fn(u32, i32, i32, i32)),
                draw_elements: proc!("glDrawElementsInstanced", unsafe extern "C" fn(u32, i32, u32, *const c_void, i32)),
            })
        } else {
            None
        };
        let vertex_api = VertexApi {
            readback: if webgl2 {
                Some(BufferReadback {
                    copy: proc!("glCopyBufferSubData", unsafe extern "C" fn(u32, u32, isize, isize, isize)),
                    map_range: proc!(
                        "glMapBufferRange",
                        unsafe extern "C" fn(u32, isize, isize, u32) -> *mut c_void
                    ),
                    unmap: proc!("glUnmapBuffer", unsafe extern "C" fn(u32) -> u8),
                })
            } else {
                None
            },
            sub_data: proc!("glBufferSubData", unsafe extern "C" fn(u32, isize, isize, *const c_void)),
            create: proc!("glGenBuffers", unsafe extern "C" fn(i32, *mut u32)),
            delete: proc!("glDeleteBuffers", unsafe extern "C" fn(i32, *const u32)),
            bind: proc!("glBindBuffer", unsafe extern "C" fn(u32, u32)),
            data: proc!(
                "glBufferData",
                unsafe extern "C" fn(u32, isize, *const c_void, u32)
            ),
            pointer: proc!(
                "glVertexAttribPointer",
                unsafe extern "C" fn(u32, i32, u32, u8, i32, *const c_void)
            ),
            value: proc!("glVertexAttrib4fv", unsafe extern "C" fn(u32, *const f32)),
            current_value: proc!("glGetVertexAttribfv", unsafe extern "C" fn(u32, u32, *mut f32)),
            enable: proc!("glEnableVertexAttribArray", unsafe extern "C" fn(u32)),
            disable: proc!("glDisableVertexAttribArray", unsafe extern "C" fn(u32)),
            draw: proc!("glDrawArrays", unsafe extern "C" fn(u32, i32, i32)),
            draw_elements: proc!(
                "glDrawElements",
                unsafe extern "C" fn(u32, i32, u32, *const c_void)
            ),
            viewport: proc!("glViewport", unsafe extern "C" fn(i32, i32, i32, i32)),
        };
        let texture_api = TextureApi {
            copy: proc!("glCopyTexImage2D", unsafe extern "C" fn(u32, i32, u32, i32, i32, i32, i32, i32)),
            copy_sub: proc!("glCopyTexSubImage2D", unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, i32, i32)),
            create: proc!("glGenTextures", unsafe extern "C" fn(i32, *mut u32)),
            delete: proc!("glDeleteTextures", unsafe extern "C" fn(i32, *const u32)),
            active: proc!("glActiveTexture", unsafe extern "C" fn(u32)),
            bind: proc!("glBindTexture", unsafe extern "C" fn(u32, u32)),
            image: proc!(
                "glTexImage2D",
                unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void)
            ),
            sub_image: proc!(
                "glTexSubImage2D",
                unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void)
            ),
            parameter: proc!("glTexParameteri", unsafe extern "C" fn(u32, u32, i32)),
            generate_mipmap: proc!("glGenerateMipmap", unsafe extern "C" fn(u32)),
        };
        let framebuffer_api = FramebufferApi {
            attachment_parameter: proc!(
                "glGetFramebufferAttachmentParameteriv",
                unsafe extern "C" fn(u32, u32, u32, *mut i32)
            ),
            create: proc!("glGenFramebuffers", unsafe extern "C" fn(i32, *mut u32)),
            delete: proc!(
                "glDeleteFramebuffers",
                unsafe extern "C" fn(i32, *const u32)
            ),
            bind: proc!("glBindFramebuffer", unsafe extern "C" fn(u32, u32)),
            texture: proc!(
                "glFramebufferTexture2D",
                unsafe extern "C" fn(u32, u32, u32, u32, i32)
            ),
            status: proc!("glCheckFramebufferStatus", unsafe extern "C" fn(u32) -> u32),
            renderbuffer: proc!(
                "glFramebufferRenderbuffer",
                unsafe extern "C" fn(u32, u32, u32, u32)
            ),
        };
        let depth_api = DepthApi {
            parameter: proc!("glGetRenderbufferParameteriv", unsafe extern "C" fn(u32, u32, *mut i32)),
            create: proc!("glGenRenderbuffers", unsafe extern "C" fn(i32, *mut u32)),
            delete: proc!(
                "glDeleteRenderbuffers",
                unsafe extern "C" fn(i32, *const u32)
            ),
            bind: proc!("glBindRenderbuffer", unsafe extern "C" fn(u32, u32)),
            storage: proc!(
                "glRenderbufferStorage",
                unsafe extern "C" fn(u32, u32, i32, i32)
            ),
            function: proc!("glDepthFunc", unsafe extern "C" fn(u32)),
            mask: proc!("glDepthMask", unsafe extern "C" fn(u8)),
            clear: proc!("glClearDepthf", unsafe extern "C" fn(f32)),
        };
        let blend_api = BlendApi {
            function: proc!(
                "glBlendFuncSeparate",
                unsafe extern "C" fn(u32, u32, u32, u32)
            ),
            equation: proc!("glBlendEquationSeparate", unsafe extern "C" fn(u32, u32)),
            color: proc!("glBlendColor", unsafe extern "C" fn(f32, f32, f32, f32)),
        };
        let query = proc!("glGetIntegerv", unsafe extern "C" fn(u32, *mut i32));
        let pixel_storei = proc!("glPixelStorei", unsafe extern "C" fn(u32, i32));
        unsafe {
            // All IPC texture uploads are tightly packed rows (UNPACK_ALIGNMENT=1)
            // so 1-, 2-, and 3-byte formats (R8, RG8, RGB8) never overread.
            pixel_storei(0x0cf5, 1);
        }
        let mut units = 0;
        unsafe {
            query(0x8b4d, &mut units);
        }
        ensure!(
            unsafe { error() } == 0 && (1..=256).contains(&units),
            "invalid texture unit limit"
        );
        let mut context = Self {
            _session: session,
            _gles,
            _egl: egl,
            _vulkan,
            _lease: lease,
            get_proc,
            version: version.to_owned(),
            renderer: renderer.to_owned(),
            width,
            height,
            byte_len,
            clear_color,
            clear_buffer,
            gl_flush: proc!("glFlush", unsafe extern "C" fn()),
            gl_finish: proc!("glFinish", unsafe extern "C" fn()),
            read,
            error,
            shaders: HashMap::new(),
            shader_source_bytes: 0,
            last_shader_id: 0,
            shader_api,
            programs: HashMap::new(),
            last_program_id: 0,
            program_api,
            current_program: 0,
            buffers: HashMap::new(),
            buffer_bytes: 0,
            last_buffer_id: 0,
            vertex_api,
            instancing,
            uniform_blocks: if webgl2 {
                Some(uniform_blocks::UniformBlocks {
                    indices: proc!("glGetUniformIndices", unsafe extern "C" fn(u32, i32, *const *const c_char, *mut u32)),
                    properties: proc!("glGetActiveUniformsiv", unsafe extern "C" fn(u32, i32, *const u32, u32, *mut i32)),
                    bind_range: proc!("glBindBufferRange", unsafe extern "C" fn(u32, u32, u32, isize, isize)),
                    block_index: proc!("glGetUniformBlockIndex", unsafe extern "C" fn(u32, *const c_char) -> u32),
                    block_name: proc!("glGetActiveUniformBlockName", unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut c_char)),
                    block_property: proc!("glGetActiveUniformBlockiv", unsafe extern "C" fn(u32, u32, u32, *mut i32)),
                    binding: proc!("glUniformBlockBinding", unsafe extern "C" fn(u32, u32, u32)),
                })
            } else { None },
            feedback: if webgl2 {
                Some(feedback::Feedback {
                    create: proc!("glGenTransformFeedbacks", unsafe extern "C" fn(i32, *mut u32)),
                    delete: proc!("glDeleteTransformFeedbacks", unsafe extern "C" fn(i32, *const u32)),
                    bind: proc!("glBindTransformFeedback", unsafe extern "C" fn(u32, u32)),
                    bind_base: proc!("glBindBufferBase", unsafe extern "C" fn(u32, u32, u32)),
                    varyings: proc!("glTransformFeedbackVaryings", unsafe extern "C" fn(u32, i32, *const *const c_char, u32)),
                    varying: proc!("glGetTransformFeedbackVarying", unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut i32, *mut u32, *mut c_char)),
                    begin: proc!("glBeginTransformFeedback", unsafe extern "C" fn(u32)),
                    end: proc!("glEndTransformFeedback", unsafe extern "C" fn()),
                    pause: proc!("glPauseTransformFeedback", unsafe extern "C" fn()),
                    resume: proc!("glResumeTransformFeedback", unsafe extern "C" fn()),
                    pointer: proc!("glVertexAttribIPointer", unsafe extern "C" fn(u32, i32, u32, i32, *const c_void)),
                    draw_buffers: proc!("glDrawBuffers", unsafe extern "C" fn(i32, *const u32)),
                    names: HashMap::new(),
                    last: 0,
                })
            } else { None },
            syncs: if webgl2 { Some(sync::Syncs::new(
                proc!("glFenceSync", unsafe extern "C" fn(u32, u32) -> Handle),
                proc!("glDeleteSync", unsafe extern "C" fn(Handle)),
                proc!("glClientWaitSync", unsafe extern "C" fn(Handle, u32, u64) -> u32),
                proc!("glWaitSync", unsafe extern "C" fn(Handle, u32, u64)),
                proc!("glGetSynciv", unsafe extern "C" fn(Handle, u32, i32, *mut i32, *mut i32)),
            )) } else { None },
            occlusion: if webgl2 { Some(occlusion::OcclusionQueries::new(
                proc!("glGenQueries", unsafe extern "C" fn(i32, *mut u32)),
                proc!("glDeleteQueries", unsafe extern "C" fn(i32, *const u32)),
                proc!("glBeginQuery", unsafe extern "C" fn(u32, u32)),
                proc!("glEndQuery", unsafe extern "C" fn(u32)),
                proc!("glGetQueryObjectuiv", unsafe extern "C" fn(u32, u32, *mut u32)),
            )) } else { None },
            vertex_arrays: if webgl2 { Some(VertexArrays::new(
                proc!("glGenVertexArrays", unsafe extern "C" fn(i32, *mut u32)),
                proc!("glBindVertexArray", unsafe extern "C" fn(u32)),
                proc!("glDeleteVertexArrays", unsafe extern "C" fn(i32, *const u32)),
            )) } else { None },
            webgl2,
            webgl2_tex: if webgl2 {
                Some(WebGl2TextureApi {
                    tex_storage_2d: proc!(
                        "glTexStorage2D",
                        unsafe extern "C" fn(u32, i32, u32, i32, i32)
                    ),
                    tex_image_3d: proc!(
                        "glTexImage3D",
                        unsafe extern "C" fn(
                            u32,
                            i32,
                            i32,
                            i32,
                            i32,
                            i32,
                            i32,
                            u32,
                            u32,
                            *const c_void,
                        )
                    ),
                    tex_sub_image_3d: proc!(
                        "glTexSubImage3D",
                        unsafe extern "C" fn(
                            u32,
                            i32,
                            i32,
                            i32,
                            i32,
                            i32,
                            i32,
                            i32,
                            u32,
                            u32,
                            *const c_void,
                        )
                    ),
                })
            } else {
                None
            },
            webgl2_fb: if webgl2 {
                Some(WebGl2FramebufferApi {
                    blit: proc!(
                        "glBlitFramebuffer",
                        unsafe extern "C" fn(
                            i32, i32, i32, i32, i32, i32, i32, i32, u32, u32,
                        )
                    ),
                    read_buffer: proc!("glReadBuffer", unsafe extern "C" fn(u32)),
                })
            } else {
                None
            },
            webgl2_attrib_i: if webgl2 {
                Some(WebGl2VertexAttribI {
                    i4iv: proc!("glVertexAttribI4iv", unsafe extern "C" fn(u32, *const i32)),
                    i4uiv: proc!("glVertexAttribI4uiv", unsafe extern "C" fn(u32, *const u32)),
                })
            } else {
                None
            },
            textures: HashMap::new(),
            texture_bytes: 0,
            last_texture_id: 0,
            texture_units: vec![0; units as usize],
            cube_units: vec![0; units as usize],
            texture_3d_units: vec![0; units as usize],
            texture_2d_array_units: vec![0; units as usize],
            texture_api,
            framebuffers: HashMap::new(),
            current_framebuffer: 0,
            current_read_framebuffer: 0,
            framebuffer_override: 0,
            last_framebuffer_id: 0,
            framebuffer_api,
            depth_buffers: HashMap::new(),
            depth_bytes: 0,
            last_depth_id: 0,
            depth_api,
            blend_api,
            raster_api: RasterApi {
                depth_range: proc!("glDepthRangef", unsafe extern "C" fn(f32, f32)),
                hint: proc!("glHint", unsafe extern "C" fn(u32, u32)),
                line_width: proc!("glLineWidth", unsafe extern "C" fn(f32)),
                polygon_offset: proc!("glPolygonOffset", unsafe extern "C" fn(f32, f32)),
                sample_coverage: proc!("glSampleCoverage", unsafe extern "C" fn(f32, u8)),
                scissor: proc!("glScissor", unsafe extern "C" fn(i32, i32, i32, i32)),
                color_mask: proc!("glColorMask", unsafe extern "C" fn(u8, u8, u8, u8)),
                cull_face: proc!("glCullFace", unsafe extern "C" fn(u32)),
                front_face: proc!("glFrontFace", unsafe extern "C" fn(u32)),
            },
            config,
            create_surface,
            alpha,
            stencil_drawing_buffer: None,
            color_write_mask: [true; 4],
            query_api: QueryApi {
                integers: proc!("glGetIntegerv", unsafe extern "C" fn(u32, *mut i32)),
                floats: proc!("glGetFloatv", unsafe extern "C" fn(u32, *mut f32)),
                booleans: proc!("glGetBooleanv", unsafe extern "C" fn(u32, *mut u8)),
                string: proc!("glGetString", unsafe extern "C" fn(u32) -> *const u8),
                attrib_location: proc!(
                    "glGetAttribLocation",
                    unsafe extern "C" fn(u32, *const c_char) -> i32
                ),
                get_uniform_fv: proc!("glGetUniformfv", unsafe extern "C" fn(u32, i32, *mut f32)),
                get_uniform_iv: proc!("glGetUniformiv", unsafe extern "C" fn(u32, i32, *mut i32)),
                active_uniform: proc!(
                    "glGetActiveUniform",
                    unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut i32, *mut u32, *mut c_char)
                ),
                active_attrib: proc!(
                    "glGetActiveAttrib",
                    unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut i32, *mut u32, *mut c_char)
                ),
                precision: proc!(
                    "glGetShaderPrecisionFormat",
                    unsafe extern "C" fn(u32, u32, *mut i32, *mut i32)
                ),
                uniform_float: [
                    proc!("glUniform1fv", unsafe extern "C" fn(i32, i32, *const f32)),
                    proc!("glUniform2fv", unsafe extern "C" fn(i32, i32, *const f32)),
                    proc!("glUniform3fv", unsafe extern "C" fn(i32, i32, *const f32)),
                    proc!("glUniform4fv", unsafe extern "C" fn(i32, i32, *const f32)),
                ],
                uniform_int: [
                    proc!("glUniform1iv", unsafe extern "C" fn(i32, i32, *const i32)),
                    proc!("glUniform2iv", unsafe extern "C" fn(i32, i32, *const i32)),
                    proc!("glUniform3iv", unsafe extern "C" fn(i32, i32, *const i32)),
                    proc!("glUniform4iv", unsafe extern "C" fn(i32, i32, *const i32)),
                ],
                clear_stencil: proc!("glClearStencil", unsafe extern "C" fn(i32)),
                stencil_mask: proc!("glStencilMaskSeparate", unsafe extern "C" fn(u32, u32)),
                stencil_func: proc!("glStencilFuncSeparate", unsafe extern "C" fn(u32, u32, i32, u32)),
                stencil_op: proc!("glStencilOpSeparate", unsafe extern "C" fn(u32, u32, u32, u32)),
            },
            enable: proc!("glEnable", unsafe extern "C" fn(u32)),
            disable: proc!("glDisable", unsafe extern "C" fn(u32)),
        };
        if stencil_only {
            context.stencil_drawing_buffer = Some(context.allocate_stencil_drawing_buffer(width, height)?);
            context.bind_framebuffer(0)?;
            unsafe { (context.vertex_api.viewport)(0, 0, width as i32, height as i32); }
            context.check_error()?;
            context.scissor(0, 0, width, height)?;
        }
        Ok(context)
    }

    // EGL has no stencil-only surface; keep that drawing storage separate from its 1x1 pbuffer.
    fn allocate_stencil_drawing_buffer(&self, width: u32, height: u32) -> Result<StencilDrawingBuffer> {
        let mut framebuffer = 0;
        let mut texture = 0;
        let mut renderbuffer = 0;
        unsafe {
            (self.query_api.integers)(0x8ca6, &mut framebuffer);
            (self.query_api.integers)(0x8069, &mut texture);
            (self.query_api.integers)(0x8ca7, &mut renderbuffer);
        }
        self.check_error()?;
        let mut storage = StencilDrawingBuffer { framebuffer: 0, color: 0, stencil: 0 };
        let allocated = (|| -> Result<()> {
            unsafe {
                (self.framebuffer_api.create)(1, &mut storage.framebuffer);
                (self.texture_api.create)(1, &mut storage.color);
                (self.depth_api.create)(1, &mut storage.stencil);
            }
            self.check_error()?;
            if storage.framebuffer == 0 || storage.color == 0 || storage.stencil == 0 {
                return Err(GlError(0x0505).into());
            }
            unsafe {
                (self.texture_api.bind)(0x0de1, storage.color);
                (self.texture_api.parameter)(0x0de1, 0x2801, 0x2600);
                (self.texture_api.image)(0x0de1, 0, 0x1908, width as i32, height as i32,
                    0, 0x1908, 0x1401, ptr::null());
            }
            self.check_error()?;
            unsafe {
                (self.depth_api.bind)(0x8d41, storage.stencil);
                (self.depth_api.storage)(0x8d41, 0x8d48, width as i32, height as i32);
            }
            self.check_error()?;
            unsafe {
                (self.framebuffer_api.bind)(0x8d40, storage.framebuffer);
                (self.framebuffer_api.texture)(0x8d40, 0x8ce0, 0x0de1, storage.color, 0);
                (self.framebuffer_api.renderbuffer)(0x8d40, 0x8d20, 0x8d41, storage.stencil);
            }
            self.check_error()?;
            let status = unsafe { (self.framebuffer_api.status)(0x8d40) };
            self.check_error()?;
            ensure!(status == 0x8cd5, "stencil drawing buffer is incomplete: {status:#x}");
            Ok(())
        })();
        unsafe {
            (self.framebuffer_api.bind)(0x8d40, framebuffer as u32);
            (self.depth_api.bind)(0x8d41, renderbuffer as u32);
            (self.texture_api.bind)(0x0de1, texture as u32);
        }
        let restored = self.check_error();
        if let Err(error) = allocated.and(restored) {
            self.delete_stencil_drawing_buffer(&storage);
            return Err(error);
        }
        Ok(storage)
    }

    fn delete_stencil_drawing_buffer(&self, storage: &StencilDrawingBuffer) {
        unsafe {
            (self.framebuffer_api.delete)(1, &storage.framebuffer);
            (self.texture_api.delete)(1, &storage.color);
            (self.depth_api.delete)(1, &storage.stencil);
        }
    }

    pub(crate) fn clear(&mut self, color: [f32; 4]) -> Result<()> {
        self.validate_framebuffer_access()?;
        unsafe {
            (self.clear_color)(color[0], color[1], color[2], color[3]);
            (self.clear_buffer)(0x4000);
        }
        self.check_error()
    }

    // Synchronization is independent of framebuffer completeness and does
    // not require rebinding or reading the default drawing buffer.
    pub(crate) fn flush(&self) -> Result<()> {
        unsafe { (self.gl_flush)() };
        self.check_error()
    }

    pub(crate) fn finish(&self) -> Result<()> {
        unsafe { (self.gl_finish)() };
        self.check_error()
    }

    pub(crate) fn read_pixels(&mut self) -> Result<Vec<u8>> {
        self.validate_framebuffer_access()?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(self.byte_len)
            .context("allocate graphics readback")?;
        pixels.resize(self.byte_len, 0);
        unsafe {
            (self.read)(
                0,
                0,
                self.width as i32,
                self.height as i32,
                0x1908,
                0x1401,
                pixels.as_mut_ptr().cast(),
            );
        }
        self.check_error()?;
        Ok(pixels)
    }

    pub(crate) fn read_drawing_buffer(&mut self) -> Result<Vec<u8>> {
        let framebuffer = self.current_framebuffer;
        if framebuffer == 0 {
            return self.read_pixels();
        }
        self.bind_framebuffer(0)?;
        let pixels = self.read_pixels();
        self.bind_framebuffer(framebuffer)?;
        pixels
    }

    fn check_error(&self) -> Result<()> {
        let error = unsafe { (self.error)() };
        if error != 0 {
            return Err(GlError(error).into());
        }
        Ok(())
    }

    pub(crate) fn create_shader(&mut self, id: u32, kind: u32) -> Result<()> {
        ensure!(id > self.last_shader_id, "shader handle is stale or reused");
        ensure!(matches!(kind, 0x8b31 | 0x8b30), "invalid shader kind");
        if self.shaders.len() >= 128 {
            return Err(GlError(0x0505).into());
        }
        self.shaders.try_reserve(1).map_err(|_| GlError(0x0505))?;
        let shader = unsafe { (self.shader_api.create)(kind) };
        if shader == 0 {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        if let Err(error) = self.check_error() {
            unsafe {
                (self.shader_api.delete)(shader);
            }
            return Err(error);
        }
        self.shaders.insert(
            id,
            Shader {
                native: shader,
                source_bytes: 0,
                attachments: 0,
                deleted: false,
            },
        );
        self.last_shader_id = id;
        Ok(())
    }

    pub(crate) fn shader_source(&mut self, id: u32, source: &str) -> Result<()> {
        ensure!(
            source.len() <= obscura_webgl::protocol::MAX_SHADER_SOURCE_BYTES,
            "shader source budget exceeded"
        );
        let shader = self.shaders.get(&id).context("unknown shader handle")?;
        let total = self.shader_source_bytes - shader.source_bytes + source.len();
        if total > 1024 * 1024 {
            return Err(GlError(0x0505).into());
        }
        let pointer = source.as_ptr().cast();
        let length = source.len() as i32;
        unsafe {
            (self.shader_api.source)(shader.native, 1, &pointer, &length);
        }
        self.check_error()?;
        self.shaders.get_mut(&id).unwrap().source_bytes = source.len();
        self.shader_source_bytes = total;
        Ok(())
    }

    pub(crate) fn compile_shader(&mut self, id: u32) -> Result<()> {
        let shader = self.shaders.get(&id).context("unknown shader handle")?;
        unsafe {
            (self.shader_api.compile)(shader.native);
        }
        self.check_error()
    }

    pub(crate) fn shader_status(&self, id: u32) -> Result<bool> {
        let shader = self.shaders.get(&id).context("unknown shader handle")?;
        let mut status = 0;
        unsafe {
            (self.shader_api.query)(shader.native, 0x8b81, &mut status);
        }
        self.check_error()?;
        Ok(status != 0)
    }

    pub(crate) fn delete_shader(&mut self, id: u32) -> Result<()> {
        let shader = self.shaders.get(&id).context("unknown shader handle")?;
        unsafe {
            (self.shader_api.delete)(shader.native);
        }
        self.check_error()?;
        self.shaders.get_mut(&id).unwrap().deleted = true;
        self.collect_shader(id);
        Ok(())
    }

    fn collect_shader(&mut self, id: u32) {
        let shader = &self.shaders[&id];
        // GL retains deleted shaders while attached; their budget stays charged too.
        if shader.deleted && shader.attachments == 0 {
            self.shader_source_bytes -= shader.source_bytes;
            self.shaders.remove(&id);
        }
    }

    // Fixed reply: truncation flag, returned byte count, then 4096 zero-filled bytes.
    pub(crate) fn shader_info_log(&self, id: u32) -> Result<Vec<u8>> {
        let shader = self.shaders.get(&id).context("unknown shader handle")?;
        self.info_log(shader.native, self.shader_api.query, self.shader_api.log)
    }

    fn info_log(
        &self,
        object: u32,
        query: unsafe extern "C" fn(u32, u32, *mut i32),
        log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
    ) -> Result<Vec<u8>> {
        let mut required = 0;
        let mut written = 0;
        let mut reply = vec![0; 4104];
        unsafe {
            query(object, 0x8b84, &mut required);
            log(object, 4096, &mut written, reply[8..].as_mut_ptr().cast());
        }
        self.check_error()?;
        ensure!((0..4096).contains(&written), "invalid graphics log length");
        reply[..4].copy_from_slice(&u32::from(required > 4096).to_le_bytes());
        reply[4..8].copy_from_slice(&(written as u32).to_le_bytes());
        Ok(reply)
    }

    pub(crate) fn create_program(&mut self, id: u32) -> Result<()> {
        ensure!(
            id > self.last_program_id,
            "program handle is stale or reused"
        );
        if self.programs.len() >= 128 {
            return Err(GlError(0x0505).into());
        }
        self.programs.try_reserve(1).map_err(|_| GlError(0x0505))?;
        let native = unsafe { (self.program_api.create)() };
        if native == 0 {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        if let Err(error) = self.check_error() {
            unsafe {
                (self.program_api.delete)(native);
            }
            return Err(error);
        }
        self.programs.insert(
            id,
            Program {
                native,
                shaders: Vec::new(),
                deleted: false,
            },
        );
        self.last_program_id = id;
        Ok(())
    }

    pub(crate) fn attach_shader(&mut self, program: u32, shader: u32) -> Result<()> {
        let target = self
            .programs
            .get_mut(&program)
            .context("unknown program handle")?;
        let source = self.shaders.get(&shader).context("unknown shader handle")?;
        ensure!(!target.shaders.contains(&shader), "shader already attached");
        target.shaders.try_reserve(1)?;
        unsafe {
            (self.program_api.attach)(target.native, source.native);
        }
        self.check_error()?;
        self.programs
            .get_mut(&program)
            .unwrap()
            .shaders
            .push(shader);
        self.shaders.get_mut(&shader).unwrap().attachments += 1;
        Ok(())
    }

    pub(crate) fn detach_shader(&mut self, program: u32, shader: u32) -> Result<()> {
        let target = self
            .programs
            .get(&program)
            .context("unknown program handle")?;
        let position = target
            .shaders
            .iter()
            .position(|id| *id == shader)
            .context("shader not attached")?;
        let source = &self.shaders[&shader];
        unsafe {
            (self.program_api.detach)(target.native, source.native);
        }
        self.check_error()?;
        self.programs
            .get_mut(&program)
            .unwrap()
            .shaders
            .remove(position);
        self.shaders.get_mut(&shader).unwrap().attachments -= 1;
        self.collect_shader(shader);
        Ok(())
    }

    pub(crate) fn validate_program(&self, id: u32) -> Result<()> {
        let program = self.programs.get(&id).context("unknown program handle")?;
        unsafe { (self.program_api.validate)(program.native); }
        self.check_error()
    }

    pub(crate) fn link_program(&mut self, id: u32) -> Result<()> {
        let program = self.programs.get(&id).context("unknown program handle")?;
        unsafe {
            (self.program_api.link)(program.native);
        }
        self.check_error()
    }

    pub(crate) fn program_status(&self, id: u32) -> Result<bool> {
        let program = self.programs.get(&id).context("unknown program handle")?;
        let mut status = 0;
        unsafe {
            (self.program_api.query)(program.native, 0x8b82, &mut status);
        }
        self.check_error()?;
        Ok(status != 0)
    }

    pub(crate) fn program_info_log(&self, id: u32) -> Result<Vec<u8>> {
        let program = self.programs.get(&id).context("unknown program handle")?;
        self.info_log(program.native, self.program_api.query, self.program_api.log)
    }

    pub(crate) fn delete_program(&mut self, id: u32) -> Result<()> {
        let program = self.programs.get(&id).context("unknown program handle")?;
        unsafe {
            (self.program_api.delete)(program.native);
        }
        self.check_error()?;
        self.programs.get_mut(&id).unwrap().deleted = true;
        self.collect_program(id);
        Ok(())
    }

    fn collect_program(&mut self, id: u32) {
        if self.current_program == id || !self.programs[&id].deleted {
            return;
        }
        for shader in self.programs.remove(&id).unwrap().shaders {
            self.shaders.get_mut(&shader).unwrap().attachments -= 1;
            self.collect_shader(shader);
        }
    }

    pub(crate) fn use_program(&mut self, id: u32) -> Result<()> {
        let native = if id == 0 {
            0
        } else {
            self.programs
                .get(&id)
                .context("unknown program handle")?
                .native
        };
        unsafe {
            (self.program_api.use_program)(native);
        }
        self.check_error()?;
        let previous = self.current_program;
        self.current_program = id;
        if previous != 0 {
            self.collect_program(previous);
        }
        Ok(())
    }

    pub(crate) fn bind_attrib_location(&self, id: u32, index: u32, name: &str) -> Result<()> {
        ensure!(
            name.len() <= 256 && name.is_ascii(),
            "invalid attribute name"
        );
        let name = CString::new(name)?;
        let program = self.programs.get(&id).context("unknown program handle")?;
        unsafe {
            (self.program_api.bind_attrib)(program.native, index, name.as_ptr());
        }
        self.check_error()
    }

    pub(crate) fn create_buffer(&mut self, id: u32) -> Result<()> {
        ensure!(id > self.last_buffer_id, "buffer handle is stale or reused");
        let retained = self.vertex_arrays.as_ref().map_or(0, VertexArrays::retained_count);
        if self.buffers.len() + retained >= obscura_webgl::protocol::MAX_BUFFERS {
            return Err(GlError(0x0505).into());
        }
        self.buffers.try_reserve(1).map_err(|_| GlError(0x0505))?;
        let mut native = 0;
        unsafe {
            (self.vertex_api.create)(1, &mut native);
        }
        if native == 0 {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        if let Err(error) = self.check_error() {
            unsafe {
                (self.vertex_api.delete)(1, &native);
            }
            return Err(error);
        }
        self.buffers.insert(
            id,
            Buffer {
                native,
                bytes: 0,
                target: 0,
            },
        );
        self.last_buffer_id = id;
        Ok(())
    }

    pub(crate) fn buffer_data(&mut self, id: u32, data: &[u8]) -> Result<()> {
        self.upload_buffer(id, 0x8892, data)
    }

    pub(crate) fn index_buffer_data(&mut self, id: u32, data: &[u8]) -> Result<()> {
        self.upload_buffer(id, 0x8893, data)
    }

    pub(crate) fn buffer_data_target(&mut self, id: u32, target: u32, data: &[u8]) -> Result<()> {
        if self.vertex_api.readback.is_none() || !matches!(target, 0x8f36 | 0x8f37 | 0x8c8e | 0x8a11) {
            return Err(GlError(0x0500).into());
        }
        self.upload_buffer(id, target, data)
    }

    // COPY_READ/WRITE can alias either class. They never reclassify an
    // existing element buffer or change which buffer is attached to a VAO.
    fn buffer_class(existing: u32, target: u32) -> u32 {
        match target {
            0x8f36 | 0x8f37 if existing != 0 => existing,
            0x8893 => 0x8893,
            _ => 0x8892,
        }
    }

    fn buffer_storage_size(&self, id: u32, target: u32) -> Result<usize> {
        if let Some(buffer) = self.buffers.get(&id) {
            if buffer.target == 0 || buffer.target == Self::buffer_class(buffer.target, target) {
                return Ok(buffer.bytes);
            }
        } else if target == 0x8893 {
            if let Some(size) = self.vertex_arrays.as_ref().and_then(|a| a.retained_element(id)) {
                return Ok(size);
            }
        }
        Err(GlError(0x0502).into())
    }

    pub(crate) fn bind_transfer_buffer(&mut self, target: u32, id: u32) -> Result<()> {
        if self.vertex_api.readback.is_none() || target == 0x8893
            || !obscura_webgl::protocol::buffer_transfer_target(target)
        {
            return Err(GlError(0x0500).into());
        }
        if id == 0 {
            unsafe { (self.vertex_api.bind)(target, 0) };
            return self.check_error();
        }
        self.bind_buffer(id, target)
    }

    fn bind_buffer(&mut self, id: u32, target: u32) -> Result<()> {
        if target == 0x8893 && self.vertex_arrays.as_ref().is_some_and(|a| a.retained_element(id).is_some()) {
            // The current VAO already owns the storage. Its deleted name is
            // unavailable for rebinding and may have been reused by GLES.
            let mut binding = 0;
            unsafe { (self.query_api.integers)(0x8895, &mut binding) };
            self.check_error()?;
            if binding == 0 {
                return Err(GlError(0x0502).into());
            }
            return Ok(());
        }
        let buffer = self.buffers.get(&id).context("unknown buffer handle")?;
        let class = Self::buffer_class(buffer.target, target);
        if buffer.target != 0 && buffer.target != class {
            return Err(GlError(0x0502).into());
        }
        unsafe {
            (self.vertex_api.bind)(target, buffer.native);
        }
        self.check_error()?;
        self.buffers.get_mut(&id).unwrap().target = class;
        if target == 0x8893 {
            if let Some(arrays) = &mut self.vertex_arrays {
                arrays.attach(u32::MAX, id, &mut self.buffer_bytes);
            }
        }
        Ok(())
    }

    fn upload_buffer(&mut self, id: u32, target: u32, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() <= obscura_webgl::protocol::MAX_BUFFER_BYTES,
            "buffer upload too large"
        );
        if self.vertex_arrays.as_ref().is_some_and(|a| a.buffer_conflicts_with_feedback(target, id)) {
            return Err(GlError(0x0502).into());
        }
        let old_size = self.buffer_storage_size(id, target)?;
        let total = self.buffer_bytes - old_size + data.len();
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        self.bind_buffer(id, target)?;
        unsafe {
            (self.vertex_api.data)(target, data.len() as isize, data.as_ptr().cast(), 0x88e4);
        }
        self.check_error()?;
        if let Some(buffer) = self.buffers.get_mut(&id) {
            buffer.bytes = data.len();
        } else {
            self.vertex_arrays.as_mut().context("missing vertex array state")?
                .resize_retained_element(id, data.len())?;
        }
        // Binding a replacement index buffer may have released retained VAO storage.
        self.buffer_bytes = self.buffer_bytes - old_size + data.len();
        Ok(())
    }

    pub(crate) fn buffer_sub_data(&mut self, id: u32, target: u32, offset: u32, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= obscura_webgl::protocol::MAX_BUFFER_BYTES, "buffer upload too large");
        if !matches!(target, 0x8892 | 0x8893)
            && (self.vertex_api.readback.is_none() || !obscura_webgl::protocol::buffer_transfer_target(target))
        {
            return Err(GlError(0x0500).into());
        }
        if self.vertex_arrays.as_ref().is_some_and(|a| a.buffer_conflicts_with_feedback(target, id)) {
            return Err(GlError(0x0502).into());
        }
        let size = self.buffer_storage_size(id, target)?;
        if offset > i32::MAX as u32 {
            return Err(GlError(0x0502).into());
        }
        if u64::from(offset) + data.len() as u64 > size as u64 {
            return Err(GlError(0x0501).into());
        }
        self.bind_buffer(id, target)?;
        unsafe {
            (self.vertex_api.sub_data)(target, offset as isize, data.len() as isize, data.as_ptr().cast());
        }
        self.check_error()
    }

    pub(crate) fn copy_buffer_sub_data(
        &mut self, (src, read_target, read_offset): (u32, u32, u32),
        (dst, write_target, write_offset): (u32, u32, u32), length: u32,
    ) -> Result<()> {
        use obscura_webgl::protocol::{MAX_BUFFER_BYTES, buffer_transfer_target};
        let api = self.vertex_api.readback.ok_or(GlError(0x0502))?;
        if !buffer_transfer_target(read_target) || !buffer_transfer_target(write_target) {
            return Err(GlError(0x0500).into());
        }
        if self.vertex_arrays.as_ref().is_some_and(|a| {
            a.read_conflicts_with_feedback(read_target, src)
                || a.read_conflicts_with_feedback(write_target, dst)
        }) {
            return Err(GlError(0x0502).into());
        }
        let read_size = self.buffer_storage_size(src, read_target)?;
        let write_size = self.buffer_storage_size(dst, write_target)?;
        // A deleted name is accessible only through the retaining VAO's
        // current element binding, already checked by buffer_storage_size.
        let class = |id, target| self.buffers.get(&id)
            .map_or(0x8893, |b| Self::buffer_class(b.target, target));
        if class(src, read_target) != class(dst, write_target)
            || (read_target == write_target && src != dst)
        {
            return Err(GlError(0x0502).into());
        }
        if length as usize > MAX_BUFFER_BYTES
            || u64::from(read_offset) + u64::from(length) > read_size as u64
            || u64::from(write_offset) + u64::from(length) > write_size as u64
            || (src == dst && read_offset.abs_diff(write_offset) < length)
        {
            return Err(GlError(0x0501).into());
        }
        if length == 0 {
            return Ok(());
        }
        self.bind_buffer(src, read_target)?;
        self.bind_buffer(dst, write_target)?;
        unsafe {
            (api.copy)(read_target, write_target, read_offset as isize, write_offset as isize, length as isize);
        }
        self.check_error()
    }

    pub(crate) fn get_buffer_sub_data(
        &mut self, id: u32, target: u32, offset: u32, length: u32,
    ) -> Result<Vec<u8>> {
        if self.vertex_arrays.as_ref().is_some_and(|a| a.read_conflicts_with_feedback(target, id)) {
            return Err(GlError(0x0502).into());
        }
        let api = self.vertex_api.readback.ok_or(GlError(0x0502))?;
        if !obscura_webgl::protocol::buffer_transfer_target(target) {
            return Err(GlError(0x0500).into());
        }
        let size = self.buffer_storage_size(id, target)?;
        let end = u64::from(offset) + u64::from(length);
        if end > size as u64 || end > obscura_webgl::protocol::MAX_BUFFER_BYTES as u64 {
            return Err(GlError(0x0501).into());
        }
        if length == 0 {
            return Ok(Vec::new());
        }
        self.bind_buffer(id, target)?;
        let mut data = vec![0u8; length as usize];
        // GL_MAP_READ_BIT exposes only the validated range. Keep the mapping
        // local and unmap before returning or attempting any other operation.
        let source = unsafe { (api.map_range)(target, offset as isize, length as isize, 1) };
        if source.is_null() {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        let valid = unsafe {
            ptr::copy_nonoverlapping(source.cast::<u8>(), data.as_mut_ptr(), data.len());
            (api.unmap)(target)
        };
        // A failed unmap leaves the GL buffer contents undefined. Discard
        // the result and end the session instead of reusing that storage.
        ensure!(valid != 0, "graphics buffer readback was invalidated");
        self.check_error()?;
        Ok(data)
    }

    pub(crate) fn delete_buffer(&mut self, id: u32) -> Result<()> {
        let buffer = self.buffers.get(&id).context("unknown buffer handle")?;
        unsafe {
            (self.vertex_api.delete)(1, &buffer.native);
        }
        self.check_error()?;
        let bytes = self.buffers.remove(&id).unwrap().bytes;
        if let Some(arrays) = &mut self.vertex_arrays {
            arrays.detach_deleted(id, bytes, &mut self.buffer_bytes);
        } else {
            self.buffer_bytes -= bytes;
        }
        Ok(())
    }

    pub(crate) fn vertex_attrib_pointer(
        &mut self,
        index: u32,
        buffer: u32,
        size: u32,
        stride: u32,
        offset: u32,
    ) -> Result<()> {
        self.vertex_attrib_pointer_typed(index, buffer, size, 0x1406, false, stride, offset)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn vertex_attrib_pointer_typed(
        &mut self, index: u32, buffer: u32, size: u32, kind: u32,
        normalized: bool, stride: u32, offset: u32,
    ) -> Result<()> {
        let component_bytes = match kind {
            0x1400 | 0x1401 => 1,
            0x1402 | 0x1403 => 2,
            0x1406 => 4,
            _ => return Err(GlError(0x0500).into()),
        };
        if !(1..=4).contains(&size) || stride > 255 {
            return Err(GlError(0x0501).into());
        }
        if offset > i32::MAX as u32 || !stride.is_multiple_of(component_bytes)
            || !offset.is_multiple_of(component_bytes) || (buffer == 0 && offset != 0)
        {
            return Err(GlError(0x0502).into());
        }
        if buffer == 0 {
            // A null pointer with no buffer resets the array binding. Never pass a client address.
            unsafe { (self.vertex_api.bind)(0x8892, 0); }
            self.check_error()?;
        } else {
            self.bind_buffer(buffer, 0x8892)?;
        }
        unsafe {
            (self.vertex_api.pointer)(index, size as i32, kind, u8::from(normalized),
                stride as i32, offset as usize as *const c_void);
        }
        self.check_error()?;
        if let Some(arrays) = &mut self.vertex_arrays {
            arrays.attach(index, buffer, &mut self.buffer_bytes);
        }
        Ok(())
    }

    pub(crate) fn vertex_attrib_value(&self, index: u32, value: [f32; 4]) -> Result<()> {
        unsafe {
            (self.vertex_api.value)(index, value.as_ptr());
        }
        self.check_error()
    }

    pub(crate) fn vertex_attrib_i4i(&self, index: u32, value: [i32; 4]) -> Result<()> {
        let api = self.webgl2_attrib_i.as_ref().ok_or(GlError(0x0502))?;
        unsafe { (api.i4iv)(index, value.as_ptr()) };
        self.check_error()
    }

    pub(crate) fn vertex_attrib_i4ui(&self, index: u32, value: [u32; 4]) -> Result<()> {
        let api = self.webgl2_attrib_i.as_ref().ok_or(GlError(0x0502))?;
        unsafe { (api.i4uiv)(index, value.as_ptr()) };
        self.check_error()
    }

    pub(crate) fn current_vertex_attrib(&self, index: u32) -> Result<[f32; 4]> {
        let mut value = [0.; 4];
        unsafe {
            (self.vertex_api.current_value)(index, 0x8626, value.as_mut_ptr());
        }
        self.check_error()?;
        Ok(value)
    }

    pub(crate) fn enable_vertex_attrib(&mut self, index: u32, enabled: bool) -> Result<()> {
        unsafe {
            if enabled {
                (self.vertex_api.enable)(index);
            } else {
                (self.vertex_api.disable)(index);
            }
        }
        self.check_error()
    }

    pub(crate) fn vertex_attrib_divisor(&self, index: u32, divisor: u32) -> Result<()> {
        let api = self.instancing.as_ref().ok_or(GlError(0x0502))?;
        unsafe { (api.divisor)(index, divisor) };
        self.check_error()
    }

    pub(crate) fn draw_arrays_instanced(
        &mut self, mode: u32, first: u32, count: u32, instances: u32,
    ) -> Result<()> {
        if self.current_program == 0 {
            return Err(GlError(0x0502).into());
        }
        self.validate_framebuffer_access()?;
        let api = self.instancing.as_ref().ok_or(GlError(0x0502))?;
        unsafe { (api.draw_arrays)(mode, first as i32, count as i32, instances as i32) };
        self.check_error()
    }

    pub(crate) fn draw_arrays(&mut self, mode: u32, first: u32, count: u32) -> Result<()> {
        ensure!(
            mode <= 6 && first <= i32::MAX as u32 && count <= i32::MAX as u32,
            "invalid draw range or mode"
        );
        if self.current_program == 0 {
            return Err(GlError(0x0502).into());
        }
        self.validate_framebuffer_access()?;
        unsafe {
            (self.vertex_api.draw)(mode, first as i32, count as i32);
        }
        self.check_error()
    }

    pub(crate) fn draw_elements(
        &mut self,
        id: u32,
        mode: u32,
        count: u32,
        kind: u32,
        offset: u32,
    ) -> Result<()> {
        self.draw_indexed(id, mode, count, kind, offset, None)
    }

    pub(crate) fn draw_indexed(
        &mut self, id: u32, mode: u32, count: u32, kind: u32, offset: u32, instances: Option<u32>,
    ) -> Result<()> {
        ensure!(
            mode <= 6 && count <= i32::MAX as u32 && instances.is_none_or(|n| n <= i32::MAX as u32),
            "invalid indexed draw"
        );
        let index_bytes = match kind {
            0x1401 => 1u64,
            0x1403 => 2,
            0x1405 if self.instancing.is_some() => 4,
            _ => return Err(GlError(0x0500).into()),
        };
        ensure!(
            u64::from(offset).is_multiple_of(index_bytes),
            "unaligned index offset"
        );
        if self.current_program == 0 {
            return Err(GlError(0x0502).into());
        }
        self.validate_framebuffer_access()?;
        let size = self.buffer_storage_size(id, 0x8893)?;
        // Robust vertex fetches do not permit reading beyond the index buffer.
        let end = u64::from(offset) + u64::from(count) * index_bytes;
        ensure!(
            count == 0 || end <= size as u64,
            "index range exceeds buffer"
        );
        self.bind_buffer(id, 0x8893)?;
        let indices = offset as usize as *const c_void;
        if let Some(instances) = instances {
            let api = self.instancing.as_ref().ok_or(GlError(0x0502))?;
            unsafe { (api.draw_elements)(mode, count as i32, kind, indices, instances as i32) };
        } else {
            unsafe { (self.vertex_api.draw_elements)(mode, count as i32, kind, indices) };
        }
        self.check_error()
    }

    fn uniform_location(&self, id: u32, name: &str) -> Result<i32> {
        if id == 0 || id != self.current_program {
            return Err(GlError(0x0502).into());
        }
        ensure!(name.len() <= 256 && name.is_ascii(), "invalid uniform name");
        let name = CString::new(name)?;
        let native = self.programs[&id].native;
        let location = unsafe { (self.program_api.uniform_location)(native, name.as_ptr()) };
        self.check_error()?;
        Ok(location)
    }

    pub(crate) fn viewport(&mut self, x: i32, y: i32, width: u32, height: u32) -> Result<()> {
        ensure!(
            width <= i32::MAX as u32 && height <= i32::MAX as u32,
            "invalid viewport dimensions"
        );
        unsafe {
            (self.vertex_api.viewport)(x, y, width as i32, height as i32);
        }
        self.check_error()
    }

    pub(crate) fn uniform_matrix(
        &self,
        id: u32,
        name: &str,
        dimension: u32,
        transpose: bool,
        value: &[f32],
    ) -> Result<()> {
        let count = obscura_webgl::protocol::matrix_count(dimension, transpose, value.len())?;
        let location = self.uniform_location(id, name)?;
        unsafe {
            (self.program_api.uniform_matrix[(dimension - 2) as usize])(
                location,
                count as i32,
                0,
                value.as_ptr(),
            );
        }
        self.check_error()
    }

    pub(crate) fn uniform1i(&self, id: u32, name: &str, value: i32) -> Result<()> {
        let location = self.uniform_location(id, name)?;
        unsafe {
            (self.program_api.uniform1i)(location, value);
        }
        self.check_error()
    }

    pub(crate) fn uniform4f(&self, id: u32, name: &str, value: [f32; 4]) -> Result<()> {
        let location = self.uniform_location(id, name)?;
        unsafe {
            (self.program_api.uniform4f)(location, value[0], value[1], value[2], value[3]);
        }
        self.check_error()
    }

    pub(crate) fn create_texture(&mut self, id: u32) -> Result<()> {
        ensure!(
            id > self.last_texture_id,
            "texture handle is stale or reused"
        );
        if self.textures.len() >= obscura_webgl::protocol::MAX_TEXTURES {
            return Err(GlError(0x0505).into());
        }
        self.textures.try_reserve(1).map_err(|_| GlError(0x0505))?;
        let mut native = 0;
        unsafe {
            (self.texture_api.create)(1, &mut native);
        }
        if native == 0 {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        if let Err(error) = self.check_error() {
            unsafe {
                (self.texture_api.delete)(1, &native);
            }
            return Err(error);
        }
        self.textures.insert(
            id,
            ImageStorage {
                native,
                bytes: 0,
                attachments: 0,
                deleted: false,
                extent: [0; 2],
                format: 0,
                mip_levels: None,
                cube_sizes: [0; 6],
            },
        );
        self.last_texture_id = id;
        Ok(())
    }

    pub(crate) fn bind_texture_target(&mut self, unit: u32, target: u32, id: u32) -> Result<()> {
        if !self.webgl2 {
            return Err(GlError(0x0500).into());
        }
        ensure!(
            matches!(target, 0x806f | 0x8c1a),
            "invalid 3D/array texture target"
        );
        ensure!(
            (unit as usize) < self.texture_units.len(),
            "invalid texture unit"
        );
        let native = if id == 0 {
            0
        } else {
            let texture = self.textures.get(&id).context("unknown texture handle")?;
            ensure!(!texture.deleted, "texture is deleted");
            texture.native
        };
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.bind)(target, native);
        }
        self.check_error()?;
        let units = if target == 0x806f {
            &mut self.texture_3d_units
        } else {
            &mut self.texture_2d_array_units
        };
        units[unit as usize] = id;
        Ok(())
    }

    fn bound_texture_for_target(&self, unit: u32, target: u32) -> Result<u32> {
        let units = match target {
            0x0de1 => &self.texture_units,
            0x8513 | 0x8515..=0x851a => &self.cube_units,
            0x806f => &self.texture_3d_units,
            0x8c1a => &self.texture_2d_array_units,
            _ => return Err(GlError(0x0500).into()),
        };
        let id = *units.get(unit as usize).context("invalid texture unit")?;
        ensure!(id != 0, "no texture bound");
        Ok(id)
    }

    pub(crate) fn tex_storage_2d(
        &mut self,
        unit: u32,
        target: u32,
        levels: u32,
        internalformat: u32,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let api = self.webgl2_tex.as_ref().ok_or(GlError(0x0502))?;
        let tex_storage_2d = api.tex_storage_2d;
        let bytes = obscura_webgl::protocol::tex_storage_2d_bytes(
            target,
            levels,
            internalformat,
            width,
            height,
        )?;
        let id = self.bound_texture_for_target(unit, target)?;
        let old_bytes = self.textures[&id].bytes;
        let total = self.texture_bytes - old_bytes + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            tex_storage_2d(target, levels as i32, internalformat, width as i32, height as i32);
        }
        self.check_error()?;
        let texture = self.textures.get_mut(&id).unwrap();
        texture.bytes = bytes;
        texture.extent = [width, height];
        texture.format = internalformat;
        self.texture_bytes = total;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tex_image_3d(
        &mut self,
        unit: u32,
        target: u32,
        level: u32,
        internalformat: u32,
        width: u32,
        height: u32,
        depth: u32,
        format: u32,
        kind: u32,
        data: Option<&[u8]>,
    ) -> Result<()> {
        let api = self.webgl2_tex.as_ref().ok_or(GlError(0x0502))?;
        let tex_image_3d = api.tex_image_3d;
        let bytes = obscura_webgl::protocol::tex_image_3d_storage_bytes(
            internalformat,
            width,
            height,
            depth,
        )?;
        let ptr = if let Some(pixels) = data {
            ensure!(
                pixels.len()
                    == obscura_webgl::protocol::pixel_transfer_bytes(
                        width, height, depth, format, kind
                    )?,
                "texImage3D byte count mismatch"
            );
            pixels.as_ptr().cast()
        } else {
            ptr::null()
        };
        let id = self.bound_texture_for_target(unit, target)?;
        let old_bytes = if level == 0 { self.textures[&id].bytes } else { 0 };
        let total = self.texture_bytes - old_bytes + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            tex_image_3d(
                target,
                level as i32,
                internalformat as i32,
                width as i32,
                height as i32,
                depth as i32,
                0,
                format,
                kind,
                ptr,
            );
        }
        self.check_error()?;
        let texture = self.textures.get_mut(&id).unwrap();
        if level == 0 {
            texture.bytes = bytes;
            texture.extent = [width, height];
            texture.format = internalformat;
        } else {
            texture.bytes += bytes;
        }
        self.texture_bytes = total;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tex_sub_image_3d(
        &mut self,
        unit: u32,
        target: u32,
        level: u32,
        x: i32,
        y: i32,
        z: i32,
        width: u32,
        height: u32,
        depth: u32,
        format: u32,
        kind: u32,
        data: &[u8],
    ) -> Result<()> {
        let api = self.webgl2_tex.as_ref().ok_or(GlError(0x0502))?;
        let tex_sub_image_3d = api.tex_sub_image_3d;
        ensure!(
            data.len()
                == obscura_webgl::protocol::pixel_transfer_bytes(
                    width, height, depth, format, kind
                )?,
            "texSubImage3D byte count mismatch"
        );
        self.bound_texture_for_target(unit, target)?;
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            tex_sub_image_3d(
                target,
                level as i32,
                x,
                y,
                z,
                width as i32,
                height as i32,
                depth as i32,
                format,
                kind,
                data.as_ptr().cast(),
            );
        }
        self.check_error()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tex_image_2d_typed(
        &mut self,
        unit: u32,
        target: u32,
        level: u32,
        internalformat: u32,
        width: u32,
        height: u32,
        format: u32,
        kind: u32,
        data: Option<&[u8]>,
    ) -> Result<()> {
        if !self.webgl2 {
            return Err(GlError(0x0502).into());
        }
        let bytes = obscura_webgl::protocol::tex_image_3d_storage_bytes(
            internalformat,
            width,
            height,
            1,
        )?;
        let ptr = if let Some(pixels) = data {
            ensure!(
                pixels.len()
                    == obscura_webgl::protocol::pixel_transfer_bytes(
                        width, height, 1, format, kind
                    )?,
                "texImage2D byte count mismatch"
            );
            pixels.as_ptr().cast()
        } else {
            ptr::null()
        };
        let id = self.bound_texture_for_target(unit, target)?;
        let old_bytes = if level == 0 && target == 0x0de1 {
            self.textures[&id].bytes
        } else {
            0
        };
        let total = self.texture_bytes - old_bytes + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.image)(
                target,
                level as i32,
                internalformat as i32,
                width as i32,
                height as i32,
                0,
                format,
                kind,
                ptr,
            );
        }
        self.check_error()?;
        let texture = self.textures.get_mut(&id).unwrap();
        if level == 0 && target == 0x0de1 {
            texture.bytes = bytes;
            texture.extent = [width, height];
            texture.format = internalformat;
        } else {
            texture.bytes += bytes;
        }
        self.texture_bytes = total;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tex_sub_image_2d_typed(
        &mut self,
        unit: u32,
        target: u32,
        level: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        format: u32,
        kind: u32,
        data: &[u8],
    ) -> Result<()> {
        if !self.webgl2 {
            return Err(GlError(0x0502).into());
        }
        ensure!(
            data.len()
                == obscura_webgl::protocol::pixel_transfer_bytes(
                    width, height, 1, format, kind
                )?,
            "texSubImage2D byte count mismatch"
        );
        self.bound_texture_for_target(unit, target)?;
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.sub_image)(
                target,
                level as i32,
                x,
                y,
                width as i32,
                height as i32,
                format,
                kind,
                data.as_ptr().cast(),
            );
        }
        self.check_error()
    }

    pub(crate) fn set_texture_parameter_target(
        &mut self,
        unit: u32,
        target: u32,
        pname: u32,
        value: i32,
    ) -> Result<()> {
        if !self.webgl2 && !matches!(target, 0x0de1 | 0x8513) {
            return Err(GlError(0x0500).into());
        }
        self.bound_texture_for_target(unit, target)?;
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.parameter)(target, pname, value);
        }
        self.check_error()
    }

    pub(crate) fn bind_framebuffer_target(&mut self, target: u32, id: u32) -> Result<()> {
        if !self.webgl2 && target != 0x8d40 {
            return Err(GlError(0x0500).into());
        }
        let native = if id == 0 {
            self.stencil_drawing_buffer
                .as_ref()
                .map_or(0, |storage| storage.framebuffer)
        } else {
            self.framebuffers
                .get(&id)
                .context("unknown framebuffer handle")?
                .native
        };
        unsafe {
            (self.framebuffer_api.bind)(target, native);
        }
        self.check_error()?;
        if target == 0x8d40 || target == 0x8ca9 {
            self.current_framebuffer = id;
            self.framebuffer_override = if id == 0 {
                0
            } else {
                self.framebuffers[&id].status_override
            };
            if !self.alpha {
                self.color_mask(self.color_write_mask)?;
            }
        }
        if target == 0x8d40 || target == 0x8ca8 {
            self.current_read_framebuffer = id;
        }
        Ok(())
    }

    pub(crate) fn blit_framebuffer(
        &mut self,
        src: [i32; 4],
        dst: [i32; 4],
        mask: u32,
        filter: u32,
    ) -> Result<()> {
        let api = self.webgl2_fb.as_ref().ok_or(GlError(0x0502))?;
        let blit = api.blit;
        unsafe {
            blit(
                src[0], src[1], src[2], src[3], dst[0], dst[1], dst[2], dst[3], mask, filter,
            );
        }
        self.check_error()
    }

    pub(crate) fn read_buffer(&self, mode: u32) -> Result<()> {
        let api = self.webgl2_fb.as_ref().ok_or(GlError(0x0502))?;
        unsafe { (api.read_buffer)(mode) };
        self.check_error()
    }

    pub(crate) fn framebuffer_texture_2d_attachment(
        &mut self,
        target: u32,
        attachment: u32,
        textarget: u32,
        texture: u32,
        level: u32,
    ) -> Result<()> {
        if !self.webgl2 {
            return Err(GlError(0x0502).into());
        }
        let fb_id = if target == 0x8ca8 {
            self.current_read_framebuffer
        } else {
            self.current_framebuffer
        };
        if fb_id == 0 {
            return Err(GlError(0x0502).into());
        }
        let native = if texture == 0 {
            0
        } else {
            let image = self
                .textures
                .get(&texture)
                .context("unknown texture handle")?;
            ensure!(!image.deleted, "texture is deleted");
            image.native
        };
        unsafe {
            (self.framebuffer_api.texture)(target, attachment, textarget, native, level as i32);
        }
        self.check_error()?;
        if attachment == 0x8ce0 {
            let previous = match self.framebuffers[&fb_id].color {
                ColorAttachment::Texture(id) => Some(id),
                _ => None,
            };
            if previous != Some(texture) {
                if let Some(old) = previous {
                    self.textures.get_mut(&old).unwrap().attachments -= 1;
                    self.collect_texture(old);
                }
                if texture != 0 {
                    self.textures.get_mut(&texture).unwrap().attachments += 1;
                }
                self.framebuffers.get_mut(&fb_id).unwrap().color = if texture == 0 {
                    ColorAttachment::None
                } else {
                    ColorAttachment::Texture(texture)
                };
            }
        }
        Ok(())
    }

    pub(crate) fn bind_texture_2d(&mut self, unit: u32, id: u32) -> Result<()> {
        self.bind_texture(unit, id, false)
    }

    pub(crate) fn bind_texture(&mut self, unit: u32, id: u32, cube: bool) -> Result<()> {
        ensure!(
            (unit as usize) < self.texture_units.len(),
            "invalid texture unit"
        );
        let native = if id == 0 {
            0
        } else {
            let texture = self.textures.get(&id).context("unknown texture handle")?;
            ensure!(!texture.deleted, "texture is deleted");
            texture.native
        };
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.bind)(if cube { 0x8513 } else { 0x0de1 }, native);
        }
        self.check_error()?;
        let units = if cube { &mut self.cube_units } else { &mut self.texture_units };
        units[unit as usize] = id;
        Ok(())
    }

    fn bound_texture(&self, unit: u32) -> Result<u32> {
        self.bound_image(unit, false)
    }

    fn bound_image(&self, unit: u32, cube: bool) -> Result<u32> {
        let units = if cube { &self.cube_units } else { &self.texture_units };
        let id = *units
            .get(unit as usize)
            .context("invalid texture unit")?;
        ensure!(id != 0, "no texture bound");
        Ok(id)
    }

    pub(crate) fn texture_image_2d(
        &mut self,
        unit: u32,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<()> {
        ensure!(
            data.len() == obscura_webgl::protocol::texture_upload_bytes(width, height)?,
            "texture byte count mismatch"
        );
        self.texture_storage_2d(unit, width, height, data.as_ptr().cast())
    }

    pub(crate) fn copy_texture_2d(
        &mut self, unit: u32, [x, y]: [i32; 2], destination: Option<[u32; 2]>, [w, h]: [u32; 2],
    ) -> Result<()> {
        let bytes = obscura_webgl::protocol::texture_storage_bytes(w, h)?;
        let id = self.bound_texture(unit)?;
        if self.framebuffer_status()? != 0x8cd5 { return Err(GlError(0x0506).into()); }
        if self.framebuffers.get(&self.current_framebuffer)
            .is_some_and(|fb| fb.color == ColorAttachment::Texture(id))
        {
            return Err(GlError(0x0502).into());
        }
        let [width, height] = self.textures[&id].extent;
        let old = width as usize * height as usize * 4;
        if let Some([dx, dy]) = destination {
            if dx > width || dy > height || w > width - dx || h > height - dy {
                return Err(GlError(0x0501).into());
            }
        } else if self.texture_bytes - old + bytes > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            if let Some([dx, dy]) = destination {
                (self.texture_api.copy_sub)(0x0de1, 0, dx as i32, dy as i32, x, y, w as i32, h as i32);
            } else {
                (self.texture_api.copy)(0x0de1, 0, 0x1908, x, y, w as i32, h as i32, 0);
            }
        }
        self.check_error()?;
        if destination.is_none() {
            let texture = self.textures.get_mut(&id).unwrap();
            texture.bytes = texture.bytes - old + bytes;
            texture.extent = [w, h];
            self.texture_bytes = self.texture_bytes - old + bytes;
        }
        Ok(())
    }

    pub(crate) fn texture_allocate_2d(&mut self, unit: u32, width: u32, height: u32) -> Result<()> {
        // Robust resource initialization guarantees that null storage starts transparent black.
        self.texture_storage_2d(unit, width, height, ptr::null())
    }

    fn texture_storage_2d(
        &mut self,
        unit: u32,
        width: u32,
        height: u32,
        data: *const c_void,
    ) -> Result<()> {
        let bytes = obscura_webgl::protocol::texture_storage_bytes(width, height)?;
        let id = self.bound_texture(unit)?;
        let texture = &self.textures[&id];
        let old_base = texture.extent[0] as usize * texture.extent[1] as usize * 4;
        let total = self.texture_bytes - old_base + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.image)(
                0x0de1,
                0,
                0x1908,
                width as i32,
                height as i32,
                0,
                0x1908,
                0x1401,
                data,
            );
        }
        self.check_error()?;
        let texture = self.textures.get_mut(&id).unwrap();
        // Replacing level zero does not release existing higher mip levels.
        texture.bytes = texture.bytes - old_base + bytes;
        texture.extent = [width, height];
        self.texture_bytes = total;
        Ok(())
    }

    pub(crate) fn cube_image(&mut self, unit: u32, face: u32, size: u32, pixels: Option<&[u8]>) -> Result<()> {
        ensure!((0x8515..=0x851a).contains(&face), "invalid cube face");
        let index = (face - 0x8515) as usize;
        let bytes = obscura_webgl::protocol::texture_storage_bytes(size, size)?;
        let data = if let Some(pixels) = pixels {
            ensure!(pixels.len() == obscura_webgl::protocol::texture_upload_bytes(size, size)?, "cube image size mismatch");
            pixels.as_ptr().cast()
        } else {
            ptr::null()
        };
        let id = self.bound_image(unit, true)?;
        let previous = self.textures[&id].cube_sizes[index] as usize;
        let old_bytes = previous * previous * 4;
        let total = self.texture_bytes - old_bytes + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.image)(face, 0, 0x1908, size as i32, size as i32, 0, 0x1908, 0x1401, data);
        }
        self.check_error()?;
        let texture = self.textures.get_mut(&id).unwrap();
        texture.cube_sizes[index] = size;
        texture.bytes = texture.bytes - old_bytes + bytes;
        self.texture_bytes = total;
        Ok(())
    }

    pub(crate) fn generate_mipmap(&mut self, unit: u32) -> Result<()> {
        let id = self.bound_texture(unit)?;
        let texture = &self.textures[&id];
        let [mut width, mut height] = texture.extent;
        if !self.webgl2 && (!width.is_power_of_two() || !height.is_power_of_two()) {
            return Err(GlError(0x0502).into());
        }
        let mut levels = texture.mip_levels.as_deref().copied().unwrap_or([0; 12]);
        let mut level = 0;
        while width > 1 || height > 1 {
            width = (width / 2).max(1);
            height = (height / 2).max(1);
            levels[level] = width * height * 4;
            level += 1;
        }
        // Levels above the new chain remain allocated after a base-level shrink.
        let bytes = texture.extent[0] as usize * texture.extent[1] as usize * 4
            + levels.iter().map(|bytes| *bytes as usize).sum::<usize>();
        let total = self.texture_bytes - texture.bytes + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.generate_mipmap)(0x0de1);
        }
        self.check_error()?;
        let texture = self.textures.get_mut(&id).unwrap();
        if let Some(stored) = &mut texture.mip_levels {
            **stored = levels;
        } else {
            texture.mip_levels = Some(Box::new(levels));
        }
        texture.bytes = bytes;
        self.texture_bytes = total;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn texture_sub_image_2d(
        &mut self,
        unit: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<()> {
        self.texture_patch(unit, 0x0de1, x, y, width, height, data)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn texture_patch(
        &mut self, unit: u32, target: u32, x: i32, y: i32, width: u32, height: u32, data: &[u8],
    ) -> Result<()> {
        ensure!(matches!(target, 0x0de1 | 0x8515..=0x851a), "invalid patch target");
        ensure!(
            data.len() == obscura_webgl::protocol::texture_upload_bytes(width, height)?,
            "texture byte count mismatch"
        );
        self.bound_image(unit, target != 0x0de1)?;
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.sub_image)(
                target,
                0,
                x,
                y,
                width as i32,
                height as i32,
                0x1908,
                0x1401,
                data.as_ptr().cast(),
            );
        }
        self.check_error()
    }

    pub(crate) fn texture_parameter(&mut self, unit: u32, pname: u32, value: u32) -> Result<()> {
        self.set_texture_parameter(unit, pname, value, false)
    }

    pub(crate) fn set_texture_parameter(&mut self, unit: u32, pname: u32, value: u32, cube: bool) -> Result<()> {
        self.bound_image(unit, cube)?;
        ensure!(
            matches!(pname, 0x2800..=0x2803),
            "unsupported texture parameter"
        );
        unsafe {
            (self.texture_api.active)(0x84c0 + unit);
            (self.texture_api.parameter)(if cube { 0x8513 } else { 0x0de1 }, pname, value as i32);
        }
        self.check_error()
    }

    pub(crate) fn delete_texture(&mut self, id: u32) -> Result<()> {
        let texture = self.textures.get(&id).context("unknown texture handle")?;
        if texture.deleted {
            return Ok(());
        }
        unsafe {
            (self.texture_api.delete)(1, &texture.native);
        }
        self.check_error()?;
        self.textures.get_mut(&id).unwrap().deleted = true;
        if let Some(framebuffer) = self.framebuffers.get_mut(&self.current_framebuffer) {
            if framebuffer.color == ColorAttachment::Texture(id) {
                framebuffer.color = ColorAttachment::None;
                self.textures.get_mut(&id).unwrap().attachments -= 1;
            }
        }
        for bound in self
            .texture_units
            .iter_mut()
            .chain(&mut self.cube_units)
            .chain(&mut self.texture_3d_units)
            .chain(&mut self.texture_2d_array_units)
        {
            if *bound == id {
                *bound = 0;
            }
        }
        self.collect_texture(id);
        Ok(())
    }

    fn collect_texture(&mut self, id: u32) {
        let texture = &self.textures[&id];
        // Unbound framebuffer attachments keep deleted textures and their storage alive.
        if texture.deleted && texture.attachments == 0 {
            self.texture_bytes -= self.textures.remove(&id).unwrap().bytes;
        }
    }

    pub(crate) fn create_framebuffer(&mut self, id: u32) -> Result<()> {
        ensure!(
            id > self.last_framebuffer_id,
            "framebuffer handle is stale or reused"
        );
        if self.framebuffers.len() >= obscura_webgl::protocol::MAX_FRAMEBUFFERS {
            return Err(GlError(0x0505).into());
        }
        self.framebuffers
            .try_reserve(1)
            .map_err(|_| GlError(0x0505))?;
        let mut native = 0;
        unsafe {
            (self.framebuffer_api.create)(1, &mut native);
        }
        if native == 0 {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        if let Err(error) = self.check_error() {
            unsafe {
                (self.framebuffer_api.delete)(1, &native);
            }
            return Err(error);
        }
        self.framebuffers.insert(
            id,
            Framebuffer {
                native,
                color: ColorAttachment::None,
                depth: 0,
                stencil: 0,
                depth_stencil: 0,
                status_override: 0,
            },
        );
        self.last_framebuffer_id = id;
        Ok(())
    }

    pub(crate) fn bind_framebuffer(&mut self, id: u32) -> Result<()> {
        let native = if id == 0 {
            self.stencil_drawing_buffer.as_ref().map_or(0, |storage| storage.framebuffer)
        } else {
            self.framebuffers
                .get(&id)
                .context("unknown framebuffer handle")?
                .native
        };
        unsafe {
            (self.framebuffer_api.bind)(0x8d40, native);
        }
        self.check_error()?;
        self.current_framebuffer = id;
        self.framebuffer_override = if id == 0 { 0 } else { self.framebuffers[&id].status_override };
        if !self.alpha {
            self.color_mask(self.color_write_mask)?;
        }
        Ok(())
    }

    pub(crate) fn framebuffer_texture_2d(&mut self, texture: u32) -> Result<()> {
        if self.current_framebuffer == 0 {
            return Err(GlError(0x0502).into());
        }
        let native = if texture == 0 {
            0
        } else {
            let source = self
                .textures
                .get(&texture)
                .context("unknown texture handle")?;
            ensure!(!source.deleted, "texture is deleted");
            source.native
        };
        unsafe {
            (self.framebuffer_api.texture)(0x8d40, 0x8ce0, 0x0de1, native, 0);
        }
        self.check_error()?;
        self.set_color_attachment(if texture == 0 { ColorAttachment::None } else { ColorAttachment::Texture(texture) });
        Ok(())
    }

    fn set_color_attachment(&mut self, attachment: ColorAttachment) {
        let target = self.framebuffers.get_mut(&self.current_framebuffer).unwrap();
        let previous = target.color;
        if previous == attachment { return; }
        target.color = attachment;
        match attachment {
            ColorAttachment::None => {},
            ColorAttachment::Texture(id) => self.textures.get_mut(&id).unwrap().attachments += 1,
            ColorAttachment::Renderbuffer(id) => self.depth_buffers.get_mut(&id).unwrap().attachments += 1,
        }
        self.release_color_attachment(previous);
    }

    fn release_color_attachment(&mut self, attachment: ColorAttachment) {
        match attachment {
            ColorAttachment::None => {},
            ColorAttachment::Texture(id) => {
                self.textures.get_mut(&id).unwrap().attachments -= 1;
                self.collect_texture(id);
            }
            ColorAttachment::Renderbuffer(id) => {
                self.depth_buffers.get_mut(&id).unwrap().attachments -= 1;
                self.collect_depth_buffer(id);
            }
        }
    }

    pub(crate) fn framebuffer_attachment_parameter(&self, attachment: u32, pname: u32) -> Result<u32> {
        if !matches!(attachment, 0x8ce0 | 0x8d00 | 0x8d20 | 0x821a) {
            return Err(GlError(0x0500).into());
        }
        if self.current_framebuffer == 0 {
            return Err(GlError(0x0502).into());
        }
        if !(0x8cd0..=0x8cd3).contains(&pname) {
            return Err(GlError(0x0500).into());
        }
        if attachment != 0x8ce0 {
            let framebuffer = &self.framebuffers[&self.current_framebuffer];
            let id = match attachment {
                0x8d00 => framebuffer.depth,
                0x8d20 => framebuffer.stencil,
                _ => framebuffer.depth_stencil,
            };
            return match (pname, id) {
                (0x8cd0, 0) => Ok(0),
                (0x8cd0, _) => Ok(0x8d41),
                (0x8cd1, id) if id != 0 => Ok(id),
                _ => Err(GlError(0x0500).into()),
            };
        }
        let mut value = 0;
        unsafe {
            (self.framebuffer_api.attachment_parameter)(0x8d40, attachment, pname, &mut value);
        }
        self.check_error()?;
        if pname == 0x8cd1 {
            let framebuffer = &self.framebuffers[&self.current_framebuffer];
            // Deleted attachments retain their private identity even if driver names are reused.
            let id = match attachment {
                0x8ce0 => match framebuffer.color {
                    ColorAttachment::None => 0,
                    ColorAttachment::Texture(id) | ColorAttachment::Renderbuffer(id) => id,
                },
                0x8d00 => framebuffer.depth,
                _ => 0,
            };
            ensure!(id != 0, "native attachment has no private handle");
            Ok(id)
        } else {
            Ok(value as u32)
        }
    }

    pub(crate) fn framebuffer_status(&self) -> Result<u32> {
        if self.framebuffer_override != 0 { return Ok(self.framebuffer_override); }
        let status = unsafe { (self.framebuffer_api.status)(0x8d40) };
        self.check_error()?;
        Ok(status)
    }

    pub(crate) fn delete_framebuffer(&mut self, id: u32) -> Result<()> {
        let framebuffer = self
            .framebuffers
            .get(&id)
            .context("unknown framebuffer handle")?;
        unsafe {
            (self.framebuffer_api.delete)(1, &framebuffer.native);
        }
        self.check_error()?;
        let removed = self.framebuffers.remove(&id).unwrap();
        if id == self.current_framebuffer {
            self.bind_framebuffer(0)?;
        }
        if id == self.current_read_framebuffer {
            self.current_read_framebuffer = 0;
        }
        self.release_color_attachment(removed.color);
        for attachment in [removed.depth, removed.stencil, removed.depth_stencil] {
            if attachment != 0 {
                self.depth_buffers.get_mut(&attachment).unwrap().attachments -= 1;
                self.collect_depth_buffer(attachment);
            }
        }
        Ok(())
    }

    pub(crate) fn create_depth_buffer(&mut self, id: u32) -> Result<()> {
        ensure!(
            id > self.last_depth_id,
            "depth buffer handle is stale or reused"
        );
        if self.depth_buffers.len() >= 128 {
            return Err(GlError(0x0505).into());
        }
        self.depth_buffers
            .try_reserve(1)
            .map_err(|_| GlError(0x0505))?;
        let mut previous = 0;
        unsafe { (self.query_api.integers)(0x8ca7, &mut previous); }
        self.check_error()?;
        let mut native = 0;
        unsafe {
            (self.depth_api.create)(1, &mut native);
        }
        if native == 0 {
            self.check_error()?;
            return Err(GlError(0x0505).into());
        }
        if let Err(error) = self.check_error() {
            unsafe {
                (self.depth_api.delete)(1, &native);
            }
            return Err(error);
        }
        // Generated names become attachable objects only after their first binding.
        // Materialize once without allocating storage or changing the caller's binding.
        unsafe { (self.depth_api.bind)(0x8d41, native); }
        let materialized = self.check_error();
        unsafe { (self.depth_api.bind)(0x8d41, previous as u32); }
        let restored = self.check_error();
        if let Err(error) = materialized.and(restored) {
            unsafe { (self.depth_api.delete)(1, &native); }
            return Err(error);
        }
        self.depth_buffers.insert(
            id,
            ImageStorage {
                native,
                bytes: 0,
                attachments: 0,
                deleted: false,
                extent: [0; 2],
                format: 0,
                mip_levels: None,
                cube_sizes: [0; 6],
            },
        );
        self.last_depth_id = id;
        Ok(())
    }

    pub(crate) fn depth_buffer_storage(&mut self, id: u32, width: u32, height: u32) -> Result<()> {
        self.renderbuffer_storage(id, 0x81a5, width, height)
    }

    pub(crate) fn renderbuffer_storage(&mut self, id: u32, format: u32, width: u32, height: u32) -> Result<()> {
        let buffer = match self.depth_buffers.get(&id) {
            Some(buffer) if !buffer.deleted => buffer,
            _ => return Err(GlError(0x0502).into()),
        };
        let valid_format = matches!(format, 0x81a5 | 0x8056 | 0x8d62 | 0x8057 | 0x8d48 | 0x84f9)
            || (self.webgl2
                && matches!(
                    format,
                    0x8051
                        | 0x8058
                        | 0x8059
                        | 0x81a6
                        | 0x8229
                        | 0x822b
                        | 0x822d
                        | 0x822e
                        | 0x822f
                        | 0x8230
                        | 0x8814
                        | 0x881a
                        | 0x88f0
                        | 0x8c43
                        | 0x8cac
                        | 0x8cad
                ));
        if !valid_format {
            return Err(GlError(0x0500).into());
        }
        if width > 4096 || height > 4096 {
            return Err(GlError(0x0501).into());
        }
        // Charge four bytes per pixel, including formats implemented with wider native storage.
        let bytes = width as usize * height as usize * 4;
        let total = self.depth_bytes - buffer.bytes + bytes;
        if total > obscura_webgl::protocol::MAX_TOTAL_GPU_BYTES {
            return Err(GlError(0x0505).into());
        }
        unsafe {
            (self.depth_api.bind)(0x8d41, buffer.native);
        }
        self.check_error()?;
        unsafe {
            (self.depth_api.storage)(0x8d41, if format == 0x84f9 { 0x88f0 } else { format }, width as i32, height as i32);
        }
        self.check_error()?;
        let buffer = self.depth_buffers.get_mut(&id).unwrap();
        buffer.bytes = bytes;
        buffer.format = format;
        buffer.extent = [width, height];
        self.depth_bytes = total;
        for framebuffer in self.framebuffers.values_mut() {
            if [framebuffer.depth, framebuffer.stencil, framebuffer.depth_stencil].contains(&id) {
                framebuffer.status_override = Self::logical_framebuffer_status(framebuffer, &self.depth_buffers);
            }
        }
        self.update_framebuffer_override();
        Ok(())
    }

    pub(crate) fn renderbuffer_parameter(&self, id: u32, pname: u32) -> Result<u32> {
        let native = match self.depth_buffers.get(&id) {
            Some(buffer) if !buffer.deleted => buffer.native,
            _ => return Err(GlError(0x0502).into()),
        };
        if !matches!(pname, 0x8d42..=0x8d44 | 0x8d50..=0x8d55) {
            return Err(GlError(0x0500).into());
        }
        let mut previous = 0;
        unsafe {
            (self.query_api.integers)(0x8ca7, &mut previous);
        }
        self.check_error()?;
        if previous as u32 != native {
            unsafe { (self.depth_api.bind)(0x8d41, native); }
            self.check_error()?;
        }
        let mut value = 0;
        unsafe { (self.depth_api.parameter)(0x8d41, pname, &mut value); }
        let result = self.check_error();
        if previous as u32 != native {
            unsafe { (self.depth_api.bind)(0x8d41, previous as u32); }
            let restored = self.check_error();
            result?;
            restored?;
        } else {
            result?;
        }
        Ok(if pname == 0x8d44 && value == 0x88f0 { 0x84f9 } else { value as u32 })
    }

    pub(crate) fn framebuffer_depth_buffer(&mut self, id: u32) -> Result<()> {
        self.framebuffer_renderbuffer(0x8d00, id)
    }

    pub(crate) fn framebuffer_renderbuffer(&mut self, attachment: u32, id: u32) -> Result<()> {
        if !matches!(attachment, 0x8ce0 | 0x8d00 | 0x8d20 | 0x821a) {
            return Err(GlError(0x0500).into());
        }
        if self.current_framebuffer == 0 { return Err(GlError(0x0502).into()); }
        let native = if id == 0 { 0 } else {
            match self.depth_buffers.get(&id) {
                Some(buffer) if !buffer.deleted => buffer.native,
                _ => return Err(GlError(0x0502).into()),
            }
        };
        if attachment == 0x8ce0 {
            unsafe { (self.framebuffer_api.renderbuffer)(0x8d40, attachment, 0x8d41, native); }
            self.check_error()?;
            self.set_color_attachment(if id == 0 { ColorAttachment::None } else { ColorAttachment::Renderbuffer(id) });
            return Ok(());
        }
        let framebuffer = &self.framebuffers[&self.current_framebuffer];
        let mut slots = [framebuffer.depth, framebuffer.stencil, framebuffer.depth_stencil];
        let index = match attachment { 0x8d00 => 0, 0x8d20 => 1, _ => 2 };
        let previous = slots[index];
        if previous == id { return Ok(()); }
        slots[index] = id;
        self.apply_depth_stencil_slots(slots)?;
        let framebuffer = self.framebuffers.get_mut(&self.current_framebuffer).unwrap();
        [framebuffer.depth, framebuffer.stencil, framebuffer.depth_stencil] = slots;
        if id != 0 { self.depth_buffers.get_mut(&id).unwrap().attachments += 1; }
        if previous != 0 {
            self.depth_buffers.get_mut(&previous).unwrap().attachments -= 1;
            self.collect_depth_buffer(previous);
        }
        self.refresh_current_framebuffer();
        Ok(())
    }

    fn apply_depth_stencil_slots(&self, slots: [u32; 3]) -> Result<()> {
        // ANGLE's WebGL validation distinguishes a packed attachment from two separate slots.
        unsafe { (self.framebuffer_api.renderbuffer)(0x8d40, 0x821a, 0x8d41, 0); }
        self.check_error()?;
        for (attachment, id) in [(0x8d00, slots[0]), (0x8d20, slots[1]), (0x821a, slots[2])] {
            if attachment == 0x821a && id == 0 { continue; }
            let native = if id == 0 { 0 } else { self.depth_buffers[&id].native };
            unsafe { (self.framebuffer_api.renderbuffer)(0x8d40, attachment, 0x8d41, native); }
            self.check_error()?;
        }
        Ok(())
    }

    fn logical_framebuffer_status(framebuffer: &Framebuffer, buffers: &HashMap<u32, ImageStorage>) -> u32 {
        let slots = [(framebuffer.depth, 0x81a5), (framebuffer.stencil, 0x8d48), (framebuffer.depth_stencil, 0x84f9)];
        if slots.iter().filter(|(id, _)| *id != 0).count() > 1 { return 0x8cdd; }
        if slots.iter().any(|(id, format)| *id != 0 && buffers[id].format != *format) { return 0x8cd6; }
        0
    }

    fn refresh_current_framebuffer(&mut self) {
        if let Some(framebuffer) = self.framebuffers.get_mut(&self.current_framebuffer) {
            framebuffer.status_override = Self::logical_framebuffer_status(framebuffer, &self.depth_buffers);
        }
        self.update_framebuffer_override();
    }

    fn update_framebuffer_override(&mut self) {
        self.framebuffer_override = self.framebuffers.get(&self.current_framebuffer).map_or(0, |framebuffer| framebuffer.status_override);
    }

    fn validate_framebuffer_access(&self) -> Result<()> {
        if self.framebuffer_override != 0 { return Err(GlError(0x0506).into()); }
        Ok(())
    }

    fn collect_depth_buffer(&mut self, id: u32) {
        let buffer = &self.depth_buffers[&id];
        if buffer.deleted && buffer.attachments == 0 {
            let buffer = self.depth_buffers.remove(&id).unwrap();
            unsafe { (self.depth_api.delete)(1, &buffer.native); }
            self.depth_bytes -= buffer.bytes;
        }
    }

    pub(crate) fn delete_depth_buffer(&mut self, id: u32) -> Result<()> {
        let buffer = self.depth_buffers.get(&id).context("unknown renderbuffer handle")?;
        if buffer.deleted { return Ok(()); }
        let native = buffer.native;
        let mut binding = 0;
        unsafe { (self.query_api.integers)(0x8ca7, &mut binding); }
        self.check_error()?;
        if binding as u32 == native {
            unsafe { (self.depth_api.bind)(0x8d41, 0); }
            self.check_error()?;
        }
        // Keep native storage alive while any logical attachment retains it, including slots
        // temporarily shadowed by a combined depth/stencil attachment on an unbound framebuffer.
        self.depth_buffers.get_mut(&id).unwrap().deleted = true;
        if let Some(framebuffer) = self.framebuffers.get_mut(&self.current_framebuffer) {
            if framebuffer.color == ColorAttachment::Renderbuffer(id) {
                unsafe { (self.framebuffer_api.renderbuffer)(0x8d40, 0x8ce0, 0x8d41, 0); }
                framebuffer.color = ColorAttachment::None;
                self.depth_buffers.get_mut(&id).unwrap().attachments -= 1;
            }
            for slot in [&mut framebuffer.depth, &mut framebuffer.stencil, &mut framebuffer.depth_stencil] {
                if *slot == id {
                    *slot = 0;
                    self.depth_buffers.get_mut(&id).unwrap().attachments -= 1;
                }
            }
            let slots = [framebuffer.depth, framebuffer.stencil, framebuffer.depth_stencil];
            self.apply_depth_stencil_slots(slots)?;
        }
        self.refresh_current_framebuffer();
        self.collect_depth_buffer(id);
        self.check_error()
    }

    pub(crate) fn capability(&self, capability: u32, enabled: bool) -> Result<()> {
        if !(capability == 0x8c89 && self.feedback.is_some()) && !matches!(capability, 0x0be2 | 0x0b44 | 0x0b71 | 0x0bd0 | 0x8037 | 0x809e | 0x80a0 | 0x0c11 | 0x0b90) {
            return Err(GlError(0x0500).into());
        }
        unsafe { if enabled { (self.enable)(capability); } else { (self.disable)(capability); } }
        self.check_error()
    }
    pub(crate) fn clear_stencil(&self, value: i32) -> Result<()> {
        unsafe { (self.query_api.clear_stencil)(value); }
        self.check_error()
    }
    pub(crate) fn stencil_func(&self, face: u32, function: u32, reference: i32, mask: u32) -> Result<()> {
        unsafe { (self.query_api.stencil_func)(face, function, reference, mask); }
        self.check_error()
    }
    pub(crate) fn stencil_mask(&self, face: u32, mask: u32) -> Result<()> {
        unsafe { (self.query_api.stencil_mask)(face, mask); }
        self.check_error()
    }
    pub(crate) fn stencil_op(&self, face: u32, fail: u32, depth_fail: u32, depth_pass: u32) -> Result<()> {
        unsafe { (self.query_api.stencil_op)(face, fail, depth_fail, depth_pass); }
        self.check_error()
    }

    pub(crate) fn depth_test(&self, enabled: bool) -> Result<()> {
        unsafe {
            if enabled {
                (self.enable)(0x0b71);
            } else {
                (self.disable)(0x0b71);
            }
        }
        self.check_error()
    }

    pub(crate) fn depth_range(&self, near: f32, far: f32) -> Result<()> {
        unsafe { (self.raster_api.depth_range)(near, far); }
        self.check_error()
    }

    pub(crate) fn hint(&self, target: u32, mode: u32) -> Result<()> {
        if target == 0x8b8b && self.instancing.is_none() {
            return Err(GlError(0x0500).into());
        }
        unsafe { (self.raster_api.hint)(target, mode); }
        self.check_error()
    }

    pub(crate) fn line_width(&self, width: f32) -> Result<()> {
        unsafe { (self.raster_api.line_width)(width); }
        self.check_error()
    }

    pub(crate) fn polygon_offset(&self, factor: f32, units: f32) -> Result<()> {
        unsafe { (self.raster_api.polygon_offset)(factor, units); }
        self.check_error()
    }

    pub(crate) fn sample_coverage(&self, value: f32, invert: bool) -> Result<()> {
        unsafe { (self.raster_api.sample_coverage)(value, u8::from(invert)); }
        self.check_error()
    }

    pub(crate) fn depth_func(&self, value: u32) -> Result<()> {
        ensure!(
            (0x0200..=0x0207).contains(&value),
            "invalid depth comparison"
        );
        unsafe {
            (self.depth_api.function)(value);
        }
        self.check_error()
    }

    pub(crate) fn depth_mask(&self, enabled: bool) -> Result<()> {
        unsafe {
            (self.depth_api.mask)(u8::from(enabled));
        }
        self.check_error()
    }

    pub(crate) fn clear_depth(&self, value: f32) -> Result<()> {
        self.validate_framebuffer_access()?;
        ensure!(value.is_finite(), "nonfinite clear depth");
        unsafe {
            (self.depth_api.clear)(value);
            (self.clear_buffer)(0x0100);
        }
        self.check_error()
    }

    pub(crate) fn blend(&self, enabled: bool) -> Result<()> {
        unsafe {
            if enabled {
                (self.enable)(0x0be2);
            } else {
                (self.disable)(0x0be2);
            }
        }
        self.check_error()
    }

    pub(crate) fn blend_func_separate(
        &self,
        src_rgb: u32,
        dst_rgb: u32,
        src_alpha: u32,
        dst_alpha: u32,
    ) -> Result<()> {
        obscura_webgl::protocol::validate_blend_factors(src_rgb, dst_rgb, src_alpha, dst_alpha)?;
        unsafe {
            (self.blend_api.function)(src_rgb, dst_rgb, src_alpha, dst_alpha);
        }
        self.check_error()
    }

    pub(crate) fn blend_equation_separate(&self, rgb: u32, alpha: u32) -> Result<()> {
        obscura_webgl::protocol::validate_blend_equations(rgb, alpha)?;
        unsafe {
            (self.blend_api.equation)(rgb, alpha);
        }
        self.check_error()
    }

    pub(crate) fn blend_color(&self, value: [f32; 4]) -> Result<()> {
        ensure!(value.iter().all(|v| v.is_finite()), "nonfinite blend color");
        unsafe {
            (self.blend_api.color)(value[0], value[1], value[2], value[3]);
        }
        self.check_error()
    }

    pub(crate) fn scissor_test(&self, enabled: bool) -> Result<()> {
        unsafe {
            if enabled {
                (self.enable)(0x0c11);
            } else {
                (self.disable)(0x0c11);
            }
        }
        self.check_error()
    }

    pub(crate) fn scissor(&self, x: i32, y: i32, width: u32, height: u32) -> Result<()> {
        ensure!(
            width <= i32::MAX as u32 && height <= i32::MAX as u32,
            "invalid scissor extent"
        );
        unsafe {
            (self.raster_api.scissor)(x, y, width as i32, height as i32);
        }
        self.check_error()
    }

    pub(crate) fn color_mask(&mut self, mask: [bool; 4]) -> Result<()> {
        unsafe {
            (self.raster_api.color_mask)(
                mask[0].into(),
                mask[1].into(),
                mask[2].into(),
                (mask[3] && (self.alpha || self.current_framebuffer != 0)).into(),
            );
        }
        self.check_error()?;
        self.color_write_mask = mask;
        Ok(())
    }

    pub(crate) fn cull(&self, enabled: bool) -> Result<()> {
        unsafe {
            if enabled {
                (self.enable)(0x0b44);
            } else {
                (self.disable)(0x0b44);
            }
        }
        self.check_error()
    }

    pub(crate) fn cull_face(&self, value: u32) -> Result<()> {
        ensure!(
            matches!(value, 0x0404 | 0x0405 | 0x0408),
            "invalid cull face"
        );
        unsafe {
            (self.raster_api.cull_face)(value);
        }
        self.check_error()
    }

    pub(crate) fn front_face(&self, value: u32) -> Result<()> {
        ensure!(matches!(value, 0x0900 | 0x0901), "invalid front face");
        unsafe {
            (self.raster_api.front_face)(value);
        }
        self.check_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn integer_uniform_vectors_store_signed_arrays_and_reject_wrong_types() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_program(1).unwrap();
        for (id, kind, source) in [
            (
                1,
                0x8b31,
                "uniform int one[2]; uniform ivec2 two[2]; uniform ivec3 three[2]; uniform ivec4 four[2]; uniform bvec4 flags; uniform float wrong; void main(){gl_Position=vec4(float(one[0]+one[1]+two[0].x+two[1].x+three[0].x+three[1].x+four[0].x+four[1].x)+wrong+float(flags.x)+float(flags.y)+float(flags.z)+float(flags.w));}",
            ),
            (
                2,
                0x8b30,
                "precision mediump float; void main(){gl_FragColor=vec4(1.);}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            assert!(context.shader_status(id).unwrap());
            context.attach_shader(1, id).unwrap();
        }
        context.link_program(1).unwrap();
        assert!(context.program_status(1).unwrap());
        context.use_program(1).unwrap();
        let get: unsafe extern "C" fn(u32, i32, *mut i32) =
            unsafe { std::mem::transmute((context.get_proc)(c"glGetUniformiv".as_ptr())) };
        let native_program = context.programs[&1].native;
        for (name, components, values) in [
            ("one", 1, vec![-17, 23]),
            ("two", 2, vec![-1, 2, -3, 4]),
            ("three", 3, vec![-1, 2, -3, 4, -5, 6]),
            ("four", 4, vec![-1, 2, -3, 4, -5, 6, -7, 8]),
        ] {
            context.uniform_int(1, name, components, &values).unwrap();
            for index in 0..2 {
                let location = context
                    .query_uniform_location(1, &format!("{name}[{index}]"))
                    .unwrap();
                assert!(location >= 0);
                let mut actual = [0; 4];
                unsafe {
                    get(native_program, location, actual.as_mut_ptr());
                }
                assert_eq!(
                    &actual[..components as usize],
                    &values[index * components as usize..(index + 1) * components as usize]
                );
            }
        }
        context.uniform_int(1, "flags", 4, &[-1, 0, 5, 0]).unwrap();
        let mut flags = [0; 4];
        unsafe {
            get(
                native_program,
                context.query_uniform_location(1, "flags").unwrap(),
                flags.as_mut_ptr(),
            );
        }
        assert_eq!(flags, [1, 0, 1, 0]);
        for (program, name, components, values) in [
            (1, "wrong", 1, vec![3]),
            (1, "two", 3, vec![1, 2, 3]),
            (2, "one", 1, vec![4]),
        ] {
            assert_eq!(
                context
                    .uniform_int(program, name, components, &values)
                    .unwrap_err()
                    .downcast_ref::<GlError>()
                    .unwrap()
                    .0,
                0x0502
            );
        }
        context.uniform_int(1, "missing", 1, &[99]).unwrap();
        context.uniform_int(1, "one", 1, &[-9]).unwrap();
        let mut value = 0;
        unsafe {
            get(
                native_program,
                context.query_uniform_location(1, "one").unwrap(),
                &mut value,
            );
        }
        assert_eq!(value, -9);
        context.check_error().unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn mipmaps_keep_retained_levels_budgeted_and_allocation_zeroed() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_texture(1).unwrap();
        context.bind_texture_2d(0, 1).unwrap();
        assert_eq!(
            context
                .generate_mipmap(0)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0502
        );
        context.texture_allocate_2d(0, 256, 256).unwrap();
        context.create_framebuffer(1).unwrap();
        context.bind_framebuffer(1).unwrap();
        context.framebuffer_texture_2d(1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![0; 4]);
        context
            .texture_sub_image_2d(0, 0, 0, 1, 1, &[20, 40, 60, 255])
            .unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![20, 40, 60, 255]);
        context.bind_framebuffer(0).unwrap();
        context.generate_mipmap(0).unwrap();
        let mip_bytes: usize = (0..8).map(|level| 4usize * (1 << (2 * level))).sum();
        assert_eq!(context.texture_bytes, 256 * 256 * 4 + mip_bytes);
        context.texture_allocate_2d(0, 4, 4).unwrap();
        assert_eq!(context.texture_bytes, 4 * 4 * 4 + mip_bytes);
        context.generate_mipmap(0).unwrap();
        // Only the first two mip levels are replaced. Old smaller levels remain allocated.
        let retained = mip_bytes - 128 * 128 * 4 - 64 * 64 * 4 + 2 * 2 * 4 + 4;
        assert_eq!(context.texture_bytes, 4 * 4 * 4 + retained);
        context.texture_allocate_2d(0, 3, 2).unwrap();
        assert_eq!(
            context
                .generate_mipmap(0)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0502
        );
        context.delete_texture(1).unwrap();
        context.delete_framebuffer(1).unwrap();
        assert_eq!(context.texture_bytes, 0);
        context.create_texture(2).unwrap();
        context.bind_texture_2d(0, 2).unwrap();
        context.texture_allocate_2d(0, 2048, 1024).unwrap();
        assert_eq!(
            context
                .generate_mipmap(0)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        assert_eq!(context.texture_bytes, 8 * 1024 * 1024);
        context.texture_allocate_2d(0, 0, 0).unwrap();
        assert_eq!(context.texture_bytes, 0);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn invalid_raster_updates_leave_native_state_unchanged() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let context = Context::new(Path::new(&runtime), 2, 2).unwrap();
        context.scissor(-1, 0, 2, 1).unwrap();
        context.cull_face(0x0404).unwrap();
        context.front_face(0x0900).unwrap();
        assert!(context.scissor(0, 0, u32::MAX, 1).is_err());
        assert!(context.scissor(0, 0, 1, u32::MAX).is_err());
        assert!(context.cull_face(0).is_err());
        assert!(context.front_face(0).is_err());
        let query: unsafe extern "C" fn(u32, *mut i32) =
            unsafe { std::mem::transmute((context.get_proc)(c"glGetIntegerv".as_ptr())) };
        let mut scissor = [0; 4];
        let mut cull = 0;
        let mut front = 0;
        unsafe {
            query(0x0c10, scissor.as_mut_ptr());
            query(0x0b45, &mut cull);
            query(0x0b46, &mut front);
        }
        assert_eq!(scissor, [-1, 0, 2, 1]);
        assert_eq!(cull, 0x0404);
        assert_eq!(front, 0x0900);
        context.check_error().unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn invalid_blend_updates_preserve_previous_state() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let query: unsafe extern "C" fn(u32, *mut i32) =
            unsafe { std::mem::transmute((context.get_proc)(c"glGetIntegerv".as_ptr())) };
        let state = || {
            [0x0be2, 0x80c9, 0x80c8, 0x80cb, 0x80ca, 0x8009, 0x883d].map(|pname| {
                let mut value = -1;
                unsafe {
                    query(pname, &mut value);
                }
                value
            })
        };
        assert_eq!(state(), [0, 1, 0, 1, 0, 0x8006, 0x8006]);
        context.blend(true).unwrap();
        context.blend_func_separate(0x0302, 0x0303, 1, 0).unwrap();
        context.blend_equation_separate(0x800a, 0x800b).unwrap();
        let expected = [1, 0x0302, 0x0303, 1, 0, 0x800a, 0x800b];
        assert_eq!(state(), expected);
        for (src_rgb, dst_rgb, src_alpha, dst_alpha) in [
            (0xffff, 0, 1, 0),
            (1, 0x0308, 1, 0),
            (1, 0, 0xffff, 0),
            (1, 0, 1, 0x0308),
            (0x8001, 0x8003, 1, 0),
            (0x8004, 0x8002, 1, 0),
        ] {
            assert!(
                context
                    .blend_func_separate(src_rgb, dst_rgb, src_alpha, dst_alpha)
                    .is_err()
            );
            assert_eq!(state(), expected);
        }
        for (rgb, alpha) in [(0x8007, 0x8006), (0x8006, 0x8008)] {
            assert!(context.blend_equation_separate(rgb, alpha).is_err());
            assert_eq!(state(), expected);
        }
        context.blend_color([0.25, 0.5, 0.75, 1.]).unwrap();
        assert!(context.blend_color([f32::NAN, 0., 0., 0.]).is_err());
        let query_float: unsafe extern "C" fn(u32, *mut f32) =
            unsafe { std::mem::transmute((context.get_proc)(c"glGetFloatv".as_ptr())) };
        let mut color = [0.; 4];
        unsafe {
            query_float(0x8005, color.as_mut_ptr());
        }
        assert_eq!(color, [0.25, 0.5, 0.75, 1.]);
        for factor in [
            0, 1, 0x0300, 0x0301, 0x0302, 0x0303, 0x0304, 0x0305, 0x0306, 0x0307, 0x8001, 0x8002,
            0x8003, 0x8004,
        ] {
            context
                .blend_func_separate(factor, factor, factor, factor)
                .unwrap();
        }
        context.blend_func_separate(0x0308, 0, 0x0308, 0).unwrap();
        // Only the RGB pair has WebGL's constant-color/constant-alpha restriction.
        context.blend_func_separate(1, 0, 0x8001, 0x8003).unwrap();
        context.blend(false).unwrap();
        assert_eq!(state()[0], 0);
        context.check_error().unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn renderbuffer_queries_report_native_storage_and_restore_binding() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let binding = |context: &Context| {
            let mut id = 0;
            unsafe { (context.query_api.integers)(0x8ca7, &mut id); }
            context.check_error().unwrap();
            id as u32
        };
        for pname in [0x8d42, u32::MAX] {
            let error = context.renderbuffer_parameter(0, pname).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0502);
        }
        context.create_depth_buffer(41).unwrap();
        for (pname, expected) in [(0x8d42,0), (0x8d43,0), (0x8d44,0x8056),
            (0x8d50,0), (0x8d51,0), (0x8d52,0), (0x8d53,0), (0x8d54,0), (0x8d55,0)] {
            assert_eq!(context.renderbuffer_parameter(41, pname).unwrap(), expected);
            assert_eq!(binding(&context), 0);
        }
        context.create_depth_buffer(53).unwrap();
        context.depth_buffer_storage(53, 3, 4).unwrap();
        let previous = binding(&context);
        for (pname, expected) in [(0x8d42,3), (0x8d43,4), (0x8d44,0x81a5),
            (0x8d50,0), (0x8d51,0), (0x8d52,0), (0x8d53,0), (0x8d54,16), (0x8d55,0)] {
            assert_eq!(context.renderbuffer_parameter(53, pname).unwrap(), expected);
            assert_eq!(context.renderbuffer_parameter(41, 0x8d42).unwrap(), 0);
            assert_eq!(binding(&context), previous);
        }
        let error = context.renderbuffer_parameter(41, u32::MAX).unwrap_err();
        assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0500);
        assert_eq!(binding(&context), previous);
        context.depth_buffer_storage(41, 2, 1).unwrap();
        let bound41 = binding(&context);
        assert_eq!(context.renderbuffer_parameter(53, 0x8d42).unwrap(), 3);
        assert_eq!(binding(&context), bound41);
        assert_eq!(context.depth_bytes, 56);
        context.depth_buffer_storage(41, 0, 0).unwrap();
        assert_eq!(context.renderbuffer_parameter(41, 0x8d42).unwrap(), 0);
        assert_eq!(context.renderbuffer_parameter(41, 0x8d43).unwrap(), 0);
        assert_eq!(context.depth_bytes, 48);
        context.create_framebuffer(61).unwrap();
        context.bind_framebuffer(61).unwrap();
        context.framebuffer_depth_buffer(53).unwrap();
        context.bind_framebuffer(0).unwrap();
        context.delete_depth_buffer(53).unwrap();
        assert!(context.depth_buffers[&53].deleted);
        let error = context.renderbuffer_parameter(53, 0x8d42).unwrap_err();
        assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0502);
        assert_eq!(binding(&context), bound41);
        assert_eq!(context.renderbuffer_parameter(41, 0x8d44).unwrap(), 0x81a5);
        context.delete_framebuffer(61).unwrap();
        assert_eq!(context.depth_bytes, 0);
    }

    fn stencil_test_program(context: &mut Context) {
        for (id, kind, source) in [
            (1, 0x8b31, "void main(){gl_Position=vec4(0.,0.,0.,1.);gl_PointSize=1.;}"),
            (2, 0x8b30, "precision mediump float;uniform vec4 tint;void main(){gl_FragColor=tint;}"),
        ] {
            context.create_shader(id, kind).unwrap(); context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap(); assert!(context.shader_status(id).unwrap());
        }
        context.create_program(1).unwrap(); context.attach_shader(1,1).unwrap();
        context.attach_shader(1,2).unwrap(); context.link_program(1).unwrap();
        assert!(context.program_status(1).unwrap()); context.use_program(1).unwrap();
        context.uniform4f(1,"tint",[1.,0.,0.,1.]).unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn stencil_slots_enforce_webgl_completeness_and_retain_shadowed_deleted_storage() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime),1,1).unwrap();
        stencil_test_program(&mut context);
        context.create_texture(1).unwrap(); context.bind_texture_2d(0,1).unwrap();
        context.texture_image_2d(0,1,1,&[0,0,255,255]).unwrap();
        context.create_framebuffer(1).unwrap(); context.bind_framebuffer(1).unwrap();
        context.framebuffer_texture_2d(1).unwrap();
        let pairs = [(0x8d00,1,0x81a5),(0x8d20,2,0x8d48),(0x821a,3,0x84f9)];
        for (_,id,format) in pairs {
            context.create_depth_buffer(id).unwrap(); context.renderbuffer_storage(id,format,1,1).unwrap();
            assert_eq!(context.renderbuffer_parameter(id,0x8d44).unwrap(),format);
        }
        assert_eq!(context.renderbuffer_parameter(2,0x8d55).unwrap(),8);
        assert_eq!(context.renderbuffer_parameter(3,0x8d55).unwrap(),8);
        assert!(context.renderbuffer_parameter(3,0x8d54).unwrap()>=16);
        for (slot,_,_) in pairs {
            for (correct,id,_) in pairs {
                context.framebuffer_renderbuffer(slot,id).unwrap();
                assert_eq!(context.framebuffer_attachment_parameter(slot,0x8cd1).unwrap(),id);
                assert_eq!(context.framebuffer_status().unwrap(),if slot==correct {0x8cd5} else {0x8cd6}, "slot {slot:#x}, format slot {correct:#x}");
                context.framebuffer_renderbuffer(slot,0).unwrap();
            }
        }
        for (first,a,_) in pairs {
            for (second,b,_) in pairs {
                if first==second {continue;}
                context.framebuffer_renderbuffer(first,a).unwrap();
                context.clear([0.,0.,1.,1.]).unwrap();
                context.framebuffer_renderbuffer(second,b).unwrap();
                assert_eq!(context.framebuffer_status().unwrap(),0x8cdd);
                assert_eq!(context.framebuffer_attachment_parameter(first,0x8cd1).unwrap(),a);
                assert_eq!(context.framebuffer_attachment_parameter(second,0x8cd1).unwrap(),b);
                for result in [context.clear([1.,0.,0.,1.]),context.draw_arrays(0,0,1),context.read_pixels().map(|_|())] {
                    assert_eq!(result.unwrap_err().downcast_ref::<GlError>().unwrap().0,0x0506);
                }
                context.framebuffer_renderbuffer(second,0).unwrap();
                assert_eq!(context.framebuffer_status().unwrap(),0x8cd5);
                assert_eq!(context.read_pixels().unwrap(),[0,0,255,255]);
                context.framebuffer_renderbuffer(first,0).unwrap();
            }
        }
        context.framebuffer_renderbuffer(0x8d00,1).unwrap();
        context.renderbuffer_storage(1,0x8d48,1,1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(),0x8cd6);
        context.renderbuffer_storage(1,0x81a5,1,1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(),0x8cd5);
        context.framebuffer_renderbuffer(0x8d00,0).unwrap();
        context.create_framebuffer(2).unwrap(); context.bind_framebuffer(2).unwrap();
        context.framebuffer_texture_2d(1).unwrap(); context.framebuffer_renderbuffer(0x8d00,1).unwrap();
        context.depth_test(true).unwrap(); context.clear_depth(1.).unwrap();
        context.uniform4f(1,"tint",[0.,0.,1.,1.]).unwrap(); context.draw_arrays(0,0,1).unwrap();
        context.framebuffer_renderbuffer(0x821a,3).unwrap();
        context.bind_framebuffer(1).unwrap(); context.delete_depth_buffer(1).unwrap();
        context.bind_framebuffer(2).unwrap(); context.framebuffer_renderbuffer(0x821a,0).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(),0x8cd5);
        assert_eq!(context.framebuffer_attachment_parameter(0x8d00,0x8cd1).unwrap(),1);
        context.uniform4f(1,"tint",[1.,0.,0.,1.]).unwrap(); context.draw_arrays(0,0,1).unwrap();
        assert_eq!(context.read_pixels().unwrap(),[0,0,255,255],"restored deleted depth still occludes");
        context.delete_framebuffer(2).unwrap(); assert!(!context.depth_buffers.contains_key(&1));
        assert_eq!(context.depth_bytes,8);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn stencil_state_drives_pixels_and_validates_effective_front_back_masks() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new_with_stencil(Path::new(&runtime),1,1,true,true,true).unwrap();
        stencil_test_program(&mut context);
        let parameter = |context: &Context,pname| u32::from_le_bytes(context.parameter(pname).unwrap()[8..12].try_into().unwrap());
        assert_eq!(parameter(&context,0x0d57),8);
        context.clear_stencil(-1).unwrap(); assert_eq!(parameter(&context,0x0b91),u32::MAX);
        context.clear_stencil(0).unwrap(); context.set_clear_color([0.,0.,1.,1.]).unwrap();
        context.clear_mask(0x4400).unwrap(); context.capability(0x0b90,true).unwrap();
        context.stencil_func(0x0408,0x0202,1,u32::MAX).unwrap(); context.draw_arrays(0,0,1).unwrap();
        assert_eq!(context.read_pixels().unwrap(),[0,0,255,255]);
        context.stencil_func(0x0408,0x0207,1,u32::MAX).unwrap();
        context.stencil_op(0x0408,0x1e00,0x1e00,0x1e01).unwrap();
        context.color_mask([false;4]).unwrap(); context.draw_arrays(0,0,1).unwrap();
        context.color_mask([true;4]).unwrap(); context.stencil_func(0x0408,0x0202,1,u32::MAX).unwrap();
        context.draw_arrays(0,0,1).unwrap(); assert_eq!(context.read_pixels().unwrap(),[255,0,0,255]);
        context.stencil_mask(0x0408,u32::MAX).unwrap(); context.clear_stencil(0xab).unwrap(); context.clear_mask(0x0400).unwrap();
        context.stencil_mask(0x0408,0x0f).unwrap(); context.clear_stencil(5).unwrap(); context.clear_mask(0x0400).unwrap();
        context.stencil_func(0x0408,0x0202,0xa5,255).unwrap(); context.stencil_op(0x0408,0x1e00,0x1e00,0x1e00).unwrap();
        context.uniform4f(1,"tint",[0.,1.,0.,1.]).unwrap(); context.draw_arrays(0,0,1).unwrap();
        assert_eq!(context.read_pixels().unwrap(),[0,255,0,255]);
        context.stencil_func(0x0408,0x0207,1,255).unwrap();
        context.stencil_mask(0x0404,0x100ff).unwrap(); context.stencil_mask(0x0405,255).unwrap();
        context.draw_arrays(0,0,1).unwrap();
        for change in 0..3 {
            context.stencil_func(0x0408,0x0207,1,255).unwrap(); context.stencil_mask(0x0408,255).unwrap();
            match change {
                0 => context.stencil_func(0x0405,0x0207,2,255).unwrap(),
                1 => context.stencil_func(0x0405,0x0207,1,254).unwrap(),
                _ => context.stencil_mask(0x0405,254).unwrap(),
            }
            let error=context.draw_arrays(0,0,1).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0,0x0502);
            context.capability(0x0b90,false).unwrap(); context.draw_arrays(0,0,1).unwrap();
            context.capability(0x0b90,true).unwrap();
        }
        context.stencil_func(0x0408,0x0207,0,255).unwrap(); context.stencil_mask(0x0408,255).unwrap();
        context.clear_stencil(17).unwrap(); context.stencil_mask(0x0404,0x1ff).unwrap();
        context.reset_drawing_buffer().unwrap();
        assert_eq!(parameter(&context,0x0b91),17); assert_eq!(parameter(&context,0x0b98),0x1ff);
        context.stencil_func(0x0408,0x0202,0,255).unwrap(); context.draw_arrays(0,0,1).unwrap();
        assert_eq!(context.read_pixels().unwrap(),[0,255,0,255]);
        context.resize(2,2).unwrap(); assert_eq!(parameter(&context,0x0d57),8);
        assert_eq!(parameter(&context,0x0b91),17); assert_eq!(parameter(&context,0x0b98),0x1ff);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn stencil_only_resize_preserves_author_state() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new_with_stencil(Path::new(&runtime),2,2,true,false,true).unwrap();
        let scissor = context.parameter(0x0c10).unwrap();
        let dimensions: Vec<_> = scissor[8..24].as_chunks::<4>().0.iter()
            .map(|bytes| i32::from_le_bytes(*bytes)).collect();
        assert_eq!(dimensions,[0,0,2,2]);
        stencil_test_program(&mut context);
        context.create_texture(11).unwrap(); context.bind_texture_2d(3,11).unwrap();
        context.texture_image_2d(3,1,1,&[0,0,255,255]).unwrap();
        context.create_depth_buffer(12).unwrap(); context.renderbuffer_storage(12,0x8d48,1,1).unwrap();
        context.create_framebuffer(13).unwrap(); context.bind_framebuffer(13).unwrap();
        context.framebuffer_texture_2d(11).unwrap(); context.framebuffer_renderbuffer(0x8d20,12).unwrap();
        context.viewport(0,0,1,1).unwrap(); context.scissor(0,0,1,1).unwrap();
        context.scissor_test(true).unwrap(); context.clear_stencil(17).unwrap();
        context.stencil_mask(0x0404,0x1ff).unwrap(); context.stencil_mask(0x0405,255).unwrap();
        context.color_mask([false,true,false,true]).unwrap();
        let bindings = |context: &Context| {
            let mut values = [0;4];
            for (slot,pname) in [0x8ca6,0x8069,0x8ca7,0x84e0].into_iter().enumerate() {
                unsafe { (context.query_api.integers)(pname,&mut values[slot]); }
            }
            context.check_error().unwrap(); values
        };
        let before = bindings(&context);
        let names = [0x0ba2,0x0c10,0x0c11,0x0b91,0x0b98,0x8ca5,0x0c23];
        let state: Vec<_> = names.iter().map(|&p|context.parameter(p).unwrap()).collect();
        context.resize(3,2).unwrap();
        assert_eq!(bindings(&context),before);
        for (p,expected) in names.into_iter().zip(state) { assert_eq!(context.parameter(p).unwrap(),expected); }
        assert_eq!(context.read_pixels_rect(0,0,1,1).unwrap(),[0,0,255,255]);
        assert_eq!(context.read_drawing_buffer().unwrap(),[0;24]);
        assert_eq!(bindings(&context),before);
        context.bind_framebuffer(0).unwrap(); context.scissor_test(false).unwrap();
        context.color_mask([true;4]).unwrap(); context.capability(0x0b90,true).unwrap();
        context.stencil_func(0x0408,0x0202,0,255).unwrap(); context.draw_arrays(0,0,1).unwrap();
        assert_eq!(context.read_pixels_rect(0,0,1,1).unwrap(),[255,0,0,255]);
        let scalar = |p| u32::from_le_bytes(context.parameter(p).unwrap()[8..12].try_into().unwrap());
        assert_eq!(scalar(0x0d56),0); assert_eq!(scalar(0x0d57),8);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn unallocated_renderbuffers_attach_before_storage_without_changing_native_binding() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime),1,1).unwrap();
        context.create_depth_buffer(41).unwrap();
        context.depth_buffer_storage(41,1,1).unwrap();
        let binding = |context: &Context| {
            let mut value = 0;
            unsafe { (context.query_api.integers)(0x8ca7, &mut value); }
            context.check_error().unwrap();
            value as u32
        };
        let previous = binding(&context);
        context.create_depth_buffer(42).unwrap();
        assert_eq!(binding(&context),previous);
        context.create_framebuffer(61).unwrap();
        context.bind_framebuffer(61).unwrap();
        context.framebuffer_renderbuffer(0x8ce0,42).unwrap();
        assert_eq!(binding(&context),previous);
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd1).unwrap(),42);
        assert_ne!(context.framebuffer_status().unwrap(),0x8cd5);
        context.renderbuffer_storage(42,0x8056,1,1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(),0x8cd5);
        context.clear([1.,0.,0.,1.]).unwrap();
        assert_eq!(context.read_pixels().unwrap(),[255,0,0,255]);
        let previous = binding(&context);
        context.create_depth_buffer(43).unwrap();
        assert_eq!(binding(&context),previous);
        context.framebuffer_depth_buffer(43).unwrap();
        assert_eq!(binding(&context),previous);
        assert_ne!(context.framebuffer_status().unwrap(),0x8cd5);
        context.depth_buffer_storage(43,1,1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(),0x8cd5);
        assert_eq!(context.read_pixels().unwrap(),[255,0,0,255]);
        assert_eq!(context.depth_bytes,12);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn color_renderbuffer_formats_report_real_channels_and_zero_new_storage() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 2, 2).unwrap();
        context.create_framebuffer(61).unwrap();
        context.bind_framebuffer(61).unwrap();
        for (id, format, bits) in [(41, 0x8056, [4,4,4,4]),
            (42, 0x8d62, [5,6,5,0]), (43, 0x8057, [5,5,5,1])] {
            context.create_depth_buffer(id).unwrap();
            context.renderbuffer_storage(id, format, 2, 2).unwrap();
            context.framebuffer_renderbuffer(0x8ce0, id).unwrap();
            assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
            assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd0).unwrap(), 0x8d41);
            assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd1).unwrap(), id);
            assert_eq!(context.renderbuffer_parameter(id, 0x8d44).unwrap(), format);
            for (pname, value) in (0x8d50..=0x8d53).zip(bits) {
                assert_eq!(context.renderbuffer_parameter(id, pname).unwrap(), value);
            }
            assert_eq!(context.renderbuffer_parameter(id, 0x8d54).unwrap(), 0);
            assert_eq!(context.renderbuffer_parameter(id, 0x8d55).unwrap(), 0);
            let alpha = if format == 0x8d62 { 255 } else { 0 };
            assert_eq!(context.read_pixels().unwrap(), [0,0,0,alpha].repeat(4));
            context.clear([1.,0.,1.,0.]).unwrap();
            assert_eq!(context.read_pixels().unwrap(), [255,0,255,alpha].repeat(4));
            context.renderbuffer_storage(id, format, 1, 1).unwrap();
            assert_eq!(context.renderbuffer_parameter(id, 0x8d42).unwrap(), 1);
            assert_eq!(context.renderbuffer_parameter(id, 0x8d43).unwrap(), 1);
            assert_eq!(context.read_pixels_rect(0,0,1,1).unwrap(), [0,0,0,alpha]);
            context.clear([0.,1.,0.,1.]).unwrap();
            assert_eq!(context.read_pixels_rect(0,0,1,1).unwrap(), [0,255,0,255]);
            context.renderbuffer_storage(id, format, 0, 0).unwrap();
            assert_ne!(context.framebuffer_status().unwrap(), 0x8cd5);
            assert_eq!(context.renderbuffer_parameter(id, 0x8d42).unwrap(), 0);
            let error = context.clear([1.;4]).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0506);
            context.renderbuffer_storage(id, format, 2, 2).unwrap();
            assert_eq!(context.read_pixels().unwrap(), [0,0,0,alpha].repeat(4));
        }
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn color_renderbuffer_replacement_and_deleted_attachments_keep_identity_and_budgets() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_texture(41).unwrap();
        context.bind_texture_2d(0,41).unwrap();
        context.texture_image_2d(0,1,1,&[0,0,255,255]).unwrap();
        context.create_depth_buffer(41).unwrap();
        context.renderbuffer_storage(41,0x8056,1,1).unwrap();
        for id in [61,62] {
            context.create_framebuffer(id).unwrap();
            context.bind_framebuffer(id).unwrap();
            context.framebuffer_texture_2d(41).unwrap();
            assert_eq!(context.read_pixels().unwrap(), [0,0,255,255]);
            context.framebuffer_renderbuffer(0x8ce0,41).unwrap();
            assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd0).unwrap(),0x8d41);
            assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd1).unwrap(),41);
        }
        context.bind_framebuffer(61).unwrap();
        context.delete_depth_buffer(41).unwrap();
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd0).unwrap(),0);
        assert_eq!(context.depth_bytes,4);
        context.bind_framebuffer(62).unwrap();
        context.delete_depth_buffer(41).unwrap();
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd1).unwrap(),41);
        context.clear([1.,0.,1.,1.]).unwrap();
        assert_eq!(context.read_pixels().unwrap(),[255,0,255,255]);
        context.framebuffer_texture_2d(41).unwrap();
        assert_eq!(context.depth_bytes,0);
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd0).unwrap(),0x1702);
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd1).unwrap(),41);
        assert_eq!(context.read_pixels().unwrap(),[0,0,255,255]);
        context.bind_framebuffer(61).unwrap();
        context.delete_texture(41).unwrap();
        assert_eq!(context.texture_bytes,4);
        context.bind_framebuffer(62).unwrap();
        context.delete_texture(41).unwrap();
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0,0x8cd1).unwrap(),41);
        context.create_depth_buffer(42).unwrap();
        context.renderbuffer_storage(42,0x8056,1,1).unwrap();
        context.framebuffer_renderbuffer(0x8ce0,42).unwrap();
        assert_eq!(context.texture_bytes,0);
        // Attachment accepts the object even if its format makes this combination incomplete.
        context.framebuffer_renderbuffer(0x8d00,42).unwrap();
        assert_ne!(context.framebuffer_status().unwrap(),0x8cd5);
        context.delete_depth_buffer(42).unwrap();
        for attachment in [0x8ce0,0x8d00] {
            assert_eq!(context.framebuffer_attachment_parameter(attachment,0x8cd0).unwrap(),0);
        }
        assert_eq!(context.depth_bytes,0);
        context.create_depth_buffer(43).unwrap();
        context.renderbuffer_storage(43,0x8056,1,1).unwrap();
        for framebuffer in [61,62] {
            context.bind_framebuffer(framebuffer).unwrap();
            context.framebuffer_renderbuffer(0x8ce0,43).unwrap();
        }
        context.bind_framebuffer(0).unwrap();
        context.delete_depth_buffer(43).unwrap();
        context.delete_framebuffer(61).unwrap();
        assert_eq!(context.depth_bytes,4);
        context.delete_framebuffer(62).unwrap();
        assert_eq!(context.depth_bytes,0);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn color_renderbuffer_allocation_failure_preserves_old_format_pixels_and_budget() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime),1,1).unwrap();
        context.create_depth_buffer(41).unwrap();
        context.renderbuffer_storage(41,0x8056,1024,2047).unwrap();
        context.create_depth_buffer(42).unwrap();
        context.renderbuffer_storage(42,0x8d62,1,1).unwrap();
        context.create_framebuffer(61).unwrap();
        context.bind_framebuffer(61).unwrap();
        context.framebuffer_renderbuffer(0x8ce0,42).unwrap();
        context.clear([1.,0.,0.,1.]).unwrap();
        let bytes=context.depth_bytes;
        let error=context.renderbuffer_storage(42,0x8057,33,32).unwrap_err();
        assert_eq!(error.downcast_ref::<GlError>().unwrap().0,0x0505);
        assert_eq!(context.depth_bytes,bytes);
        assert_eq!(context.renderbuffer_parameter(42,0x8d44).unwrap(),0x8d62);
        assert_eq!(context.renderbuffer_parameter(42,0x8d42).unwrap(),1);
        assert_eq!(context.renderbuffer_parameter(42,0x8d43).unwrap(),1);
        assert_eq!(context.read_pixels().unwrap(),[255,0,0,255]);
        let error=context.renderbuffer_storage(42,u32::MAX,1,1).unwrap_err();
        assert_eq!(error.downcast_ref::<GlError>().unwrap().0,0x0500);
        assert_eq!(context.read_pixels().unwrap(),[255,0,0,255]);
        context.renderbuffer_storage(41,0x8056,1,1).unwrap();
        context.renderbuffer_storage(42,0x8057,33,32).unwrap();
        assert_eq!(context.depth_bytes,4+33*32*4);
        assert_eq!(context.renderbuffer_parameter(42,0x8d44).unwrap(),0x8057);
        assert_eq!(context.read_pixels().unwrap(),[0,0,0,0]);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn typed_vertex_attributes_use_native_conversion_and_preserve_buffer_storage() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        for (id, kind, source) in [
            (1, 0x8b31, "attribute vec4 tint; varying vec4 color; void main(){gl_Position=vec4(0.,0.,0.,1.);gl_PointSize=1.;color=tint;}"),
            (2, 0x8b30, "precision mediump float; varying vec4 color; void main(){gl_FragColor=color;}"),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            assert!(context.shader_status(id).unwrap());
        }
        context.create_program(1).unwrap();
        context.attach_shader(1, 1).unwrap();
        context.attach_shader(1, 2).unwrap();
        context.bind_attrib_location(1, 0, "tint").unwrap();
        context.link_program(1).unwrap();
        assert!(context.program_status(1).unwrap());
        context.use_program(1).unwrap();
        context.create_buffer(41).unwrap();
        context.enable_vertex_attrib(0, true).unwrap();
        for (kind, normalized, data) in [
            (0x1400, true, vec![127u8, 0, 128, 127]),
            (0x1401, true, vec![255u8, 0, 0, 255]),
            (0x1402, true, [32767i16, 0, -32768, 32767].into_iter().flat_map(i16::to_ne_bytes).collect()),
            (0x1403, true, [65535u16, 0, 0, 65535].into_iter().flat_map(u16::to_ne_bytes).collect()),
            (0x1406, true, [1f32, 0., 0., 1.].into_iter().flat_map(f32::to_ne_bytes).collect()),
            (0x1400, false, vec![1u8, 0, 255, 1]),
            (0x1401, false, vec![1u8, 0, 0, 1]),
            (0x1402, false, [1i16, 0, -1, 1].into_iter().flat_map(i16::to_ne_bytes).collect()),
            (0x1403, false, [1u16, 0, 0, 1].into_iter().flat_map(u16::to_ne_bytes).collect()),
        ] {
            let component = (data.len()/4) as u32;
            let mut padded = vec![0; component as usize];
            padded.extend(&data);
            context.buffer_data(41, &padded).unwrap();
            context.vertex_attrib_pointer_typed(0, 41, 4, kind, normalized, data.len() as u32, component).unwrap();
            context.clear([0.; 4]).unwrap();
            context.draw_arrays(0, 0, 1).unwrap();
            assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255], "type {kind:#x}, normalized {normalized}");
            assert_eq!(context.buffer_bytes, padded.len());
        }
        for (size, kind, stride, offset, code) in [
            (4, 0x1404, 0, 0, 0x0500),
            (0, 0x1401, 0, 0, 0x0501),
            (4, 0x1401, 256, 0, 0x0501),
            (4, 0x1402, 3, 0, 0x0502),
            (4, 0x1403, 0, 1, 0x0502),
            (4, 0x1406, 0, 2, 0x0502),
            (4, 0x1401, 0, 0x80000000, 0x0502),
        ] {
            let error = context.vertex_attrib_pointer_typed(0, 41, size, kind, false, stride, offset).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, code);
        }
        // Offsets are not checked against storage until vertex fetch, which ANGLE handles robustly.
        context.vertex_attrib_pointer_typed(0, 41, 4, 0x1401, true, 0, i32::MAX as u32).unwrap();
        context.buffer_data(41, &[0,255,0,255]).unwrap();
        context.vertex_attrib_pointer_typed(0, 41, 4, 0x1401, true, 0, 0).unwrap();
        context.clear([0.; 4]).unwrap();
        context.draw_arrays(0, 0, 1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0,255,0,255]);
        context.buffer_sub_data(41, 0x8892, 0, &[255,0,0,255]).unwrap();
        context.draw_arrays(0, 0, 1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255,0,0,255]);
        context.vertex_attrib_pointer_typed(0, 0, 4, 0x1401, true, 0, 0).unwrap();
        let mut binding = [0f32; 4];
        unsafe { (context.vertex_api.current_value)(0, 0x889f, binding.as_mut_ptr()); }
        context.check_error().unwrap();
        assert_eq!(binding[0], 0., "null array pointer must clear the actual native buffer binding");
        context.enable_vertex_attrib(0, false).unwrap();
        context.vertex_attrib_value(0, [0., 0., 1., 1.]).unwrap();
        context.draw_arrays(0, 0, 1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0,0,255,255]);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn buffer_sub_data_updates_vertex_and_index_draws_without_reallocating() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 3, 1).unwrap();
        for (id, kind, source) in [
            (1, 0x8b31, "attribute vec2 position; attribute vec4 tint; varying vec4 color; void main(){gl_Position=vec4(position,0.,1.);gl_PointSize=1.;color=tint;}"),
            (2, 0x8b30, "precision mediump float; varying vec4 color; void main(){gl_FragColor=color;}"),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            assert!(context.shader_status(id).unwrap());
        }
        context.create_program(1).unwrap();
        context.attach_shader(1, 1).unwrap();
        context.attach_shader(1, 2).unwrap();
        context.bind_attrib_location(1, 0, "position").unwrap();
        context.bind_attrib_location(1, 1, "tint").unwrap();
        context.link_program(1).unwrap();
        assert!(context.program_status(1).unwrap());
        context.use_program(1).unwrap();
        context.create_buffer(41).unwrap();
        context.create_buffer(42).unwrap();
        let vertices: Vec<_> = [-2f32/3., 0., 1., 0., 0., 1.,
            0., 0., 0., 1., 0., 1., 2./3., 0., 0., 0., 1., 1.]
            .into_iter().flat_map(f32::to_ne_bytes).collect();
        context.buffer_data(41, &vertices).unwrap();
        context.index_buffer_data(42, &[0, 2]).unwrap();
        context.vertex_attrib_pointer(0, 41, 2, 24, 0).unwrap();
        context.vertex_attrib_pointer(1, 41, 4, 24, 8).unwrap();
        context.enable_vertex_attrib(0, true).unwrap();
        context.enable_vertex_attrib(1, true).unwrap();
        context.draw_elements(42, 0, 2, 0x1401, 0).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255,0,0,255, 0,0,0,0, 0,0,255,255]);
        let yellow: Vec<_> = [1f32, 1., 0., 1.].into_iter().flat_map(f32::to_ne_bytes).collect();
        context.buffer_sub_data(41, 0x8892, 8, &yellow).unwrap();
        context.clear([0.;4]).unwrap();
        context.draw_elements(42, 0, 2, 0x1401, 0).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255,255,0,255, 0,0,0,0, 0,0,255,255]);
        context.buffer_sub_data(42, 0x8893, 1, &[1]).unwrap();
        context.buffer_sub_data(41, 0x8892, vertices.len() as u32, &[]).unwrap();
        for (id, target, offset, bytes, code) in [
            (41, 0x8892, vertices.len() as u32, &[0u8][..], 0x0501),
            (41, 0x8892, vertices.len() as u32+1, &[][..], 0x0501),
            (41, 0x8892, u32::MAX, &[0u8][..], 0x0502),
            (41, 0x8892, i32::MAX as u32, &[0u8][..], 0x0501),
            (42, 0x8893, 2, &[0u8][..], 0x0501),
            (41, 0x8893, 0, &[0u8][..], 0x0502),
            (41, 0, 0, &[0u8][..], 0x0500),
        ] {
            let error = context.buffer_sub_data(id, target, offset, bytes).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, code);
        }
        context.clear([0.;4]).unwrap();
        context.draw_elements(42, 0, 2, 0x1401, 0).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255,255,0,255, 0,255,0,255, 0,0,0,0]);
        assert_eq!(context.buffers[&41].bytes, vertices.len());
        assert_eq!(context.buffers[&42].bytes, 2);
        assert_eq!(context.buffer_bytes, vertices.len()+2);
        context.create_buffer(43).unwrap();
        context.buffer_sub_data(43, 0x8892, 0, &[]).unwrap();
        let error = context.buffer_sub_data(43, 0x8892, 1, &[]).unwrap_err();
        assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0501);
        assert_eq!(context.buffer_bytes, vertices.len()+2);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn framebuffer_attachment_queries_preserve_identity_and_retained_storage() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let invalid = |context: &Context, attachment, pname, code| {
            let error = context.framebuffer_attachment_parameter(attachment, pname).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, code);
        };
        for pname in [0x8cd0, 0x8cd1, 0x8cd2, 0x8cd3, u32::MAX] {
            invalid(&context, 0x8ce0, pname, 0x0502);
        }
        invalid(&context, u32::MAX, 0x8cd0, 0x0500);
        invalid(&context, u32::MAX, u32::MAX, 0x0500);
        context.create_texture(41).unwrap();
        context.bind_texture_2d(0, 41).unwrap();
        context.texture_image_2d(0, 1, 1, &[0; 4]).unwrap();
        context.create_depth_buffer(53).unwrap();
        context.depth_buffer_storage(53, 1, 1).unwrap();
        assert_ne!(context.textures[&41].native, 41);
        assert_ne!(context.depth_buffers[&53].native, 53);
        for id in [61, 62] {
            context.create_framebuffer(id).unwrap();
            context.bind_framebuffer(id).unwrap();
            for attachment in [0x8ce0, 0x8d00, 0x8d20, 0x821a] {
                assert_eq!(context.framebuffer_attachment_parameter(attachment, 0x8cd0).unwrap(), 0);
                for pname in 0x8cd1..=0x8cd3 {
                    invalid(&context, attachment, pname, 0x0500);
                }
            }
            context.framebuffer_texture_2d(41).unwrap();
            context.framebuffer_depth_buffer(53).unwrap();
            assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd0).unwrap(), 0x1702);
            assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd1).unwrap(), 41);
            assert_eq!(context.framebuffer_attachment_parameter(0x8d00, 0x8cd0).unwrap(), 0x8d41);
            assert_eq!(context.framebuffer_attachment_parameter(0x8d00, 0x8cd1).unwrap(), 53);
            for pname in [0x8cd2, 0x8cd3] {
                assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, pname).unwrap(), 0);
                invalid(&context, 0x8d00, pname, 0x0500);
            }
            // WebGL's combined slot stays empty when only DEPTH_ATTACHMENT is populated.
            assert_eq!(context.framebuffer_attachment_parameter(0x821a, 0x8cd0).unwrap(), 0);
            for pname in 0x8cd1..=0x8cd3 {
                invalid(&context, 0x821a, pname, 0x0500);
            }
            invalid(&context, 0x8ce1, 0x8cd0, 0x0500);
            invalid(&context, 0x8ce0, 0x8210, 0x0500);
        }
        context.bind_framebuffer(61).unwrap();
        context.delete_texture(41).unwrap();
        context.delete_depth_buffer(53).unwrap();
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd0).unwrap(), 0);
        assert_eq!(context.framebuffer_attachment_parameter(0x8d00, 0x8cd0).unwrap(), 0);
        assert_eq!((context.texture_bytes, context.depth_bytes), (4, 4));
        context.bind_framebuffer(62).unwrap();
        context.delete_texture(41).unwrap();
        context.delete_depth_buffer(53).unwrap();
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd1).unwrap(), 41);
        assert_eq!(context.framebuffer_attachment_parameter(0x8d00, 0x8cd1).unwrap(), 53);
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        context.clear([1., 0., 0., 1.]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255]);
        context.framebuffer_texture_2d(0).unwrap();
        assert_eq!(context.texture_bytes, 0);
        assert_eq!(context.framebuffer_attachment_parameter(0x8ce0, 0x8cd0).unwrap(), 0);
        invalid(&context, 0x8ce0, 0x8cd1, 0x0500);
        context.delete_framebuffer(62).unwrap();
        assert_eq!(context.depth_bytes, 0);
        invalid(&context, 0x8d00, 0x8cd1, 0x0502);
        context.clear([0., 1., 0., 1.]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0, 255, 0, 255]);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn depth_attachment_resize_and_detach_update_framebuffer_completeness() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 2, 2).unwrap();
        context.create_texture(1).unwrap();
        context.bind_texture_2d(0, 1).unwrap();
        context.texture_image_2d(0, 2, 2, &[0; 16]).unwrap();
        context.create_framebuffer(1).unwrap();
        context.bind_framebuffer(1).unwrap();
        context.framebuffer_texture_2d(1).unwrap();
        context.create_depth_buffer(1).unwrap();
        context.depth_buffer_storage(1, 2, 2).unwrap();
        context.framebuffer_depth_buffer(1).unwrap();
        context.framebuffer_depth_buffer(1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        context.depth_buffer_storage(1, 0, 0).unwrap();
        assert_ne!(context.framebuffer_status().unwrap(), 0x8cd5);
        assert!(context.clear_depth(1.).is_err());
        context.depth_buffer_storage(1, 2, 2).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        context.clear_depth(1.).unwrap();
        context.framebuffer_depth_buffer(0).unwrap();
        context.delete_depth_buffer(1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        context.clear([0., 1., 0., 1.]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0, 255, 0, 255].repeat(4));
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn depth_storage_limits_retain_deleted_attachments_until_release() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        for id in 1..=9 {
            context.create_depth_buffer(id).unwrap();
            if id <= 8 {
                context.depth_buffer_storage(id, 512, 512).unwrap();
            }
        }
        assert!(context.depth_buffer_storage(9, 512, 512).is_err());
        assert!(context.depth_buffer_storage(9, u32::MAX, 1).is_err());
        assert!(context.framebuffer_depth_buffer(1).is_err());
        for id in 1..=2 {
            context.create_framebuffer(id).unwrap();
            context.bind_framebuffer(id).unwrap();
            context.framebuffer_depth_buffer(1).unwrap();
        }
        context.bind_framebuffer(1).unwrap();
        context.delete_depth_buffer(1).unwrap();
        assert!(context.depth_buffer_storage(9, 512, 512).is_err());
        assert!(context.framebuffer_depth_buffer(1).is_err());
        assert!(context.depth_buffer_storage(1, 1, 1).is_err());
        context.delete_depth_buffer(1).unwrap();
        context.delete_framebuffer(2).unwrap();
        context.depth_buffer_storage(9, 512, 512).unwrap();
        context.depth_buffer_storage(2, 0, 0).unwrap();
        context.create_depth_buffer(10).unwrap();
        context.depth_buffer_storage(10, 512, 512).unwrap();
        assert!(context.depth_buffer_storage(2, 512, 512).is_err());
        context.delete_depth_buffer(3).unwrap();
        context.depth_buffer_storage(2, 512, 512).unwrap();
        for id in 11..=130 {
            context.create_depth_buffer(id).unwrap();
        }
        assert!(context.create_depth_buffer(131).is_err());
        context.delete_depth_buffer(2).unwrap();
        context.create_depth_buffer(131).unwrap();
        assert!(context.depth_func(0).is_err());
        assert!(context.clear_depth(f32::NAN).is_err());
        context.depth_func(0x0201).unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn framebuffer_replacement_and_resize_update_readback_and_completeness() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 2, 2).unwrap();
        for (id, size) in [(1, 2), (2, 1)] {
            context.create_texture(id).unwrap();
            context.bind_texture_2d(id - 1, id).unwrap();
            context
                .texture_image_2d(id - 1, size, size, &vec![0; (size * size * 4) as usize])
                .unwrap();
        }
        context.create_framebuffer(1).unwrap();
        context.bind_framebuffer(1).unwrap();
        context.framebuffer_texture_2d(1).unwrap();
        context.clear([1., 0., 0., 1.]).unwrap();
        context.framebuffer_texture_2d(2).unwrap();
        context.framebuffer_texture_2d(2).unwrap();
        context.clear([0., 0., 1., 1.]).unwrap();
        let mut clipped = vec![0; 16];
        clipped[..4].copy_from_slice(&[0, 0, 255, 255]);
        assert_eq!(context.read_pixels().unwrap(), clipped);
        context.texture_image_2d(1, 0, 0, &[]).unwrap();
        assert_ne!(context.framebuffer_status().unwrap(), 0x8cd5);
        assert!(context.clear([1.; 4]).is_err());
        context.framebuffer_texture_2d(1).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255].repeat(4));
        context.delete_texture(2).unwrap();
        context.delete_framebuffer(1).unwrap();
        context.create_framebuffer(2).unwrap();
        context.bind_framebuffer(2).unwrap();
        context.framebuffer_texture_2d(1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255].repeat(4));
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn deleted_texture_budget_is_retained_by_unbound_framebuffers() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let pixels = vec![0; 128 * 256 * 4];
        for id in 1..=65 {
            context.create_texture(id).unwrap();
            context.bind_texture_2d(0, id).unwrap();
            if id <= 64 {
                context.texture_image_2d(0, 128, 256, &pixels).unwrap();
            }
        }
        assert!(context.framebuffer_texture_2d(1).is_err());
        for id in 1..=2 {
            context.create_framebuffer(id).unwrap();
            context.bind_framebuffer(id).unwrap();
            context.framebuffer_texture_2d(1).unwrap();
        }
        context.bind_framebuffer(1).unwrap();
        context.bind_texture_2d(3, 1).unwrap();
        context.delete_texture(1).unwrap();
        assert!(
            context
                .texture_sub_image_2d(3, 0, 0, 1, 1, &[255; 4])
                .is_err()
        );
        assert_eq!(context.texture_bytes, 8 * 1024 * 1024);
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd7);
        assert!(context.clear([1.; 4]).is_err());
        assert!(context.read_pixels().is_err());
        assert!(context.texture_image_2d(0, 128, 256, &pixels).is_err());
        assert!(context.bind_texture_2d(1, 1).is_err());
        assert!(context.framebuffer_texture_2d(1).is_err());
        context.delete_texture(1).unwrap();
        context.bind_framebuffer(2).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        context.clear([1.; 4]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![255; 4]);
        context.framebuffer_texture_2d(0).unwrap();
        context.texture_image_2d(0, 128, 256, &pixels).unwrap();
        context.delete_framebuffer(2).unwrap();
        assert_eq!(context.framebuffer_status().unwrap(), 0x8cd5);
        assert_eq!(context.read_pixels().unwrap(), vec![0; 4]);
        assert!(context.create_framebuffer(2).is_err());
        for id in 3..=129 {
            context.create_framebuffer(id).unwrap();
        }
        assert_eq!(
            context
                .create_framebuffer(130)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.delete_framebuffer(1).unwrap();
        context.create_framebuffer(130).unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn framebuffer_sampling_feedback_fails_without_modifying_pixels() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_program(1).unwrap();
        for (id, kind, source) in [
            (
                1,
                0x8b31,
                "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
            ),
            (
                2,
                0x8b30,
                "precision mediump float; uniform sampler2D tex; void main(){gl_FragColor=texture2D(tex,vec2(.5));}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            context.attach_shader(1, id).unwrap();
        }
        context.bind_attrib_location(1, 0, "pos").unwrap();
        context.link_program(1).unwrap();
        context.use_program(1).unwrap();
        context.create_buffer(1).unwrap();
        context
            .buffer_data(
                1,
                &[-1f32, -1., 3., -1., -1., 3.]
                    .into_iter()
                    .flat_map(f32::to_ne_bytes)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        context.vertex_attrib_pointer(0, 1, 2, 0, 0).unwrap();
        context.enable_vertex_attrib(0, true).unwrap();
        context.create_texture(1).unwrap();
        context.bind_texture_2d(0, 1).unwrap();
        context
            .texture_image_2d(0, 1, 1, &[0, 255, 0, 255])
            .unwrap();
        context.texture_parameter(0, 0x2801, 0x2600).unwrap();
        context.create_framebuffer(1).unwrap();
        context.bind_framebuffer(1).unwrap();
        context.framebuffer_texture_2d(1).unwrap();
        assert!(context.draw_arrays(4, 0, 3).is_err());
        assert_eq!(context.read_pixels().unwrap(), vec![0, 255, 0, 255]);
        context.bind_framebuffer(0).unwrap();
        context.draw_arrays(4, 0, 3).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![0, 255, 0, 255]);
        context.delete_texture(1).unwrap();
        context.delete_framebuffer(1).unwrap();
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn generated_mipmap_is_sampled_by_native_shader() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_program(1).unwrap();
        for (id, kind, source) in [
            (
                1,
                0x8b31,
                "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
            ),
            (
                2,
                0x8b30,
                "precision mediump float; uniform sampler2D tex; void main(){gl_FragColor=texture2D(tex,gl_FragCoord.xy);}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            context.attach_shader(1, id).unwrap();
        }
        context.bind_attrib_location(1, 0, "pos").unwrap();
        context.link_program(1).unwrap();
        context.use_program(1).unwrap();
        context.create_buffer(1).unwrap();
        context
            .buffer_data(
                1,
                &[-1f32, -1., 3., -1., -1., 3.]
                    .into_iter()
                    .flat_map(f32::to_ne_bytes)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        context.vertex_attrib_pointer(0, 1, 2, 0, 0).unwrap();
        context.enable_vertex_attrib(0, true).unwrap();
        context.create_texture(1).unwrap();
        context.bind_texture_2d(0, 1).unwrap();
        context
            .texture_image_2d(
                0,
                2,
                2,
                &[
                    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
                ],
            )
            .unwrap();
        context.texture_parameter(0, 0x2801, 0x2700).unwrap();
        context.generate_mipmap(0).unwrap();
        context.draw_arrays(4, 0, 3).unwrap();
        let pixel = context.read_pixels().unwrap();
        assert!(
            pixel[..3].iter().all(|value| (127..=128).contains(value)),
            "{pixel:?}"
        );
        assert_eq!(pixel[3], 255);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn matrix_updates_reject_invalid_shapes_transpose_and_program_types() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_program(1).unwrap();
        for (id, kind, source) in [
            (
                1,
                0x8b31,
                "uniform mat4 model; void main(){gl_Position=model*vec4(0.,0.,0.,1.);}",
            ),
            (
                2,
                0x8b30,
                "precision mediump float; void main(){gl_FragColor=vec4(1.);}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            context.attach_shader(1, id).unwrap();
        }
        context.link_program(1).unwrap();
        assert!(
            context
                .uniform_matrix(1, "model", 4, false, &[0.; 16])
                .is_err()
        );
        context.use_program(1).unwrap();
        for (dimension, transpose, length) in [
            (1, false, 1),
            (5, false, 25),
            (4, true, 16),
            (4, false, 15),
            (3, false, 10),
            (4, false, 0),
            (4, false, 4112),
        ] {
            assert!(
                context
                    .uniform_matrix(1, "model", dimension, transpose, &vec![0.; length])
                    .is_err()
            );
        }
        assert!(
            context
                .uniform_matrix(1, "model", 2, false, &[0.; 4])
                .is_err()
        );
        context
            .uniform_matrix(1, "model", 4, false, &[0.; 16])
            .unwrap();
        context
            .uniform_matrix(1, "absent", 3, false, &[0.; 9])
            .unwrap();
        context.link_program(1).unwrap();
        context
            .uniform_matrix(1, "model", 4, false, &[1.; 16])
            .unwrap();
        assert!(context.viewport(0, 0, u32::MAX, 1).is_err());
        context.viewport(-1, -1, 2, 2).unwrap();
        context.clear([1.; 4]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![255; 4]);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn index_bounds_and_buffer_target_restrictions_preserve_drawing_state() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 2, 2).unwrap();
        context.create_program(1).unwrap();
        for (id, kind, source) in [
            (
                1,
                0x8b31,
                "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
            ),
            (
                2,
                0x8b30,
                "precision mediump float; void main(){gl_FragColor=vec4(1.);}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            context.attach_shader(1, id).unwrap();
        }
        context.bind_attrib_location(1, 0, "pos").unwrap();
        context.link_program(1).unwrap();
        context.use_program(1).unwrap();
        context.create_buffer(1).unwrap();
        context
            .buffer_data(
                1,
                &[-1f32, -1., 3., -1., -1., 3.]
                    .into_iter()
                    .flat_map(f32::to_ne_bytes)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        context.vertex_attrib_pointer(0, 1, 2, 0, 0).unwrap();
        context.enable_vertex_attrib(0, true).unwrap();
        context.create_buffer(2).unwrap();
        context.index_buffer_data(2, &[0, 1, 2]).unwrap();
        assert!(context.buffer_data(2, &[0; 24]).is_err());
        assert!(context.index_buffer_data(1, &[0, 1, 2]).is_err());
        assert!(context.vertex_attrib_pointer(0, 2, 2, 0, 0).is_err());
        context.create_buffer(3).unwrap();
        context.vertex_attrib_pointer(1, 3, 2, 0, 0).unwrap();
        assert!(context.index_buffer_data(3, &[0, 1, 2]).is_err());
        assert!(context.draw_elements(1, 4, 3, 0x1401, 0).is_err());
        for (count, kind, offset) in [
            (4, 0x1401, 0),
            (3, 0x1401, 1),
            (3, 0x1403, 0),
            (1, 0x1403, 1),
            (1, 0x1405, 0),
            (i32::MAX as u32, 0x1403, 0),
            (3, 0x1401, u32::MAX),
        ] {
            assert!(context.draw_elements(2, 4, count, kind, offset).is_err());
        }
        assert_eq!(context.read_pixels().unwrap(), vec![0; 16]);
        context.draw_elements(2, 4, 3, 0x1401, 0).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![255; 16]);
        context.index_buffer_data(2, &[0]).unwrap();
        assert!(context.draw_elements(2, 4, 3, 0x1401, 0).is_err());
        assert_eq!(context.read_pixels().unwrap(), vec![255; 16]);
        context.index_buffer_data(2, &[]).unwrap();
        context.draw_elements(2, 4, 0, 0x1401, 100).unwrap();
        assert!(context.draw_elements(2, 4, 1, 0x1401, 0).is_err());
        context.delete_buffer(2).unwrap();
        assert!(context.draw_elements(2, 4, 3, 0x1401, 0).is_err());
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn cube_faces_share_storage_budget_and_release_charges_independently() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        context.create_texture(1).unwrap();
        context.create_texture(2).unwrap();
        context.bind_texture(0, 1, true).unwrap();
        context.bind_texture(1, 1, true).unwrap();
        context.bind_texture_2d(0, 2).unwrap();

        const FACE: u32 = 0x8515;
        const BYTES: usize = 1024 * 1024 * 4;
        context.cube_image(0, FACE, 1024, None).unwrap();
        context.cube_image(1, FACE + 1, 1024, None).unwrap();
        assert_eq!(context.texture_bytes, 2 * BYTES);
        for result in [
            context.cube_image(1, FACE + 2, 1, None),
            context.texture_allocate_2d(0, 1, 1),
        ] {
            assert_eq!(result.unwrap_err().downcast_ref::<GlError>().unwrap().0, 0x0505);
        }
        assert_eq!(context.textures[&1].cube_sizes, [1024, 1024, 0, 0, 0, 0]);
        assert_eq!(context.textures[&2].bytes, 0);
        assert_eq!(context.texture_bytes, 2 * BYTES);

        // Replace the first face on another unit. A patch changes pixels
        // without changing the charge, and failed allocations can now retry.
        context.cube_image(1, FACE, 2, Some(&[99; 16])).unwrap();
        context.texture_patch(0, FACE, 1, 1, 1, 1, &[255; 4]).unwrap();
        context.cube_image(0, FACE + 2, 1, None).unwrap();
        context.texture_allocate_2d(0, 1, 1).unwrap();
        assert_eq!(context.textures[&1].cube_sizes, [2, 1024, 1, 0, 0, 0]);
        assert_eq!(context.textures[&1].bytes, BYTES + 20);
        assert_eq!(context.texture_bytes, BYTES + 24);

        context.delete_texture(1).unwrap();
        assert_eq!(&context.cube_units[..2], &[0, 0]);
        assert_eq!(context.texture_units[0], 2);
        assert_eq!(context.texture_bytes, 4);
        context.delete_texture(2).unwrap();
        assert_eq!(context.texture_bytes, 0);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn texture_budgets_and_bindings_recover_after_replacement_and_deletion() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let pixels = vec![0; 128 * 256 * 4];
        for id in 1..=65 {
            context.create_texture(id).unwrap();
            context.bind_texture_2d(0, id).unwrap();
            if id <= 64 {
                context.texture_image_2d(0, 128, 256, &pixels).unwrap();
            }
        }
        assert!(context.texture_image_2d(0, 128, 256, &pixels).is_err());
        context.bind_texture_2d(1, 1).unwrap();
        for _ in 0..3 {
            context
                .texture_sub_image_2d(1, 127, 255, 1, 1, &[255; 4])
                .unwrap();
            assert_eq!(context.texture_bytes, 8 * 1024 * 1024);
        }
        context.texture_image_2d(1, 0, 0, &[]).unwrap();
        context.texture_image_2d(0, 128, 256, &pixels).unwrap();
        context.bind_texture_2d(2, 2).unwrap();
        context.bind_texture_2d(3, 2).unwrap();
        context.delete_texture(2).unwrap();
        assert!(context.texture_image_2d(2, 1, 1, &[0; 4]).is_err());
        assert!(context.texture_image_2d(3, 1, 1, &[0; 4]).is_err());
        context.texture_image_2d(1, 128, 256, &pixels).unwrap();
        assert!(context.bind_texture_2d(u32::MAX, 1).is_err());
        assert!(context.bind_texture_2d(0, 999).is_err());
        assert!(context.texture_image_2d(0, 1, 1, &[0; 3]).is_err());
        assert!(context.texture_image_2d(0, u32::MAX, 1, &[]).is_err());
        assert!(context.texture_parameter(0, 0x2801, 123).is_err());
        assert!(context.create_texture(2).is_err());
        for id in 66..=129 {
            context.create_texture(id).unwrap();
        }
        assert_eq!(
            context
                .create_texture(130)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.delete_texture(1).unwrap();
        context.create_texture(130).unwrap();
        context.bind_texture_2d(0, 0).unwrap();
        assert!(context.texture_parameter(0, 0x2801, 0x2600).is_err());
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn uniform_updates_require_the_current_program_and_resolve_names_after_relink() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        for (id, kind, source) in [
            (1, 0x8b31, "void main(){gl_Position=vec4(0.,0.,0.,1.);}"),
            (
                2,
                0x8b30,
                "precision mediump float; uniform vec4 tint; void main(){gl_FragColor=tint;}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
        }
        for id in 1..=2 {
            context.create_program(id).unwrap();
            context.attach_shader(id, 1).unwrap();
            context.attach_shader(id, 2).unwrap();
            context.link_program(id).unwrap();
        }
        assert!(context.uniform4f(1, "tint", [1.; 4]).is_err());
        context.use_program(1).unwrap();
        // An ES2 helper must reject ES3 uploads even for inactive uniforms.
        assert!(context.uniform_uint(1, "absent", 1, &[1]).is_err());
        assert!(context.uniform_matrix_webgl2(1, "absent", 2, 3, false, &[1.; 6]).is_err());
        assert!(context.uniform4f(2, "tint", [1.; 4]).is_err());
        assert!(context.uniform1i(1, "tint", 1).is_err());
        context.uniform4f(1, "tint", [1.; 4]).unwrap();
        context.uniform1i(1, "absent", -1).unwrap();
        context.use_program(2).unwrap();
        let read = |context: &Context| {
            let reply = context.uniform_value(1, "tint").unwrap();
            assert_eq!(&reply[..8], &[2, 0, 0, 0, 4, 0, 0, 0]);
            f32::from_le_bytes(reply[8..12].try_into().unwrap())
        };
        assert_eq!(read(&context), 1.);
        assert!(context.uniform_value(1, "absent").is_err());
        context.use_program(1).unwrap();
        context.link_program(1).unwrap();
        assert_eq!(read(&context), 0.);
        context.uniform4f(1, "tint", [0.; 4]).unwrap();
        context.delete_program(1).unwrap();
        context.uniform4f(1, "tint", [1.; 4]).unwrap();
        context.use_program(2).unwrap();
        assert!(context.uniform4f(1, "tint", [1.; 4]).is_err());
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn constant_attributes_query_native_state_and_feed_disabled_arrays() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let parameter = context.parameter(0x8869).unwrap();
        let limit = u32::from_le_bytes(parameter[8..12].try_into().unwrap());
        for index in 0..limit {
            assert_eq!(context.current_vertex_attrib(index).unwrap(), [0., 0., 0., 1.]);
        }
        for index in [limit, u32::MAX] {
            let error = context.vertex_attrib_value(index, [1.; 4]).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0501);
            let error = context.current_vertex_attrib(index).unwrap_err();
            assert_eq!(error.downcast_ref::<GlError>().unwrap().0, 0x0501);
        }
        context.vertex_attrib_value(2, [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.]).unwrap();
        let nonfinite = context.current_vertex_attrib(2).unwrap();
        assert!(nonfinite[0].is_nan());
        assert_eq!(nonfinite[1..3], [f32::INFINITY, f32::NEG_INFINITY]);
        assert_eq!(nonfinite[3].to_bits(), (-0f32).to_bits());
        for (id, kind, source) in [
            (1, 0x8b31, "attribute vec4 position; attribute vec4 tint; varying vec4 color; void main(){gl_Position=position;gl_PointSize=1.;color=tint;}"),
            (2, 0x8b30, "precision mediump float; varying vec4 color; void main(){gl_FragColor=color;}"),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            assert!(context.shader_status(id).unwrap());
        }
        context.create_program(1).unwrap();
        context.attach_shader(1, 1).unwrap();
        context.attach_shader(1, 2).unwrap();
        context.bind_attrib_location(1, 0, "position").unwrap();
        context.bind_attrib_location(1, 1, "tint").unwrap();
        context.link_program(1).unwrap();
        assert!(context.program_status(1).unwrap());
        context.use_program(1).unwrap();
        context.vertex_attrib_value(1, [1., 0., 0., 1.]).unwrap();
        // No vertex buffers or enabled arrays: both inputs are native constants.
        context.draw_arrays(0, 0, 1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255]);
        context.create_buffer(1).unwrap();
        let green: Vec<_> = [0f32, 1., 0., 1.].into_iter().flat_map(f32::to_ne_bytes).collect();
        context.buffer_data(1, &green).unwrap();
        context.vertex_attrib_pointer(1, 1, 4, 0, 0).unwrap();
        context.enable_vertex_attrib(1, true).unwrap();
        context.draw_arrays(0, 0, 1).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0, 255, 0, 255]);
        assert_eq!(context.current_vertex_attrib(1).unwrap(), [1., 0., 0., 1.]);
        context.enable_vertex_attrib(1, false).unwrap();
        context.delete_buffer(1).unwrap();
        context.resize(2, 2).unwrap();
        assert_eq!(context.current_vertex_attrib(1).unwrap(), [1., 0., 0., 1.]);
        context.draw_arrays(0, 0, 1).unwrap();
        assert_eq!(&context.read_pixels().unwrap()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn drawing_validates_consumed_attribute_ranges_and_releases_bound_objects() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 3, 2).unwrap();
        context.create_program(1).unwrap();
        assert!(context.use_program(1).is_err());
        for (id, kind, source) in [
            (
                1,
                0x8b31,
                "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
            ),
            (
                2,
                0x8b30,
                "precision mediump float; void main(){gl_FragColor=vec4(0.,1.,0.,1.);}",
            ),
        ] {
            context.create_shader(id, kind).unwrap();
            context.shader_source(id, source).unwrap();
            context.compile_shader(id).unwrap();
            context.attach_shader(1, id).unwrap();
        }
        context.bind_attrib_location(1, 0, "pos").unwrap();
        context.link_program(1).unwrap();
        context.use_program(1).unwrap();
        context.create_buffer(1).unwrap();
        let vertices: Vec<_> = [-1f32, -1., 3., -1., -1., 3.]
            .into_iter()
            .flat_map(f32::to_ne_bytes)
            .collect();
        context.buffer_data(1, &vertices).unwrap();
        assert!(context.vertex_attrib_pointer(0, 1, 2, 0, 1).is_err());
        context.vertex_attrib_pointer(0, 1, 2, 0, 0).unwrap();
        context.enable_vertex_attrib(0, true).unwrap();
        // This runtime uses robust zero fetches, permitted by current WebGL.
        context.draw_arrays(4, 3, 3).unwrap();
        context.draw_arrays(4, 1_000_000, 3).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![0; 24]);
        context.draw_arrays(4, 0, 3).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0, 255, 0, 255].repeat(6));
        context.create_buffer(2).unwrap();
        context.buffer_data(2, &[]).unwrap();
        context.vertex_attrib_pointer(1, 2, 2, 0, 0).unwrap();
        context.enable_vertex_attrib(1, true).unwrap();
        // An unused attribute with an empty buffer must not invalidate this draw.
        context.draw_arrays(4, 0, 3).unwrap();
        context.delete_buffer(1).unwrap();
        assert!(context.draw_arrays(4, 0, 3).is_err());
        assert!(context.create_buffer(1).is_err());
        context.delete_shader(1).unwrap();
        context.delete_shader(2).unwrap();
        context.delete_program(1).unwrap();
        assert!(context.program_status(1).unwrap());
        context.create_program(2).unwrap();
        assert!(context.use_program(2).is_err());
        assert!(context.program_status(1).unwrap());
        context.use_program(1).unwrap();
        assert!(context.program_status(1).unwrap());
        context.use_program(0).unwrap();
        assert!(context.program_status(1).is_err());
        assert!(context.shader_status(1).is_err());
        assert!(context.draw_arrays(4, 0, 3).is_err());
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn buffer_limits_recover_on_replacement_and_deletion() {
        use obscura_webgl::protocol::MAX_BUFFER_BYTES;
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let data = vec![0; MAX_BUFFER_BYTES];
        for id in 1..=65 {
            context.create_buffer(id).unwrap();
            if id <= 64 {
                if id % 2 == 0 {
                    context.index_buffer_data(id, &data).unwrap();
                } else {
                    context.buffer_data(id, &data).unwrap();
                }
            }
        }
        assert_eq!(
            context
                .buffer_data(65, &data)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.buffer_data(1, &[]).unwrap();
        context.buffer_data(65, &data).unwrap();
        context.delete_buffer(2).unwrap();
        context.buffer_data(1, &data).unwrap();
        for id in 66..=129 {
            context.create_buffer(id).unwrap();
        }
        assert_eq!(
            context
                .create_buffer(130)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.delete_buffer(1).unwrap();
        context.create_buffer(130).unwrap();
        assert!(
            context
                .buffer_data(130, &vec![0; MAX_BUFFER_BYTES + 1])
                .is_err()
        );
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn attached_shader_budget_survives_deletion_until_last_program_releases_it() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let source = " ".repeat(64 * 1024);
        for id in 1..=17 {
            context.create_shader(id, 0x8b31).unwrap();
            if id <= 16 {
                context.shader_source(id, &source).unwrap();
            }
        }
        context.create_program(1).unwrap();
        context.create_program(2).unwrap();
        context.attach_shader(1, 1).unwrap();
        context.attach_shader(2, 1).unwrap();
        assert!(context.attach_shader(1, 1).is_err());
        assert!(context.attach_shader(1, 2).is_err());
        assert!(context.detach_shader(1, 2).is_err());
        context.delete_shader(1).unwrap();
        context.delete_shader(1).unwrap();
        assert_eq!(
            context
                .shader_source(17, &source)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.detach_shader(1, 1).unwrap();
        assert_eq!(
            context
                .shader_source(17, &source)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.delete_program(2).unwrap();
        assert!(context.shader_status(1).is_err());
        context.shader_source(17, &source).unwrap();
        context.delete_program(1).unwrap();
        assert!(context.create_program(2).is_err());
        for id in 3..=130 {
            context.create_program(id).unwrap();
        }
        assert_eq!(
            context
                .create_program(131)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.delete_program(3).unwrap();
        context.create_program(131).unwrap();
        assert!(context.program_status(3).is_err());
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn shader_budgets_recover_after_source_replacement_and_deletion() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut context = Context::new(Path::new(&runtime), 1, 1).unwrap();
        let source = " ".repeat(64 * 1024);
        for id in 1..=17 {
            context.create_shader(id, 0x8b31).unwrap();
            if id <= 16 {
                context.shader_source(id, &source).unwrap();
            }
        }
        assert_eq!(
            context
                .shader_source(17, &source)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.shader_source(1, "").unwrap();
        context.shader_source(17, &source).unwrap();
        context.delete_shader(2).unwrap();
        context.shader_source(1, &source).unwrap();
        assert!(context.create_shader(2, 0x8b31).is_err());
        for id in 18..=129 {
            context.create_shader(id, 0x8b31).unwrap();
        }
        assert_eq!(
            context
                .create_shader(130, 0x8b31)
                .unwrap_err()
                .downcast_ref::<GlError>()
                .unwrap()
                .0,
            0x0505
        );
        context.delete_shader(1).unwrap();
        context.create_shader(130, 0x8b31).unwrap();
    }

    #[test]
    fn rejects_invalid_dimensions_before_loading_driver() {
        for (width, height) in [(0, 1), (1, 0), (4097, 1), (1, 4097), (u32::MAX, u32::MAX)] {
            let error = Context::new(Path::new("/missing-runtime"), width, height)
                .err()
                .unwrap();
            assert!(error.to_string().contains("dimensions"), "{error:#}");
        }
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn owns_a_nondefault_surface_and_reads_repeated_clears() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        assert!(Context::new(Path::new("/missing-runtime"), 7, 5).is_err());
        let mut context = Context::new(Path::new(&runtime), 7, 5).unwrap();
        assert_eq!(context.read_pixels().unwrap(), vec![0; 7 * 5 * 4]);
        context.clear([1.0, 0.0, 0.0, 1.0]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255].repeat(35));
        assert!(Context::new(Path::new(&runtime), 1, 1).is_err());
        assert_eq!(context.read_pixels().unwrap(), [255, 0, 0, 255].repeat(35));
        context.clear([0.0, 1.0, 0.0, 1.0]).unwrap();
        assert_eq!(context.read_pixels().unwrap(), [0, 255, 0, 255].repeat(35));
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn webgl2_buffer_copy_checks_handles_classes_ranges_and_overlap() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut gl = Context::new_with_profile(
            Path::new(&runtime), 1, 1, true, false, false, true, false,
        ).unwrap();
        for id in 1..=3 {
            gl.create_buffer(id).unwrap();
        }
        gl.buffer_data_target(1, 0x8f36, &[1,2,3,4]).unwrap();
        gl.buffer_data_target(2, 0x8f37, &[0; 4]).unwrap();
        gl.index_buffer_data(3, &[5; 4]).unwrap();
        gl.copy_buffer_sub_data((1,0x8f36,1), (2,0x8f37,0), 2).unwrap();
        gl.copy_buffer_sub_data((2,0x8892,0), (2,0x8f37,2), 2).unwrap();
        for (from, to) in [
            ((1,0x8f36,0), (3,0x8f37,0)),
            ((3,0x8893,0), (2,0x8f37,0)),
            ((2,0x8f36,1), (2,0x8f37,2)),
            ((1,0x8f36,0), (2,0x8f37,3)),
            ((1,0x8f36,u32::MAX), (2,0x8f37,0)),
        ] {
            assert!(gl.copy_buffer_sub_data(from, to, 2).is_err());
        }
        gl.delete_buffer(1).unwrap();
        assert!(gl.copy_buffer_sub_data((1,0x8f36,0), (2,0x8f37,0), 1).is_err());
        assert_eq!(gl.get_buffer_sub_data(2, 0x8f37, 0, 4).unwrap(), [2,3,2,3]);
        assert_eq!(gl.get_buffer_sub_data(3, 0x8f36, 0, 4).unwrap(), [5; 4]);
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn webgl2_buffer_readback_observes_native_updates_and_releases_mappings() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut gl = Context::new_with_profile(
            Path::new(&runtime), 1, 1, true, false, false, true, false,
        ).unwrap();
        gl.create_buffer(1).unwrap();
        gl.buffer_data(1, &[0, 1, 2, 3, 4]).unwrap();
        assert_eq!(gl.get_buffer_sub_data(1, 0x8892, 1, 3).unwrap(), [1, 2, 3]);
        gl.buffer_sub_data(1, 0x8892, 2, &[9, 8]).unwrap();
        assert_eq!(gl.get_buffer_sub_data(1, 0x8892, 0, 5).unwrap(), [0, 1, 9, 8, 4]);
        assert!(gl.get_buffer_sub_data(1, 0x8892, 5, 0).unwrap().is_empty());
        assert!(gl.get_buffer_sub_data(1, 0x8892, 3, 3).is_err());
        assert!(gl.get_buffer_sub_data(1, 0x8892, u32::MAX, 1).is_err());
        assert!(gl.get_buffer_sub_data(1, 0x8893, 0, 1).is_err());
        gl.buffer_data(1, &[6]).unwrap();
        assert!(gl.get_buffer_sub_data(1, 0x8892, 0, 2).is_err());
        assert_eq!(gl.get_buffer_sub_data(1, 0x8892, 0, 1).unwrap(), [6]);
        gl.delete_buffer(1).unwrap();
        assert!(gl.get_buffer_sub_data(1, 0x8892, 0, 1).is_err());
    }
}
