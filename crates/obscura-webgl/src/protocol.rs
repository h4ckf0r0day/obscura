use anyhow::{Context, Result, bail, ensure};
use std::io::{Cursor, Read};

pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SHADER_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_BUFFER_BYTES: usize = 4 * 1024 * 1024;
pub fn buffer_transfer_target(target: u32) -> bool {
    matches!(target, 0x8892 | 0x8893 | 0x8f36 | 0x8f37 | 0x8c8e | 0x8a11)
}
pub const MAX_TEXTURE_UPLOAD_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BUFFERS: usize = 2048;
pub const MAX_TEXTURES: usize = 512;
pub const MAX_FRAMEBUFFERS: usize = 128;
pub const MAX_SYNCS: usize = 512;
pub const MAX_QUERIES: usize = 128;
pub const MAX_TOTAL_GPU_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_MATRIX_COMPONENTS: usize = 4096;
const MAX_READBACK_BYTES: usize = 64 * 1024 * 1024;
// Status byte zero is success; 1..=5 index these recoverable GL errors.
pub const GL_ERRORS: [u32; 5] = [0x0500, 0x0501, 0x0502, 0x0505, 0x0506];

pub fn depth_storage_bytes(width: u32, height: u32) -> Result<usize> {
    ensure!(
        width <= 4096 && height <= 4096,
        "depth dimensions exceed budget"
    );
    // Allow for native depth storage using four bytes even for DEPTH_COMPONENT16.
    let bytes = width as usize * height as usize * 4;
    ensure!(bytes <= 8 * 1024 * 1024, "depth storage exceeds budget");
    Ok(bytes)
}

pub fn matrix_count(dimension: u32, transpose: bool, components: usize) -> Result<usize> {
    ensure!(!transpose, "matrix transpose must be false");
    matrix_count_2(dimension, dimension, components)
}

pub fn matrix_count_2(columns: u32, rows: u32, components: usize) -> Result<usize> {
    ensure!(
        (2..=4).contains(&columns) && (2..=4).contains(&rows),
        "invalid matrix dimensions"
    );
    let size = (columns * rows) as usize;
    ensure!(
        components >= size
            && components <= MAX_MATRIX_COMPONENTS
            && components.is_multiple_of(size),
        "invalid matrix component count"
    );
    Ok(components / size)
}

pub fn texture_storage_bytes(width: u32, height: u32) -> Result<usize> {
    ensure!(
        width <= 4096 && height <= 4096,
        "texture dimensions exceed budget"
    );
    Ok(width as usize * height as usize * 4)
}

/// Conservative bytes-per-texel for WebGL 1/2 sized and unsized internal formats.
pub fn sized_internalformat_bytes_per_texel(internalformat: u32) -> Option<usize> {
    match internalformat {
        // 1-byte formats: R8, R8_SNORM, R8I, R8UI, ALPHA, LUMINANCE
        0x8229 | 0x8f94 | 0x8231 | 0x8232 | 0x1906 | 0x1909 => Some(1),
        // 2-byte formats: RG8, RG8_SNORM, RG8I, RG8UI, R16F, R16I, R16UI,
        // LUMINANCE_ALPHA, RGB565, RGBA4, RGB5_A1, DEPTH_COMPONENT16
        0x822b | 0x8f95 | 0x8237 | 0x8238 | 0x822d | 0x8233 | 0x8234 | 0x190a | 0x8d62
        | 0x8056 | 0x8057 | 0x81a5 => Some(2),
        // 3-byte formats: RGB, RGB8, SRGB, SRGB8, RGB8_SNORM, RGB8I, RGB8UI
        0x1907 | 0x8051 | 0x8c40 | 0x8c41 | 0x8f96 | 0x8d8f | 0x8d7d => Some(3),
        // 4-byte formats: RGBA, RGBA8, SRGB8_ALPHA8, RGBA8_SNORM, RGBA8I, RGBA8UI,
        // RGB10_A2, RGB10_A2UI, R11F_G11F_B10F, RGB9_E5, R32F, R32I, R32UI,
        // RG16F, RG16I, RG16UI, DEPTH_COMPONENT, DEPTH_COMPONENT24,
        // DEPTH_COMPONENT32F, DEPTH_STENCIL, DEPTH24_STENCIL8, RED, RG
        0x1908 | 0x8058 | 0x8c43 | 0x8f97 | 0x8d8e | 0x8d7c | 0x8059 | 0x906f | 0x8c3a
        | 0x8c3d | 0x822e | 0x8235 | 0x8236 | 0x822f | 0x8239 | 0x823a | 0x1902 | 0x81a6
        | 0x8cac | 0x84f9 | 0x88f0 | 0x1903 | 0x8227 => Some(4),
        // 8-byte formats: RG32F, RG32I, RG32UI, RGBA16F, RGBA16I, RGBA16UI,
        // RGB16F, RGB16I, RGB16UI, DEPTH32F_STENCIL8
        0x8230 | 0x823b | 0x823c | 0x881a | 0x8d88 | 0x8d76 | 0x881b | 0x8d89 | 0x8d77
        | 0x8cad => Some(8),
        // 12-byte formats: RGB32F, RGB32I, RGB32UI
        0x8815 | 0x8d83 | 0x8d71 => Some(12),
        // 16-byte formats: RGBA32F, RGBA32I, RGBA32UI
        0x8814 | 0x8d82 | 0x8d70 => Some(16),
        _ => None,
    }
}

/// Validates and computes total mip-chain byte storage for `glTexStorage2D`.
pub fn tex_storage_2d_bytes(
    target: u32,
    levels: u32,
    internalformat: u32,
    width: u32,
    height: u32,
) -> Result<usize> {
    ensure!(
        matches!(target, 0x0de1 | 0x8513),
        "invalid texStorage2D target"
    );
    ensure!(
        (1..=4096).contains(&width) && (1..=4096).contains(&height),
        "texStorage2D dimensions exceed budget"
    );
    ensure!(
        target != 0x8513 || width == height,
        "cube map texStorage2D must be square"
    );
    let max_dim = width.max(height);
    let max_levels = 32 - max_dim.leading_zeros();
    ensure!(
        levels >= 1 && levels <= max_levels,
        "invalid texStorage2D level count"
    );
    let bpt = sized_internalformat_bytes_per_texel(internalformat)
        .context("unsupported texStorage2D internalformat")?;
    let faces = if target == 0x8513 { 6usize } else { 1usize };
    let mut w = width;
    let mut h = height;
    let mut total = 0usize;
    for _ in 0..levels {
        let level_bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(bpt))
            .and_then(|n| n.checked_mul(faces))
            .context("texStorage2D byte overflow")?;
        total = total
            .checked_add(level_bytes)
            .context("texStorage2D total overflow")?;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    ensure!(
        total <= MAX_TOTAL_GPU_BYTES,
        "texStorage2D exceeds budget"
    );
    Ok(total)
}

/// Validates and computes tight pixel-transfer payload size for typed 2D/3D uploads.
pub fn pixel_transfer_bytes(
    width: u32,
    height: u32,
    depth: u32,
    format: u32,
    kind: u32,
) -> Result<usize> {
    ensure!(
        width <= 4096 && height <= 4096 && depth <= 2048,
        "texture upload dimensions exceed budget"
    );
    let components: usize = match format {
        0x1903 | 0x8d94 | 0x1906 | 0x1909 | 0x1902 => 1,
        0x8227 | 0x8228 | 0x190a | 0x84f9 => 2,
        0x1907 | 0x8d98 | 0x8c40 => 3,
        0x1908 | 0x8d99 => 4,
        _ => bail!("unsupported pixel format"),
    };
    let bytes_per_texel: usize = match kind {
        // Packed single-element formats
        0x8033 | 0x8034 | 0x8363 => 2,
        0x8368 | 0x8c3b | 0x8c3e | 0x84fa => 4,
        0x8dad => 8,
        // Per-component scalar formats
        0x1400 | 0x1401 => components,
        0x1402 | 0x1403 | 0x140b => components * 2,
        0x1404 | 0x1405 | 0x1406 => components * 4,
        _ => bail!("unsupported pixel type"),
    };
    let bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(depth as usize))
        .and_then(|n| n.checked_mul(bytes_per_texel))
        .context("texture upload byte overflow")?;
    ensure!(
        bytes <= MAX_TEXTURE_UPLOAD_BYTES,
        "texture upload exceeds budget"
    );
    Ok(bytes)
}

pub fn tex_image_3d_storage_bytes(
    internalformat: u32,
    width: u32,
    height: u32,
    depth: u32,
) -> Result<usize> {
    ensure!(
        width <= 4096 && height <= 4096 && depth <= 2048,
        "3D texture dimensions exceed budget"
    );
    let bpt = sized_internalformat_bytes_per_texel(internalformat)
        .context("unsupported texture internalformat")?;
    let bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(depth as usize))
        .and_then(|n| n.checked_mul(bpt))
        .context("3D texture byte overflow")?;
    ensure!(
        bytes <= MAX_TOTAL_GPU_BYTES,
        "texture storage exceeds budget"
    );
    Ok(bytes)
}

pub fn texture_upload_bytes(width: u32, height: u32) -> Result<usize> {
    ensure!(
        width <= 4096 && height <= 4096,
        "texture dimensions exceed budget"
    );
    let bytes = width as usize * height as usize * 4;
    ensure!(
        bytes <= MAX_TEXTURE_UPLOAD_BYTES,
        "texture upload exceeds budget"
    );
    Ok(bytes)
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Clear([f32; 4]),
    ReadPixels,
    CreateShader {
        id: u32,
        kind: u32,
    },
    ShaderSource {
        id: u32,
        source: String,
    },
    CompileShader(u32),
    ShaderStatus(u32),
    DeleteShader(u32),
    ShaderInfoLog(u32),
    CreateProgram(u32),
    AttachShader {
        program: u32,
        shader: u32,
    },
    DetachShader {
        program: u32,
        shader: u32,
    },
    LinkProgram(u32),
    ProgramStatus(u32),
    ProgramInfoLog(u32),
    DeleteProgram(u32),
    UseProgram(u32),
    BindAttribLocation {
        program: u32,
        index: u32,
        name: String,
    },
    FenceSync(u32),
    DeleteSync(u32),
    ClientWaitSync { id: u32, flags: u32 },
    WaitSync(u32),
    GetSyncParameter { id: u32, pname: u32 },
    CreateVertexArray(u32),
    BindVertexArray(u32),
    BindElementBuffer(u32),
    DeleteVertexArray(u32),
    CreateBuffer(u32),
    BufferData {
        id: u32,
        data: Vec<u8>,
    },
    BufferSubData { id: u32, target: u32, offset: u32, data: Vec<u8> },
    GetBufferSubData { id: u32, target: u32, offset: u32, length: u32 },
    BufferDataTarget { id: u32, target: u32, data: Vec<u8> },
    CopyBufferSubData {
        src: u32, read_target: u32, dst: u32, write_target: u32,
        read_offset: u32, write_offset: u32, length: u32,
    },
    DeleteBuffer(u32),
    VertexAttribPointer {
        index: u32,
        buffer: u32,
        size: u32,
        stride: u32,
        offset: u32,
    },
    VertexAttribPointerTyped {
        index: u32,
        buffer: u32,
        size: u32,
        kind: u32,
        normalized: bool,
        stride: u32,
        offset: u32,
    },
    EnableVertexAttrib {
        index: u32,
        enabled: bool,
    },
    VertexAttribDivisor { index: u32, divisor: u32 },
    DrawArraysInstanced { mode: u32, first: u32, count: u32, instances: u32 },
    DrawElementsInstanced {
        buffer: u32, mode: u32, count: u32, kind: u32, offset: u32, instances: u32,
    },
    DrawArrays {
        mode: u32,
        first: u32,
        count: u32,
    },
    CreateTexture(u32),
    BindCubeMap { unit: u32, id: u32 },
    CubeParameter { unit: u32, pname: u32, value: u32 },
    CubeAllocate { unit: u32, face: u32, size: u32 },
    CubeImage { unit: u32, face: u32, size: u32, data: Vec<u8> },
    CubeSubImage {
        unit: u32, face: u32, x: i32, y: i32,
        width: u32, height: u32, data: Vec<u8>,
    },
    BindTexture2D {
        unit: u32,
        id: u32,
    },
    TextureImage2D {
        unit: u32,
        width: u32,
        height: u32,
        data: Vec<u8>,
    },
    TextureSubImage2D {
        unit: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        data: Vec<u8>,
    },
    GenerateMipmap(u32),
    TextureAllocate2D {
        unit: u32,
        width: u32,
        height: u32,
    },
    TextureParameter {
        unit: u32,
        pname: u32,
        value: u32,
    },
    DeleteTexture(u32),
    Uniform1i {
        program: u32,
        name: String,
        value: i32,
    },
    Uniform4f {
        program: u32,
        name: String,
        value: [f32; 4],
    },
    IndexBufferData {
        id: u32,
        data: Vec<u8>,
    },
    DrawElements {
        buffer: u32,
        mode: u32,
        count: u32,
        kind: u32,
        offset: u32,
    },
    Viewport {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    UniformMatrix {
        program: u32,
        name: String,
        dimension: u32,
        transpose: bool,
        value: Vec<f32>,
    },
    UniformMatrixWebGL2 {
        program: u32,
        name: String,
        columns: u32,
        rows: u32,
        transpose: bool,
        value: Vec<f32>,
    },
    CreateFramebuffer(u32),
    BindFramebuffer(u32),
    FramebufferTexture2D(u32),
    FramebufferStatus,
    FramebufferAttachmentParameter { attachment: u32, pname: u32 },
    RenderbufferParameter { id: u32, pname: u32 },
    DeleteFramebuffer(u32),
    CreateDepthBuffer(u32),
    DepthBufferStorage {
        id: u32,
        width: u32,
        height: u32,
    },
    FramebufferDepthBuffer(u32),
    RenderbufferStorage { id: u32, format: u32, width: u32, height: u32 },
    TransformFeedbackVaryings { program: u32, mode: u32, names: Vec<String> },
    CreateFeedback(u32),
    BindFeedback(u32),
    DeleteFeedback(u32),
    FeedbackBuffer { index: u32, id: u32 },
    BeginFeedback(u32),
    EndFeedback,
    PauseFeedback,
    ResumeFeedback,
    IntegerPointer { index: u32, buffer: u32, size: u32, kind: u32, stride: u32, offset: u32 },
    CopyTexture2D {
        unit: u32, source: [i32; 2], destination: Option<[u32; 2]>, size: [u32; 2],
    },
    DrawBuffers(Vec<u32>),
    UniformIndex { program: u32, name: String, block: bool },
    UniformProperty { program: u32, index: u32, pname: u32, block: bool },
    UniformBlockBinding { program: u32, index: u32, binding: u32 },
    UniformBufferBase { index: u32, id: u32 },
    UniformBufferRange { index: u32, id: u32, offset: u32, size: u32 },
    BindTransferBuffer { target: u32, id: u32 },
    FeedbackVarying { program: u32, index: u32 },
    Capability { capability: u32, enabled: bool },
    ClearStencil(i32),
    StencilFunc { face: u32, function: u32, reference: i32, mask: u32 },
    StencilMask { face: u32, mask: u32 },
    StencilOp { face: u32, fail: u32, depth_fail: u32, depth_pass: u32 },
    FramebufferRenderbuffer { attachment: u32, id: u32 },
    DeleteDepthBuffer(u32),
    DepthTest(bool),
    DepthRange(f32, f32),
    Hint(u32, u32),
    LineWidth(f32),
    PolygonOffset(f32, f32),
    SampleCoverage(f32, bool),
    ValidateProgram(u32),
    DepthFunc(u32),
    DepthMask(bool),
    ClearDepth(f32),
    Blend(bool),
    BlendFuncSeparate {
        src_rgb: u32,
        dst_rgb: u32,
        src_alpha: u32,
        dst_alpha: u32,
    },
    BlendEquationSeparate {
        rgb: u32,
        alpha: u32,
    },
    BlendColor([f32; 4]),
    ScissorTest(bool),
    Scissor {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    ColorMask([bool; 4]),
    Cull(bool),
    CullFace(u32),
    FrontFace(u32),
    GetError,
    Flush,
    Finish,
    ReadDrawingBuffer,
    GetParameter(u32),
    GetAttribLocation {
        program: u32,
        name: String,
    },
    GetUniform {
        program: u32,
        name: String,
    },
    GetUniformLocation {
        program: u32,
        name: String,
    },
    ProgramParameter {
        id: u32,
        pname: u32,
    },
    ShaderParameter {
        id: u32,
        pname: u32,
    },
    ActiveInfo {
        program: u32,
        index: u32,
        uniform: bool,
    },
    ShaderPrecision {
        shader: u32,
        precision: u32,
    },
    VertexAttribValue {
        index: u32,
        value: [f32; 4],
    },
    CurrentVertexAttrib(u32),
    UniformInt {
        program: u32,
        name: String,
        components: u32,
        value: Vec<i32>,
    },
    UniformUint {
        program: u32,
        name: String,
        components: u32,
        value: Vec<u32>,
    },
    UniformFloat {
        program: u32,
        name: String,
        components: u32,
        value: Vec<f32>,
    },
    ClearColor([f32; 4]),
    ClearMask(u32),
    DepthClearValue(f32),
    Resize {
        width: u32,
        height: u32,
    },
    ResetDrawingBuffer,
    ReadPixelsRect {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    TexStorage2D {
        unit: u32,
        target: u32,
        levels: u32,
        internalformat: u32,
        width: u32,
        height: u32,
    },
    BindFramebufferTarget {
        target: u32,
        id: u32,
    },
    BlitFramebuffer {
        src: [i32; 4],
        dst: [i32; 4],
        mask: u32,
        filter: u32,
    },
    BindTextureTarget {
        unit: u32,
        target: u32,
        id: u32,
    },
    TextureParameterTarget {
        unit: u32,
        target: u32,
        pname: u32,
        value: i32,
    },
    TexImage3D {
        unit: u32,
        target: u32,
        level: u32,
        internalformat: u32,
        width: u32,
        height: u32,
        depth: u32,
        format: u32,
        kind: u32,
        data: Option<Vec<u8>>,
    },
    TexSubImage3D {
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
        data: Vec<u8>,
    },
    VertexAttribI4i {
        index: u32,
        value: [i32; 4],
    },
    VertexAttribI4ui {
        index: u32,
        value: [u32; 4],
    },
    CreateQuery(u32),
    DeleteQuery(u32),
    BeginQuery {
        target: u32,
        id: u32,
    },
    EndQuery(u32),
    GetQueryParameter {
        id: u32,
        pname: u32,
    },
    TexImage2DTyped {
        unit: u32,
        target: u32,
        level: u32,
        internalformat: u32,
        width: u32,
        height: u32,
        format: u32,
        kind: u32,
        data: Option<Vec<u8>>,
    },
    TexSubImage2DTyped {
        unit: u32,
        target: u32,
        level: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        format: u32,
        kind: u32,
        data: Vec<u8>,
    },
    ReadBuffer(u32),
    FramebufferTexture2DAttachment {
        target: u32,
        attachment: u32,
        textarget: u32,
        texture: u32,
        level: u32,
    },
}
impl Command {
    pub fn reply_bytes(&self, pixel_bytes: usize) -> Option<usize> {
        match self {
            Self::ReadPixels | Self::ReadDrawingBuffer => Some(pixel_bytes),
            Self::ClientWaitSync { .. }
            | Self::GetSyncParameter { .. }
            | Self::GetQueryParameter { .. }
            | Self::ShaderStatus(_)
            | Self::ProgramStatus(_)
            | Self::FramebufferStatus
            | Self::GetError => Some(4),
            Self::ShaderInfoLog(_) | Self::ProgramInfoLog(_) => Some(4104),
            Self::GetParameter(_) => Some(264),
            Self::CurrentVertexAttrib(_) => Some(16),
            Self::FramebufferAttachmentParameter { .. }
            | Self::RenderbufferParameter { .. } => Some(4),
            Self::GetAttribLocation { .. }
            | Self::GetUniformLocation { .. }
            | Self::ProgramParameter { .. }
            | Self::ShaderParameter { .. } => Some(4),
            Self::UniformProperty { block: true, pname: 0x8a41 | 0x8a43, .. } => Some(4100),
            Self::UniformIndex { .. } | Self::UniformProperty { .. } => Some(4),
            Self::GetUniform { .. } => Some(72),
            Self::GetBufferSubData { length, .. } => Some(*length as usize),
            Self::FeedbackVarying { .. } => Some(268),
            Self::ActiveInfo { .. } => Some(268),
            Self::ShaderPrecision { .. } => Some(12),
            Self::ReadPixelsRect { width, height, .. } => {
                Some(*width as usize * *height as usize * 4)
            }
            _ => None,
        }
    }
}
#[derive(Debug, PartialEq)]
pub struct Batch {
    pub width: u32,
    pub height: u32,
    pub commands: Vec<Command>,
}
impl Batch {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_REQUEST_BYTES,
            "graphics request too large"
        );
        let mut input = Cursor::new(bytes);
        let mut magic = [0; 4];
        input.read_exact(&mut magic)?;
        ensure!(&magic == b"OGL1", "unsupported graphics protocol");
        fn word(input: &mut impl Read) -> Result<u32> {
            let mut bytes = [0; 4];
            input.read_exact(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }
        let width = word(&mut input)?;
        let height = word(&mut input)?;
        let mut count = [0; 2];
        input.read_exact(&mut count)?;
        let count = u16::from_le_bytes(count) as usize;
        ensure!((1..=64).contains(&count), "invalid graphics command count");
        let mut commands = Vec::with_capacity(count);
        for _ in 0..count {
            let mut opcode = [0];
            input.read_exact(&mut opcode)?;
            commands.push(match opcode[0] {
                1 => {
                    let mut color = [0.; 4];
                    for channel in &mut color {
                        *channel = f32::from_bits(word(&mut input)?);
                    }
                    Command::Clear(color)
                }
                2 => Command::ReadPixels,
                3 => Command::CreateShader {
                    id: word(&mut input)?,
                    kind: word(&mut input)?,
                },
                4 => {
                    let id = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(
                        length <= MAX_SHADER_SOURCE_BYTES,
                        "shader source exceeds budget"
                    );
                    let mut source = vec![0; length];
                    input.read_exact(&mut source)?;
                    Command::ShaderSource {
                        id,
                        source: String::from_utf8(source)?,
                    }
                }
                5 => Command::CompileShader(word(&mut input)?),
                6 => Command::ShaderStatus(word(&mut input)?),
                7 => Command::DeleteShader(word(&mut input)?),
                8 => Command::ShaderInfoLog(word(&mut input)?),
                9 => Command::CreateProgram(word(&mut input)?),
                10 => Command::AttachShader {
                    program: word(&mut input)?,
                    shader: word(&mut input)?,
                },
                11 => Command::DetachShader {
                    program: word(&mut input)?,
                    shader: word(&mut input)?,
                },
                12 => Command::LinkProgram(word(&mut input)?),
                13 => Command::ProgramStatus(word(&mut input)?),
                14 => Command::ProgramInfoLog(word(&mut input)?),
                15 => Command::DeleteProgram(word(&mut input)?),
                16 => Command::UseProgram(word(&mut input)?),
                17 => {
                    let program = word(&mut input)?;
                    let index = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= 256, "attribute name too long");
                    let mut name = vec![0; length];
                    input.read_exact(&mut name)?;
                    Command::BindAttribLocation {
                        program,
                        index,
                        name: String::from_utf8(name)?,
                    }
                }
                109 => Command::FenceSync(word(&mut input)?),
                110 => Command::DeleteSync(word(&mut input)?),
                111 => Command::ClientWaitSync {
                    id: word(&mut input)?,
                    flags: word(&mut input)?,
                },
                112 => Command::WaitSync(word(&mut input)?),
                113 => Command::GetSyncParameter {
                    id: word(&mut input)?,
                    pname: word(&mut input)?,
                },
                104 => Command::CreateVertexArray(word(&mut input)?),
                105 => Command::BindVertexArray(word(&mut input)?),
                108 => Command::BindElementBuffer(word(&mut input)?),
                106 => Command::DeleteVertexArray(word(&mut input)?),
                18 => Command::CreateBuffer(word(&mut input)?),
                19 | 31 => {
                    let id = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= MAX_BUFFER_BYTES, "buffer upload too large");
                    let mut data = vec![0; length];
                    input.read_exact(&mut data)?;
                    if opcode[0] == 19 {
                        Command::BufferData { id, data }
                    } else {
                        Command::IndexBufferData { id, data }
                    }
                }
                20 => Command::DeleteBuffer(word(&mut input)?),
                21 => Command::VertexAttribPointer {
                    index: word(&mut input)?,
                    buffer: word(&mut input)?,
                    size: word(&mut input)?,
                    stride: word(&mut input)?,
                    offset: word(&mut input)?,
                },
                22 => {
                    let index = word(&mut input)?;
                    let enabled = word(&mut input)?;
                    ensure!(enabled <= 1, "invalid attribute enable flag");
                    Command::EnableVertexAttrib {
                        index,
                        enabled: enabled != 0,
                    }
                }
                23 => Command::DrawArrays {
                    mode: word(&mut input)?,
                    first: word(&mut input)?,
                    count: word(&mut input)?,
                },
                24 => Command::CreateTexture(word(&mut input)?),
                25 => Command::BindTexture2D {
                    unit: word(&mut input)?,
                    id: word(&mut input)?,
                },
                26 | 60 => {
                    let unit = word(&mut input)?;
                    let (x, y) = if opcode[0] == 60 {
                        (word(&mut input)? as i32, word(&mut input)? as i32)
                    } else {
                        (0, 0)
                    };
                    let width = word(&mut input)?;
                    let height = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(
                        length == texture_upload_bytes(width, height)?,
                        "texture byte count mismatch"
                    );
                    let mut data = vec![0; length];
                    input.read_exact(&mut data)?;
                    if opcode[0] == 60 {
                        Command::TextureSubImage2D {
                            unit,
                            x,
                            y,
                            width,
                            height,
                            data,
                        }
                    } else {
                        Command::TextureImage2D {
                            unit,
                            width,
                            height,
                            data,
                        }
                    }
                }
                27 => Command::TextureParameter {
                    unit: word(&mut input)?,
                    pname: word(&mut input)?,
                    value: word(&mut input)?,
                },
                28 => Command::DeleteTexture(word(&mut input)?),
                29 | 30 => {
                    let program = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= 256, "uniform name too long");
                    let mut name = vec![0; length];
                    input.read_exact(&mut name)?;
                    let name = String::from_utf8(name)?;
                    if opcode[0] == 29 {
                        Command::Uniform1i {
                            program,
                            name,
                            value: word(&mut input)? as i32,
                        }
                    } else {
                        let mut value = [0.; 4];
                        for component in &mut value {
                            *component = f32::from_bits(word(&mut input)?);
                        }
                        Command::Uniform4f {
                            program,
                            name,
                            value,
                        }
                    }
                }
                32 => Command::DrawElements {
                    buffer: word(&mut input)?,
                    mode: word(&mut input)?,
                    count: word(&mut input)?,
                    kind: word(&mut input)?,
                    offset: word(&mut input)?,
                },
                33 => Command::Viewport {
                    x: word(&mut input)? as i32,
                    y: word(&mut input)? as i32,
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                34 | 103 => {
                    let program = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= 256, "uniform name too long");
                    let mut name = vec![0; length];
                    input.read_exact(&mut name)?;
                    let name = String::from_utf8(name)?;
                    let columns = word(&mut input)?;
                    let rows = if opcode[0] == 103 { word(&mut input)? } else { columns };
                    let transpose = word(&mut input)?;
                    ensure!(transpose <= 1, "invalid matrix transpose");
                    let components = word(&mut input)? as usize;
                    if opcode[0] == 103 {
                        matrix_count_2(columns, rows, components)?;
                    } else {
                        matrix_count(columns, transpose != 0, components)?;
                    }
                    let mut value = Vec::with_capacity(components);
                    for _ in 0..components {
                        value.push(f32::from_bits(word(&mut input)?));
                    }
                    if opcode[0] == 103 {
                        Command::UniformMatrixWebGL2 {
                            program, name, columns, rows, transpose: transpose != 0, value,
                        }
                    } else {
                        Command::UniformMatrix {
                            program, name, dimension: columns, transpose: false, value,
                        }
                    }
                }
                35 => Command::CreateFramebuffer(word(&mut input)?),
                36 => Command::BindFramebuffer(word(&mut input)?),
                37 => Command::FramebufferTexture2D(word(&mut input)?),
                38 => Command::FramebufferStatus,
                39 => Command::DeleteFramebuffer(word(&mut input)?),
                40 => Command::CreateDepthBuffer(word(&mut input)?),
                41 => Command::DepthBufferStorage {
                    id: word(&mut input)?,
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                42 => Command::FramebufferDepthBuffer(word(&mut input)?),
                43 => Command::DeleteDepthBuffer(word(&mut input)?),
                44 | 46 => {
                    let value = word(&mut input)?;
                    ensure!(value <= 1, "invalid depth boolean");
                    if opcode[0] == 44 {
                        Command::DepthTest(value != 0)
                    } else {
                        Command::DepthMask(value != 0)
                    }
                }
                128 | 131 => {
                    let a = f32::from_bits(word(&mut input)?);
                    let b = f32::from_bits(word(&mut input)?);
                    if opcode[0] == 128 { Command::DepthRange(a, b) } else { Command::PolygonOffset(a, b) }
                }
                129 => Command::Hint(word(&mut input)?, word(&mut input)?),
                130 => Command::LineWidth(f32::from_bits(word(&mut input)?)),
                132 => {
                    let value = f32::from_bits(word(&mut input)?);
                    let invert = word(&mut input)?;
                    ensure!(invert <= 1, "invalid sample coverage inversion");
                    Command::SampleCoverage(value, invert != 0)
                }
                133 => Command::ValidateProgram(word(&mut input)?),
                45 => Command::DepthFunc(word(&mut input)?),
                47 => Command::ClearDepth(f32::from_bits(word(&mut input)?)),
                48 => {
                    let value = word(&mut input)?;
                    ensure!(value <= 1, "invalid blend boolean");
                    Command::Blend(value != 0)
                }
                49 => Command::BlendFuncSeparate {
                    src_rgb: word(&mut input)?,
                    dst_rgb: word(&mut input)?,
                    src_alpha: word(&mut input)?,
                    dst_alpha: word(&mut input)?,
                },
                50 => Command::BlendEquationSeparate {
                    rgb: word(&mut input)?,
                    alpha: word(&mut input)?,
                },
                51 => Command::BlendColor([
                    f32::from_bits(word(&mut input)?),
                    f32::from_bits(word(&mut input)?),
                    f32::from_bits(word(&mut input)?),
                    f32::from_bits(word(&mut input)?),
                ]),
                52 | 55 => {
                    let value = word(&mut input)?;
                    ensure!(value <= 1, "invalid raster boolean");
                    if opcode[0] == 52 {
                        Command::ScissorTest(value != 0)
                    } else {
                        Command::Cull(value != 0)
                    }
                }
                53 => Command::Scissor {
                    x: word(&mut input)? as i32,
                    y: word(&mut input)? as i32,
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                54 => {
                    let mut mask = [false; 4];
                    for channel in &mut mask {
                        let value = word(&mut input)?;
                        ensure!(value <= 1, "invalid color mask boolean");
                        *channel = value != 0;
                    }
                    Command::ColorMask(mask)
                }
                56 => Command::CullFace(word(&mut input)?),
                57 => Command::FrontFace(word(&mut input)?),
                58 => Command::GetError,
                59 => Command::ReadDrawingBuffer,
                61 => Command::GetParameter(word(&mut input)?),
                62 | 63 | 68 | 77 | 91 | 102 | 135 | 136 => {
                    let program = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= 256, "graphics name too long");
                    let mut name = vec![0; length];
                    input.read_exact(&mut name)?;
                    let name = String::from_utf8(name)?;
                    match opcode[0] {
                        62 => Command::GetAttribLocation { program, name },
                        63 => Command::GetUniformLocation { program, name },
                        135 | 136 => Command::UniformIndex { program, name, block: opcode[0] == 136 },
                        91 => Command::GetUniform { program, name },
                        _ => {
                            let components = word(&mut input)?;
                            let length = word(&mut input)? as usize;
                            ensure!(length <= MAX_MATRIX_COMPONENTS, "uniform upload too large");
                            if opcode[0] == 102 {
                                let mut value = Vec::with_capacity(length);
                                for _ in 0..length {
                                    value.push(word(&mut input)?);
                                }
                                Command::UniformUint { program, name, components, value }
                            } else if opcode[0] == 77 {
                                let mut value = Vec::with_capacity(length);
                                for _ in 0..length {
                                    value.push(word(&mut input)? as i32);
                                }
                                Command::UniformInt {
                                    program,
                                    name,
                                    components,
                                    value,
                                }
                            } else {
                                let mut value = Vec::with_capacity(length);
                                for _ in 0..length {
                                    value.push(f32::from_bits(word(&mut input)?));
                                }
                                Command::UniformFloat {
                                    program,
                                    name,
                                    components,
                                    value,
                                }
                            }
                        }
                    }
                }
                64 | 65 => {
                    let id = word(&mut input)?;
                    let pname = word(&mut input)?;
                    if opcode[0] == 64 {
                        Command::ProgramParameter { id, pname }
                    } else {
                        Command::ShaderParameter { id, pname }
                    }
                }
                66 => {
                    let program = word(&mut input)?;
                    let index = word(&mut input)?;
                    let uniform = word(&mut input)?;
                    ensure!(uniform <= 1, "invalid reflection boolean");
                    Command::ActiveInfo {
                        program,
                        index,
                        uniform: uniform != 0,
                    }
                }
                67 => Command::ShaderPrecision {
                    shader: word(&mut input)?,
                    precision: word(&mut input)?,
                },
                69 => {
                    let mut color = [0.; 4];
                    for value in &mut color {
                        *value = f32::from_bits(word(&mut input)?);
                    }
                    Command::ClearColor(color)
                }
                70 => Command::ClearMask(word(&mut input)?),
                71 => Command::DepthClearValue(f32::from_bits(word(&mut input)?)),
                72 => Command::Resize {
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                73 => Command::ResetDrawingBuffer,
                74 => Command::ReadPixelsRect {
                    x: word(&mut input)? as i32,
                    y: word(&mut input)? as i32,
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                75 => Command::GenerateMipmap(word(&mut input)?),
                76 => Command::TextureAllocate2D {
                    unit: word(&mut input)?,
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                78 => Command::VertexAttribValue {
                    index: word(&mut input)?,
                    value: [
                        f32::from_bits(word(&mut input)?),
                        f32::from_bits(word(&mut input)?),
                        f32::from_bits(word(&mut input)?),
                        f32::from_bits(word(&mut input)?),
                    ],
                },
                79 => Command::CurrentVertexAttrib(word(&mut input)?),
                80 => Command::FramebufferAttachmentParameter {
                    attachment: word(&mut input)?,
                    pname: word(&mut input)?,
                },
                81 => {
                    let id = word(&mut input)?;
                    let target = word(&mut input)?;
                    let offset = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= MAX_BUFFER_BYTES, "buffer upload too large");
                    let mut data = vec![0; length];
                    input.read_exact(&mut data)?;
                    Command::BufferSubData { id, target, offset, data }
                }
                107 => Command::GetBufferSubData {
                    id: word(&mut input)?,
                    target: word(&mut input)?,
                    offset: word(&mut input)?,
                    length: word(&mut input)?,
                },
                114 => Command::CopyBufferSubData {
                    src: word(&mut input)?, read_target: word(&mut input)?,
                    dst: word(&mut input)?, write_target: word(&mut input)?,
                    read_offset: word(&mut input)?, write_offset: word(&mut input)?,
                    length: word(&mut input)?,
                },
                115 => {
                    let id = word(&mut input)?;
                    let target = word(&mut input)?;
                    let length = word(&mut input)? as usize;
                    ensure!(length <= MAX_BUFFER_BYTES, "buffer upload too large");
                    let mut data = vec![0; length];
                    input.read_exact(&mut data)?;
                    Command::BufferDataTarget { id, target, data }
                }
                82 => Command::RenderbufferParameter {
                    id: word(&mut input)?,
                    pname: word(&mut input)?,
                },
                83 => {
                    let index = word(&mut input)?;
                    let buffer = word(&mut input)?;
                    let size = word(&mut input)?;
                    let kind = word(&mut input)?;
                    let normalized = word(&mut input)?;
                    ensure!(normalized <= 1, "invalid attribute normalization flag");
                    Command::VertexAttribPointerTyped {
                        index, buffer, size, kind, normalized: normalized != 0,
                        stride: word(&mut input)?, offset: word(&mut input)?,
                    }
                }
                84 => Command::RenderbufferStorage {
                    id: word(&mut input)?, format: word(&mut input)?,
                    width: word(&mut input)?, height: word(&mut input)?,
                },
                85 => Command::FramebufferRenderbuffer {
                    attachment: word(&mut input)?, id: word(&mut input)?,
                },
                116 => {
                    let program = word(&mut input)?;
                    let mode = word(&mut input)?;
                    let count = word(&mut input)?;
                    ensure!(count <= 128, "too many feedback varyings");
                    let mut names = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        let size = word(&mut input)? as usize;
                        ensure!(size <= 256, "feedback varying name too long");
                        let mut name = vec![0; size];
                        input.read_exact(&mut name)?;
                        names.push(String::from_utf8(name)?);
                    }
                    Command::TransformFeedbackVaryings { program, mode, names }
                }
                117 => Command::CreateFeedback(word(&mut input)?),
                118 => Command::BindFeedback(word(&mut input)?),
                119 => Command::DeleteFeedback(word(&mut input)?),
                120 => Command::FeedbackBuffer { index: word(&mut input)?, id: word(&mut input)? },
                121 => Command::BeginFeedback(word(&mut input)?),
                122 => Command::EndFeedback,
                123 => Command::PauseFeedback,
                124 => Command::ResumeFeedback,
                125 => Command::IntegerPointer {
                    index: word(&mut input)?, buffer: word(&mut input)?, size: word(&mut input)?,
                    kind: word(&mut input)?, stride: word(&mut input)?, offset: word(&mut input)?,
                },
                134 => {
                    let unit = word(&mut input)?;
                    let source = [word(&mut input)? as i32, word(&mut input)? as i32];
                    let destination = match word(&mut input)? {
                        0 => None,
                        1 => Some([word(&mut input)?, word(&mut input)?]),
                        _ => bail!("invalid copy destination"),
                    };
                    let size = [word(&mut input)?, word(&mut input)?];
                    Command::CopyTexture2D { unit, source, destination, size }
                }
                126 => {
                    let count = word(&mut input)?;
                    ensure!(count <= 16, "too many draw buffers");
                    let buffers = (0..count).map(|_| word(&mut input)).collect::<Result<Vec<_>>>()?;
                    Command::DrawBuffers(buffers)
                }
                137 | 138 => Command::UniformProperty {
                    program: word(&mut input)?, index: word(&mut input)?,
                    pname: word(&mut input)?, block: opcode[0] == 138,
                },
                139 => Command::UniformBlockBinding {
                    program: word(&mut input)?, index: word(&mut input)?, binding: word(&mut input)?,
                },
                141 => Command::UniformBufferRange {
                    index: word(&mut input)?, id: word(&mut input)?,
                    offset: word(&mut input)?, size: word(&mut input)?,
                },
                142 => Command::BindTransferBuffer { target: word(&mut input)?, id: word(&mut input)? },
                140 => Command::UniformBufferBase { index: word(&mut input)?, id: word(&mut input)? },
                127 => Command::FeedbackVarying { program: word(&mut input)?, index: word(&mut input)? },
                86 => {
                    let capability = word(&mut input)?;
                    let enabled = word(&mut input)?;
                    ensure!(enabled <= 1, "invalid capability flag");
                    Command::Capability { capability, enabled: enabled != 0 }
                }
                87 => Command::ClearStencil(word(&mut input)? as i32),
                88 => Command::StencilFunc { face: word(&mut input)?, function: word(&mut input)?,
                    reference: word(&mut input)? as i32, mask: word(&mut input)? },
                89 => Command::StencilMask { face: word(&mut input)?, mask: word(&mut input)? },
                90 => Command::StencilOp { face: word(&mut input)?, fail: word(&mut input)?,
                    depth_fail: word(&mut input)?, depth_pass: word(&mut input)? },
                92 => Command::VertexAttribDivisor { index: word(&mut input)?, divisor: word(&mut input)? },
                93 => Command::DrawArraysInstanced {
                    mode: word(&mut input)?, first: word(&mut input)?,
                    count: word(&mut input)?, instances: word(&mut input)?,
                },
                94 => Command::BindCubeMap { unit: word(&mut input)?, id: word(&mut input)? },
                95 => Command::CubeParameter {
                    unit: word(&mut input)?, pname: word(&mut input)?, value: word(&mut input)?,
                },
                96 => Command::CubeAllocate {
                    unit: word(&mut input)?, face: word(&mut input)?, size: word(&mut input)?,
                },
                97 | 98 => {
                    let unit = word(&mut input)?;
                    let face = word(&mut input)?;
                    let sub = opcode[0] == 98;
                    let (x, y) = if sub {
                        (word(&mut input)? as i32, word(&mut input)? as i32)
                    } else {
                        (0, 0)
                    };
                    let width = word(&mut input)?;
                    let height = if sub { word(&mut input)? } else { width };
                    let mut data = vec![0; texture_upload_bytes(width, height)?];
                    input.read_exact(&mut data)?;
                    if sub {
                        Command::CubeSubImage { unit, face, x, y, width, height, data }
                    } else {
                        Command::CubeImage { unit, face, size: width, data }
                    }
                }
                99 => Command::DrawElementsInstanced {
                    buffer: word(&mut input)?, mode: word(&mut input)?, count: word(&mut input)?,
                    kind: word(&mut input)?, offset: word(&mut input)?, instances: word(&mut input)?,
                },
                100 => Command::Flush,
                101 => Command::Finish,
                143 => Command::TexStorage2D {
                    unit: word(&mut input)?,
                    target: word(&mut input)?,
                    levels: word(&mut input)?,
                    internalformat: word(&mut input)?,
                    width: word(&mut input)?,
                    height: word(&mut input)?,
                },
                144 => Command::BindFramebufferTarget {
                    target: word(&mut input)?,
                    id: word(&mut input)?,
                },
                145 => Command::BlitFramebuffer {
                    src: [
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                    ],
                    dst: [
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                    ],
                    mask: word(&mut input)?,
                    filter: word(&mut input)?,
                },
                146 => Command::BindTextureTarget {
                    unit: word(&mut input)?,
                    target: word(&mut input)?,
                    id: word(&mut input)?,
                },
                147 => Command::TextureParameterTarget {
                    unit: word(&mut input)?,
                    target: word(&mut input)?,
                    pname: word(&mut input)?,
                    value: word(&mut input)? as i32,
                },
                148 => {
                    let unit = word(&mut input)?;
                    let target = word(&mut input)?;
                    let level = word(&mut input)?;
                    let internalformat = word(&mut input)?;
                    let width = word(&mut input)?;
                    let height = word(&mut input)?;
                    let depth = word(&mut input)?;
                    let format = word(&mut input)?;
                    let kind = word(&mut input)?;
                    let has_data = word(&mut input)?;
                    ensure!(has_data <= 1, "invalid texImage3D data flag");
                    let data = if has_data == 1 {
                        let expected = pixel_transfer_bytes(width, height, depth, format, kind)?;
                        let len = word(&mut input)? as usize;
                        ensure!(len == expected, "texImage3D byte count mismatch");
                        let mut buf = vec![0; len];
                        input.read_exact(&mut buf)?;
                        Some(buf)
                    } else {
                        None
                    };
                    Command::TexImage3D {
                        unit,
                        target,
                        level,
                        internalformat,
                        width,
                        height,
                        depth,
                        format,
                        kind,
                        data,
                    }
                }
                149 => {
                    let unit = word(&mut input)?;
                    let target = word(&mut input)?;
                    let level = word(&mut input)?;
                    let x = word(&mut input)? as i32;
                    let y = word(&mut input)? as i32;
                    let z = word(&mut input)? as i32;
                    let width = word(&mut input)?;
                    let height = word(&mut input)?;
                    let depth = word(&mut input)?;
                    let format = word(&mut input)?;
                    let kind = word(&mut input)?;
                    let expected = pixel_transfer_bytes(width, height, depth, format, kind)?;
                    let len = word(&mut input)? as usize;
                    ensure!(len == expected, "texSubImage3D byte count mismatch");
                    let mut data = vec![0; len];
                    input.read_exact(&mut data)?;
                    Command::TexSubImage3D {
                        unit,
                        target,
                        level,
                        x,
                        y,
                        z,
                        width,
                        height,
                        depth,
                        format,
                        kind,
                        data,
                    }
                }
                150 => Command::VertexAttribI4i {
                    index: word(&mut input)?,
                    value: [
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                        word(&mut input)? as i32,
                    ],
                },
                151 => Command::VertexAttribI4ui {
                    index: word(&mut input)?,
                    value: [
                        word(&mut input)?,
                        word(&mut input)?,
                        word(&mut input)?,
                        word(&mut input)?,
                    ],
                },
                152 => Command::CreateQuery(word(&mut input)?),
                153 => Command::DeleteQuery(word(&mut input)?),
                154 => Command::BeginQuery {
                    target: word(&mut input)?,
                    id: word(&mut input)?,
                },
                155 => Command::EndQuery(word(&mut input)?),
                156 => Command::GetQueryParameter {
                    id: word(&mut input)?,
                    pname: word(&mut input)?,
                },
                157 => {
                    let unit = word(&mut input)?;
                    let target = word(&mut input)?;
                    let level = word(&mut input)?;
                    let internalformat = word(&mut input)?;
                    let width = word(&mut input)?;
                    let height = word(&mut input)?;
                    let format = word(&mut input)?;
                    let kind = word(&mut input)?;
                    let has_data = word(&mut input)?;
                    ensure!(has_data <= 1, "invalid texImage2D data flag");
                    let data = if has_data == 1 {
                        let expected = pixel_transfer_bytes(width, height, 1, format, kind)?;
                        let len = word(&mut input)? as usize;
                        ensure!(len == expected, "texImage2D byte count mismatch");
                        let mut buf = vec![0; len];
                        input.read_exact(&mut buf)?;
                        Some(buf)
                    } else {
                        None
                    };
                    Command::TexImage2DTyped {
                        unit,
                        target,
                        level,
                        internalformat,
                        width,
                        height,
                        format,
                        kind,
                        data,
                    }
                }
                158 => {
                    let unit = word(&mut input)?;
                    let target = word(&mut input)?;
                    let level = word(&mut input)?;
                    let x = word(&mut input)? as i32;
                    let y = word(&mut input)? as i32;
                    let width = word(&mut input)?;
                    let height = word(&mut input)?;
                    let format = word(&mut input)?;
                    let kind = word(&mut input)?;
                    let expected = pixel_transfer_bytes(width, height, 1, format, kind)?;
                    let len = word(&mut input)? as usize;
                    ensure!(len == expected, "texSubImage2D byte count mismatch");
                    let mut data = vec![0; len];
                    input.read_exact(&mut data)?;
                    Command::TexSubImage2DTyped {
                        unit,
                        target,
                        level,
                        x,
                        y,
                        width,
                        height,
                        format,
                        kind,
                        data,
                    }
                }
                159 => Command::ReadBuffer(word(&mut input)?),
                160 => Command::FramebufferTexture2DAttachment {
                    target: word(&mut input)?,
                    attachment: word(&mut input)?,
                    textarget: word(&mut input)?,
                    texture: word(&mut input)?,
                    level: word(&mut input)?,
                },
                _ => bail!("unknown graphics command"),
            });
        }
        ensure!(
            input.position() as usize == bytes.len(),
            "trailing graphics request bytes"
        );
        let batch = Self {
            width,
            height,
            commands,
        };
        batch.readback_bytes()?;
        Ok(batch)
    }
    pub fn pixel_bytes(&self) -> Result<usize> {
        ensure!(
            (1..=4096).contains(&self.width) && (1..=4096).contains(&self.height),
            "invalid graphics dimensions"
        );
        (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4))
            .context("graphics dimensions overflow")
    }
    pub fn readback_bytes(&self) -> Result<usize> {
        let pixels = self.pixel_bytes()?;
        ensure!(
            (1..=64).contains(&self.commands.len()),
            "invalid graphics command count"
        );
        let mut total = 0usize;
        for command in &self.commands {
            match command {
                Command::Clear(color) | Command::ClearColor(color) => ensure!(
                    color.iter().all(|value| value.is_finite()),
                    "nonfinite graphics color"
                ),
                Command::ReadPixels | Command::ReadDrawingBuffer => {
                    total = total
                        .checked_add(pixels)
                        .context("graphics readback overflow")?
                }
                Command::CreateShader { id, kind } => ensure!(
                    *id != 0 && matches!(*kind, 0x8b31 | 0x8b30),
                    "invalid shader creation"
                ),
                Command::ShaderSource { id, source } => ensure!(
                    *id != 0 && source.len() <= MAX_SHADER_SOURCE_BYTES,
                    "invalid shader source"
                ),
                Command::ClientWaitSync { id, flags } => {
                    ensure!(*id != 0 && *flags <= 1, "invalid client wait");
                    total += 4;
                }
                Command::GetSyncParameter { id, pname } => {
                    ensure!(*id != 0 && (0x9112..=0x9115).contains(pname), "invalid sync query");
                    total += 4;
                }
                Command::FenceSync(id)
                | Command::DeleteSync(id)
                | Command::WaitSync(id)
                | Command::CompileShader(id)
                | Command::DeleteShader(id)
                | Command::CreateProgram(id)
                | Command::ValidateProgram(id)
                | Command::LinkProgram(id)
                | Command::DeleteProgram(id)
                | Command::CreateVertexArray(id)
                | Command::DeleteVertexArray(id)
                | Command::CreateBuffer(id)
                | Command::DeleteBuffer(id)
                | Command::CreateTexture(id)
                | Command::DeleteTexture(id)
                | Command::CreateFramebuffer(id)
                | Command::DeleteFramebuffer(id)
                | Command::CreateDepthBuffer(id)
                | Command::DeleteDepthBuffer(id) => {
                    ensure!(*id != 0, "invalid graphics handle")
                }
                Command::AttachShader { program, shader }
                | Command::DetachShader { program, shader } => {
                    ensure!(*program != 0 && *shader != 0, "invalid graphics handle");
                }
                Command::ShaderStatus(id) | Command::ProgramStatus(id) => {
                    ensure!(*id != 0, "invalid graphics handle");
                    total += 4;
                }
                Command::FramebufferStatus | Command::GetError
                | Command::FramebufferAttachmentParameter { .. }
                | Command::RenderbufferParameter { .. } => total += 4,
                Command::BindFramebuffer(_)
                | Command::FramebufferTexture2D(_)
                | Command::FramebufferDepthBuffer(_)
                | Command::DepthTest(_)
                | Command::Blend(_)
                | Command::ScissorTest(_)
                | Command::ColorMask(_)
                | Command::Cull(_)
                | Command::DepthMask(_) => {}
                Command::CullFace(value) => ensure!(
                    matches!(value, 0x0404 | 0x0405 | 0x0408),
                    "invalid cull face"
                ),
                Command::FrontFace(value) => {
                    ensure!(matches!(value, 0x0900 | 0x0901), "invalid front face")
                }
                Command::DepthBufferStorage { id, width, height } => {
                    ensure!(*id != 0, "invalid depth buffer handle");
                    depth_storage_bytes(*width, *height)?;
                }
                Command::DepthRange(a, b) => ensure!(
                    a.is_finite() && b.is_finite() && a <= b, "invalid depth range"
                ),
                Command::Hint(target, mode) => ensure!(
                    matches!(target, 0x8192 | 0x8b8b) && matches!(mode, 0x1100..=0x1102),
                    "invalid hint"
                ),
                Command::LineWidth(width) => ensure!(width.is_finite() && *width > 0., "invalid line width"),
                Command::PolygonOffset(a, b) => ensure!(a.is_finite() && b.is_finite(), "invalid polygon offset"),
                Command::SampleCoverage(value, _) => ensure!(value.is_finite(), "invalid sample coverage"),
                Command::DepthFunc(value) => ensure!(
                    (0x0200..=0x0207).contains(value),
                    "invalid depth comparison"
                ),
                Command::ClearDepth(value) | Command::DepthClearValue(value) => {
                    ensure!(value.is_finite(), "nonfinite clear depth")
                }
                Command::ClearMask(_) | Command::ResetDrawingBuffer
                | Command::Flush | Command::Finish => {}
                Command::ReadPixelsRect { width, height, .. } => {
                    ensure!(
                        *width <= 4096 && *height <= 4096,
                        "readback dimensions exceed budget"
                    );
                    total += *width as usize * *height as usize * 4;
                }
                Command::GetParameter(_) => total += 264,
                Command::CurrentVertexAttrib(_) => total += 16,
                Command::VertexAttribValue { .. } => {},
                Command::GetAttribLocation { program, name }
                | Command::UniformIndex { program, name, .. }
                | Command::GetUniformLocation { program, name }
                | Command::GetUniform { program, name }
                | Command::UniformFloat { program, name, .. }
                | Command::UniformUint { program, name, .. }
                | Command::UniformInt { program, name, .. } => {
                    ensure!(
                        *program != 0
                            && name.len() <= 256
                            && name.is_ascii()
                            && !name.contains('\0'),
                        "invalid graphics name"
                    );
                    let shape = match command {
                        Command::UniformFloat {
                            components, value, ..
                        } => Some((*components, value.len())),
                        Command::UniformUint {
                            components, value, ..
                        } => Some((*components, value.len())),
                        Command::UniformInt {
                            components, value, ..
                        } => Some((*components, value.len())),
                        _ => None,
                    };
                    if let Some((components, length)) = shape {
                        ensure!(
                            (1..=4).contains(&components)
                                && length > 0
                                && length <= MAX_MATRIX_COMPONENTS
                                && length.is_multiple_of(components as usize),
                            "invalid uniform payload"
                        );
                    } else {
                        total += command.reply_bytes(0).unwrap();
                    }
                }
                Command::ProgramParameter { id, .. } | Command::ShaderParameter { id, .. } => {
                    ensure!(*id != 0, "invalid graphics handle");
                    total += 4;
                }
                Command::UniformProperty { program, .. } | Command::UniformBlockBinding { program, .. } => {
                    ensure!(*program != 0, "invalid program handle");
                    total += command.reply_bytes(0).unwrap_or(0);
                }
                Command::UniformBufferBase { .. } => {}
                Command::UniformBufferRange { id, offset, size, .. } => {
                    ensure!(*id != 0 && *offset <= i32::MAX as u32 && *size != 0 && *size <= i32::MAX as u32,
                        "invalid uniform buffer range");
                }
                Command::BindTransferBuffer { target, .. } => {
                    ensure!(*target != 0x8893 && buffer_transfer_target(*target), "invalid generic buffer binding");
                }
                Command::TransformFeedbackVaryings { program, names, .. } => {
                    ensure!(*program != 0 && names.len() <= 128 && names.iter().all(|n|
                        n.len() <= 256 && n.is_ascii() && !n.contains('\0')), "invalid feedback varying");
                }
                Command::CreateFeedback(id) | Command::DeleteFeedback(id) => {
                    ensure!(*id != 0, "invalid feedback handle");
                }
                Command::CopyTexture2D { destination, size: [w, h], .. } => {
                    texture_storage_bytes(*w, *h)?;
                    if let Some([x, y]) = destination {
                        ensure!(*x <= 4096 && *y <= 4096, "invalid texture copy offset");
                    }
                }
                Command::DrawBuffers(buffers) => ensure!(buffers.len() <= 16, "too many draw buffers"),
                Command::BindFeedback(_) | Command::BeginFeedback(_) | Command::EndFeedback
                | Command::FeedbackBuffer { .. } | Command::PauseFeedback | Command::ResumeFeedback
                | Command::IntegerPointer { .. } => {}
                Command::FeedbackVarying { program, .. } |
                Command::ActiveInfo { program, .. } => {
                    ensure!(*program != 0, "invalid graphics handle");
                    total += 268;
                }
                Command::ShaderPrecision { .. } => total += 12,
                Command::Resize { width, height } => {
                    ensure!(
                        self.commands.len() == 1
                            && (1..=4096).contains(width)
                            && (1..=4096).contains(height),
                        "invalid graphics resize"
                    );
                }
                Command::BlendFuncSeparate {
                    src_rgb,
                    dst_rgb,
                    src_alpha,
                    dst_alpha,
                } => {
                    validate_blend_factors(*src_rgb, *dst_rgb, *src_alpha, *dst_alpha)?;
                }
                Command::BlendEquationSeparate { rgb, alpha } => {
                    validate_blend_equations(*rgb, *alpha)?;
                }
                Command::BlendColor(value) => {
                    ensure!(value.iter().all(|v| v.is_finite()), "nonfinite blend color")
                }
                Command::ShaderInfoLog(id) | Command::ProgramInfoLog(id) => {
                    ensure!(*id != 0, "invalid graphics handle");
                    total += 4104;
                }
                Command::UseProgram(_) | Command::EnableVertexAttrib { .. }
                | Command::VertexAttribPointerTyped { .. }
                | Command::RenderbufferStorage { .. }
                | Command::FramebufferRenderbuffer { .. }
                | Command::Capability { .. } | Command::ClearStencil(_)
                | Command::StencilFunc { .. } | Command::StencilMask { .. } | Command::StencilOp { .. } => {}
                Command::BindAttribLocation { program, name, .. } => {
                    ensure!(
                        *program != 0
                            && name.len() <= 256
                            && name.is_ascii()
                            && !name.contains('\0'),
                        "invalid attribute name or program"
                    );
                }
                Command::BufferData { id, data } | Command::IndexBufferData { id, data }
                | Command::BufferSubData { id, data, .. } => {
                    ensure!(
                        *id != 0 && data.len() <= MAX_BUFFER_BYTES,
                        "invalid buffer upload"
                    );
                }
                Command::BufferDataTarget { id, target, data } => {
                    ensure!(
                        *id != 0 && matches!(target, 0x8f36 | 0x8f37 | 0x8c8e | 0x8a11)
                            && data.len() <= MAX_BUFFER_BYTES,
                        "invalid buffer target upload"
                    );
                }
                Command::CopyBufferSubData {
                    src, read_target, dst, write_target, read_offset, write_offset, length,
                } => {
                    ensure!(
                        *src != 0 && *dst != 0 && buffer_transfer_target(*read_target)
                            && buffer_transfer_target(*write_target)
                            && u64::from(*read_offset) + u64::from(*length) <= MAX_BUFFER_BYTES as u64
                            && u64::from(*write_offset) + u64::from(*length) <= MAX_BUFFER_BYTES as u64,
                        "invalid buffer copy"
                    );
                }
                Command::GetBufferSubData { id, target, offset, length } => {
                    ensure!(
                        *id != 0 && buffer_transfer_target(*target)
                            && u64::from(*offset) + u64::from(*length) <= MAX_BUFFER_BYTES as u64,
                        "invalid buffer readback"
                    );
                    total += *length as usize;
                }
                Command::VertexAttribPointer {
                    buffer,
                    size,
                    stride,
                    offset,
                    ..
                } => {
                    ensure!(
                        *buffer != 0
                            && (1..=4).contains(size)
                            && *stride <= 255
                            && stride.is_multiple_of(4)
                            && offset.is_multiple_of(4),
                        "invalid float attribute format"
                    );
                }
                Command::BindVertexArray(_) | Command::BindElementBuffer(_)
                | Command::VertexAttribDivisor { .. } => {}
                Command::DrawArraysInstanced { mode, first, count, instances } => {
                    ensure!(
                        *mode <= 6 && *first <= i32::MAX as u32 && *count <= i32::MAX as u32
                            && *instances <= i32::MAX as u32,
                        "invalid instanced draw"
                    );
                }
                Command::DrawElementsInstanced { buffer, mode, count, kind, offset, instances } => {
                    ensure!(
                        *buffer != 0 && *mode <= 6 && *count <= i32::MAX as u32
                            && *instances <= i32::MAX as u32
                            && match kind {
                                0x1401 => true,
                                0x1403 => offset.is_multiple_of(2),
                                0x1405 => offset.is_multiple_of(4),
                                _ => false,
                            },
                        "invalid indexed instanced draw"
                    );
                }
                Command::DrawArrays { mode, first, count } => {
                    ensure!(
                        *mode <= 6 && *first <= i32::MAX as u32 && *count <= i32::MAX as u32,
                        "invalid draw range or mode"
                    );
                }
                Command::DrawElements {
                    buffer,
                    mode,
                    count,
                    kind,
                    offset,
                } => {
                    ensure!(
                        *buffer != 0
                            && *mode <= 6
                            && *count <= i32::MAX as u32
                            && matches!(*kind, 0x1401 | 0x1403),
                        "invalid indexed draw"
                    );
                    ensure!(
                        *kind != 0x1403 || offset.is_multiple_of(2),
                        "unaligned index offset"
                    );
                }
                Command::BindTexture2D { .. } | Command::BindCubeMap { .. } | Command::GenerateMipmap(_) => {}
                Command::CubeAllocate { face, size, .. } => {
                    ensure!((0x8515..=0x851a).contains(face), "invalid cube face");
                    texture_storage_bytes(*size, *size)?;
                }
                Command::CubeImage { face, size, data, .. } => {
                    ensure!((0x8515..=0x851a).contains(face), "invalid cube face");
                    ensure!(data.len() == texture_upload_bytes(*size, *size)?, "cube image size mismatch");
                }
                Command::CubeSubImage { face, width, height, data, .. } => {
                    ensure!((0x8515..=0x851a).contains(face), "invalid cube face");
                    ensure!(data.len() == texture_upload_bytes(*width, *height)?, "cube patch size mismatch");
                }
                Command::TextureAllocate2D { width, height, .. } => {
                    texture_storage_bytes(*width, *height)?;
                }
                Command::TexStorage2D {
                    target,
                    levels,
                    internalformat,
                    width,
                    height,
                    ..
                } => {
                    tex_storage_2d_bytes(*target, *levels, *internalformat, *width, *height)?;
                }
                Command::BindFramebufferTarget { target, .. } => ensure!(
                    matches!(*target, 0x8d40 | 0x8ca8 | 0x8ca9),
                    "invalid framebuffer target"
                ),
                Command::BlitFramebuffer { mask, filter, .. } => ensure!(
                    (*mask & !(0x4000 | 0x0100 | 0x0400)) == 0
                        && matches!(*filter, 0x2600 | 0x2601),
                    "invalid blitFramebuffer arguments"
                ),
                Command::BindTextureTarget { target, .. } => ensure!(
                    matches!(*target, 0x806f | 0x8c1a),
                    "invalid 3D/array texture target"
                ),
                Command::TextureParameterTarget { target, pname, .. } => ensure!(
                    matches!(*target, 0x0de1 | 0x8513 | 0x806f | 0x8c1a)
                        && matches!(
                            *pname,
                            0x2800..=0x2803 | 0x8072 | 0x813a..=0x813d | 0x884c | 0x884d
                        ),
                    "invalid texture parameter target or pname"
                ),
                Command::TexImage3D {
                    target,
                    level,
                    internalformat,
                    width,
                    height,
                    depth,
                    format,
                    kind,
                    data,
                    ..
                } => {
                    ensure!(
                        matches!(*target, 0x806f | 0x8c1a) && *level <= 12,
                        "invalid texImage3D target or level"
                    );
                    tex_image_3d_storage_bytes(*internalformat, *width, *height, *depth)?;
                    if let Some(bytes) = data {
                        ensure!(
                            bytes.len()
                                == pixel_transfer_bytes(*width, *height, *depth, *format, *kind)?,
                            "texImage3D byte count mismatch"
                        );
                    }
                }
                Command::TexSubImage3D {
                    target,
                    level,
                    width,
                    height,
                    depth,
                    format,
                    kind,
                    data,
                    ..
                } => {
                    ensure!(
                        matches!(*target, 0x806f | 0x8c1a) && *level <= 12,
                        "invalid texSubImage3D target or level"
                    );
                    ensure!(
                        data.len()
                            == pixel_transfer_bytes(*width, *height, *depth, *format, *kind)?,
                        "texSubImage3D byte count mismatch"
                    );
                }
                Command::VertexAttribI4i { .. } | Command::VertexAttribI4ui { .. } => {}
                Command::CreateQuery(id) | Command::DeleteQuery(id) => {
                    ensure!(*id != 0, "invalid query handle");
                }
                Command::BeginQuery { target, id } => ensure!(
                    *id != 0 && matches!(*target, 0x8c2f | 0x8d6a | 0x8c88),
                    "invalid beginQuery"
                ),
                Command::EndQuery(target) => ensure!(
                    matches!(*target, 0x8c2f | 0x8d6a | 0x8c88),
                    "invalid endQuery target"
                ),
                Command::GetQueryParameter { id, pname } => {
                    ensure!(
                        *id != 0 && matches!(*pname, 0x8866 | 0x8867),
                        "invalid query parameter"
                    );
                    total += 4;
                }
                Command::TexImage2DTyped {
                    target,
                    level,
                    internalformat,
                    width,
                    height,
                    format,
                    kind,
                    data,
                    ..
                } => {
                    ensure!(
                        matches!(*target, 0x0de1 | 0x8515..=0x851a) && *level <= 12,
                        "invalid texImage2D target or level"
                    );
                    tex_image_3d_storage_bytes(*internalformat, *width, *height, 1)?;
                    if let Some(bytes) = data {
                        ensure!(
                            bytes.len() == pixel_transfer_bytes(*width, *height, 1, *format, *kind)?,
                            "texImage2D byte count mismatch"
                        );
                    }
                }
                Command::TexSubImage2DTyped {
                    target,
                    level,
                    width,
                    height,
                    format,
                    kind,
                    data,
                    ..
                } => {
                    ensure!(
                        matches!(*target, 0x0de1 | 0x8515..=0x851a) && *level <= 12,
                        "invalid texSubImage2D target or level"
                    );
                    ensure!(
                        data.len() == pixel_transfer_bytes(*width, *height, 1, *format, *kind)?,
                        "texSubImage2D byte count mismatch"
                    );
                }
                Command::ReadBuffer(mode) => ensure!(
                    *mode == 0 || *mode == 0x0405 || (0x8ce0..=0x8cef).contains(mode),
                    "invalid readBuffer mode"
                ),
                Command::FramebufferTexture2DAttachment {
                    target,
                    attachment,
                    textarget,
                    level,
                    ..
                } => ensure!(
                    matches!(*target, 0x8d40 | 0x8ca8 | 0x8ca9)
                        && ((0x8ce0..=0x8cef).contains(attachment)
                            || matches!(*attachment, 0x8d00 | 0x8d20 | 0x821a))
                        && matches!(*textarget, 0x0de1 | 0x8515..=0x851a)
                        && *level <= 12,
                    "invalid framebufferTexture2D attachment"
                ),
                Command::TextureSubImage2D {
                    width,
                    height,
                    data,
                    ..
                }
                | Command::TextureImage2D {
                    width,
                    height,
                    data,
                    ..
                } => {
                    ensure!(
                        data.len() == texture_upload_bytes(*width, *height)?,
                        "texture byte count mismatch"
                    );
                }
                Command::TextureParameter { pname, .. } | Command::CubeParameter { pname, .. } => {
                    ensure!(
                        matches!(*pname, 0x2800..=0x2803),
                        "unsupported texture parameter"
                    );
                }
                Command::Uniform1i { program, name, .. }
                | Command::Uniform4f { program, name, .. }
                | Command::UniformMatrixWebGL2 { program, name, .. }
                | Command::UniformMatrix { program, name, .. } => {
                    ensure!(
                        *program != 0
                            && name.len() <= 256
                            && name.is_ascii()
                            && !name.contains('\0'),
                        "invalid uniform name or program"
                    );
                    if let Command::UniformMatrix {
                        dimension,
                        transpose,
                        value,
                        ..
                    } = command
                    {
                        matrix_count(*dimension, *transpose, value.len())?;
                    } else if let Command::UniformMatrixWebGL2 { columns, rows, value, .. } = command {
                        matrix_count_2(*columns, *rows, value.len())?;
                    }
                }
                Command::Viewport { width, height, .. }
                | Command::Scissor { width, height, .. } => {
                    ensure!(
                        *width <= i32::MAX as u32 && *height <= i32::MAX as u32,
                        "invalid viewport dimensions"
                    );
                }
            }
        }
        ensure!(
            total <= MAX_READBACK_BYTES,
            "graphics readback budget exceeded"
        );
        Ok(total)
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.readback_bytes()?;
        let mut bytes = b"OGL1".to_vec();
        bytes.extend(self.width.to_le_bytes());
        bytes.extend(self.height.to_le_bytes());
        bytes.extend((self.commands.len() as u16).to_le_bytes());
        for command in &self.commands {
            match command {
                Command::Clear(color) => {
                    bytes.push(1);
                    for value in color {
                        bytes.extend(value.to_le_bytes());
                    }
                }
                Command::ReadPixels => bytes.push(2),
                Command::CreateShader { id, kind } => {
                    bytes.push(3);
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(kind.to_le_bytes());
                }
                Command::ShaderSource { id, source } => {
                    bytes.push(4);
                    bytes.extend(id.to_le_bytes());
                    bytes.extend((source.len() as u32).to_le_bytes());
                    bytes.extend(source.as_bytes());
                }
                Command::CompileShader(id) => {
                    bytes.push(5);
                    bytes.extend(id.to_le_bytes());
                }
                Command::ShaderStatus(id) => {
                    bytes.push(6);
                    bytes.extend(id.to_le_bytes());
                }
                Command::DeleteShader(id) => {
                    bytes.push(7);
                    bytes.extend(id.to_le_bytes());
                }
                Command::ShaderInfoLog(id) => {
                    bytes.push(8);
                    bytes.extend(id.to_le_bytes());
                }
                Command::ClientWaitSync { id, flags } => {
                    bytes.push(111);
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(flags.to_le_bytes());
                }
                Command::GetSyncParameter { id, pname } => {
                    bytes.push(113);
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                }
                Command::FenceSync(id)
                | Command::DeleteSync(id)
                | Command::WaitSync(id)
                | Command::CreateProgram(id)
                | Command::ValidateProgram(id)
                | Command::LinkProgram(id)
                | Command::ProgramStatus(id)
                | Command::ProgramInfoLog(id)
                | Command::DeleteProgram(id)
                | Command::UseProgram(id)
                | Command::CreateVertexArray(id)
                | Command::BindVertexArray(id)
                | Command::BindElementBuffer(id)
                | Command::DeleteVertexArray(id)
                | Command::CreateBuffer(id)
                | Command::DeleteBuffer(id) => {
                    bytes.push(match command {
                        Command::FenceSync(_) => 109,
                        Command::DeleteSync(_) => 110,
                        Command::WaitSync(_) => 112,
                        Command::CreateProgram(_) => 9,
                        Command::ValidateProgram(_) => 133,
                        Command::LinkProgram(_) => 12,
                        Command::ProgramStatus(_) => 13,
                        Command::ProgramInfoLog(_) => 14,
                        Command::DeleteProgram(_) => 15,
                        Command::UseProgram(_) => 16,
                        Command::CreateVertexArray(_) => 104,
                        Command::BindVertexArray(_) => 105,
                        Command::BindElementBuffer(_) => 108,
                        Command::DeleteVertexArray(_) => 106,
                        Command::CreateBuffer(_) => 18,
                        _ => 20,
                    });
                    bytes.extend(id.to_le_bytes());
                }
                Command::AttachShader { program, shader }
                | Command::DetachShader { program, shader } => {
                    bytes.push(if matches!(command, Command::AttachShader { .. }) {
                        10
                    } else {
                        11
                    });
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(shader.to_le_bytes());
                }
                Command::BindAttribLocation {
                    program,
                    index,
                    name,
                } => {
                    bytes.push(17);
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(index.to_le_bytes());
                    bytes.extend((name.len() as u32).to_le_bytes());
                    bytes.extend(name.as_bytes());
                }
                Command::BufferData { id, data } | Command::IndexBufferData { id, data } => {
                    bytes.push(if matches!(command, Command::BufferData { .. }) {
                        19
                    } else {
                        31
                    });
                    bytes.extend(id.to_le_bytes());
                    bytes.extend((data.len() as u32).to_le_bytes());
                    bytes.extend(data);
                }
                Command::VertexAttribPointer {
                    index,
                    buffer,
                    size,
                    stride,
                    offset,
                } => {
                    bytes.push(21);
                    for word in [index, buffer, size, stride, offset] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::VertexAttribPointerTyped { index, buffer, size, kind, normalized, stride, offset } => {
                    bytes.push(83);
                    for word in [*index, *buffer, *size, *kind, u32::from(*normalized), *stride, *offset] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::EnableVertexAttrib { index, enabled } => {
                    bytes.push(22);
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(u32::from(*enabled).to_le_bytes());
                }
                Command::VertexAttribDivisor { index, divisor } => {
                    bytes.push(92);
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(divisor.to_le_bytes());
                }
                Command::DrawArraysInstanced { mode, first, count, instances } => {
                    bytes.push(93);
                    for word in [mode, first, count, instances] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::DrawElementsInstanced { buffer, mode, count, kind, offset, instances } => {
                    bytes.push(99);
                    for word in [buffer, mode, count, kind, offset, instances] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::DrawArrays { mode, first, count } => {
                    bytes.push(23);
                    for word in [mode, first, count] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::DrawElements {
                    buffer,
                    mode,
                    count,
                    kind,
                    offset,
                } => {
                    bytes.push(32);
                    for word in [buffer, mode, count, kind, offset] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::CreateTexture(id) | Command::DeleteTexture(id) => {
                    bytes.push(if matches!(command, Command::CreateTexture(_)) {
                        24
                    } else {
                        28
                    });
                    bytes.extend(id.to_le_bytes());
                }
                Command::BindCubeMap { unit, id } => {
                    bytes.push(94);
                    bytes.extend(unit.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::CubeParameter { unit, pname, value } => {
                    bytes.push(95);
                    for word in [unit, pname, value] { bytes.extend(word.to_le_bytes()); }
                }
                Command::CubeAllocate { unit, face, size } => {
                    bytes.push(96);
                    for word in [unit, face, size] { bytes.extend(word.to_le_bytes()); }
                }
                Command::CubeImage { unit, face, size, data } => {
                    bytes.push(97);
                    for word in [unit, face, size] { bytes.extend(word.to_le_bytes()); }
                    bytes.extend(data);
                }
                Command::CubeSubImage { unit, face, x, y, width, height, data } => {
                    bytes.push(98);
                    for word in [unit, face] { bytes.extend(word.to_le_bytes()); }
                    bytes.extend(x.to_le_bytes());
                    bytes.extend(y.to_le_bytes());
                    for word in [width, height] { bytes.extend(word.to_le_bytes()); }
                    bytes.extend(data);
                }
                Command::BindTexture2D { unit, id } => {
                    bytes.push(25);
                    bytes.extend(unit.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::TextureSubImage2D {
                    unit,
                    width,
                    height,
                    data,
                    ..
                }
                | Command::TextureImage2D {
                    unit,
                    width,
                    height,
                    data,
                } => {
                    if let Command::TextureSubImage2D { x, y, .. } = command {
                        bytes.push(60);
                        bytes.extend(unit.to_le_bytes());
                        bytes.extend(x.to_le_bytes());
                        bytes.extend(y.to_le_bytes());
                    } else {
                        bytes.push(26);
                        bytes.extend(unit.to_le_bytes());
                    }
                    for word in [width, height] {
                        bytes.extend(word.to_le_bytes());
                    }
                    bytes.extend((data.len() as u32).to_le_bytes());
                    bytes.extend(data);
                }
                Command::GenerateMipmap(unit) => {
                    bytes.push(75);
                    bytes.extend(unit.to_le_bytes());
                }
                Command::TextureAllocate2D {
                    unit,
                    width,
                    height,
                } => {
                    bytes.push(76);
                    for word in [unit, width, height] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::TextureParameter { unit, pname, value } => {
                    bytes.push(27);
                    for word in [unit, pname, value] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::Uniform1i { program, name, .. }
                | Command::Uniform4f { program, name, .. }
                | Command::UniformMatrixWebGL2 { program, name, .. }
                | Command::UniformMatrix { program, name, .. } => {
                    bytes.push(match command {
                        Command::Uniform1i { .. } => 29,
                        Command::Uniform4f { .. } => 30,
                        Command::UniformMatrixWebGL2 { .. } => 103,
                        _ => 34,
                    });
                    bytes.extend(program.to_le_bytes());
                    bytes.extend((name.len() as u32).to_le_bytes());
                    bytes.extend(name.as_bytes());
                    match command {
                        Command::Uniform1i { value, .. } => bytes.extend(value.to_le_bytes()),
                        Command::Uniform4f { value, .. } => {
                            for component in value {
                                bytes.extend(component.to_le_bytes());
                            }
                        }
                        Command::UniformMatrix { dimension, transpose, value, .. }
                        | Command::UniformMatrixWebGL2 { columns: dimension, transpose, value, .. } => {
                            bytes.extend(dimension.to_le_bytes());
                            if let Command::UniformMatrixWebGL2 { rows, .. } = command {
                                bytes.extend(rows.to_le_bytes());
                            }
                            bytes.extend(u32::from(*transpose).to_le_bytes());
                            bytes.extend((value.len() as u32).to_le_bytes());
                            for component in value {
                                bytes.extend(component.to_le_bytes());
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                Command::Viewport {
                    x,
                    y,
                    width,
                    height,
                } => {
                    bytes.push(33);
                    bytes.extend(x.to_le_bytes());
                    bytes.extend(y.to_le_bytes());
                    bytes.extend(width.to_le_bytes());
                    bytes.extend(height.to_le_bytes());
                }
                Command::CreateFramebuffer(id)
                | Command::BindFramebuffer(id)
                | Command::FramebufferTexture2D(id)
                | Command::DeleteFramebuffer(id) => {
                    bytes.push(match command {
                        Command::CreateFramebuffer(_) => 35,
                        Command::BindFramebuffer(_) => 36,
                        Command::FramebufferTexture2D(_) => 37,
                        _ => 39,
                    });
                    bytes.extend(id.to_le_bytes());
                }
                Command::BufferSubData { id, target, offset, data } => {
                    bytes.push(81);
                    for word in [*id, *target, *offset, data.len() as u32] {
                        bytes.extend(word.to_le_bytes());
                    }
                    bytes.extend(data);
                }
                Command::GetBufferSubData { id, target, offset, length } => {
                    bytes.push(107);
                    for word in [id, target, offset, length] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::BufferDataTarget { id, target, data } => {
                    bytes.push(115);
                    for word in [*id, *target, data.len() as u32] {
                        bytes.extend(word.to_le_bytes());
                    }
                    bytes.extend(data);
                }
                Command::CopyBufferSubData {
                    src, read_target, dst, write_target, read_offset, write_offset, length,
                } => {
                    bytes.push(114);
                    for word in [src, read_target, dst, write_target, read_offset, write_offset, length] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::RenderbufferStorage { id, format, width, height } => {
                    bytes.push(84);
                    for word in [id, format, width, height] { bytes.extend(word.to_le_bytes()); }
                }
                Command::FramebufferRenderbuffer { attachment, id } => {
                    bytes.push(85);
                    bytes.extend(attachment.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::TransformFeedbackVaryings { program, mode, names } => {
                    bytes.push(116);
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(mode.to_le_bytes());
                    bytes.extend((names.len() as u32).to_le_bytes());
                    for name in names {
                        bytes.extend((name.len() as u32).to_le_bytes());
                        bytes.extend(name.as_bytes());
                    }
                }
                Command::CreateFeedback(id) | Command::BindFeedback(id)
                | Command::DeleteFeedback(id) | Command::BeginFeedback(id) => {
                    bytes.push(match command {
                        Command::CreateFeedback(_) => 117,
                        Command::BindFeedback(_) => 118,
                        Command::DeleteFeedback(_) => 119,
                        _ => 121,
                    });
                    bytes.extend(id.to_le_bytes());
                }
                Command::FeedbackBuffer { index, id } => {
                    bytes.push(120);
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::EndFeedback => bytes.push(122),
                Command::PauseFeedback => bytes.push(123),
                Command::ResumeFeedback => bytes.push(124),
                Command::IntegerPointer { index, buffer, size, kind, stride, offset } => {
                    bytes.push(125);
                    for word in [index, buffer, size, kind, stride, offset] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::CopyTexture2D { unit, source, destination, size } => {
                    bytes.push(134);
                    bytes.extend(unit.to_le_bytes());
                    for word in source { bytes.extend(word.to_le_bytes()); }
                    bytes.extend(u32::from(destination.is_some()).to_le_bytes());
                    if let Some(offset) = destination {
                        for word in offset { bytes.extend(word.to_le_bytes()); }
                    }
                    for word in size { bytes.extend(word.to_le_bytes()); }
                }
                Command::DrawBuffers(buffers) => {
                    bytes.push(126);
                    bytes.extend((buffers.len() as u32).to_le_bytes());
                    for buffer in buffers { bytes.extend(buffer.to_le_bytes()); }
                }
                Command::UniformProperty { program, index, pname, block } => {
                    bytes.push(if *block { 138 } else { 137 });
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                }
                Command::UniformBlockBinding { program, index, binding } => {
                    bytes.push(139);
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(binding.to_le_bytes());
                }
                Command::UniformBufferRange { index, id, offset, size } => {
                    bytes.push(141);
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(offset.to_le_bytes());
                    bytes.extend(size.to_le_bytes());
                }
                Command::BindTransferBuffer { target, id } => {
                    bytes.push(142);
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::UniformBufferBase { index, id } => {
                    bytes.push(140);
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::FeedbackVarying { program, index } => {
                    bytes.push(127);
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(index.to_le_bytes());
                }
                Command::Capability { capability, enabled } => {
                    bytes.push(86); bytes.extend(capability.to_le_bytes()); bytes.extend(u32::from(*enabled).to_le_bytes());
                }
                Command::ClearStencil(value) => { bytes.push(87); bytes.extend(value.to_le_bytes()); }
                Command::StencilFunc { face, function, reference, mask } => {
                    bytes.push(88);
                    for word in [*face, *function, *reference as u32, *mask] { bytes.extend(word.to_le_bytes()); }
                }
                Command::StencilMask { face, mask } => {
                    bytes.push(89); bytes.extend(face.to_le_bytes()); bytes.extend(mask.to_le_bytes());
                }
                Command::StencilOp { face, fail, depth_fail, depth_pass } => {
                    bytes.push(90);
                    for word in [face, fail, depth_fail, depth_pass] { bytes.extend(word.to_le_bytes()); }
                }
                Command::RenderbufferParameter { id, pname } => {
                    bytes.push(82);
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                }
                Command::FramebufferStatus => bytes.push(38),
                Command::FramebufferAttachmentParameter { attachment, pname } => {
                    bytes.push(80);
                    bytes.extend(attachment.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                }
                Command::CreateDepthBuffer(id)
                | Command::FramebufferDepthBuffer(id)
                | Command::DeleteDepthBuffer(id)
                | Command::DepthFunc(id) => {
                    bytes.push(match command {
                        Command::CreateDepthBuffer(_) => 40,
                        Command::FramebufferDepthBuffer(_) => 42,
                        Command::DeleteDepthBuffer(_) => 43,
                        _ => 45,
                    });
                    bytes.extend(id.to_le_bytes());
                }
                Command::DepthBufferStorage { id, width, height } => {
                    bytes.push(41);
                    for word in [id, width, height] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::DepthTest(value) | Command::DepthMask(value) => {
                    bytes.push(if matches!(command, Command::DepthTest(_)) {
                        44
                    } else {
                        46
                    });
                    bytes.extend(u32::from(*value).to_le_bytes());
                }
                Command::ClearDepth(value) => {
                    bytes.push(47);
                    bytes.extend(value.to_le_bytes());
                }
                Command::Blend(value) => {
                    bytes.push(48);
                    bytes.extend(u32::from(*value).to_le_bytes());
                }
                Command::BlendFuncSeparate {
                    src_rgb,
                    dst_rgb,
                    src_alpha,
                    dst_alpha,
                } => {
                    bytes.push(49);
                    for word in [src_rgb, dst_rgb, src_alpha, dst_alpha] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::BlendEquationSeparate { rgb, alpha } => {
                    bytes.push(50);
                    bytes.extend(rgb.to_le_bytes());
                    bytes.extend(alpha.to_le_bytes());
                }
                Command::DepthRange(a, b) | Command::PolygonOffset(a, b) => {
                    bytes.push(if matches!(command, Command::DepthRange(..)) { 128 } else { 131 });
                    bytes.extend(a.to_le_bytes());
                    bytes.extend(b.to_le_bytes());
                }
                Command::Hint(target, mode) => {
                    bytes.push(129);
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(mode.to_le_bytes());
                }
                Command::LineWidth(width) => {
                    bytes.push(130);
                    bytes.extend(width.to_le_bytes());
                }
                Command::SampleCoverage(value, invert) => {
                    bytes.push(132);
                    bytes.extend(value.to_le_bytes());
                    bytes.extend(u32::from(*invert).to_le_bytes());
                }
                Command::BlendColor(value) => {
                    bytes.push(51);
                    for component in value {
                        bytes.extend(component.to_le_bytes());
                    }
                }
                Command::ScissorTest(value) | Command::Cull(value) => {
                    bytes.push(if matches!(command, Command::ScissorTest(_)) {
                        52
                    } else {
                        55
                    });
                    bytes.extend(u32::from(*value).to_le_bytes());
                }
                Command::Scissor {
                    x,
                    y,
                    width,
                    height,
                } => {
                    bytes.push(53);
                    bytes.extend(x.to_le_bytes());
                    bytes.extend(y.to_le_bytes());
                    bytes.extend(width.to_le_bytes());
                    bytes.extend(height.to_le_bytes());
                }
                Command::ColorMask(mask) => {
                    bytes.push(54);
                    for channel in mask {
                        bytes.extend(u32::from(*channel).to_le_bytes());
                    }
                }
                Command::CullFace(value) | Command::FrontFace(value) => {
                    bytes.push(if matches!(command, Command::CullFace(_)) {
                        56
                    } else {
                        57
                    });
                    bytes.extend(value.to_le_bytes());
                }
                Command::GetError => bytes.push(58),
                Command::Flush => bytes.push(100),
                Command::Finish => bytes.push(101),
                Command::ReadDrawingBuffer => bytes.push(59),
                Command::GetParameter(pname) => {
                    bytes.push(61);
                    bytes.extend(pname.to_le_bytes());
                }
                Command::GetAttribLocation { program, name }
                | Command::UniformIndex { program, name, .. }
                | Command::GetUniformLocation { program, name }
                | Command::GetUniform { program, name }
                | Command::UniformFloat { program, name, .. }
                | Command::UniformUint { program, name, .. }
                | Command::UniformInt { program, name, .. } => {
                    bytes.push(match command {
                        Command::GetAttribLocation { .. } => 62,
                        Command::UniformIndex { block: false, .. } => 135,
                        Command::UniformIndex { block: true, .. } => 136,
                        Command::GetUniformLocation { .. } => 63,
                        Command::GetUniform { .. } => 91,
                        Command::UniformInt { .. } => 77,
                        Command::UniformUint { .. } => 102,
                        _ => 68,
                    });
                    bytes.extend(program.to_le_bytes());
                    bytes.extend((name.len() as u32).to_le_bytes());
                    bytes.extend(name.as_bytes());
                    match command {
                        Command::UniformFloat {
                            components, value, ..
                        } => {
                            bytes.extend(components.to_le_bytes());
                            bytes.extend((value.len() as u32).to_le_bytes());
                            for v in value {
                                bytes.extend(v.to_le_bytes());
                            }
                        }
                        Command::UniformUint { components, value, .. } => {
                            bytes.extend(components.to_le_bytes());
                            bytes.extend((value.len() as u32).to_le_bytes());
                            for v in value {
                                bytes.extend(v.to_le_bytes());
                            }
                        }
                        Command::UniformInt {
                            components, value, ..
                        } => {
                            bytes.extend(components.to_le_bytes());
                            bytes.extend((value.len() as u32).to_le_bytes());
                            for v in value {
                                bytes.extend(v.to_le_bytes());
                            }
                        }
                        _ => {}
                    }
                }
                Command::ProgramParameter { id, pname }
                | Command::ShaderParameter { id, pname } => {
                    bytes.push(if matches!(command, Command::ProgramParameter { .. }) {
                        64
                    } else {
                        65
                    });
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                }
                Command::ActiveInfo {
                    program,
                    index,
                    uniform,
                } => {
                    bytes.push(66);
                    bytes.extend(program.to_le_bytes());
                    bytes.extend(index.to_le_bytes());
                    bytes.extend(u32::from(*uniform).to_le_bytes());
                }
                Command::ShaderPrecision { shader, precision } => {
                    bytes.push(67);
                    bytes.extend(shader.to_le_bytes());
                    bytes.extend(precision.to_le_bytes());
                }
                Command::ClearColor(color) => {
                    bytes.push(69);
                    for value in color {
                        bytes.extend(value.to_le_bytes());
                    }
                }
                Command::ClearMask(mask) => {
                    bytes.push(70);
                    bytes.extend(mask.to_le_bytes());
                }
                Command::DepthClearValue(value) => {
                    bytes.push(71);
                    bytes.extend(value.to_le_bytes());
                }
                Command::Resize { width, height } => {
                    bytes.push(72);
                    bytes.extend(width.to_le_bytes());
                    bytes.extend(height.to_le_bytes());
                }
                Command::VertexAttribValue { index, value } => {
                    bytes.push(78);
                    bytes.extend(index.to_le_bytes());
                    for component in value {
                        bytes.extend(component.to_le_bytes());
                    }
                }
                Command::CurrentVertexAttrib(index) => {
                    bytes.push(79);
                    bytes.extend(index.to_le_bytes());
                }
                Command::ResetDrawingBuffer => bytes.push(73),
                Command::ReadPixelsRect {
                    x,
                    y,
                    width,
                    height,
                } => {
                    bytes.push(74);
                    bytes.extend(x.to_le_bytes());
                    bytes.extend(y.to_le_bytes());
                    bytes.extend(width.to_le_bytes());
                    bytes.extend(height.to_le_bytes());
                }
                Command::TexStorage2D {
                    unit,
                    target,
                    levels,
                    internalformat,
                    width,
                    height,
                } => {
                    bytes.push(143);
                    for word in [unit, target, levels, internalformat, width, height] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::BindFramebufferTarget { target, id } => {
                    bytes.push(144);
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::BlitFramebuffer {
                    src,
                    dst,
                    mask,
                    filter,
                } => {
                    bytes.push(145);
                    for coord in src.iter().chain(dst.iter()) {
                        bytes.extend(coord.to_le_bytes());
                    }
                    bytes.extend(mask.to_le_bytes());
                    bytes.extend(filter.to_le_bytes());
                }
                Command::BindTextureTarget { unit, target, id } => {
                    bytes.push(146);
                    for word in [unit, target, id] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
                Command::TextureParameterTarget {
                    unit,
                    target,
                    pname,
                    value,
                } => {
                    bytes.push(147);
                    bytes.extend(unit.to_le_bytes());
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                    bytes.extend(value.to_le_bytes());
                }
                Command::TexImage3D {
                    unit,
                    target,
                    level,
                    internalformat,
                    width,
                    height,
                    depth,
                    format,
                    kind,
                    data,
                } => {
                    bytes.push(148);
                    for word in [
                        unit,
                        target,
                        level,
                        internalformat,
                        width,
                        height,
                        depth,
                        format,
                        kind,
                    ] {
                        bytes.extend(word.to_le_bytes());
                    }
                    if let Some(payload) = data {
                        bytes.extend(1u32.to_le_bytes());
                        bytes.extend((payload.len() as u32).to_le_bytes());
                        bytes.extend(payload);
                    } else {
                        bytes.extend(0u32.to_le_bytes());
                    }
                }
                Command::TexSubImage3D {
                    unit,
                    target,
                    level,
                    x,
                    y,
                    z,
                    width,
                    height,
                    depth,
                    format,
                    kind,
                    data,
                } => {
                    bytes.push(149);
                    bytes.extend(unit.to_le_bytes());
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(level.to_le_bytes());
                    bytes.extend(x.to_le_bytes());
                    bytes.extend(y.to_le_bytes());
                    bytes.extend(z.to_le_bytes());
                    for word in [width, height, depth, format, kind] {
                        bytes.extend(word.to_le_bytes());
                    }
                    bytes.extend((data.len() as u32).to_le_bytes());
                    bytes.extend(data);
                }
                Command::VertexAttribI4i { index, value } => {
                    bytes.push(150);
                    bytes.extend(index.to_le_bytes());
                    for component in value {
                        bytes.extend(component.to_le_bytes());
                    }
                }
                Command::VertexAttribI4ui { index, value } => {
                    bytes.push(151);
                    bytes.extend(index.to_le_bytes());
                    for component in value {
                        bytes.extend(component.to_le_bytes());
                    }
                }
                Command::CreateQuery(id) => {
                    bytes.push(152);
                    bytes.extend(id.to_le_bytes());
                }
                Command::DeleteQuery(id) => {
                    bytes.push(153);
                    bytes.extend(id.to_le_bytes());
                }
                Command::BeginQuery { target, id } => {
                    bytes.push(154);
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(id.to_le_bytes());
                }
                Command::EndQuery(target) => {
                    bytes.push(155);
                    bytes.extend(target.to_le_bytes());
                }
                Command::GetQueryParameter { id, pname } => {
                    bytes.push(156);
                    bytes.extend(id.to_le_bytes());
                    bytes.extend(pname.to_le_bytes());
                }
                Command::TexImage2DTyped {
                    unit,
                    target,
                    level,
                    internalformat,
                    width,
                    height,
                    format,
                    kind,
                    data,
                } => {
                    bytes.push(157);
                    for word in [
                        unit,
                        target,
                        level,
                        internalformat,
                        width,
                        height,
                        format,
                        kind,
                    ] {
                        bytes.extend(word.to_le_bytes());
                    }
                    if let Some(payload) = data {
                        bytes.extend(1u32.to_le_bytes());
                        bytes.extend((payload.len() as u32).to_le_bytes());
                        bytes.extend(payload);
                    } else {
                        bytes.extend(0u32.to_le_bytes());
                    }
                }
                Command::TexSubImage2DTyped {
                    unit,
                    target,
                    level,
                    x,
                    y,
                    width,
                    height,
                    format,
                    kind,
                    data,
                } => {
                    bytes.push(158);
                    bytes.extend(unit.to_le_bytes());
                    bytes.extend(target.to_le_bytes());
                    bytes.extend(level.to_le_bytes());
                    bytes.extend(x.to_le_bytes());
                    bytes.extend(y.to_le_bytes());
                    for word in [width, height, format, kind] {
                        bytes.extend(word.to_le_bytes());
                    }
                    bytes.extend((data.len() as u32).to_le_bytes());
                    bytes.extend(data);
                }
                Command::ReadBuffer(mode) => {
                    bytes.push(159);
                    bytes.extend(mode.to_le_bytes());
                }
                Command::FramebufferTexture2DAttachment {
                    target,
                    attachment,
                    textarget,
                    texture,
                    level,
                } => {
                    bytes.push(160);
                    for word in [target, attachment, textarget, texture, level] {
                        bytes.extend(word.to_le_bytes());
                    }
                }
            }
            ensure!(
                bytes.len() <= MAX_REQUEST_BYTES,
                "graphics request too large"
            );
        }
        Ok(bytes)
    }
}

pub fn validate_blend_factors(
    src_rgb: u32,
    dst_rgb: u32,
    src_alpha: u32,
    dst_alpha: u32,
) -> Result<()> {
    for (factor, source) in [
        (src_rgb, true),
        (dst_rgb, false),
        (src_alpha, true),
        (dst_alpha, false),
    ] {
        ensure!(
            matches!(factor, 0 | 1 | 0x0300..=0x0307 | 0x8001..=0x8004)
                || (source && factor == 0x0308),
            "invalid blend factor"
        );
    }
    // WebGL forbids mixing constant color and constant alpha in the RGB factors.
    ensure!(
        !((matches!(src_rgb, 0x8001 | 0x8002) && matches!(dst_rgb, 0x8003 | 0x8004))
            || (matches!(dst_rgb, 0x8001 | 0x8002) && matches!(src_rgb, 0x8003 | 0x8004))),
        "incompatible constant blend factors"
    );
    Ok(())
}

pub fn validate_blend_equations(rgb: u32, alpha: u32) -> Result<()> {
    ensure!(
        [rgb, alpha]
            .iter()
            .all(|v| matches!(v, 0x8006 | 0x800a | 0x800b)),
        "invalid blend equation"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_and_finish_only_return_command_status() {
        let batch = Batch {
            width: 4096,
            height: 4096,
            commands: vec![Command::Flush, Command::Finish],
        };
        let mut wire = batch.encode().unwrap();
        assert_eq!(&wire[14..], &[100, 101]);
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 0);
        for command in &batch.commands {
            assert_eq!(command.reply_bytes(batch.pixel_bytes().unwrap()), None);
        }
        wire.push(0);
        assert!(Batch::decode(&wire).is_err());
    }

    #[test]
    fn stencil_commands_are_fixed_size_and_keep_native_validation() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }.encode().unwrap();
        for (opcode, words) in [(86, vec![0x0b90u32, 1]), (87, vec![u32::MAX]),
            (88, vec![0x0408, 0x0207, u32::MAX, u32::MAX]),
            (89, vec![0x0404, 0x12345678]), (90, vec![0x0405, 0x1e00, 0x1e01, 0x8507])] {
            let mut wire = header[..14].to_vec(); wire.push(opcode);
            for word in words { wire.extend(word.to_le_bytes()); }
            let batch = Batch::decode(&wire).expect("stencil commands must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), 0);
            for length in 0..wire.len() { assert!(Batch::decode(&wire[..length]).is_err()); }
            wire.push(0); assert!(Batch::decode(&wire).is_err());
        }
    }

    #[test]
    fn color_renderbuffer_wire_is_fixed_size_and_preserves_recoverable_errors() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }.encode().unwrap();
        for (opcode, words) in [(84, vec![41u32, 0x8056, 2, 2]),
            (84, vec![0, u32::MAX, 0, 0]), (85, vec![0x8ce0, 41]), (85, vec![0, 0])] {
            let mut wire = header[..14].to_vec();
            wire.push(opcode);
            for word in words { wire.extend(word.to_le_bytes()); }
            let batch = Batch::decode(&wire).expect("color renderbuffer commands must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), 0);
            for length in 0..wire.len() { assert!(Batch::decode(&wire[..length]).is_err()); }
            wire.push(0);
            assert!(Batch::decode(&wire).is_err());
        }
    }

    #[test]
    fn typed_vertex_pointer_wire_is_fixed_size_and_keeps_native_validation() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }
            .encode().unwrap();
        for words in [[1u32, 41, 4, 0x1401, 1, 7, 3], [u32::MAX, 41, 0, 0, 0, u32::MAX, u32::MAX]] {
            let mut wire = header[..14].to_vec();
            wire.push(83);
            for word in words { wire.extend(word.to_le_bytes()); }
            let batch = Batch::decode(&wire).expect("typed vertex pointers must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), 0);
            assert_eq!(batch.commands[0].reply_bytes(4), None);
            for length in 0..wire.len() { assert!(Batch::decode(&wire[..length]).is_err()); }
            wire.push(0);
            assert!(Batch::decode(&wire).is_err());
        }
    }

    #[test]
    fn renderbuffer_query_wire_is_fixed_size_with_recoverable_parameter_validation() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }
            .encode().unwrap();
        for (id, pname) in [(41u32, 0x8d44u32), (0, u32::MAX)] {
            let mut wire = header[..14].to_vec();
            wire.push(82);
            wire.extend(id.to_le_bytes());
            wire.extend(pname.to_le_bytes());
            let batch = Batch::decode(&wire).expect("renderbuffer queries must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), 4);
            assert_eq!(batch.commands[0].reply_bytes(4), Some(4));
            for length in 0..wire.len() {
                assert!(Batch::decode(&wire[..length]).is_err());
            }
            wire.push(0);
            assert!(Batch::decode(&wire).is_err());
        }
    }

    #[test]
    fn buffer_sub_data_wire_bounds_payload_without_rejecting_native_range_errors() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }
            .encode().unwrap();
        for length in [0, 7, MAX_BUFFER_BYTES] {
            let mut wire = header[..14].to_vec();
            wire.push(81);
            for word in [41, 0x8892, u32::MAX, length as u32] {
                wire.extend(word.to_le_bytes());
            }
            wire.extend(vec![0xa5; length]);
            let batch = Batch::decode(&wire).expect("buffer subdata must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), 0);
            assert_eq!(batch.commands[0].reply_bytes(4), None);
            for cut in [0, 14, 18, 22, 26, wire.len() - 1] {
                assert!(Batch::decode(&wire[..cut]).is_err());
            }
            wire.push(0);
            assert!(Batch::decode(&wire).is_err());
        }
        let mut oversized = header[..14].to_vec();
        oversized.push(81);
        for word in [41, 0x8892, 0, MAX_BUFFER_BYTES as u32 + 1] {
            oversized.extend(word.to_le_bytes());
        }
        assert!(Batch::decode(&oversized).is_err());
    }

    #[test]
    fn framebuffer_attachment_query_wire_is_bounded_and_keeps_native_validation() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }
            .encode().unwrap();
        for (attachment, pname) in [(0x8ce0u32, 0x8cd1u32), (u32::MAX, u32::MAX)] {
            let mut wire = header[..14].to_vec();
            wire.push(80);
            wire.extend(attachment.to_le_bytes());
            wire.extend(pname.to_le_bytes());
            let batch = Batch::decode(&wire).expect("framebuffer attachment queries must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), 4);
            assert_eq!(batch.commands[0].reply_bytes(4), Some(4));
            for length in 0..wire.len() {
                assert!(Batch::decode(&wire[..length]).is_err());
            }
            wire.push(0);
            assert!(Batch::decode(&wire).is_err());
        }
    }

    #[test]
    fn constant_attribute_wire_is_fixed_size_and_preserves_float_bits() {
        let header = Batch { width: 1, height: 1, commands: vec![Command::GetError] }
            .encode().unwrap();
        for opcode in [78, 79] {
            let mut wire = header[..14].to_vec();
            wire.push(opcode);
            wire.extend(u32::MAX.to_le_bytes());
            if opcode == 78 {
                for bits in [0x8000_0000u32, 0x7fc0_1234, 0x7f80_0000, 0xff80_0000] {
                    wire.extend(bits.to_le_bytes());
                }
            }
            let batch = Batch::decode(&wire).expect("constant attributes must decode");
            assert_eq!(batch.encode().unwrap(), wire);
            assert_eq!(batch.readback_bytes().unwrap(), if opcode == 79 { 16 } else { 0 });
            assert_eq!(batch.commands[0].reply_bytes(4), if opcode == 79 { Some(16) } else { None });
            for length in 0..wire.len() {
                assert!(Batch::decode(&wire[..length]).is_err());
            }
            wire.push(0);
            assert!(Batch::decode(&wire).is_err());
        }
    }

    #[test]
    fn webgl2_uniform_commands_keep_shapes_and_lengths_bounded() {
        for (opcode, command) in [
            (102, Command::UniformUint {
                program: 1, name: "u".into(), components: 2, value: vec![1, u32::MAX],
            }),
            (103, Command::UniformMatrixWebGL2 {
                program: 1, name: "m".into(), columns: 2, rows: 3, transpose: true,
                value: vec![0.5; 12],
            }),
        ] {
            let batch = Batch { width: 1, height: 1, commands: vec![command] };
            let wire = batch.encode().unwrap();
            assert_eq!(wire[14], opcode);
            assert_eq!(batch.readback_bytes().unwrap(), 0);
            assert_eq!(Batch::decode(&wire).unwrap(), batch);
            for end in 0..wire.len() {
                assert!(Batch::decode(&wire[..end]).is_err());
            }
            // Header, opcode, program, name length and one-byte name.
            let fields = 14 + 1 + 4 + 4 + 1;
            let words = if opcode == 102 { 2 } else { 4 };
            for i in 0..words {
                let mut invalid = wire.clone();
                let offset = fields + i * 4;
                invalid[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
                assert!(Batch::decode(&invalid).is_err());
            }
        }
        assert!(matrix_count_2(2, 3, 5).is_err());
        assert!(matrix_count_2(1, 3, 3).is_err());
        assert!(matrix_count_2(3, 5, 15).is_err());
        assert!(matrix_count_2(2, 4, MAX_MATRIX_COMPONENTS + 8).is_err());
    }

    #[test]
    fn integer_uniform_wire_preserves_signed_values_and_rejects_malformed_shapes() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![Command::UniformInt {
                program: 1,
                name: "values[0]".into(),
                components: 2,
                value: vec![i32::MIN, -1, 0, i32::MAX],
            }],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(wire[14], 77);
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 0);
        assert_eq!(
            &wire[wire.len() - 16..],
            &[
                0, 0, 0, 128, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 127
            ]
        );
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for (components, count) in [(0, 1), (5, 5), (2, 3), (1, 0), (4, 4100)] {
            let invalid = Batch {
                width: 1,
                height: 1,
                commands: vec![Command::UniformInt {
                    program: 1,
                    name: "values".into(),
                    components,
                    value: vec![0; count],
                }],
            };
            assert!(invalid.encode().is_err());
        }
        let mut oversized = wire;
        let count_offset = 14 + 1 + 4 + 4 + "values[0]".len() + 4;
        oversized[count_offset..count_offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Batch::decode(&oversized).is_err());
    }

    #[test]
    fn mipmap_and_null_allocation_keep_uploads_bounded() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::TextureAllocate2D {
                    unit: 3,
                    width: 256,
                    height: 256,
                },
                Command::GenerateMipmap(3),
                Command::TextureAllocate2D {
                    unit: 3,
                    width: 0,
                    height: 0,
                },
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 0);
        assert!(texture_upload_bytes(1025, 1024).is_err());
        assert!(texture_storage_bytes(4097, 1).is_err());
        assert_eq!(texture_storage_bytes(256, 256).unwrap(), 256 * 256 * 4);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
    }

    #[test]
    fn decodes_scissor_enable() {
        let wire = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x34\x01\0\0\0";
        let batch = Batch::decode(wire).expect("scissor enable command");
        assert_eq!(batch.encode().unwrap(), wire);
    }

    #[test]
    fn raster_wire_validates_extents_boolean_masks_and_face_enums() {
        let batch = Batch {
            width: 2,
            height: 2,
            commands: vec![
                Command::ScissorTest(true),
                Command::Scissor {
                    x: -1,
                    y: -2,
                    width: 3,
                    height: 0,
                },
                Command::ColorMask([true, false, true, false]),
                Command::Cull(true),
                Command::CullFace(0x0408),
                Command::FrontFace(0x0900),
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 0);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for (offset, value) in [
            (15, 2u32),
            (28, u32::MAX),
            (32, u32::MAX),
            (37, 2),
            (41, 2),
            (45, 2),
            (49, 2),
            (54, 2),
            (59, 0),
            (64, 0),
        ] {
            let mut invalid = wire.clone();
            invalid[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(Batch::decode(&invalid).is_err(), "offset {offset}");
        }
    }

    #[test]
    fn decodes_blend_enable() {
        let wire = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x30\x01\0\0\0";
        let batch = Batch::decode(wire).expect("blend enable command");
        assert_eq!(batch.encode().unwrap(), wire);
    }

    #[test]
    fn blend_wire_rejects_invalid_factors_equations_and_truncation() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::Blend(true),
                Command::BlendFuncSeparate {
                    src_rgb: 0x0302,
                    dst_rgb: 0x0303,
                    src_alpha: 1,
                    dst_alpha: 0,
                },
                Command::BlendEquationSeparate {
                    rgb: 0x800a,
                    alpha: 0x800b,
                },
                Command::BlendColor([0.25, 0.5, 2., -1.]),
                Command::Blend(false),
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 0);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for (offset, word) in [
            (15, 2u32),
            (20, 0xffff),
            (24, 0x0308),
            (28, 0xffff),
            (32, 0x0308),
            (37, 0x8007),
            (41, 0x8008),
            (46, f32::NAN.to_bits()),
            (50, f32::INFINITY.to_bits()),
            (63, 2),
        ] {
            let mut invalid = wire.clone();
            invalid[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            assert!(Batch::decode(&invalid).is_err(), "offset {offset}");
        }
        for factors in [
            [0x8001, 0x8003, 1, 0],
            [0x8002, 0x8004, 1, 0],
            [0x8003, 0x8002, 1, 0],
            [0x8004, 0x8001, 1, 0],
        ] {
            let mut invalid = wire.clone();
            for (offset, value) in [20, 24, 28, 32].into_iter().zip(factors) {
                invalid[offset..offset + 4].copy_from_slice(&u32::to_le_bytes(value));
            }
            assert!(Batch::decode(&invalid).is_err());
        }
    }
    #[test]
    fn validates_raster_state_and_program_commands() {
        let mut batch = Batch { width: 1, height: 1, commands: vec![
            Command::DepthRange(0.25, 0.75), Command::PolygonOffset(-2., 4.),
            Command::LineWidth(1.), Command::Hint(0x8192, 0x1101),
            Command::ValidateProgram(1), Command::SampleCoverage(0.5, true),
        ] };
        let mut wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap().encode().unwrap(), wire);
        let end = wire.len();
        wire[end - 4] = 2;
        assert!(Batch::decode(&wire).is_err());
        for invalid in [
            Command::DepthRange(1., 0.), Command::PolygonOffset(f32::NAN, 0.),
            Command::LineWidth(0.), Command::Hint(0x8192, 0),
            Command::ValidateProgram(0), Command::SampleCoverage(f32::INFINITY, false),
        ] {
            batch.commands = vec![invalid];
            assert!(batch.encode().is_err());
        }
    }
    #[test]
    fn decodes_depth_test_enable() {
        let wire = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x2c\x01\0\0\0";
        let batch = Batch::decode(wire).expect("depth test command");
        assert_eq!(batch.encode().unwrap(), wire);
    }
    #[test]
    fn depth_wire_rejects_invalid_bools_enums_and_storage_sizes() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::CreateDepthBuffer(1),
                Command::DepthBufferStorage {
                    id: 1,
                    width: 2,
                    height: 2,
                },
                Command::FramebufferDepthBuffer(1),
                Command::DepthFunc(0x0201),
                Command::DepthTest(true),
                Command::DepthMask(false),
                Command::ClearDepth(1.),
                Command::FramebufferDepthBuffer(0),
                Command::DeleteDepthBuffer(1),
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for opcode in [44, 46] {
            let mut bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0".to_vec();
            bytes.push(opcode);
            bytes.extend(2u32.to_le_bytes());
            assert!(Batch::decode(&bytes).is_err());
        }
        for command in [
            Command::CreateDepthBuffer(0),
            Command::DeleteDepthBuffer(0),
            Command::DepthBufferStorage {
                id: 0,
                width: 1,
                height: 1,
            },
            Command::DepthBufferStorage {
                id: 1,
                width: u32::MAX,
                height: 1,
            },
            Command::DepthBufferStorage {
                id: 1,
                width: 4096,
                height: 4096,
            },
            Command::DepthFunc(0x0208),
            Command::ClearDepth(f32::NAN),
            Command::ClearDepth(f32::INFINITY),
        ] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![command]
                }
                .encode()
                .is_err()
            );
        }
        assert_eq!(depth_storage_bytes(1024, 2048).unwrap(), 8 * 1024 * 1024);
        assert_eq!(depth_storage_bytes(0, 4096).unwrap(), 0);
        assert!(depth_storage_bytes(1024, 2049).is_err());
    }
    #[test]
    fn decodes_default_framebuffer_binding() {
        let wire = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x24\0\0\0\0";
        let batch = Batch::decode(wire).expect("framebuffer binding command");
        assert_eq!(batch.encode().unwrap(), wire);
    }
    #[test]
    fn framebuffer_wire_preserves_status_reply_and_rejects_invalid_handles() {
        let wire = b"OGL1\x01\0\0\0\x01\0\0\0\x05\0\x23\x01\0\0\0\x24\x01\0\0\0\x25\0\0\0\0\x26\x27\x01\0\0\0";
        let batch = Batch::decode(wire).unwrap();
        assert_eq!(
            batch.commands,
            vec![
                Command::CreateFramebuffer(1),
                Command::BindFramebuffer(1),
                Command::FramebufferTexture2D(0),
                Command::FramebufferStatus,
                Command::DeleteFramebuffer(1)
            ]
        );
        assert_eq!(batch.encode().unwrap(), wire);
        assert_eq!(batch.readback_bytes().unwrap(), 4);
        assert_eq!(Command::FramebufferStatus.reply_bytes(4), Some(4));
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for command in [Command::CreateFramebuffer(0), Command::DeleteFramebuffer(0)] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![command]
                }
                .encode()
                .is_err()
            );
        }
    }
    #[test]
    fn decodes_signed_viewport_origin() {
        let wire = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x21\xff\xff\xff\xff\xfe\xff\xff\xff\x03\0\0\0\x04\0\0\0";
        let batch = Batch::decode(wire).expect("viewport command");
        assert_eq!(batch.encode().unwrap(), wire);
    }
    #[test]
    fn matrix_wire_checks_shape_transpose_and_allocation_boundaries() {
        let matrix = Command::UniformMatrix {
            program: 1,
            name: "m".into(),
            dimension: 2,
            transpose: false,
            value: vec![1., 2., 3., 4.],
        };
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![matrix],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(&wire[24..36], &[2, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0]);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for (field, value) in [
            (15, 0u32),
            (24, 0),
            (24, 5),
            (28, 1),
            (28, 2),
            (32, 0),
            (32, 3),
            (32, u32::MAX),
        ] {
            let mut invalid = wire.clone();
            invalid[field..field + 4].copy_from_slice(&value.to_le_bytes());
            assert!(Batch::decode(&invalid).is_err());
        }
        for (dimension, length, valid) in [
            (2, 8, true),
            (3, 18, true),
            (4, 32, true),
            (4, MAX_MATRIX_COMPONENTS, true),
            (4, MAX_MATRIX_COMPONENTS + 16, false),
        ] {
            let result = Batch {
                width: 1,
                height: 1,
                commands: vec![Command::UniformMatrix {
                    program: 1,
                    name: "m".into(),
                    dimension,
                    transpose: false,
                    value: vec![1.; length],
                }],
            }
            .encode();
            assert_eq!(result.is_ok(), valid);
            if let Ok(encoded) = result {
                assert!(Batch::decode(&encoded).is_ok());
            }
        }
        for command in [
            Command::UniformMatrix {
                program: 1,
                name: "m".into(),
                dimension: 4,
                transpose: true,
                value: vec![0.; 16],
            },
            Command::UniformMatrix {
                program: 1,
                name: "m\0x".into(),
                dimension: 4,
                transpose: false,
                value: vec![0.; 16],
            },
            Command::Viewport {
                x: 0,
                y: 0,
                width: u32::MAX,
                height: 1,
            },
            Command::Viewport {
                x: 0,
                y: 0,
                width: 1,
                height: u32::MAX,
            },
        ] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![command]
                }
                .encode()
                .is_err()
            );
        }
    }
    #[test]
    fn decodes_index_buffer_upload() {
        let bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x1f\x01\0\0\0\x03\0\0\0\0\x01\x02";
        let batch = Batch::decode(bytes).expect("index upload command");
        assert_eq!(batch.encode().unwrap(), bytes);
    }
    #[test]
    fn indexed_draw_wire_rejects_invalid_types_alignment_and_lengths() {
        let bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x20\x02\0\0\0\x04\0\0\0\x06\0\0\0\x03\x14\0\0\x02\0\0\0";
        let batch = Batch::decode(bytes).unwrap();
        assert_eq!(
            batch.commands,
            vec![Command::DrawElements {
                buffer: 2,
                mode: 4,
                count: 6,
                kind: 0x1403,
                offset: 2
            }]
        );
        assert_eq!(batch.encode().unwrap(), bytes);
        for length in 0..bytes.len() {
            assert!(Batch::decode(&bytes[..length]).is_err());
        }
        for (field, word) in [(15, 0u32), (19, 7), (23, u32::MAX), (27, 0x1405), (31, 1)] {
            let mut invalid = bytes.to_vec();
            invalid[field..field + 4].copy_from_slice(&word.to_le_bytes());
            assert!(Batch::decode(&invalid).is_err());
        }
        let upload = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x1f\x01\0\0\0\x03\0\0\0\0\x01\x02";
        for length in 0..upload.len() {
            assert!(Batch::decode(&upload[..length]).is_err());
        }
        let mut invalid = upload.to_vec();
        invalid[19..23].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Batch::decode(&invalid).is_err());
        for length in [MAX_BUFFER_BYTES, MAX_BUFFER_BYTES + 1] {
            let result = Batch {
                width: 1,
                height: 1,
                commands: vec![Command::IndexBufferData {
                    id: 1,
                    data: vec![0; length],
                }],
            }
            .encode();
            assert_eq!(result.is_ok(), length == MAX_BUFFER_BYTES);
        }
    }
    #[test]
    fn texture_patch_wire_preserves_signed_offsets_and_bounds_payloads() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![Command::TextureSubImage2D {
                unit: 3,
                x: -1,
                y: i32::MAX,
                width: 1,
                height: 1,
                data: vec![1, 2, 3, 4],
            }],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        let mut bad_wire = wire;
        bad_wire[35..39].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Batch::decode(&bad_wire).is_err());
        for (width, height, data) in [
            (1, 1, vec![0; 3]),
            (1, 1, vec![0; 5]),
            (u32::MAX, 0, vec![]),
            (1025, 1024, vec![0; 1025 * 1024 * 4]),
        ] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![Command::TextureSubImage2D {
                        unit: 0,
                        x: 0,
                        y: 0,
                        width,
                        height,
                        data,
                    }]
                }
                .encode()
                .is_err()
            );
        }
    }

    #[test]
    fn cube_face_commands_are_bounded_and_round_trip() {
        let mut batch = Batch {
            width: 4,
            height: 4,
            commands: vec![
                Command::BindCubeMap { unit: 2, id: 1 },
                Command::CubeParameter { unit: 2, pname: 0x2801, value: 0x2600 },
                Command::CubeAllocate { unit: 2, face: 0x851a, size: 4 },
                Command::CubeImage { unit: 2, face: 0x8515, size: 2, data: vec![1; 16] },
                Command::CubeSubImage {
                    unit: 2, face: 0x8516, x: 0, y: 1, width: 2, height: 1, data: vec![3; 8],
                },
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert!(Batch::decode(&wire[..wire.len() - 1]).is_err());
        batch.commands[3] = Command::CubeImage { unit: 2, face: 0x8515, size: 2, data: vec![1; 15] };
        assert!(batch.encode().is_err());
        batch.commands[3] = Command::CubeAllocate { unit: 2, face: 0x851b, size: 1 };
        assert!(batch.encode().is_err());
    }

    #[test]
    fn sync_commands_validate_names_flags_and_scalar_queries() {
        let mut batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::FenceSync(1),
                Command::ClientWaitSync { id: 1, flags: 1 },
                Command::WaitSync(1),
                Command::GetSyncParameter { id: 1, pname: 0x9114 },
                Command::DeleteSync(1),
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.commands[1].reply_bytes(4), Some(4));
        assert_eq!(batch.commands[3].reply_bytes(4), Some(4));
        for invalid in [
            Command::FenceSync(0),
            Command::ClientWaitSync { id: 1, flags: 2 },
            Command::GetSyncParameter { id: 1, pname: 0x9116 },
        ] {
            batch.commands[0] = invalid;
            assert!(batch.encode().is_err());
        }
    }

    #[test]
    fn instanced_attributes_and_draws_round_trip_with_signed_limits() {
        let batch = |instances| Batch {
            width: 4,
            height: 4,
            commands: vec![
                Command::CreateVertexArray(1),
                Command::BindVertexArray(1),
                Command::BindElementBuffer(1),
                Command::BindElementBuffer(0),
                Command::VertexAttribDivisor { index: 1, divisor: 3 },
                Command::BindVertexArray(0),
                Command::DeleteVertexArray(1),
                Command::DrawArraysInstanced { mode: 4, first: 0, count: 3, instances },
                Command::DrawElementsInstanced { buffer: 1, mode: 4, count: 3, kind: 0x1405, offset: 4, instances },
            ],
        };
        let wire = batch(2).encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch(2));
        assert!(Batch::decode(&wire[..wire.len() - 1]).is_err());
        assert!(batch(u32::MAX).encode().is_err());
    }

    #[test]
    fn uniform_query_checks_program_name_and_fixed_readback() {
        let query = |program, name: &str| Batch {
            width: 1,
            height: 1,
            commands: vec![Command::GetUniform {
                program,
                name: name.into(),
            }],
        };
        let batch = query(1, "c[1]");
        assert_eq!(batch.readback_bytes().unwrap(), 72);
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert!(Batch::decode(&wire[..wire.len() - 1]).is_err());
        assert!(query(0, "c").encode().is_err());
        assert!(query(1, "x\0y").encode().is_err());
        assert!(query(1, &"a".repeat(257)).encode().is_err());
    }

    #[test]
    fn webgl_query_commands_round_trip_and_bound_payloads() {
        let batch = Batch {
            width: 2,
            height: 3,
            commands: vec![
                Command::GetParameter(0x0d33),
                Command::GetAttribLocation {
                    program: 1,
                    name: "pos".into(),
                },
                Command::GetUniformLocation {
                    program: 1,
                    name: "tint".into(),
                },
                Command::ProgramParameter {
                    id: 1,
                    pname: 0x8b86,
                },
                Command::ShaderParameter {
                    id: 1,
                    pname: 0x8b81,
                },
                Command::ActiveInfo {
                    program: 1,
                    index: 2,
                    uniform: true,
                },
                Command::ShaderPrecision {
                    shader: 0x8b30,
                    precision: 0x8df2,
                },
                Command::UniformFloat {
                    program: 1,
                    name: "tint".into(),
                    components: 3,
                    value: vec![0., 1., 0.],
                },
                Command::ClearColor([0., 0.5, 1., 0.]),
                Command::ClearMask(0x4000),
                Command::DepthClearValue(0.5),
                Command::ResetDrawingBuffer,
                Command::ReadPixelsRect {
                    x: -1,
                    y: 2,
                    width: 3,
                    height: 4,
                },
            ],
        };
        let bytes = batch.encode().unwrap();
        assert_eq!(Batch::decode(&bytes).unwrap(), batch);
        for length in 0..bytes.len() {
            assert!(Batch::decode(&bytes[..length]).is_err());
        }
        for command in [
            Command::UniformFloat {
                program: 1,
                name: "x".into(),
                components: 0,
                value: vec![0.],
            },
            Command::GetUniformLocation {
                program: 1,
                name: "x".repeat(257),
            },
            Command::ReadPixelsRect {
                x: 0,
                y: 0,
                width: u32::MAX,
                height: 0,
            },
        ] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![command]
                }
                .encode()
                .is_err()
            );
        }
    }

    #[test]
    fn decodes_texture_creation_command() {
        let bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x18\x01\0\0\0";
        let batch = Batch::decode(bytes).expect("texture creation command");
        assert_eq!(batch.encode().unwrap(), bytes);
    }
    #[test]
    fn texture_and_uniform_payloads_validate_sizes_and_names() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::CreateTexture(1),
                Command::BindTexture2D { unit: 2, id: 1 },
                Command::TextureImage2D {
                    unit: 2,
                    width: 1,
                    height: 1,
                    data: vec![0, 255, 0, 128],
                },
                Command::TextureParameter {
                    unit: 2,
                    pname: 0x2801,
                    value: 0x2600,
                },
                Command::Uniform1i {
                    program: 1,
                    name: "tex".into(),
                    value: -1,
                },
                Command::Uniform4f {
                    program: 1,
                    name: "tint".into(),
                    value: [0., 1., 0.5, -1.],
                },
                Command::DeleteTexture(1),
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        for length in 0..wire.len() {
            assert!(Batch::decode(&wire[..length]).is_err());
        }
        for command in [
            Command::CreateTexture(0),
            Command::DeleteTexture(0),
            Command::TextureImage2D {
                unit: 0,
                width: 1,
                height: 1,
                data: vec![0; 3],
            },
            Command::TextureImage2D {
                unit: 0,
                width: 1,
                height: 1,
                data: vec![0; 5],
            },
            Command::TextureImage2D {
                unit: 0,
                width: u32::MAX,
                height: u32::MAX,
                data: vec![],
            },
            Command::TextureImage2D {
                unit: 0,
                width: 1025,
                height: 1024,
                data: vec![0; 1025 * 1024 * 4],
            },
            Command::TextureParameter {
                unit: 0,
                pname: 0,
                value: 0,
            },
            Command::Uniform1i {
                program: 0,
                name: "tex".into(),
                value: 1,
            },
            Command::Uniform1i {
                program: 1,
                name: "a".repeat(257),
                value: 1,
            },
            Command::Uniform4f {
                program: 1,
                name: "a\0b".into(),
                value: [0.; 4],
            },
            Command::Uniform4f {
                program: 1,
                name: "é".into(),
                value: [0.; 4],
            },
        ] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![command]
                }
                .encode()
                .is_err()
            );
        }
        let upload = Batch {
            width: 1,
            height: 1,
            commands: vec![Command::TextureImage2D {
                unit: 0,
                width: 1,
                height: 1,
                data: vec![0; 4],
            }],
        }
        .encode()
        .unwrap();
        for field in [19, 23, 27] {
            let mut invalid = upload.clone();
            invalid[field..field + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(Batch::decode(&invalid).is_err());
        }
        let mut name = Batch {
            width: 1,
            height: 1,
            commands: vec![Command::Uniform1i {
                program: 1,
                name: "tex".into(),
                value: 1,
            }],
        }
        .encode()
        .unwrap();
        name[19..23].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Batch::decode(&name).is_err());
    }
    #[test]
    fn decodes_program_unbind_command() {
        let bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x10\0\0\0\0";
        let batch = Batch::decode(bytes).expect("program binding command");
        assert_eq!(batch.encode().unwrap(), bytes);
    }
    #[test]
    fn vertex_commands_reject_malformed_payloads_before_native_calls() {
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::CreateBuffer(1),
                Command::BufferData {
                    id: 1,
                    data: vec![0, 255, 0, 128],
                },
                Command::BindAttribLocation {
                    program: 1,
                    index: 2,
                    name: "pos".into(),
                },
                Command::VertexAttribPointer {
                    index: 2,
                    buffer: 1,
                    size: 1,
                    stride: 4,
                    offset: 0,
                },
                Command::EnableVertexAttrib {
                    index: 2,
                    enabled: true,
                },
                Command::DrawArrays {
                    mode: 0,
                    first: 0,
                    count: 1,
                },
                Command::EnableVertexAttrib {
                    index: 2,
                    enabled: false,
                },
                Command::DeleteBuffer(1),
            ],
        };
        let bytes = batch.encode().unwrap();
        assert_eq!(Batch::decode(&bytes).unwrap(), batch);
        for length in 0..bytes.len() {
            assert!(Batch::decode(&bytes[..length]).is_err());
        }
        for mut wire in [
            b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x13\x01\0\0\0\xff\xff\xff\xff".to_vec(),
            b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x11\x01\0\0\0\0\0\0\0\xff\xff\xff\xff".to_vec(),
            b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x16\0\0\0\0\x02\0\0\0".to_vec(),
        ] {
            assert!(Batch::decode(&wire).is_err());
            wire.extend([0; 16]);
            assert!(Batch::decode(&wire).is_err());
        }
        for command in [
            Command::BufferData {
                id: 0,
                data: vec![],
            },
            Command::BufferData {
                id: 1,
                data: vec![0; MAX_BUFFER_BYTES + 1],
            },
            Command::BindAttribLocation {
                program: 1,
                index: 0,
                name: "a\0b".into(),
            },
            Command::BindAttribLocation {
                program: 1,
                index: 0,
                name: "a".repeat(257),
            },
            Command::VertexAttribPointer {
                index: 0,
                buffer: 1,
                size: 0,
                stride: 0,
                offset: 0,
            },
            Command::VertexAttribPointer {
                index: 0,
                buffer: 1,
                size: 5,
                stride: 0,
                offset: 0,
            },
            Command::VertexAttribPointer {
                index: 0,
                buffer: 1,
                size: 2,
                stride: 256,
                offset: 0,
            },
            Command::VertexAttribPointer {
                index: 0,
                buffer: 1,
                size: 2,
                stride: 3,
                offset: 0,
            },
            Command::VertexAttribPointer {
                index: 0,
                buffer: 1,
                size: 2,
                stride: 0,
                offset: 3,
            },
            Command::DrawArrays {
                mode: 7,
                first: 0,
                count: 1,
            },
            Command::DrawArrays {
                mode: 4,
                first: u32::MAX,
                count: 1,
            },
            Command::DrawArrays {
                mode: 4,
                first: 0,
                count: u32::MAX,
            },
        ] {
            assert!(
                Batch {
                    width: 1,
                    height: 1,
                    commands: vec![command]
                }
                .encode()
                .is_err()
            );
        }
        assert!(
            Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Command::BufferData {
                        id: 1,
                        data: vec![0; MAX_BUFFER_BYTES]
                    },
                    Command::BufferData {
                        id: 2,
                        data: vec![0; MAX_BUFFER_BYTES]
                    },
                ]
            }
            .encode()
            .is_err()
        );
    }
    #[test]
    fn program_commands_validate_handles_lengths_and_reply_budget() {
        let bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x07\0\x09\x01\0\0\0\x0a\x01\0\0\0\x02\0\0\0\x0b\x01\0\0\0\x02\0\0\0\x0c\x01\0\0\0\x0d\x01\0\0\0\x0e\x01\0\0\0\x0f\x01\0\0\0";
        let mut batch = Batch::decode(bytes).unwrap();
        assert_eq!(
            batch.commands,
            vec![
                Command::CreateProgram(1),
                Command::AttachShader {
                    program: 1,
                    shader: 2
                },
                Command::DetachShader {
                    program: 1,
                    shader: 2
                },
                Command::LinkProgram(1),
                Command::ProgramStatus(1),
                Command::ProgramInfoLog(1),
                Command::DeleteProgram(1),
            ]
        );
        assert_eq!(batch.encode().unwrap(), bytes);
        assert_eq!(batch.readback_bytes().unwrap(), 4108);
        for length in 0..bytes.len() {
            assert!(Batch::decode(&bytes[..length]).is_err());
        }
        for command in [
            Command::CreateProgram(0),
            Command::LinkProgram(0),
            Command::ProgramStatus(0),
            Command::ProgramInfoLog(0),
            Command::DeleteProgram(0),
            Command::AttachShader {
                program: 0,
                shader: 1,
            },
            Command::AttachShader {
                program: 1,
                shader: 0,
            },
            Command::DetachShader {
                program: 0,
                shader: 1,
            },
            Command::DetachShader {
                program: 1,
                shader: 0,
            },
        ] {
            batch.commands = vec![command];
            assert!(batch.encode().is_err());
        }
    }
    #[test]
    fn shader_source_framing_is_bounded_and_binary_safe() {
        let bytes = b"OGL1\x01\0\0\0\x01\0\0\0\x01\0\x04\x01\0\0\0\x03\0\0\0a\0b";
        let batch = Batch::decode(bytes).unwrap();
        assert_eq!(
            batch.commands,
            vec![Command::ShaderSource {
                id: 1,
                source: "a\0b".into()
            }]
        );
        assert_eq!(batch.encode().unwrap(), bytes);
        for length in 0..bytes.len() {
            assert!(Batch::decode(&bytes[..length]).is_err());
        }
        let mut oversized = bytes.to_vec();
        oversized[19..23].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Batch::decode(&oversized).is_err());
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![Command::ShaderSource {
                id: 1,
                source: "x".repeat(MAX_SHADER_SOURCE_BYTES + 1),
            }],
        };
        assert!(batch.encode().is_err());
    }
    #[test]
    fn decodes_versioned_commands_and_rejects_truncation() {
        let bytes =
            b"OGL1\x03\0\0\0\x02\0\0\0\x02\0\x01\0\0\x80\x3f\0\0\0\0\0\0\0\0\0\0\x80\x3f\x02";
        let expected = Batch {
            width: 3,
            height: 2,
            commands: vec![Command::Clear([1., 0., 0., 1.]), Command::ReadPixels],
        };
        assert_eq!(Batch::decode(bytes).unwrap(), expected);
        assert_eq!(expected.encode().unwrap(), bytes);
        for length in 0..bytes.len() {
            assert!(Batch::decode(&bytes[..length]).is_err(), "length {length}");
        }
        let mut unknown = bytes.to_vec();
        unknown[14] = 255;
        assert!(Batch::decode(&unknown).is_err());
        let mut bad_version = bytes.to_vec();
        bad_version[3] = b'2';
        assert!(Batch::decode(&bad_version).is_err());
    }
    #[test]
    fn rejects_excessive_dimensions_commands_and_readback() {
        for batch in [
            Batch {
                width: 0,
                height: 1,
                commands: vec![],
            },
            Batch {
                width: u32::MAX,
                height: u32::MAX,
                commands: vec![],
            },
            Batch {
                width: 1,
                height: 1,
                commands: (0..65).map(|_| Command::ReadPixels).collect(),
            },
            Batch {
                width: 4096,
                height: 4096,
                commands: vec![Command::ReadPixels, Command::ReadPixels],
            },
        ] {
            assert!(batch.encode().is_err());
        }
    }

    #[test]
    fn buffer_copy_wire_checks_both_ranges_and_generic_uploads() {
        let copy = |src, read_target, dst, write_target, read_offset, write_offset, length| {
            Command::CopyBufferSubData {
                src, read_target, dst, write_target, read_offset, write_offset, length,
            }
        };
        let max = MAX_BUFFER_BYTES as u32;
        let mut batch = Batch {
            width: 1, height: 1,
            commands: vec![
                copy(1, 0x8f36, 2, 0x8f37, 1, 0, max - 1),
                Command::BufferDataTarget { id: 2, target: 0x8c8e, data: vec![5; 8] },
                Command::GetBufferSubData { id: 2, target: 0x8f37, offset: 0, length: 8 },
            ],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(wire[14], 114);
        assert_eq!(wire[43], 115);
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 8);
        for cut in 0..wire.len() {
            assert!(Batch::decode(&wire[..cut]).is_err());
        }
        for invalid in [
            copy(0, 0x8892, 2, 0x8f37, 0, 0, 1),
            copy(1, 0x8f36, 0, 0x8892, 0, 0, 1),
            copy(1, 0x8f36, 2, 0, 0, 0, 1),
            copy(1, 0x8f36, 2, 0x8f37, max, 0, 1),
            copy(1, 0x8f36, 2, 0x8f37, 0, u32::MAX, 1),
            Command::BufferDataTarget { id: 1, target: 0x8f36, data: vec![0; MAX_BUFFER_BYTES + 1] },
            Command::BufferDataTarget { id: 1, target: 0, data: vec![] },
        ] {
            batch.commands = vec![invalid];
            assert!(batch.encode().is_err());
        }
    }

    #[test]
    fn buffer_readback_wire_bounds_the_entire_requested_range() {
        let read = |id, target, offset, length| Command::GetBufferSubData { id, target, offset, length };
        let max = MAX_BUFFER_BYTES as u32;
        let mut batch = Batch {
            width: 1, height: 1,
            commands: vec![read(1, 0x8892, 0, max), read(2, 0x8893, max - 1, 1)],
        };
        let wire = batch.encode().unwrap();
        assert_eq!(wire[14], 107);
        assert_eq!(batch.readback_bytes().unwrap(), MAX_BUFFER_BYTES + 1);
        assert_eq!(Batch::decode(&wire).unwrap(), batch);
        for end in 0..wire.len() {
            assert!(Batch::decode(&wire[..end]).is_err());
        }
        for invalid in [
            read(0, 0x8892, 0, 1), read(1, 0, 0, 1), read(1, 0x8892, 1, max),
            read(1, 0x8892, u32::MAX, 2), read(1, 0x8892, 0, u32::MAX),
        ] {
            batch.commands = vec![invalid];
            assert!(batch.encode().is_err());
        }
    }

    #[test]
    fn uniform_blocks_bound_names_and_vector_replies() {
        let mut batch = Batch {
            width: 1, height: 1,
            commands: vec![
                Command::UniformIndex { program: 1, name: "Color".into(), block: true },
                Command::UniformIndex { program: 1, name: "tint".into(), block: false },
                Command::UniformProperty { program: 1, index: 0, pname: 0x8a3b, block: false },
                Command::UniformProperty { program: 1, index: 0, pname: 0x8a43, block: true },
                Command::UniformBlockBinding { program: 1, index: 0, binding: 3 },
                Command::UniformBufferBase { index: 3, id: 2 },
                Command::UniformBufferRange { index: 0, id: 2, offset: 256, size: 16 },
                Command::BindTransferBuffer { target: 0x8f37, id: 0 },
                Command::BufferDataTarget { id: 2, target: 0x8a11, data: vec![0;16] },
            ],
        };
        let bytes = batch.encode().unwrap();
        assert_eq!(Batch::decode(&bytes).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 4112);
        assert!(Batch::decode(&bytes[..bytes.len() - 1]).is_err());
        batch.commands = vec![Command::UniformBufferRange { index: 1, id: 2, offset: 0, size: 0 }];
        assert!(batch.encode().is_err());
        batch.commands = vec![Command::BindTransferBuffer { target: 0x8893, id: 0 }];
        assert!(batch.encode().is_err());
        batch.commands = vec![Command::UniformIndex { program: 1, name: "x".repeat(257), block: true }];
        assert!(batch.encode().is_err());
        batch.commands = vec![Command::UniformBlockBinding { program: 0, index: 0, binding: 0 }];
        assert!(batch.encode().is_err());
    }

    #[test]
    fn feedback_commands_bound_names_and_draw_buffer_counts() {
        let mut batch = Batch {
            width: 1,
            height: 1,
            commands: vec![
                Command::TransformFeedbackVaryings {
                    program: 1, mode: 0x8c8d, names: vec!["out_a".into(), "out_b".into()],
                },
                Command::CreateFeedback(1),
                Command::BindFeedback(1),
                Command::FeedbackBuffer { index: 0, id: 1 },
                Command::IntegerPointer { index: 0, buffer: 2, size: 1, kind: 0x1405, stride: 4, offset: 0 },
                Command::DrawBuffers(vec![0]),
                Command::BeginFeedback(0),
                Command::PauseFeedback,
                Command::ResumeFeedback,
                Command::EndFeedback,
                Command::FeedbackVarying { program: 1, index: 0 },
                Command::DeleteFeedback(1),
            ],
        };
        let encoded = batch.encode().unwrap();
        assert_eq!(Batch::decode(&encoded).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 268);
        assert!(Batch::decode(&encoded[..encoded.len() - 1]).is_err());
        for names in [vec![String::new(); 129], vec!["a".repeat(257)], vec!["a\0b".into()]] {
            batch.commands = vec![Command::TransformFeedbackVaryings { program: 1, mode: 0x8c8c, names }];
            assert!(batch.encode().is_err());
        }
        batch.commands = vec![Command::DrawBuffers(vec![0; 17])];
        assert!(batch.encode().is_err());
    }

    #[test]
    fn webgl2_storage_blit_3d_attrib_and_query_commands_round_trip_and_bound_inputs() {
        let mut batch = Batch {
            width: 4,
            height: 4,
            commands: vec![
                Command::TexStorage2D {
                    unit: 0,
                    target: 0x0de1,
                    levels: 3,
                    internalformat: 0x8058, // RGBA8
                    width: 4,
                    height: 4,
                },
                Command::BindFramebufferTarget {
                    target: 0x8ca8,
                    id: 1,
                },
                Command::BlitFramebuffer {
                    src: [0, 0, 4, 4],
                    dst: [0, 0, 4, 4],
                    mask: 0x4000,
                    filter: 0x2600,
                },
                Command::BindTextureTarget {
                    unit: 0,
                    target: 0x806f,
                    id: 2,
                },
                Command::TextureParameterTarget {
                    unit: 0,
                    target: 0x806f,
                    pname: 0x8072,
                    value: 0x812f,
                },
                Command::TexImage3D {
                    unit: 0,
                    target: 0x806f,
                    level: 0,
                    internalformat: 0x8058,
                    width: 2,
                    height: 2,
                    depth: 2,
                    format: 0x1908,
                    kind: 0x1401,
                    data: Some(vec![7u8; 2 * 2 * 2 * 4]),
                },
                Command::TexSubImage3D {
                    unit: 0,
                    target: 0x806f,
                    level: 0,
                    x: 0,
                    y: 0,
                    z: 1,
                    width: 2,
                    height: 2,
                    depth: 1,
                    format: 0x1908,
                    kind: 0x1401,
                    data: vec![9u8; 2 * 2 * 4],
                },
                Command::VertexAttribI4i {
                    index: 1,
                    value: [-1, 2, -3, 4],
                },
                Command::VertexAttribI4ui {
                    index: 2,
                    value: [1, 2, 3, 4],
                },
                Command::CreateQuery(1),
                Command::BeginQuery {
                    target: 0x8c2f,
                    id: 1,
                },
                Command::EndQuery(0x8c2f),
                Command::GetQueryParameter {
                    id: 1,
                    pname: 0x8867,
                },
                Command::DeleteQuery(1),
                Command::TexImage2DTyped {
                    unit: 0,
                    target: 0x0de1,
                    level: 0,
                    internalformat: 0x8229, // R8
                    width: 3,
                    height: 2,
                    format: 0x1903, // RED
                    kind: 0x1401,
                    data: Some(vec![255u8; 6]),
                },
                Command::TexSubImage2DTyped {
                    unit: 0,
                    target: 0x0de1,
                    level: 0,
                    x: 1,
                    y: 0,
                    width: 2,
                    height: 2,
                    format: 0x1903,
                    kind: 0x1401,
                    data: vec![128u8; 4],
                },
                Command::ReadBuffer(0x8ce0),
                Command::FramebufferTexture2DAttachment {
                    target: 0x8ca9,
                    attachment: 0x8ce0,
                    textarget: 0x0de1,
                    texture: 2,
                    level: 0,
                },
            ],
        };
        let encoded = batch.encode().unwrap();
        assert_eq!(Batch::decode(&encoded).unwrap(), batch);
        assert_eq!(batch.readback_bytes().unwrap(), 4);
        assert!(Batch::decode(&encoded[..encoded.len() - 1]).is_err());

        // Bounds & enum rejection checks:
        assert!(tex_storage_2d_bytes(0x0de1, 0, 0x8058, 4, 4).is_err());
        assert!(tex_storage_2d_bytes(0x0de1, 4, 0x8058, 4, 4).is_err()); // max_levels for 4x4 is 3
        assert!(tex_storage_2d_bytes(0x0de1, 1, 0x8814, 4096, 2048).is_err()); // 128 MiB > 64 MiB
        assert!(tex_storage_2d_bytes(0x8513, 1, 0x8058, 4, 8).is_err()); // non-square cube map
        assert_eq!(MAX_BUFFERS, 2048);
        assert_eq!(MAX_TEXTURES, 512);
        assert_eq!(MAX_BUFFER_BYTES, 4 * 1024 * 1024);
        assert_eq!(MAX_TEXTURE_UPLOAD_BYTES, 4 * 1024 * 1024);
        assert_eq!(MAX_REQUEST_BYTES, 8 * 1024 * 1024);
        assert_eq!(MAX_TOTAL_GPU_BYTES, 64 * 1024 * 1024);
        batch.commands = vec![Command::BlitFramebuffer {
            src: [0; 4],
            dst: [0; 4],
            mask: 0xffff,
            filter: 0x2600,
        }];
        assert!(batch.encode().is_err());
        batch.commands = vec![Command::BeginQuery {
            target: 0xdead,
            id: 1,
        }];
        assert!(batch.encode().is_err());
        batch.commands = vec![Command::GetQueryParameter {
            id: 0,
            pname: 0x8867,
        }];
        assert!(batch.encode().is_err());
    }
}
