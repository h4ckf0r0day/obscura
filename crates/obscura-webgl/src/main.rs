use anyhow::{Result, bail, ensure};
use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr;

#[cfg(target_os = "linux")]
mod limits;
mod native;
#[cfg(target_os = "linux")]
mod sandbox;

fn self_test(directory: &Path) -> Result<serde_json::Value> {
    let mut context = native::Context::new(directory, 3, 2)?;
    unsafe { native_self_test(&mut context) }
}

unsafe fn native_self_test(context: &mut native::Context) -> Result<serde_json::Value> {
    let get_proc = context.get_proc;
    macro_rules! proc {
        ($name:literal, $ty:ty) => {{
            let address = get_proc(concat!($name, "\0").as_ptr().cast());
            ensure!(!address.is_null(), "missing entry point {}", $name);
            std::mem::transmute::<*const c_void, $ty>(address)
        }};
    }

    let read_pixels = proc!(
        "glReadPixels",
        unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void)
    );
    let mut pixels = context.read_pixels()?;
    ensure!(
        pixels == [0; 24],
        "new surface contains uninitialized pixels"
    );
    let enable = proc!("glEnable", unsafe extern "C" fn(u32));
    let scissor = proc!("glScissor", unsafe extern "C" fn(i32, i32, i32, i32));
    context.clear([17.0 / 255.0, 34.0 / 255.0, 51.0 / 255.0, 1.0])?;
    enable(0x0c11);
    scissor(0, 0, 1, 1);
    context.clear([1.0, 0.0, 0.0, 1.0])?;
    read_pixels(0, 0, 3, 2, 0x1908, 0x1401, pixels.as_mut_ptr().cast());
    let gl_error = proc!("glGetError", unsafe extern "C" fn() -> u32)();
    ensure!(gl_error == 0, "readback failed: GL {gl_error:#x}");
    let create_shader = proc!("glCreateShader", unsafe extern "C" fn(u32) -> u32);
    let shader_source = proc!(
        "glShaderSource",
        unsafe extern "C" fn(u32, i32, *const *const c_char, *const i32)
    );
    let compile_shader = proc!("glCompileShader", unsafe extern "C" fn(u32));
    let get_shader = proc!("glGetShaderiv", unsafe extern "C" fn(u32, u32, *mut i32));
    let shader_log = proc!(
        "glGetShaderInfoLog",
        unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char)
    );
    let compile = |kind: u32, source: &CStr| -> Result<(u32, bool)> {
        let shader = create_shader(kind);
        ensure!(shader != 0, "shader allocation failed");
        shader_source(shader, 1, &source.as_ptr(), ptr::null());
        compile_shader(shader);
        let mut status = 0;
        get_shader(shader, 0x8b81, &mut status);
        Ok((shader, status == 1))
    };
    let (_, invalid_compiled) = compile(0x8b31, c"this is not a shader")?;
    ensure!(
        !invalid_compiled,
        "invalid GLSL shader compiled successfully"
    );
    let shaders = [
        (0x8b31, c"attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}"),
        (0x8b30, c"precision mediump float; uniform sampler2D tex; void main(){gl_FragColor=texture2D(tex,vec2(.5));}"),
    ];
    let program = proc!("glCreateProgram", unsafe extern "C" fn() -> u32)();
    ensure!(program != 0, "program allocation failed");
    let attach_shader = proc!("glAttachShader", unsafe extern "C" fn(u32, u32));
    for (kind, source) in shaders {
        let (shader, compiled) = compile(kind, source)?;
        if !compiled {
            let mut log = [0u8; 4096];
            let mut length = 0;
            shader_log(
                shader,
                log.len() as i32,
                &mut length,
                log.as_mut_ptr().cast(),
            );
            bail!(
                "shader compilation failed: {}",
                String::from_utf8_lossy(&log[..(length.max(0) as usize).min(log.len())])
            );
        }
        attach_shader(program, shader);
    }
    proc!(
        "glBindAttribLocation",
        unsafe extern "C" fn(u32, u32, *const c_char)
    )(program, 0, c"pos".as_ptr());
    proc!("glLinkProgram", unsafe extern "C" fn(u32))(program);
    let mut linked = 0;
    proc!("glGetProgramiv", unsafe extern "C" fn(u32, u32, *mut i32))(program, 0x8b82, &mut linked);
    ensure!(linked == 1, "textured triangle program failed to link");
    proc!("glUseProgram", unsafe extern "C" fn(u32))(program);
    let mut buffer = 0;
    proc!("glGenBuffers", unsafe extern "C" fn(i32, *mut u32))(1, &mut buffer);
    proc!("glBindBuffer", unsafe extern "C" fn(u32, u32))(0x8892, buffer);
    let vertices = [-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0];
    proc!(
        "glBufferData",
        unsafe extern "C" fn(u32, isize, *const c_void, u32)
    )(
        0x8892,
        std::mem::size_of_val(&vertices) as isize,
        vertices.as_ptr().cast(),
        0x88e4,
    );
    proc!("glEnableVertexAttribArray", unsafe extern "C" fn(u32))(0);
    proc!(
        "glVertexAttribPointer",
        unsafe extern "C" fn(u32, i32, u32, u8, i32, *const c_void)
    )(0, 2, 0x1406, 0, 0, ptr::null());
    let mut texture = 0;
    proc!("glGenTextures", unsafe extern "C" fn(i32, *mut u32))(1, &mut texture);
    proc!("glBindTexture", unsafe extern "C" fn(u32, u32))(0x0de1, texture);
    let texel = [63u8, 127, 191, 255];
    proc!(
        "glTexImage2D",
        unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void)
    )(
        0x0de1,
        0,
        0x1908,
        1,
        1,
        0,
        0x1908,
        0x1401,
        texel.as_ptr().cast(),
    );
    let texture_parameter = proc!("glTexParameteri", unsafe extern "C" fn(u32, u32, i32));
    texture_parameter(0x0de1, 0x2801, 0x2600);
    texture_parameter(0x0de1, 0x2800, 0x2600);
    proc!("glDisable", unsafe extern "C" fn(u32))(0x0c11);
    proc!("glViewport", unsafe extern "C" fn(i32, i32, i32, i32))(0, 0, 3, 2);
    proc!("glDrawArrays", unsafe extern "C" fn(u32, i32, i32))(0x0004, 0, 3);
    let mut textured_pixels = [0u8; 24];
    read_pixels(
        0,
        0,
        3,
        2,
        0x1908,
        0x1401,
        textured_pixels.as_mut_ptr().cast(),
    );
    let gl_error = proc!("glGetError", unsafe extern "C" fn() -> u32)();
    ensure!(gl_error == 0, "textured draw failed: GL {gl_error:#x}");
    Ok(serde_json::json!({
        "api": "OpenGL ES 2.0", "version": context.version, "renderer": context.renderer,
        "software": true, "webgl_compatibility": true, "robust_initialization": true,
        "robust_access": true, "client_arrays_disabled": true,
        "width": 3, "height": 2, "rgba_bottom_up": pixels, "gl_error": gl_error,
        "invalid_shader_rejected": !invalid_compiled,
        "textured_rgba_bottom_up": textured_pixels,
    }))
}

fn serve_session(directory: &Path, radv: bool) -> Result<()> {
    use obscura_webgl::protocol::{Batch, Command, GL_ERRORS, MAX_REQUEST_BYTES};
    use std::io::{Read, Write};
    #[cfg(target_os = "linux")]
    limits::apply()?;
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    ensure!(
        &header[..4] == b"OGS2" || &header[..4] == b"OGW1" || &header[..4] == b"OGW2",
        "unsupported session protocol"
    );
    let mut width = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let mut height = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let webgl2 = &header[..4] == b"OGW2";
    let webgl = webgl2 || &header[..4] == b"OGW1";
    let flags = if webgl {
        let mut flags = [0; 4];
        input.read_exact(&mut flags)?;
        u32::from_le_bytes(flags)
    } else {
        1
    };
    ensure!(flags <= 7, "invalid WebGL context flags");
    #[cfg(target_os = "linux")]
    if !radv {
        limits::restrict_software_session_affinity();
    }
    ensure!(!radv || webgl, "GPU mode requires a WebGL session");
    let mut context = native::Context::new_with_profile(
        directory,
        width,
        height,
        flags & 1 != 0,
        flags & 2 != 0,
        flags & 4 != 0,
        webgl2,
        radv,
    )?;
    if webgl {
        context.reset_drawing_buffer()?;
    }
    output.write_all(&0u32.to_le_bytes())?;
    output.flush()?;
    let mut pending_errors = 0u8;
    loop {
        let mut size = [0; 4];
        // EOF between frames closes the session; EOF inside a frame is an error.
        if input.read(&mut size[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut size[1..])?;
        let size = u32::from_le_bytes(size) as usize;
        ensure!(size <= MAX_REQUEST_BYTES, "graphics request too large");
        let mut bytes = vec![0; size];
        input.read_exact(&mut bytes)?;
        let batch = Batch::decode(&bytes)?;
        ensure!(
            (batch.width, batch.height) == (width, height),
            "session dimensions differ"
        );
        let response_size = batch.readback_bytes()?
            + batch
                .commands
                .iter()
                .filter(|command| command.reply_bytes(0).is_some())
                .count()
                * 4;
        // The host waits for this whole frame before reporting a successful batch.
        let command_count = batch.commands.len();
        let pixel_bytes = batch.pixel_bytes()?;
        let mut statuses = [0u8; 68];
        output.write_all(&((response_size + command_count + 4) as u32).to_le_bytes())?;
        for (index, command) in batch.commands.into_iter().enumerate() {
            let reply_size = command.reply_bytes(pixel_bytes);
            let result: Result<()> = (|| {
                match command {
                    Command::Clear(color) => context.clear(color)?,
                    Command::Flush => context.flush()?,
                    Command::Finish => context.finish()?,
                    Command::ReadPixels | Command::ReadDrawingBuffer => {
                        let pixels = if matches!(command, Command::ReadDrawingBuffer) {
                            context.read_drawing_buffer()?
                        } else {
                            context.read_pixels()?
                        };
                        output.write_all(&(pixels.len() as u32).to_le_bytes())?;
                        output.write_all(&pixels)?;
                    }
                    Command::CreateShader { id, kind } => context.create_shader(id, kind)?,
                    Command::ShaderSource { id, source } => context.shader_source(id, &source)?,
                    Command::CompileShader(id) => context.compile_shader(id)?,
                    Command::ShaderStatus(id) => {
                        let status = context.shader_status(id)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&u32::from(status).to_le_bytes())?;
                    }
                    Command::DeleteShader(id) => context.delete_shader(id)?,
                    Command::ShaderInfoLog(id) => {
                        let log = context.shader_info_log(id)?;
                        output.write_all(&(log.len() as u32).to_le_bytes())?;
                        output.write_all(&log)?;
                    }
                    Command::CreateProgram(id) => context.create_program(id)?,
                    Command::AttachShader { program, shader } => {
                        context.attach_shader(program, shader)?
                    }
                    Command::DetachShader { program, shader } => {
                        context.detach_shader(program, shader)?
                    }
                    Command::LinkProgram(id) => context.link_program(id)?,
                    Command::ProgramStatus(id) => {
                        let status = context.program_status(id)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&u32::from(status).to_le_bytes())?;
                    }
                    Command::ProgramInfoLog(id) => {
                        let log = context.program_info_log(id)?;
                        output.write_all(&(log.len() as u32).to_le_bytes())?;
                        output.write_all(&log)?;
                    }
                    Command::DeleteProgram(id) => context.delete_program(id)?,
                    Command::UseProgram(id) => context.use_program(id)?,
                    Command::BindAttribLocation {
                        program,
                        index,
                        name,
                    } => context.bind_attrib_location(program, index, &name)?,
                    Command::FenceSync(id) => context.fence_sync(id)?,
                    Command::DeleteSync(id) => context.delete_sync(id)?,
                    Command::ClientWaitSync { id, flags } => {
                        let status = context.client_wait_sync(id, flags)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&status.to_le_bytes())?;
                    }
                    Command::WaitSync(id) => context.wait_sync(id)?,
                    Command::GetSyncParameter { id, pname } => {
                        let value = context.sync_parameter(id, pname)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&value.to_le_bytes())?;
                    }
                    Command::CreateVertexArray(id) => context.create_vertex_array(id)?,
                    Command::BindVertexArray(id) => context.bind_vertex_array(id)?,
                    Command::BindElementBuffer(id) => context.bind_element_buffer(id)?,
                    Command::DeleteVertexArray(id) => context.delete_vertex_array(id)?,
                    Command::CreateBuffer(id) => context.create_buffer(id)?,
                    Command::BufferData { id, data } => context.buffer_data(id, &data)?,
                    Command::IndexBufferData { id, data } => {
                        context.index_buffer_data(id, &data)?
                    }
                    Command::BufferSubData { id, target, offset, data } => {
                        context.buffer_sub_data(id, target, offset, &data)?;
                    }
                    Command::BufferDataTarget { id, target, data } => {
                        context.buffer_data_target(id, target, &data)?;
                    }
                    Command::CopyBufferSubData {
                        src, read_target, dst, write_target, read_offset, write_offset, length,
                    } => context.copy_buffer_sub_data(
                        (src, read_target, read_offset), (dst, write_target, write_offset), length,
                    )?,
                    Command::GetBufferSubData { id, target, offset, length } => {
                        let bytes = context.get_buffer_sub_data(id, target, offset, length)?;
                        output.write_all(&(bytes.len() as u32).to_le_bytes())?;
                        output.write_all(&bytes)?;
                    }
                    Command::DeleteBuffer(id) => context.delete_buffer(id)?,
                    Command::VertexAttribPointer {
                        index,
                        buffer,
                        size,
                        stride,
                        offset,
                    } => context.vertex_attrib_pointer(index, buffer, size, stride, offset)?,
                    Command::VertexAttribPointerTyped { index, buffer, size, kind, normalized, stride, offset } => {
                        context.vertex_attrib_pointer_typed(index, buffer, size, kind, normalized, stride, offset)?;
                    }

                    Command::VertexAttribValue { index, value } => {
                        context.vertex_attrib_value(index, value)?;
                    }
                    Command::CurrentVertexAttrib(index) => {
                        let reply = context.current_vertex_attrib(index)?;
                        output.write_all(&16u32.to_le_bytes())?;
                        for value in reply {
                            output.write_all(&value.to_le_bytes())?;
                        }
                    }
                    Command::EnableVertexAttrib { index, enabled } => {
                        context.enable_vertex_attrib(index, enabled)?
                    }
                    Command::VertexAttribDivisor { index, divisor } => {
                        context.vertex_attrib_divisor(index, divisor)?;
                    }
                    Command::DrawArraysInstanced { mode, first, count, instances } => {
                        context.draw_arrays_instanced(mode, first, count, instances)?;
                    }
                    Command::DrawArrays { mode, first, count } => {
                        context.draw_arrays(mode, first, count)?
                    }
                    Command::DrawElementsInstanced { buffer, mode, count, kind, offset, instances } => {
                        context.draw_indexed(buffer, mode, count, kind, offset, Some(instances))?
                    }
                    Command::DrawElements {
                        buffer,
                        mode,
                        count,
                        kind,
                        offset,
                    } => context.draw_elements(buffer, mode, count, kind, offset)?,
                    Command::CreateTexture(id) => context.create_texture(id)?,
                    Command::BindCubeMap { unit, id } => context.bind_texture(unit, id, true)?,
                    Command::CubeParameter { unit, pname, value } => {
                        context.set_texture_parameter(unit, pname, value, true)?
                    }
                    Command::CubeAllocate { unit, face, size } => context.cube_image(unit, face, size, None)?,
                    Command::CubeImage { unit, face, size, data } => context.cube_image(unit, face, size, Some(&data))?,
                    Command::CubeSubImage { unit, face, x, y, width, height, data } => {
                        context.texture_patch(unit, face, x, y, width, height, &data)?
                    }
                    Command::BindTexture2D { unit, id } => context.bind_texture_2d(unit, id)?,
                    Command::TextureImage2D {
                        unit,
                        width,
                        height,
                        data,
                    } => context.texture_image_2d(unit, width, height, &data)?,
                    Command::TextureSubImage2D {
                        unit,
                        x,
                        y,
                        width,
                        height,
                        data,
                    } => context.texture_sub_image_2d(unit, x, y, width, height, &data)?,
                    Command::GenerateMipmap(unit) => context.generate_mipmap(unit)?,
                    Command::TextureAllocate2D {
                        unit,
                        width,
                        height,
                    } => {
                        context.texture_allocate_2d(unit, width, height)?;
                    }
                    Command::TextureParameter { unit, pname, value } => {
                        context.texture_parameter(unit, pname, value)?
                    }
                    Command::DeleteTexture(id) => context.delete_texture(id)?,
                    Command::Uniform1i {
                        program,
                        name,
                        value,
                    } => context.uniform1i(program, &name, value)?,
                    Command::Uniform4f {
                        program,
                        name,
                        value,
                    } => context.uniform4f(program, &name, value)?,
                    Command::UniformMatrix {
                        program,
                        name,
                        dimension,
                        transpose,
                        value,
                    } => context.uniform_matrix(program, &name, dimension, transpose, &value)?,
                    Command::UniformMatrixWebGL2 {
                        program, name, columns, rows, transpose, value,
                    } => context.uniform_matrix_webgl2(program, &name, columns, rows, transpose, &value)?,
                    Command::Viewport {
                        x,
                        y,
                        width,
                        height,
                    } => context.viewport(x, y, width, height)?,
                    Command::CreateFramebuffer(id) => context.create_framebuffer(id)?,
                    Command::BindFramebuffer(id) => context.bind_framebuffer(id)?,
                    Command::FramebufferTexture2D(texture) => {
                        context.framebuffer_texture_2d(texture)?
                    }
                    Command::FramebufferAttachmentParameter { attachment, pname } => {
                        let value = context.framebuffer_attachment_parameter(attachment, pname)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&value.to_le_bytes())?;
                    }
                    Command::RenderbufferParameter { id, pname } => {
                        let value = context.renderbuffer_parameter(id, pname)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&value.to_le_bytes())?;
                    }
                    Command::FramebufferStatus => {
                        let status = context.framebuffer_status()?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&status.to_le_bytes())?;
                    }
                    Command::DeleteFramebuffer(id) => context.delete_framebuffer(id)?,
                    Command::CreateDepthBuffer(id) => context.create_depth_buffer(id)?,
                    Command::DepthBufferStorage { id, width, height } => {
                        context.depth_buffer_storage(id, width, height)?
                    }
                    Command::TransformFeedbackVaryings { program, mode, names } => {
                        context.set_feedback_varyings(program, mode, names)?;
                    }
                    Command::CreateFeedback(id) => context.create_feedback(id)?,
                    Command::BindFeedback(id) => context.bind_feedback(id)?,
                    Command::DeleteFeedback(id) => context.delete_feedback(id)?,
                    Command::FeedbackBuffer { index, id } => context.feedback_buffer(index, id)?,
                    Command::BeginFeedback(mode) => context.begin_feedback(mode)?,
                    Command::EndFeedback => context.end_feedback()?,
                    Command::PauseFeedback => context.pause_feedback(true)?,
                    Command::ResumeFeedback => context.pause_feedback(false)?,
                    Command::IntegerPointer { index, buffer, size, kind, stride, offset } => {
                        context.integer_pointer(index, buffer, size, kind, stride, offset)?;
                    }
                    Command::CopyTexture2D { unit, source, destination, size } => {
                        context.copy_texture_2d(unit, source, destination, size)?;
                    }
                    Command::DrawBuffers(buffers) => context.draw_buffers(&buffers)?,
                    Command::UniformIndex { program, ref name, block } => {
                        let index = context.uniform_index(program, name, block)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&index.to_le_bytes())?;
                    }
                    Command::UniformProperty { program, index, pname, block } => {
                        let data = context.uniform_property(program, index, pname, block)?;
                        output.write_all(&(data.len() as u32).to_le_bytes())?;
                        output.write_all(&data)?;
                    }
                    Command::UniformBlockBinding { program, index, binding } => {
                        context.uniform_block_binding(program, index, binding)?;
                    }
                    Command::UniformBufferBase { index, id } => context.uniform_buffer(index, id, None)?,
                    Command::UniformBufferRange { index, id, offset, size } => {
                        context.uniform_buffer(index, id, Some((offset, size)))?;
                    }
                    Command::BindTransferBuffer { target, id } => context.bind_transfer_buffer(target, id)?,
                    Command::FeedbackVarying { program, index } => {
                        let reply = context.feedback_varying(program, index)?;
                        output.write_all(&(reply.len() as u32).to_le_bytes())?;
                        output.write_all(&reply)?;
                    }
                    Command::Capability { capability, enabled } => context.capability(capability, enabled)?,
                    Command::ClearStencil(value) => context.clear_stencil(value)?,
                    Command::StencilFunc { face, function, reference, mask } => context.stencil_func(face, function, reference, mask)?,
                    Command::StencilMask { face, mask } => context.stencil_mask(face, mask)?,
                    Command::StencilOp { face, fail, depth_fail, depth_pass } => context.stencil_op(face, fail, depth_fail, depth_pass)?,
                    Command::FramebufferDepthBuffer(id) => context.framebuffer_depth_buffer(id)?,
                    Command::RenderbufferStorage { id, format, width, height } => {
                        context.renderbuffer_storage(id, format, width, height)?;
                    }
                    Command::FramebufferRenderbuffer { attachment, id } => context.framebuffer_renderbuffer(attachment, id)?,
                    Command::DeleteDepthBuffer(id) => context.delete_depth_buffer(id)?,
                    Command::DepthTest(enabled) => context.depth_test(enabled)?,
                    Command::DepthRange(a, b) => context.depth_range(a, b)?,
                    Command::Hint(target, mode) => context.hint(target, mode)?,
                    Command::LineWidth(width) => context.line_width(width)?,
                    Command::PolygonOffset(a, b) => context.polygon_offset(a, b)?,
                    Command::SampleCoverage(value, invert) => context.sample_coverage(value, invert)?,
                    Command::ValidateProgram(id) => context.validate_program(id)?,
                    Command::DepthFunc(value) => context.depth_func(value)?,
                    Command::DepthMask(enabled) => context.depth_mask(enabled)?,
                    Command::ClearDepth(value) => context.clear_depth(value)?,
                    Command::Blend(enabled) => context.blend(enabled)?,
                    Command::BlendFuncSeparate {
                        src_rgb,
                        dst_rgb,
                        src_alpha,
                        dst_alpha,
                    } => {
                        context.blend_func_separate(src_rgb, dst_rgb, src_alpha, dst_alpha)?;
                    }
                    Command::BlendEquationSeparate { rgb, alpha } => {
                        context.blend_equation_separate(rgb, alpha)?
                    }
                    Command::BlendColor(value) => context.blend_color(value)?,
                    Command::ScissorTest(value) => context.scissor_test(value)?,
                    Command::Scissor {
                        x,
                        y,
                        width,
                        height,
                    } => context.scissor(x, y, width, height)?,
                    Command::ColorMask(value) => context.color_mask(value)?,
                    Command::Cull(value) => context.cull(value)?,
                    Command::CullFace(value) => context.cull_face(value)?,
                    Command::FrontFace(value) => context.front_face(value)?,
                    Command::GetParameter(pname) => {
                        let reply = context.parameter(pname)?;
                        output.write_all(&(reply.len() as u32).to_le_bytes())?;
                        output.write_all(&reply)?;
                    }
                    Command::GetUniform { program, ref name } => {
                        let reply = context.uniform_value(program, name)?;
                        output.write_all(&(reply.len() as u32).to_le_bytes())?;
                        output.write_all(&reply)?;
                    }
                    Command::GetAttribLocation { program, ref name }
                    | Command::GetUniformLocation { program, ref name } => {
                        let reply = if matches!(command, Command::GetAttribLocation { .. }) {
                            context.attrib_location(program, name)?
                        } else {
                            context.query_uniform_location(program, name)?
                        };
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&reply.to_le_bytes())?;
                    }
                    Command::ProgramParameter { id, pname }
                    | Command::ShaderParameter { id, pname } => {
                        let reply = if matches!(command, Command::ProgramParameter { .. }) {
                            context.program_parameter(id, pname)?
                        } else {
                            context.shader_parameter(id, pname)?
                        };
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&reply.to_le_bytes())?;
                    }
                    Command::ActiveInfo {
                        program,
                        index,
                        uniform,
                    } => {
                        let reply = context.active_info(program, index, uniform)?;
                        output.write_all(&(reply.len() as u32).to_le_bytes())?;
                        output.write_all(&reply)?;
                    }
                    Command::ShaderPrecision { shader, precision } => {
                        let reply = context.shader_precision(shader, precision)?;
                        output.write_all(&(reply.len() as u32).to_le_bytes())?;
                        output.write_all(&reply)?;
                    }
                    Command::UniformInt {
                        program,
                        name,
                        components,
                        value,
                    } => {
                        context.uniform_int(program, &name, components, &value)?;
                    }
                    Command::UniformUint {
                        program, name, components, value,
                    } => context.uniform_uint(program, &name, components, &value)?,
                    Command::UniformFloat {
                        program,
                        name,
                        components,
                        value,
                    } => context.uniform_float(program, &name, components, &value)?,
                    Command::ClearColor(color) => context.set_clear_color(color)?,
                    Command::ClearMask(mask) => context.clear_mask(mask)?,
                    Command::DepthClearValue(value) => context.depth_clear_value(value)?,
                    Command::Resize {
                        width: new_width,
                        height: new_height,
                    } => {
                        context.resize(new_width, new_height)?;
                        width = new_width;
                        height = new_height;
                    }
                    Command::ResetDrawingBuffer => context.reset_drawing_buffer()?,
                    Command::ReadPixelsRect {
                        x,
                        y,
                        width,
                        height,
                    } => {
                        let reply = context.read_pixels_rect(x, y, width, height)?;
                        output.write_all(&(reply.len() as u32).to_le_bytes())?;
                        output.write_all(&reply)?;
                    }
                    Command::GetError => {
                        let error = if pending_errors == 0 {
                            0
                        } else {
                            let index = pending_errors.trailing_zeros() as usize;
                            pending_errors &= !(1 << index);
                            GL_ERRORS[index]
                        };
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&error.to_le_bytes())?;
                    }
                    Command::TexStorage2D {
                        unit,
                        target,
                        levels,
                        internalformat,
                        width,
                        height,
                    } => context.tex_storage_2d(
                        unit,
                        target,
                        levels,
                        internalformat,
                        width,
                        height,
                    )?,
                    Command::BindFramebufferTarget { target, id } => {
                        context.bind_framebuffer_target(target, id)?
                    }
                    Command::BlitFramebuffer {
                        src,
                        dst,
                        mask,
                        filter,
                    } => context.blit_framebuffer(src, dst, mask, filter)?,
                    Command::BindTextureTarget { unit, target, id } => {
                        context.bind_texture_target(unit, target, id)?
                    }
                    Command::TextureParameterTarget {
                        unit,
                        target,
                        pname,
                        value,
                    } => context.set_texture_parameter_target(unit, target, pname, value)?,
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
                    } => context.tex_image_3d(
                        unit,
                        target,
                        level,
                        internalformat,
                        width,
                        height,
                        depth,
                        format,
                        kind,
                        data.as_deref(),
                    )?,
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
                    } => context.tex_sub_image_3d(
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
                        &data,
                    )?,
                    Command::VertexAttribI4i { index, value } => {
                        context.vertex_attrib_i4i(index, value)?
                    }
                    Command::VertexAttribI4ui { index, value } => {
                        context.vertex_attrib_i4ui(index, value)?
                    }
                    Command::CreateQuery(id) => context.create_query(id)?,
                    Command::DeleteQuery(id) => context.delete_query(id)?,
                    Command::BeginQuery { target, id } => context.begin_query(target, id)?,
                    Command::EndQuery(target) => context.end_query(target)?,
                    Command::GetQueryParameter { id, pname } => {
                        let reply = context.get_query_parameter(id, pname)?;
                        output.write_all(&4u32.to_le_bytes())?;
                        output.write_all(&reply.to_le_bytes())?;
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
                    } => context.tex_image_2d_typed(
                        unit,
                        target,
                        level,
                        internalformat,
                        width,
                        height,
                        format,
                        kind,
                        data.as_deref(),
                    )?,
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
                    } => context.tex_sub_image_2d_typed(
                        unit,
                        target,
                        level,
                        x,
                        y,
                        width,
                        height,
                        format,
                        kind,
                        &data,
                    )?,
                    Command::ReadBuffer(mode) => context.read_buffer(mode)?,
                    Command::FramebufferTexture2DAttachment {
                        target,
                        attachment,
                        textarget,
                        texture,
                        level,
                    } => context.framebuffer_texture_2d_attachment(
                        target,
                        attachment,
                        textarget,
                        texture,
                        level,
                    )?,
                }
                Ok(())
            })();
            if let Err(error) = result {
                let Some(position) = error
                    .downcast_ref::<native::GlError>()
                    .and_then(|error| GL_ERRORS.iter().position(|code| *code == error.0))
                else {
                    return Err(error);
                };
                statuses[index] = position as u8 + 1;
                pending_errors |= 1 << position;
                if let Some(length) = reply_size {
                    // Preserve bounded framing; the supervisor discards failed query data.
                    output.write_all(&(length as u32).to_le_bytes())?;
                    std::io::copy(&mut std::io::repeat(0).take(length as u64), &mut output)?;
                }
            }
        }
        statuses[command_count..command_count + 4].copy_from_slice(b"DONE");
        output.write_all(&statuses[..command_count + 4])?;
        output.flush()?;
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3
        || (args[0] != "--self-test" && args[0] != "--probe" && args[0] != "--session" && args[0] != "--session-radv")
        || args[1] != "--runtime-dir"
    {
        bail!(
            "usage: obscura-webgl-helper (--probe|--self-test|--session|--session-radv) --runtime-dir DIRECTORY"
        );
    }
    if args[0] == "--session" || args[0] == "--session-radv" {
        return serve_session(Path::new(&args[2]), args[0] == "--session-radv");
    }
    let result = if args[0] == "--probe" {
        #[cfg(target_os = "linux")]
        {
            obscura_webgl::probe(
                &std::env::current_exe()?,
                Path::new(&args[2]),
                std::time::Duration::from_secs(10),
            )?
        }
        #[cfg(not(target_os = "linux"))]
        {
            bail!("supervised graphics probes are currently supported only on Linux")
        }
    } else {
        self_test(Path::new(&args[2]))?
    };
    println!("{result}");
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
