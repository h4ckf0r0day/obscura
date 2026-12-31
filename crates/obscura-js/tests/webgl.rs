#![cfg(all(feature = "native-webgl", target_os = "linux"))]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;
use std::collections::BTreeSet;

fn runtime() -> ObscuraJsRuntime {
    assert_eq!(std::env::var("OBSCURA_WEBGL_ENABLE").as_deref(), Ok("1"));
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<html style='margin:0'><body style='margin:0'><canvas id='canvas' width='4' height='4' style='display:block'></canvas></body></html>"));
    runtime.set_viewport(4., 4.);
    runtime.run_page_init();
    runtime
}

fn children() -> BTreeSet<u32> {
    std::fs::read_dir("/proc/self/task")
        .unwrap()
        .flatten()
        .flat_map(|task| {
            std::fs::read_to_string(task.path().join("children"))
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn kill_helpers_and_wait(helpers: &[u32]) {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    for &pid in helpers {
        // Each session owns this unreaped child and its process group. Match
        // Session's teardown so the sandbox worker cannot outlive its launcher.
        assert_eq!(unsafe { kill(-i32::try_from(pid).unwrap(), 9) }, 0);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    for pid in helpers {
        loop {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Ok(stat) => {
                    let state = stat.rsplit_once(") ").unwrap().1.as_bytes()[0];
                    if matches!(state, b'Z' | b'X') {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => panic!("inspect killed helper {pid}: {error}"),
            }
            assert!(
                std::time::Instant::now() < deadline,
                "helper {pid} did not exit"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    // Do not reap here: the runtime still owns the children and verifies cleanup.
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_context_is_lazy_and_exclusive_and_drop_reaps_the_helper() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(() => {
        const c = document.createElement('canvas');
        const ctx = c.getContext('2d'); ctx.fillRect(0,0,1,1);
        return [c.getContext('webgl') === null];
    })()"#
            )
            .unwrap(),
        json!([true])
    );
    assert_eq!(
        children(),
        before,
        "ordinary canvas work started a graphics helper"
    );
    assert_eq!(
        runtime
            .evaluate(
                r#"(() => {
        const c = document.getElementById('canvas'), gl = c.getContext('webgl');
        return [gl instanceof WebGLRenderingContext, c.getContext('webgl') === gl,
            c.getContext('experimental-webgl') === gl, c.getContext('2d') === null,
            gl.canvas === c, gl.drawingBufferWidth, gl.drawingBufferHeight,
            gl.isContextLost(), gl.getError(), gl.getExtension('OBSCURA_nonexistent')];
    })()"#
            )
            .unwrap(),
        json!([true, true, true, true, true, 4, 4, false, 0, null])
    );
    assert_ne!(
        children(),
        before,
        "native context was not backed by a helper process"
    );
    drop(runtime);
    assert_eq!(
        children(),
        before,
        "runtime drop retained the graphics helper"
    );
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn offscreen_canvas_does_not_claim_unbacked_webgl_support() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const canvas = new OffscreenCanvas(1, 1);
        let conversions = 0;
        const id = { toString() { conversions++; return 'webgl'; } };
        return [canvas.getContext('webgl'), canvas.getContext('experimental-webgl'),
            canvas.getContext(id), conversions, canvas.getContext('webgl2'),
            canvas.getContext('2d') !== null];
    })()"#).unwrap(), json!([null, null, null, 1, null, true]));
    assert_eq!(children(), before, "unbacked offscreen contexts started a helper");
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn offscreen_canvas_2d_upload_retains_pixels_and_resets_on_resize() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = document.getElementById('canvas').getContext('webgl');
            const image = new OffscreenCanvas(1, 1);
            const ctx = image.getContext('2d');
            ctx.canvas.height = 2;
            ctx.fillStyle = '#ff0000';
            ctx.fillRect(0, 0, 1, 1);
            ctx.fillStyle = '#00ff00';
            ctx.fillRect(0, 1, 1, 1);
            const t = g.TEXTURE_2D, rgba = g.RGBA, b = g.UNSIGNED_BYTE;
            const tex = g.createTexture();
            g.bindTexture(t, tex);
            g.bindFramebuffer(g.FRAMEBUFFER, g.createFramebuffer());
            g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, t, tex, 0);
            const pixels = () => {
                const out = new Uint8Array(8);
                g.readPixels(0, 0, 1, 2, rgba, b, out);
                return Array.from(out);
            };
            g.texImage2D(t, 0, rgba, rgba, b, image);
            const before = pixels();
            g.pixelStorei(g.UNPACK_FLIP_Y_WEBGL, true);
            g.texSubImage2D(t, 0, 0, 0, rgba, b, image);
            const flipped = pixels();
            image.width = 1;
            g.texSubImage2D(t, 0, 0, 0, rgba, b, image);
            let forged = false;
            try { g.texImage2D(t, 0, rgba, rgba, b, Object.create(image)); }
            catch (e) { forged = e instanceof TypeError; }
            return [ctx.canvas === image, image.height, ctx === image.getContext('2d'),
                before, flipped, pixels(), forged, g.getError(), g.isContextLost()];
        })()
    "#).unwrap(), json!([true, 2, true, [255,0,0,255,0,255,0,255],
        [0,255,0,255,255,0,0,255], [0,0,0,0,0,0,0,0], true, 0, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_clear_and_read_pixels_match_the_canvas_presentation() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl', {preserveDrawingBuffer:true});
        gl.clearColor(0,1,0,1); gl.clear(gl.COLOR_BUFFER_BIT);
        const pixels = new Uint8Array(4); gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        gl.enable(0xdead); const invalid = gl.getError();
        return [Array.from(pixels),invalid,gl.getError(),Array.from(gl.getParameter(gl.VIEWPORT)),
            gl.getParameter(gl.MAX_TEXTURE_SIZE) >= 64,gl.getSupportedExtensions().every(x => gl.getExtension(x) !== null)];
    })()"#).unwrap(), json!([[0,255,0,255],0x0500,0,[0,0,4,4],true,true]));
    let region = obscura_js::CaptureRegion::new(0., 0., 4., 4., 1.);
    let (width, height, pixels) = runtime
        .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
        .unwrap();
    assert_eq!((width, height), (4, 4));
    assert_eq!(pixels, [0, 255, 0, 255].repeat(16));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_read_pixels_converts_arguments_and_preserves_clipped_bytes() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl');
        gl.clearColor(1,0,0,1); gl.clear(gl.COLOR_BUFFER_BIT);
        const pixels = new Uint8Array(8).fill(17), order = [];
        const arg = value => ({valueOf() { order.push(value); return value; }});
        gl.readPixels(arg(-1.5),arg(0),arg('2'),arg(1.9),arg(gl.RGBA),arg(gl.UNSIGNED_BYTE),pixels);
        const result = [order, Array.from(pixels), gl.getError()];
        pixels.fill(17);
        gl.readPixels(4,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        result.push(Array.from(pixels), gl.getError());
        gl.readPixels(4,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels.subarray(0,3));
        result.push(gl.getError());
        gl.readPixels(0,0,1,1,gl.RGB,gl.UNSIGNED_BYTE,pixels);
        result.push(gl.getError());
        gl.readPixels(0,0,1,1,0xdead,gl.UNSIGNED_BYTE,pixels);
        result.push(gl.getError(), Array.from(pixels));
        const marker = {};
        try { gl.readPixels({valueOf(){throw marker}},0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,{}); }
        catch (error) { result.push(error === marker); }
        return result;
    })()"#).unwrap(), json!([
        [-1.5,0,"2",1.9,6408,5121], [17,17,17,17,255,0,0,255], 0,
        [17,17,17,17,17,17,17,17], 0, 0x0502, 0x0502, 0x0500,
        [17,17,17,17,17,17,17,17], true
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_read_pixels_clips_to_current_attachment_with_padded_rows() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl');
        gl.bindFramebuffer(gl.FRAMEBUFFER,gl.createFramebuffer());
        gl.pixelStorei(gl.PACK_ALIGNMENT,8);
        const bytes = new Uint8ClampedArray(48), dest = bytes.subarray(2,46);
        function read(x,y) {
            bytes.fill(17);
            gl.readPixels(x,y,3,3,gl.RGBA,gl.UNSIGNED_BYTE,dest);
            return [gl.getError(), Array.from(bytes.keys()).filter(i => bytes[i] !== 17)];
        }
        const result = [read(8,8)];
        const texture = gl.createTexture();
        gl.bindTexture(gl.TEXTURE_2D,texture);
        gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,1,1,0,gl.RGBA,gl.UNSIGNED_BYTE,null);
        gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);
        gl.clearColor(0,1,0,1); gl.clear(gl.COLOR_BUFFER_BIT);
        result.push(read(-1,-1), Array.from(bytes.subarray(22,26)));
        const buffer = gl.createRenderbuffer();
        gl.bindRenderbuffer(gl.RENDERBUFFER,buffer);
        gl.renderbufferStorage(gl.RENDERBUFFER,gl.RGBA4,1,2);
        gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.RENDERBUFFER,buffer);
        gl.clear(gl.COLOR_BUFFER_BIT);
        result.push(read(0,0));
        gl.bindFramebuffer(gl.FRAMEBUFFER,null);
        gl.clear(gl.COLOR_BUFFER_BIT);
        result.push(read(3,3));
        return result;
    })()"#).unwrap(), json!([
        [0x0506,[]], [0,[22,23,24,25]], [0,255,0,255],
        [0,[2,3,4,5,18,19,20,21]], [0,[2,3,4,5]]
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_read_pixels_borrowed_across_realms_uses_owner_bounds() {
    let mut runtime = runtime();
    runtime.set_url("http://example.com/");
    let frame = obscura_js::frame::FrameRealm::new(
        &mut runtime,
        77,
        0,
        "http://example.com/frame",
        "<html><body><canvas id='canvas' width='1' height='1'></canvas></body></html>",
    ).unwrap();
    frame.evaluate(&mut runtime, r#"(() => {
        globalThis.childGL = document.getElementById('canvas').getContext('webgl', {preserveDrawingBuffer:true});
        childGL.clearColor(0,1,0,1);
        childGL.clear(childGL.COLOR_BUFFER_BIT);
        return true;
    })()"#).unwrap();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl = __obscura_frameObjects[77].window.childGL;
        const dest = new Uint8Array(8).fill(17);
        WebGLRenderingContext.prototype.readPixels.call(gl,0,0,2,1,gl.RGBA,gl.UNSIGNED_BYTE,dest);
        return [gl.getError(),Array.from(dest)];
    })()"#).unwrap(), json!([0,[0,255,0,255,17,17,17,17]]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_compiles_real_shaders_draws_a_triangle_and_reports_invalid_source() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl', {preserveDrawingBuffer:true});
        const vertex = gl.createShader(gl.VERTEX_SHADER);
        gl.shaderSource(vertex,'attribute vec2 position; void main(){gl_Position=vec4(position,0.,1.);}');
        gl.compileShader(vertex);
        const fragment = gl.createShader(gl.FRAGMENT_SHADER);
        gl.shaderSource(fragment,'precision mediump float; uniform vec4 color; void main(){gl_FragColor=color;}');
        gl.compileShader(fragment);
        const program = gl.createProgram();gl.attachShader(program,vertex);gl.attachShader(program,fragment);gl.linkProgram(program);gl.useProgram(program);
        const position = gl.getAttribLocation(program,'position'), color = gl.getUniformLocation(program,'color');
        const buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
        gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);
        gl.vertexAttribPointer(position,2,gl.FLOAT,false,0,0);gl.enableVertexAttribArray(position);
        gl.uniform4f(color,1,0,0,1);gl.drawArrays(gl.TRIANGLES,0,3);
        const pixels=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        const bad=gl.createShader(gl.FRAGMENT_SHADER);gl.shaderSource(bad,'not valid GLSL');gl.compileShader(bad);
        return [gl.getShaderParameter(vertex,gl.COMPILE_STATUS),gl.getShaderParameter(fragment,gl.COMPILE_STATUS),
            gl.getProgramParameter(program,gl.LINK_STATUS),Array.from(pixels),gl.getShaderParameter(bad,gl.COMPILE_STATUS),
            gl.getShaderInfoLog(bad).length>0,gl.getUniformLocation(program,'missing') === null,
            gl.getAttribLocation(program,'missing'),gl.getError()];
    })()"#).unwrap(), json!([true,true,true,[255,0,0,255],false,true,true,-1,0]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_texture_updates_validate_bounds_and_preserve_other_pixels() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const texture=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,texture);
        gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,2,2,0,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array([
            255,0,0,255,255,0,0,255,255,0,0,255,255,0,0,255]));
        const fb=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,fb);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);
        gl.texSubImage2D(gl.TEXTURE_2D,0,1,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array([0,255,0,255,0,0,255,255]));
        const pixels=new Uint8Array(16);gl.readPixels(0,0,2,2,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        gl.texSubImage2D(gl.TEXTURE_2D,0,2,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array(4));
        return [gl.checkFramebufferStatus(gl.FRAMEBUFFER),Array.from(pixels),gl.getError(),gl.getError()];
    })()"#).unwrap(), json!([0x8cd5,[255,0,0,255,0,255,0,255,255,0,0,255,0,0,255,255],0x0501,0]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_canvas_and_image_data_uploads_preserve_pixels_and_unpack_state() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl');
        const texture = gl.createTexture(), target = gl.TEXTURE_2D;
        gl.bindTexture(target, texture);
        gl.texImage2D(target, 0, gl.RGBA, 1, 2, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
        gl.bindFramebuffer(gl.FRAMEBUFFER, gl.createFramebuffer());
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, target, texture, 0);
        const out = [];
        function read() {
            const p = new Uint8Array(8);
            gl.readPixels(0, 0, 1, 2, gl.RGBA, gl.UNSIGNED_BYTE, p);
            out.push([gl.getError(), Array.from(p)]);
        }
        function upload(source, sub = false) {
            if (sub) gl.texSubImage2D(target, 0, 0, 0, gl.RGBA, gl.UNSIGNED_BYTE, source);
            else gl.texImage2D(target, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
            read();
        }
        const data = new Uint8ClampedArray(16).subarray(4, 12);
        data.set([255,0,0,128,0,255,0,255]);
        const image = new ImageData(data, 1, 2);
        upload(image);
        gl.texImage2D(target, 0, gl.RGBA, 1, 2, 0, gl.RGBA, gl.UNSIGNED_BYTE, data);
        read();
        const src = document.createElement('canvas');
        src.width = 1; src.height = 2;
        upload(src);
        const ctx = src.getContext('2d');
        ctx.fillStyle = 'red'; ctx.fillRect(0, 0, 1, 1);
        ctx.fillStyle = 'blue'; ctx.fillRect(0, 1, 1, 1);
        upload(src, true);
        gl.pixelStorei(gl.UNPACK_ALIGNMENT, 8);
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
        gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
        upload(src);
        upload(image, true);
        const copy = ctx.getImageData(0, 0, 1, 2);
        upload(copy, true);
        upload(ctx.createImageData(copy), true);
        out.push(Array.from(data));
        const other = document.createElement('canvas');
        other.width = 1; other.height = 2;
        const gl2 = other.getContext('webgl');
        gl2.clearColor(0, 1, 1, 1); gl2.clear(gl2.COLOR_BUFFER_BIT);
        gl2.enable(gl2.SCISSOR_TEST); gl2.scissor(0, 1, 1, 1);
        gl2.clearColor(0, 0.25, 0, 0.5); gl2.clear(gl2.COLOR_BUFFER_BIT);
        gl2._snapshotForCanvas = () => { throw Error("Author method called") };
        upload(other);
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
        gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
        upload(other);
        src.width = 0;
        gl.texImage2D(target, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, src);
        out.push(gl.getError());
        try { upload({width: 1, height: 2, data}); } catch (e) { out.push(e.name); }
        read();
        return out;
    })()"#).unwrap();
    assert_eq!(actual, json!([
        [0, [255,0,0,128,0,255,0,255]],
        [0, [255,0,0,128,0,255,0,255]],
        [0, [0,0,0,0,0,0,0,0]],
        [0, [255,0,0,255,0,0,255,255]],
        [0, [0,0,255,255,255,0,0,255]],
        [0, [0,255,0,255,128,0,0,128]],
        [0, [0,0,255,255,255,0,0,255]],
        [0, [0,0,0,0,0,0,0,0]],
        [255,0,0,128,0,255,0,255],
        [0, [0,255,255,255,0,64,0,128]],
        [0, [0,128,0,128,0,255,255,255]],
        0x0501, "TypeError",
        [0, [0,128,0,128,0,255,255,255]],
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_texture_overloads_validate_source_brand_and_format_before_upload() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl');
        const t = gl.TEXTURE_2D, f = gl.RGBA, b = gl.UNSIGNED_BYTE;
        const image = new ImageData(1, 1);
        image.data.set([1, 2, 3, 4]);
        const out = {};
        function test(key, fn) {
            try { fn(); out[key] = gl.getError(); }
            catch (e) { out[key] = [e.name, gl.getError()]; }
        }
        const upload = x => gl.texImage2D(t, 0, f, f, b, x);
        test('unboundObject', () => upload({}));
        const texture = gl.createTexture();
        gl.bindTexture(t, texture);
        test('extra', () => gl.texImage2D(t, 0, f, 1, 1, 0, f, b, null, 1n));
        test('nullSubimage', () => gl.texSubImage2D(t, 0, 0, 0, 1, 1, f, b, null));
        test('imageMismatch', () => gl.texImage2D(t, 0, gl.RGB, f, b, image));
        test('arrayMismatch', () => gl.texImage2D(t, 0, gl.RGB, 1, 1, 0, f, b, image.data));
        test('reverseMismatch', () => gl.texImage2D(t, 0, f, gl.RGB, b, image));
        test('unknown', () => gl.texImage2D(t, 0, 0xdead, f, b, image));
        const fake = Object.create(ImageData.prototype, {
            width: {value: 1}, height: {value: 1}, data: {value: image.data}
        });
        test('fake', () => upload(fake));
        for (const key of ['width', 'height', 'data']) {
            Object.defineProperty(image, key, {get() { throw Error('author getter'); }});
        }
        test('shadow', () => upload(image));
        gl.bindFramebuffer(gl.FRAMEBUFFER, gl.createFramebuffer());
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, t, texture, 0);
        const pixels = new Uint8Array(4);
        gl.readPixels(0, 0, 1, 1, f, b, pixels);
        out.pixels = Array.from(pixels);
        out.error = gl.getError();
        return out;
    })()"#).unwrap();
    assert_eq!(actual, json!({
        "unboundObject": ["TypeError", 0], "extra": 0, "nullSubimage": 0x0501,
        "imageMismatch": 0x0502, "arrayMismatch": 0x0502, "reverseMismatch": 0x0502,
        "unknown": 0x0501, "fake": ["TypeError", 0], "shadow": 0,
        "pixels": [1, 2, 3, 4], "error": 0,
    }));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_texture_upload_larger_than_one_message_reaches_the_framebuffer() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const texture=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,texture);
        const pixels=new Uint8Array(256*256*4);
        for(let i=0;i<pixels.length;i+=4){pixels[i]=255;pixels[i+3]=255;}
        const subarray = Uint8Array.prototype.subarray;
        Uint8Array.prototype.subarray = () => { throw Error("Author method called during upload"); };
        try {
            gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,256,256,0,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        } finally {
            Uint8Array.prototype.subarray = subarray;
        }
        const uploadError=gl.getError();
        const fb=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,fb);
        gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);
        const readback=new Uint8Array(4);
        gl.readPixels(255,255,1,1,gl.RGBA,gl.UNSIGNED_BYTE,readback);
        return [gl.getParameter(gl.MAX_TEXTURE_SIZE)>=256,uploadError,
            gl.checkFramebufferStatus(gl.FRAMEBUFFER),Array.from(readback),gl.getError()];
    })()"#).unwrap(), json!([true,0,0x8cd5,[255,0,0,255],0]));
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl2_syncs_are_context_local_and_visible_after_a_task() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.evaluate(r#"(() => {
            const gl = globalThis.syncGL = document.getElementById('canvas').getContext('webgl2');
            const other = document.createElement('canvas').getContext('webgl2');
            const first = gl.fenceSync(0, 0), badCondition = gl.getError();
            const second = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 1), badFlags = gl.getError();
            gl.clear(gl.COLOR_BUFFER_BIT);
            const fence = globalThis.syncFence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
            gl.waitSync(fence, 0, gl.TIMEOUT_IGNORED);
            const poll = gl.clientWaitSync(fence, gl.SYNC_FLUSH_COMMANDS_BIT, 0);
            globalThis.pollFence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
            gl.finish();
            return [
                first, badCondition, second, badFlags, gl.getParameter(gl.MAX_CLIENT_WAIT_TIMEOUT_WEBGL),
                fence instanceof WebGLSync, gl.isSync(fence), gl.isSync(null), other.isSync(fence),
                other.getSyncParameter(fence, gl.SYNC_FLAGS), other.getError(),
                gl.getSyncParameter(fence, gl.OBJECT_TYPE), gl.getSyncParameter(fence, gl.SYNC_CONDITION),
                gl.getSyncParameter(fence, gl.SYNC_FLAGS), gl.getSyncParameter(fence, gl.SYNC_STATUS),
                poll, gl.getError(), gl.clientWaitSync(fence, 0, 1), gl.getError(),
                gl.clientWaitSync(fence, 2, 0), gl.getError(),
                gl.getSyncParameter(fence, 0), gl.getError()
            ];
        })()"#).unwrap(),
        json!([null, 0x0500, null, 0x0501, 0, true, true, false, false, null, 0x0502,
               0x9116, 0x9117, 0, 0x9118, 0x911b, 0, 0x911d, 0x0502, 0x911d, 0x0502, null, 0x0500])
    );
    runtime.run_event_loop_bounded(50).await.unwrap();
    assert_eq!(
        runtime.evaluate(r#"(() => {
            const gl = syncGL, fence = syncFence;
            const status = gl.getSyncParameter(fence, gl.SYNC_STATUS);
            const poll = gl.clientWaitSync(fence, 0, 0);
            const direct = gl.clientWaitSync(pollFence, 0, 0);
            gl.deleteSync(pollFence);
            gl.waitSync(fence, 0, 0);
            const badTimeout = gl.getError();
            gl.deleteSync(fence);
            gl.deleteSync(fence);
            gl.deleteSync(null);
            return [status, poll, direct, badTimeout, gl.isSync(fence), gl.getError(),
                gl.clientWaitSync(fence, 0, 0), gl.getError()];
        })()"#).unwrap(),
        json!([0x9119, 0x911a, 0x911a, 0x0501, false, 0, 0x911d, 0x0502])
    );
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_collected_fences_release_slots_without_invalidating_live_syncs() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.evaluate(r#"(() => {
            const gl = globalThis.syncGL = document.getElementById('canvas').getContext('webgl2');
            const kept = globalThis.syncs = Array.from({length: 512},
                () => gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0));
            const full = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0) === null;
            const allValid = kept.every(Boolean);
            kept.length = 1;
            return [allValid, full, gl.getError()];
        })()"#).unwrap(),
        json!([true, true, 0x0505])
    );
    runtime.collect_garbage();
    assert_eq!(
        runtime.evaluate(r#"(() => {
            const gl = syncGL;
            const replacement = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
            const live = gl.getSyncParameter(syncs[0], gl.OBJECT_TYPE);
            gl.deleteSync(syncs[0]);
            const lost = gl.getExtension('WEBGL_lose_context');
            const ok = [live, gl.isSync(replacement), gl.getError()];
            lost.loseContext();
            const invalid = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
            return [...ok, invalid instanceof WebGLSync, gl.isSync(invalid), gl.isSync(replacement)];
        })()"#).unwrap(),
        json!([0x9116, true, 0, true, false, false])
    );
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_objects_reject_cross_context_and_deleted_use() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const other=document.createElement('canvas');other.width=1;other.height=1;
        const second=other.getContext('webgl');
        const buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
        second.bindBuffer(second.ARRAY_BUFFER,buffer); const foreign=second.getError();
        let fake=false;try { gl.bindBuffer(gl.ARRAY_BUFFER,{}); } catch(e) { fake=e instanceof TypeError; }
        gl.deleteBuffer(buffer); gl.bindBuffer(gl.ARRAY_BUFFER,buffer);const deleted=gl.getError();
        gl.deleteBuffer(buffer);const repeated=gl.getError();
        return [buffer instanceof WebGLBuffer,foreign,fake,deleted,repeated,gl.isBuffer(buffer),second.isContextLost()];
    })()"#).unwrap(),json!([true,0x0502,true,0x0502,0,false,false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_resize_preserves_context_objects_and_state_but_clears_pixels() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const c=document.getElementById('canvas'),gl=c.getContext('webgl',{preserveDrawingBuffer:true});
        const buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([1,2,3]),gl.STATIC_DRAW);
        gl.viewport(1,1,2,2);gl.clearColor(1,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);
        c.width=3;c.height=2;
        const pixels=new Uint8Array(4);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        return [c.getContext('webgl')===gl,gl.isContextLost(),gl.isBuffer(buffer),gl.getParameter(gl.ARRAY_BUFFER_BINDING)===buffer,
            Array.from(gl.getParameter(gl.VIEWPORT)),Array.from(gl.getParameter(gl.COLOR_CLEAR_VALUE)),
            gl.drawingBufferWidth,gl.drawingBufferHeight,Array.from(pixels),gl.getError()];
    })()"#).unwrap(),json!([true,false,true,true,[1,1,2,2],[1,0,0,1],3,2,[0,0,0,0],0]));
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_retired_frame_loses_context_without_touching_parent_canvas() {
    let mut runtime = runtime();
    runtime.set_url("http://example.com/");
    runtime.evaluate(r#"(() => {
        globalThis.parentGL=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true});
        parentGL.clearColor(0,1,0,1);parentGL.clear(parentGL.COLOR_BUFFER_BIT);
    })()"#).unwrap();
    let frame = obscura_js::frame::FrameRealm::new(
        &mut runtime,
        77,
        0,
        "http://example.com/frame",
        "<html><body><canvas id='canvas' width='4' height='4'></canvas></body></html>",
    )
    .unwrap();
    assert_eq!(
        frame
            .evaluate(
                &mut runtime,
                r#"(() => {
        globalThis.childCanvas=document.getElementById('canvas');
        globalThis.childGL=childCanvas.getContext('webgl',{preserveDrawingBuffer:true});
        return !!childGL;
    })()"#
            )
            .unwrap(),
        json!(true)
    );
    runtime
        .evaluate(
            r#"(() => {
        globalThis.retainedGL=__obscura_frameObjects[77].window.childGL;
        globalThis.retainedCanvas=__obscura_frameObjects[77].window.childCanvas;
    })()"#,
        )
        .unwrap();
    drop(frame);
    assert_eq!(runtime.evaluate(r#"(() => {
        retainedGL.clearColor(1,0,0,1);retainedGL.clear(retainedGL.COLOR_BUFFER_BIT);
        const pixels=new Uint8Array(4);parentGL.readPixels(0,0,1,1,parentGL.RGBA,parentGL.UNSIGNED_BYTE,pixels);
        return [retainedGL.isContextLost(),retainedGL.getError(),retainedGL.getError(),Array.from(pixels),parentGL.getError()];
    })()"#).unwrap(),json!([true,0x9242,0,[0,255,0,255],0]));
    runtime.run_event_loop_bounded(20).await.unwrap();
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_typed_texture_unpack_transforms_preserve_the_input() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const t=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,t);
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL,true);gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL,true);
        const input=new Uint8Array([200,40,10,128,20,80,240,64]);
        gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,1,2,0,gl.RGBA,gl.UNSIGNED_BYTE,input);
        const f=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,f);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,t,0);
        const first=new Uint8Array(8);gl.readPixels(0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,first);
        const update=new Uint8Array([100,20,10,128,40,80,200,64]);
        gl.texSubImage2D(gl.TEXTURE_2D,0,0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,update);
        const second=new Uint8Array(8);gl.readPixels(0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,second);
        return [Array.from(first),Array.from(second),Array.from(input),Array.from(update),gl.getError()];
    })()"#).unwrap(),json!([[5,20,60,64,100,20,5,128],[10,20,50,64,50,10,5,128],
        [200,40,10,128,20,80,240,64],[100,20,10,128,40,80,200,64],0]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_deleted_attached_shader_stays_usable_until_detached() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const s=gl.createShader(gl.VERTEX_SHADER),p=gl.createProgram();
        gl.shaderSource(s,'void main(){gl_Position=vec4(0.,0.,0.,1.);}');gl.compileShader(s);
        gl.attachShader(p,s);gl.deleteShader(s);
        const retained=[gl.isShader(s),gl.getShaderParameter(s,gl.DELETE_STATUS),gl.getShaderParameter(s,gl.COMPILE_STATUS)];
        gl.compileShader(s);retained.push(gl.getError());gl.detachShader(p,s);
        const dead=[gl.isShader(s),gl.getShaderParameter(s,gl.DELETE_STATUS),gl.getError(),gl.getShaderInfoLog(s),gl.getError()];
        gl.clearColor(NaN,0,0,1);gl.clearDepth(NaN);
        return [retained,dead,Array.from(gl.getParameter(gl.COLOR_CLEAR_VALUE)),gl.getParameter(gl.DEPTH_CLEAR_VALUE),gl.getError(),gl.isContextLost()];
    })()"#).unwrap(),json!([[true,true,true,0],[false,null,0x0501,null,0x0501],[0,0,0,1],0,0,false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_borrowed_canvas_attribute_resize_clears_presented_pixels_immediately() {
    let mut runtime = runtime();
    runtime.evaluate(r#"(() => {
        const c=document.getElementById('canvas'),gl=c.getContext('webgl',{preserveDrawingBuffer:true});
        gl.clearColor(0,1,0,1);gl.clear(gl.COLOR_BUFFER_BIT);
    })()"#).unwrap();
    let region = obscura_js::CaptureRegion::new(0., 0., 4., 4., 1.);
    let (_, _, before) = runtime
        .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
        .unwrap();
    assert_eq!(before, [0, 255, 0, 255].repeat(16));
    runtime
        .evaluate(
            "Element.prototype.setAttribute.call(document.getElementById('canvas'),'width','4')",
        )
        .unwrap();
    let (_, _, after) = runtime
        .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
        .unwrap();
    assert_eq!(
        after, [255; 64],
        "same-size attribute assignment retained old WebGL pixels"
    );
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_preserve_drawing_buffer_clears_after_composition_not_microtasks() {
    for preserve in [false, true] {
        let mut runtime = runtime();
        let source=r#"(() => {
            globalThis.gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:PRESERVE});
            globalThis.readPixel=()=>{const p=new Uint8Array(4);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,p);return Array.from(p)};
            gl.clearColor(0,1,0,1);gl.clear(gl.COLOR_BUFFER_BIT);
            Promise.resolve().then(()=>{
                globalThis.afterMicrotask=readPixel();gl.flush();globalThis.afterFlush=readPixel();
                gl.finish();globalThis.afterFinish=readPixel();
            });
        })()"#.replace("PRESERVE",if preserve {"true"} else {"false"});
        runtime.execute_script("presentation", &source).unwrap();
        runtime.run_event_loop_bounded(20).await.unwrap();
        assert_eq!(
            runtime
                .evaluate("[afterMicrotask,afterFlush,afterFinish,gl.getError()]")
                .unwrap(),
            json!([[0, 255, 0, 255], [0, 255, 0, 255], [0, 255, 0, 255], 0]),
            "preserve={preserve}"
        );
        let region = obscura_js::CaptureRegion::new(0., 0., 4., 4., 1.);
        let (_, _, pixels) = runtime
            .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
            .unwrap();
        assert_eq!(pixels, [0, 255, 0, 255].repeat(16));
        let expected = if preserve {
            json!([0, 255, 0, 255])
        } else {
            json!([0, 0, 0, 0])
        };
        assert_eq!(
            runtime.evaluate("readPixel()").unwrap(),
            expected,
            "preserve={preserve}"
        );
    }
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_flush_and_finish_preserve_bindings_and_pending_errors() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"
        (() => {
            const g = document.getElementById("canvas").getContext("webgl");
            const fb = g.createFramebuffer();
            g.bindFramebuffer(g.FRAMEBUFFER, fb);
            // Synchronizing is valid even though a draw or read here would fail.
            const out = [g.flush() === undefined, g.finish() === undefined, g.getError()];
            g.clear(g.COLOR_BUFFER_BIT);
            g.flush();
            g.finish();
            out.push(g.getParameter(g.FRAMEBUFFER_BINDING) === fb,
                g.getError() === g.INVALID_FRAMEBUFFER_OPERATION, g.getError(), g.isContextLost());
            return out;
        })()
    "#).unwrap();
    assert_eq!(result, json!([true, true, 0, true, true, 0, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_invalid_draw_bounds_and_blend_values_do_not_lose_the_context() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true});
        const shader=(type,text)=>{const s=gl.createShader(type);gl.shaderSource(s,text);gl.compileShader(s);return s};
        const program=gl.createProgram();
        gl.attachShader(program,shader(gl.VERTEX_SHADER,'attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}'));
        gl.attachShader(program,shader(gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(1.,0.,0.,1.);}'));
        gl.linkProgram(program);gl.useProgram(program);
        const vertices=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,vertices);
        gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);
        const pos=gl.getAttribLocation(program,'p');gl.vertexAttribPointer(pos,2,gl.FLOAT,false,0,0);gl.enableVertexAttribArray(pos);
        const indices=gl.createBuffer();gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,indices);
        gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint8Array([0]),gl.STATIC_DRAW);
        const result=[];
        gl.drawElements(gl.TRIANGLES,3,gl.UNSIGNED_BYTE,0);result.push(gl.getError(),gl.isContextLost());
        gl.blendFuncSeparate(gl.ONE,gl.SRC_ALPHA_SATURATE,gl.ONE,gl.ZERO);result.push(gl.getError(),gl.isContextLost());
        gl.drawArrays(gl.TRIANGLES,0,0x80000000);result.push(gl.getError(),gl.isContextLost());
        gl.drawArrays(gl.TRIANGLES,0x80000000,1);result.push(gl.getError(),gl.isContextLost());
        gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint8Array([0,1,2]),gl.STATIC_DRAW);
        gl.drawElements(gl.TRIANGLES,3,gl.UNSIGNED_BYTE,0);
        const pixel=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
        return [result,Array.from(pixel),gl.getError()];
    })()"#).unwrap(),json!([[0x0502,false,0x0500,false,0x0501,false,0x0501,false],[255,0,0,255],0]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_alpha_false_starts_with_an_opaque_black_drawing_surface() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl',{alpha:false,depth:false});
        return [gl.getContextAttributes().alpha,gl.getContextAttributes().depth,gl.getParameter(gl.ALPHA_BITS),gl.getError()];
    })()"#).unwrap(),json!([false,false,0,0]));
    let region = obscura_js::CaptureRegion::new(0., 0., 4., 4., 1.);
    let (_, _, pixels) = runtime
        .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
        .unwrap();
    assert_eq!(pixels, [0, 0, 0, 255].repeat(16));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_premultiplied_rgb_above_alpha_preserves_additive_color_when_presented() {
    for premultiplied in [false, true] {
        let mut runtime = runtime();
        let source=r#"(() => {
            document.body.style.background='#0000ff';
            const gl=document.getElementById('canvas').getContext('webgl',{premultipliedAlpha:PREMULTIPLIED});
            gl.clearColor(1,0,0,0.5);gl.clear(gl.COLOR_BUFFER_BIT);
        })()"#.replace("PREMULTIPLIED",if premultiplied {"true"} else {"false"});
        runtime.evaluate(&source).unwrap();
        let region = obscura_js::CaptureRegion::new(0., 0., 4., 4., 1.);
        let (_, _, pixels) = runtime
            .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
            .unwrap();
        let expected = if premultiplied {
            [255, 0, 127, 255]
        } else {
            [128, 0, 127, 255]
        };
        assert_eq!(
            pixels,
            expected.repeat(16),
            "premultipliedAlpha={premultiplied}"
        );
    }
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_context_budget_is_shared_by_frames_and_released_on_frame_drop() {
    let mut runtime = runtime();
    runtime.set_url("http://example.com/");
    assert_eq!(
        runtime
            .evaluate(
                r#"(() => {
        globalThis.contexts=[];
        for(let i=0;i<3;i++) {
            const c=document.createElement('canvas');c.width=1;c.height=1;
            contexts.push(c.getContext('webgl'));
        }
        return contexts.every(Boolean);
    })()"#
            )
            .unwrap(),
        json!(true)
    );
    let frame = obscura_js::frame::FrameRealm::new(
        &mut runtime,
        78,
        0,
        "http://example.com/frame",
        "<html><body><canvas id='canvas' width='1' height='1'></canvas></body></html>",
    )
    .unwrap();
    assert_eq!(
        frame
            .evaluate(
                &mut runtime,
                r#"(() => {
        globalThis.childGL=document.getElementById('canvas').getContext('webgl');
        const extra=document.createElement('canvas');extra.width=1;extra.height=1;
        return [!!childGL,extra.getContext('webgl')===null];
    })()"#
            )
            .unwrap(),
        json!([true, true])
    );
    drop(frame);
    assert_eq!(
        runtime
            .evaluate(
                r#"(() => {
        const extra=document.createElement('canvas');extra.width=1;extra.height=1;
        const gl=extra.getContext('webgl');
        const overflow=document.createElement('canvas');overflow.width=1;overflow.height=1;
        return [!!gl,contexts.every(c=>!c.isContextLost()),overflow.getContext('webgl')===null];
    })()"#
            )
            .unwrap(),
        json!([true, true, true])
    );
    runtime.run_event_loop_bounded(20).await.unwrap();
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_image_uploads_and_subimages_use_decoded_pixels_and_unpack_flags() {
    let mut runtime = runtime();
    let result = runtime.evaluate_for_cdp(r#"(async () => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const texture=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,texture);
        const image=new Image();
        image.src='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAACCAYAAACZgbYnAAAAEklEQVR4nGM4ocHVwCAS8MEBAA74Aw89gdiZAAAAAElFTkSuQmCC';
        await image.decode();
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL,true);
        gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL,true);
        gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,image);
        const framebuffer=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,framebuffer);
        gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);
        const pixels=new Uint8Array(8);gl.readPixels(0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        const first=Array.from(pixels);
        gl.texSubImage2D(gl.TEXTURE_2D,0,0,0,gl.RGBA,gl.UNSIGNED_BYTE,image);
        gl.readPixels(0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        const second=Array.from(pixels),error=gl.getError();
        gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,new Image());
        return [first,second,error,gl.getError(),gl.isContextLost()];
    })()"#,true,true).await.unwrap().value.unwrap();
    assert_eq!(
        result,
        json!([
            [5, 20, 60, 64, 100, 20, 5, 128],
            [5, 20, 60, 64, 100, 20, 5, 128],
            0,
            0x0501,
            false
        ])
    );
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_texture_upload_accepts_image_bitmap_and_detached_cross_document_images() {
    let mut runtime = runtime();
    let result = runtime.evaluate_for_cdp(r#"(async () => {
        const gl = document.getElementById('canvas').getContext('webgl');
        const t = gl.TEXTURE_2D, rgba = gl.RGBA, ub = gl.UNSIGNED_BYTE;
        const texture = gl.createTexture();
        gl.bindTexture(t, texture);

        const srcData = new ImageData(1, 1);
        srcData.data.set([12, 34, 56, 255]);
        const bitmap = await createImageBitmap(srcData);
        gl.texImage2D(t, 0, rgba, rgba, ub, bitmap);
        const uploadErr = gl.getError();

        const fb = gl.createFramebuffer();
        gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, t, texture, 0);
        const out = new Uint8Array(4);
        gl.readPixels(0, 0, 1, 1, rgba, ub, out);

        const subData = new ImageData(1, 1);
        subData.data.set([90, 80, 70, 255]);
        const subBitmap = await createImageBitmap(subData);
        gl.texSubImage2D(t, 0, 0, 0, rgba, ub, subBitmap);
        const subErr = gl.getError();
        const out2 = new Uint8Array(4);
        gl.readPixels(0, 0, 1, 1, rgba, ub, out2);

        bitmap.close();
        gl.texImage2D(t, 0, rgba, rgba, ub, bitmap);
        const closedErr = gl.getError();

        let forgedBitmapThrows = false;
        try { gl.texImage2D(t, 0, rgba, rgba, ub, Object.create(ImageBitmap.prototype)); }
        catch (e) { forgedBitmapThrows = e instanceof TypeError; }

        const otherDoc = document.implementation.createHTMLDocument('other');
        const crossImg = otherDoc.createElement('img');
        gl.texImage2D(t, 0, rgba, rgba, ub, crossImg);
        const crossDocErr = gl.getError();

        let forgedImgThrows = false;
        try { gl.texImage2D(t, 0, rgba, rgba, ub, Object.create(new Image())); }
        catch (e) { forgedImgThrows = e instanceof TypeError; }

        return {
            uploadErr,
            first: Array.from(out),
            subErr,
            second: Array.from(out2),
            closedErr,
            forgedBitmapThrows,
            crossDocErr,
            forgedImgThrows,
        };
    })()"#, true, true).await.unwrap().value.unwrap();
    assert_eq!(
        result,
        json!({
            "uploadErr": 0,
            "first": [12, 34, 56, 255],
            "subErr": 0,
            "second": [90, 80, 70, 255],
            "closedErr": 0x0501,
            "forgedBitmapThrows": true,
            "crossDocErr": 0x0502,
            "forgedImgThrows": true,
        })
    );
}

struct ImageServer {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ImageServer {
    fn start() -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            const PNG: &[u8] = &[
                137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0,
                2, 8, 6, 0, 0, 0, 153, 129, 182, 39, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 56,
                161, 193, 213, 192, 32, 18, 240, 193, 1, 0, 14, 248, 3, 15, 61, 129, 216, 153, 0,
                0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
            ];
            while !stopping.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket
                            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                            .unwrap();
                        let mut request = [0; 4096];
                        let size = socket.read(&mut request).unwrap_or(0);
                        let request = String::from_utf8_lossy(&request[..size]);
                        let path = request
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let redirect = match path {
                            "/redirect" => Some(format!("http://localhost:{port}/image.png")),
                            "/bounce" => Some(format!("http://localhost:{port}/back")),
                            "/back" => Some(format!("http://127.0.0.1:{port}/image.png")),
                            _ => None,
                        };
                        if let Some(location) = redirect {
                            let _ = write!(
                                socket,
                                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                        } else {
                            let cors = if path == "/cors.png" {
                                "Access-Control-Allow-Origin: *\r\n"
                            } else {
                                ""
                            };
                            let _ = write!(
                                socket,
                                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\n{cors}Connection: close\r\n\r\n",
                                PNG.len()
                            );
                            let _ = socket.write_all(PNG);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(1))
                    }
                    Err(error) => panic!("image fixture listener failed: {error}"),
                }
            }
        });
        Self {
            port,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for ImageServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_image_upload_checks_response_origin_and_every_redirect() {
    let server = ImageServer::start();
    let mut runtime = runtime();
    runtime.set_url(&format!("http://127.0.0.1:{}/page", server.port));
    runtime.set_http_client(std::sync::Arc::new(
        obscura_net::ObscuraHttpClient::with_full_options(
            std::sync::Arc::new(obscura_net::CookieJar::new()),
            None,
            true,
        ),
    ));
    runtime
        .evaluate(&format!("globalThis.imagePort={}", server.port))
        .unwrap();
    let result=runtime.evaluate_for_cdp(r#"(async () => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const texture=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,texture);
        const results=[];
        for (const [url,cors] of [
            [`http://127.0.0.1:${imagePort}/image.png`,false],
            [`http://localhost:${imagePort}/image.png`,false],
            [`http://127.0.0.1:${imagePort}/redirect`,false],
            [`http://127.0.0.1:${imagePort}/bounce`,false],
            [`http://localhost:${imagePort}/cors.png`,true],
        ]) {
            const image=new Image();if(cors)image.crossOrigin='anonymous';image.src=url;await image.decode();
            let failure=null;
            try {gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,image);}catch(error){failure=error.name;}
            results.push([failure,gl.getError(),gl.isContextLost()]);
        }
        const framebuffer=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,framebuffer);
        gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);
        const pixels=new Uint8Array(8);gl.readPixels(0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
        return [results,Array.from(pixels),gl.getError()];
    })()"#,true,true).await.unwrap().value.unwrap();
    assert_eq!(
        result,
        json!([
            [
                [null, 0, false],
                ["SecurityError", 0, false],
                ["SecurityError", 0, false],
                ["SecurityError", 0, false],
                [null, 0, false]
            ],
            [200, 40, 10, 128, 20, 80, 240, 64],
            0
        ])
    );
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_lost_helpers_release_the_context_budget_without_changing_canvas_mode() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(() => {
        globalThis.oldCanvases=[];globalThis.oldContexts=[];
        for(let i=0;i<4;i++) {
            const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
            oldCanvases.push(canvas);oldContexts.push(canvas.getContext('webgl'));
        }
        return oldContexts.every(Boolean);
    })()"#
            )
            .unwrap(),
        json!(true)
    );
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 4);
    kill_helpers_and_wait(&helpers);
    assert_eq!(
        runtime
            .evaluate(
                r#"(() => {
        const old=oldContexts.map((gl,i)=>{
            gl.clearColor(1,0,0,1);
            return [gl.isContextLost(),gl.getError(),gl.getError(),
                oldCanvases[i].getContext('webgl')===gl,oldCanvases[i].getContext('2d')===null];
        });
        const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
        const gl=canvas.getContext('webgl');
        if(!gl)return [old,false];
        gl.clearColor(0,1,0,1);gl.clear(gl.COLOR_BUFFER_BIT);
        const pixel=new Uint8Array(4);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
        return [old,true,Array.from(pixel),gl.getError(),gl.isContextLost()];
    })()"#
            )
            .unwrap(),
        json!([
            [
                [true, 0x9242, 0, true, true],
                [true, 0x9242, 0, true, true],
                [true, 0x9242, 0, true, true],
                [true, 0x9242, 0, true, true]
            ],
            true,
            [0, 255, 0, 255],
            0,
            false
        ])
    );
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_debug_renderer_extension_requires_enabling_and_follows_context_lifetime() {
    let before_children = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        globalThis.gl=document.getElementById('canvas').getContext('webgl');
        const before=[gl.getParameter(0x9245),gl.getError(),gl.getParameter(0x9246),gl.getError()];
        let missing=false,symbol=false;
        try {gl.getExtension();}catch(error){missing=error instanceof TypeError;}
        try {gl.getExtension(Symbol('extension'));}catch(error){symbol=error instanceof TypeError;}
        globalThis.debugInfo=gl.getExtension('WEBGL_debug_renderer_info');
        return [before,gl.getSupportedExtensions().includes('WEBGL_debug_renderer_info'),!!debugInfo,
            missing,symbol,gl.getExtension(null),gl.getExtension(undefined)];
    })()"#).unwrap(),json!([[null,0x0500,null,0x0500],true,true,true,true,null,null]));
    assert_eq!(runtime.evaluate(r#"(() => {
        const prototype=Object.getPrototypeOf(debugInfo);
        const descriptor=Object.getOwnPropertyDescriptor(prototype,'UNMASKED_VENDOR_WEBGL');
        const vendor=gl.getParameter(debugInfo.UNMASKED_VENDOR_WEBGL);
        const renderer=gl.getParameter(debugInfo.UNMASKED_RENDERER_WEBGL);
        const other=document.createElement('canvas');other.width=1;other.height=1;
        globalThis.otherGL=other.getContext('webgl');
        const otherBefore=[otherGL.getParameter(0x9245),otherGL.getError()];
        return [gl.getExtension('webgl_debug_renderer_INFO')===debugInfo,
            gl.getExtension('WEBGL_debug_renderer_info')===debugInfo,
            gl.getExtension('WEBGL_debug_renderer_info '),gl.getExtension('webgl_debug_renderer_ınfo'),
            typeof globalThis.WEBGL_debug_renderer_info,Object.getOwnPropertyNames(debugInfo),
            [debugInfo.UNMASKED_VENDOR_WEBGL,debugInfo.UNMASKED_RENDERER_WEBGL],
            Object.prototype.toString.call(debugInfo),Object.getPrototypeOf(prototype)===Object.prototype,
            [descriptor.writable,descriptor.enumerable,descriptor.configurable],
            typeof vendor==='string'&&vendor.length>0,typeof renderer==='string'&&renderer.length>0,
            gl.getError(),otherBefore,otherGL.getExtension('WEBGL_debug_renderer_info')!==debugInfo];
    })()"#).unwrap(),json!([true,true,null,null,"undefined",[],[0x9245,0x9246],
        "[object WebGLDebugRendererInfo]",true,[false,true,false],true,true,0,[null,0x0500],true]));
    let helpers: Vec<_> = children().difference(&before_children).copied().collect();
    assert_eq!(helpers.len(), 2);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(() => {
        gl.clearColor(0,0,0,0);
        return [gl.isContextLost(),gl.getExtension('WEBGL_debug_renderer_info'),gl.getSupportedExtensions(),
            gl.getParameter(debugInfo.UNMASKED_VENDOR_WEBGL),gl.getParameter(debugInfo.UNMASKED_RENDERER_WEBGL),
            gl.getError(),gl.getError(),[debugInfo.UNMASKED_VENDOR_WEBGL,debugInfo.UNMASKED_RENDERER_WEBGL]];
    })()"#).unwrap(),json!([true,null,null,null,null,0x9242,0,[0x9245,0x9246]]));
    drop(runtime);
    assert_eq!(children(), before_children);
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_uniforms_validate_arguments_before_location_and_program_state() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl');
        const p=gl.createProgram();
        for(const [type,source] of [
          [gl.VERTEX_SHADER, 'uniform mat2 m; void main(){gl_Position=vec4(m*vec2(1.),0.,1.);}'],
          [gl.FRAGMENT_SHADER, 'precision mediump float;uniform vec4 x;void main(){gl_FragColor=x;}']
        ]) {
          const s=gl.createShader(type);
          gl.shaderSource(s,source);gl.compileShader(s);gl.attachShader(p,s);
        }
        gl.linkProgram(p);gl.useProgram(p);
        let count=0;
        const x=gl.getUniformLocation(p,{toString(){count++; return 'x'}}),m=gl.getUniformLocation(p,'m');
        const out={count};
        function test(key,fn){try{fn();out[key]=gl.getError()}catch(e){out[key]=[e.name,gl.getError()]}}
        test('uniform1iMissing',()=>gl.uniform1i(null));
        test('uniform1iBigInt',()=>gl.uniform1i(null,1n));
        test('uniform4fMissing',()=>gl.uniform4f(x,1,2,3));
        test('uniform4fBigInt',()=>gl.uniform4f(null,1,2,3,4n));
        test('uniform4fvEmpty',()=>gl.uniform4fv(x,[]));
        test('uniform4fvNullEmpty',()=>gl.uniform4fv(null,[]));
        test('uniform4fvNullShort',()=>gl.uniform4fv(null,[1]));
        test('uniform4fvNullBigInt',()=>gl.uniform4fv(null,[1n]));
        test('uniform4fvBigInt',()=>gl.uniform4fv(x,[1,2,3,4n]));
        test('uniform4fvString',()=>gl.uniform4fv(x,'1234'));
        test('uniform4fvArrayLike',()=>gl.uniform4fv(x,{length:4}));
        test('uniform4fvUndefined',()=>gl.uniform4fv(undefined,[1,2,3,4]));
        test('uniform4fvSet',()=>gl.uniform4fv(x,new Set([1,2,3,4])));
        test('matrixEmpty',()=>gl.uniformMatrix2fv(m,false,[]));
        test('matrixNullEmpty',()=>gl.uniformMatrix2fv(null,false,[]));
        test('matrixNullTranspose',()=>gl.uniformMatrix2fv(null,true,[1,2,3,4]));
        test('matrixNullMissing',()=>gl.uniformMatrix2fv(null,false));
        test('matrixNullBigInt',()=>gl.uniformMatrix2fv(null,false,[1n]));
        test('matrixTranspose',()=>gl.uniformMatrix2fv(m,true,[1,2,3,4]));
        test('matrixBigInt',()=>gl.uniformMatrix2fv(m,false,[0,1,2,3n]));
        test('matrixTyped',()=>gl.uniformMatrix2fv(m,false,new Float32Array([1,0,0,1])));
        test('relink',()=>gl.uniform4fv(x,[{valueOf(){gl.linkProgram(p);return 1}},2,3,4]));
        return out;
    })()"#).unwrap();
    assert_eq!(actual, json!({
        "count": 1,
        "uniform1iMissing": ["TypeError", 0],
        "uniform1iBigInt": ["TypeError", 0],
        "uniform4fMissing": ["TypeError", 0],
        "uniform4fBigInt": ["TypeError", 0],
        "uniform4fvEmpty": 1281,
        "uniform4fvNullEmpty": 1281,
        "uniform4fvNullShort": 0,
        "uniform4fvNullBigInt": ["TypeError", 0],
        "uniform4fvBigInt": ["TypeError", 0],
        "uniform4fvString": ["TypeError", 0],
        "uniform4fvArrayLike": ["TypeError", 0],
        "uniform4fvUndefined": 0,
        "uniform4fvSet": 0,
        "matrixEmpty": 1281,
        "matrixNullEmpty": 1281,
        "matrixNullTranspose": 0,
        "matrixNullMissing": ["TypeError", 0],
        "matrixNullBigInt": ["TypeError", 0],
        "matrixTranspose": 1281,
        "matrixBigInt": ["TypeError", 0],
        "matrixTyped": 0,
        "relink": 1282,
    }));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_integer_uniforms_render_arrays_booleans_and_signed_conversions() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
 const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true});
 const p=gl.createProgram(),shaders=[];
 for(const [type,source] of [[gl.VERTEX_SHADER,'attribute vec2 position; void main(){gl_Position=vec4(position,0.,1.);}'],[gl.FRAGMENT_SHADER,`precision mediump float;
 uniform int scalar[2]; uniform ivec2 pair[2]; uniform ivec3 triple[2]; uniform ivec4 quad[2]; uniform bvec4 flags; uniform ivec4 converted;
 void main(){bool ok=scalar[0]==7 && scalar[1]==8 && all(equal(pair[0],ivec2(1,2))) && all(equal(pair[1],ivec2(3,4))) && all(equal(triple[0],ivec3(1,2,3))) && all(equal(triple[1],ivec3(4,5,6))) && all(equal(quad[0],ivec4(1,2,3,4))) && all(equal(quad[1],ivec4(5,6,7,8))) && all(equal(flags,bvec4(true,false,true,false))) && all(equal(converted,ivec4(-1,1,0,0)));gl_FragColor=ok?vec4(0.,1.,0.,1.):vec4(1.,0.,0.,1.);}`]]){const s=gl.createShader(type);gl.shaderSource(s,source);gl.compileShader(s);shaders.push(gl.getShaderParameter(s,gl.COMPILE_STATUS));gl.attachShader(p,s);}
 gl.linkProgram(p);gl.useProgram(p);
 const position=gl.getAttribLocation(p,'position'),b=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,b);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);gl.vertexAttribPointer(position,2,gl.FLOAT,false,0,0);gl.enableVertexAttribArray(position);
 const loc=n=>gl.getUniformLocation(p,n);
 gl.uniform1iv(loc('scalar[0]'),new Int32Array([7,8]));gl.uniform2iv(loc('pair[0]'),[1,2,0,0]);gl.uniform2i(loc('pair[1]'),3,4);gl.uniform3iv(loc('triple[0]'),new Int32Array([1,2,3,0,0,0]));gl.uniform3i(loc('triple[1]'),4,5,6);gl.uniform4iv(loc('quad[0]'),[1,2,3,4,0,0,0,0]);gl.uniform4i(loc('quad[1]'),5,6,7,8);gl.uniform4iv(loc('flags'),[-3,0,9,0]);
 function draw(){gl.drawArrays(gl.TRIANGLES,0,3);const pixels=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);return Array.from(pixels);}
 gl.uniform4iv(loc('converted'),[4294967295,4294967297,NaN,Infinity]);const vector=draw();
 gl.uniform4i(loc('converted'),4294967295,4294967297,NaN,Infinity);const scalar=draw();
 gl.uniform4iv(loc('converted'),new Float32Array([-1.9,1.9,0,0]));const floatSequence=draw();
 return {shaders,linked:gl.getProgramParameter(p,gl.LINK_STATUS),vector,scalar,floatSequence,error:gl.getError(),lost:gl.isContextLost()};
})()"#).unwrap(), json!({"shaders": [true, true], "linked": true, "vector": [0, 255, 0, 255], "scalar": [0, 255, 0, 255], "floatSequence": [0, 255, 0, 255], "error": 0, "lost": false}));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_integer_uniforms_validate_values_and_location_lifetimes() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
 const gl=document.getElementById('canvas').getContext('webgl');
 function program(g){const p=g.createProgram();for(const [type,source] of [[g.VERTEX_SHADER,'void main(){gl_Position=vec4(0.,0.,0.,1.);}'],[g.FRAGMENT_SHADER,'precision mediump float; uniform ivec4 value; void main(){gl_FragColor=vec4(value)/255.;}']]){const s=g.createShader(type);g.shaderSource(s,source);g.compileShader(s);g.attachShader(p,s);}g.linkProgram(p);return p;}
 const p=program(gl);gl.useProgram(p);const loc=gl.getUniformLocation(p,'value'),errors={};
 function probe(name,fn){try{fn();errors[name]=gl.getError();}catch(e){errors[name]=e.name;}}
 probe('emptyValid',()=>gl.uniform4iv(loc,[]));probe('emptyNull',()=>gl.uniform4iv(null,[]));probe('badLength',()=>gl.uniform4iv(loc,[1,2,3]));probe('badLengthNull',()=>gl.uniform4iv(null,[1]));probe('undefinedLocation',()=>gl.uniform4iv(undefined,[1]));
 for(const name of ['uniform1iv','uniform2iv','uniform3iv','uniform4iv','uniform2i','uniform3i','uniform4i'])probe('missing_'+name,()=>gl[name](null));
 probe('bigintScalar',()=>gl.uniform4i(null,1n,2,3,4));probe('bigintSequence',()=>gl.uniform4iv(null,[1n,2,3,4]));probe('arrayLike',()=>gl.uniform4iv(loc,{0:1,1:2,2:3,3:4,length:4}));probe('primitiveString',()=>gl.uniform4iv(loc,'1234'));probe('dataView',()=>gl.uniform4iv(loc,new DataView(new ArrayBuffer(16))));probe('nullData',()=>gl.uniform4iv(null,null));probe('wrongType',()=>gl.uniform2iv(loc,[1,2]));
 const other=document.createElement('canvas').getContext('webgl'),op=program(other),foreign=other.getUniformLocation(op,'value');probe('foreignVector',()=>gl.uniform4iv(foreign,[1,2,3,4]));probe('foreignScalar',()=>gl.uniform4i(foreign,1,2,3,4));gl.linkProgram(p);probe('staleVector',()=>gl.uniform4iv(loc,[1,2,3,4]));probe('staleScalar',()=>gl.uniform4i(loc,1,2,3,4));
 return {errors,lost:gl.isContextLost(),finalError:gl.getError()};
})()"#).unwrap(), json!({"errors": {"emptyValid": 1281, "emptyNull": 1281, "badLength": 1281, "badLengthNull": 0, "undefinedLocation": 0, "missing_uniform1iv": "TypeError", "missing_uniform2iv": "TypeError", "missing_uniform3iv": "TypeError", "missing_uniform4iv": "TypeError", "missing_uniform2i": "TypeError", "missing_uniform3i": "TypeError", "missing_uniform4i": "TypeError", "bigintScalar": "TypeError", "bigintSequence": "TypeError", "arrayLike": "TypeError", "primitiveString": "TypeError", "dataView": "TypeError", "nullData": "TypeError", "wrongType": 1282, "foreignVector": 1282, "foreignScalar": 1282, "staleVector": 1282, "staleScalar": 1282}, "lost": false, "finalError": 0}));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_constant_vertex_attributes_draw_without_buffers_and_survive_array_overrides() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true}),p=gl.createProgram(),compiled=[];
for(const [type,source] of [[gl.VERTEX_SHADER,'attribute vec4 color;varying vec4 v;void main(){gl_Position=vec4(0.,0.,0.,1.);gl_PointSize=4.;v=color;}'],[gl.FRAGMENT_SHADER,'precision mediump float;varying vec4 v;void main(){gl_FragColor=v;}']]){const shader=gl.createShader(type);gl.shaderSource(shader,source);gl.compileShader(shader);compiled.push(gl.getShaderParameter(shader,gl.COMPILE_STATUS));gl.attachShader(p,shader);}
gl.linkProgram(p);gl.useProgram(p);const index=gl.getAttribLocation(p,'color');
function draw(){gl.clearColor(0,0,0,0);gl.clear(gl.COLOR_BUFFER_BIT);gl.drawArrays(gl.POINTS,0,1);const pixels=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);return Array.from(pixels);}
const phases=[];for(let n=1;n<=4;n++){const values=[.25,.5,.75,.5].slice(0,n);gl['vertexAttrib'+n+'f'](index,...values);phases.push({kind:'scalar'+n,current:Array.from(gl.getVertexAttrib(index,gl.CURRENT_VERTEX_ATTRIB)),pixel:draw()});gl['vertexAttrib'+n+'fv'](index,new Float32Array([...values,9]));phases.push({kind:'vector'+n,current:Array.from(gl.getVertexAttrib(index,gl.CURRENT_VERTEX_ATTRIB)),pixel:draw()});}
gl.vertexAttrib4f(index,0,1,0,1);const buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([1,0,0,1]),gl.STATIC_DRAW);gl.vertexAttribPointer(index,4,gl.FLOAT,false,0,0);gl.enableVertexAttribArray(index);const enabled={pixel:draw(),constant:Array.from(gl.getVertexAttrib(index,gl.CURRENT_VERTEX_ATTRIB))};gl.disableVertexAttribArray(index);const disabled=draw();
const other=document.createElement('canvas').getContext('webgl');other.vertexAttrib4f(index,0,0,1,1);const isolated=[Array.from(gl.getVertexAttrib(index,gl.CURRENT_VERTEX_ATTRIB)),Array.from(other.getVertexAttrib(index,other.CURRENT_VERTEX_ATTRIB))];return{compiled,linked:gl.getProgramParameter(p,gl.LINK_STATUS),phases,enabled,disabled,isolated,error:gl.getError(),lost:gl.isContextLost()};
})()"#).unwrap(),json!({"compiled": [true, true], "linked": true, "phases": [{"kind": "scalar1", "current": [0.25, 0, 0, 1], "pixel": [64, 0, 0, 255]}, {"kind": "vector1", "current": [0.25, 0, 0, 1], "pixel": [64, 0, 0, 255]}, {"kind": "scalar2", "current": [0.25, 0.5, 0, 1], "pixel": [64, 128, 0, 255]}, {"kind": "vector2", "current": [0.25, 0.5, 0, 1], "pixel": [64, 128, 0, 255]}, {"kind": "scalar3", "current": [0.25, 0.5, 0.75, 1], "pixel": [64, 128, 191, 255]}, {"kind": "vector3", "current": [0.25, 0.5, 0.75, 1], "pixel": [64, 128, 191, 255]}, {"kind": "scalar4", "current": [0.25, 0.5, 0.75, 0.5], "pixel": [64, 128, 191, 128]}, {"kind": "vector4", "current": [0.25, 0.5, 0.75, 0.5], "pixel": [64, 128, 191, 128]}], "enabled": {"pixel": [255, 0, 0, 255], "constant": [0, 1, 0, 1]}, "disabled": [0, 255, 0, 255], "isolated": [[0, 1, 0, 1], [0, 0, 1, 1]], "error": 0, "lost": false}));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_constant_vertex_attributes_validate_arguments_and_return_fresh_current_values() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
const gl=document.getElementById('canvas').getContext('webgl'),out={};const encode=v=>Array.from(v,x=>Number.isNaN(x)?'NaN':x===Infinity?'Infinity':x===-Infinity?'-Infinity':Object.is(x,-0)?'-0':x);
const a=gl.getVertexAttrib(0,gl.CURRENT_VERTEX_ATTRIB),b=gl.getVertexAttrib(0,gl.CURRENT_VERTEX_ATTRIB);out.defaults={zero:encode(a),one:encode(gl.getVertexAttrib(1,gl.CURRENT_VERTEX_ATTRIB)),type:a instanceof Float32Array,fresh:a!==b};a[0]=9;out.defaults.isolated=gl.getVertexAttrib(0,gl.CURRENT_VERTEX_ATTRIB)[0]===0;
function probe(name,fn){try{fn();out[name]={error:gl.getError(),current:encode(gl.getVertexAttrib(1,gl.CURRENT_VERTEX_ATTRIB))}}catch(e){out[name]={exception:e.name,error:gl.getError()}}}
for(let n=1;n<=4;n++){probe('scalar'+n,()=>gl['vertexAttrib'+n+'f'](1,...[.25,.5,.75,.5].slice(0,n)));probe('vector'+n,()=>gl['vertexAttrib'+n+'fv'](1,[.25,.5,.75,.5,9].slice(0,n+1)));probe('missingScalar'+n,()=>gl['vertexAttrib'+n+'f'](1,...[1,2,3].slice(0,n-1)));probe('shortVector'+n,()=>gl['vertexAttrib'+n+'fv'](1,[1,2,3].slice(0,n-1)));probe('missingVector'+n,()=>gl['vertexAttrib'+n+'fv'](1));}
probe('nanInfinity',()=>gl.vertexAttrib4f(1,NaN,Infinity,-Infinity,-0));probe('finiteOverflow',()=>gl.vertexAttrib4f(1,1e100,-1e100,1e-100,-1e-100));probe('bigintScalar',()=>gl.vertexAttrib1f(1,1n));probe('bigintVector',()=>gl.vertexAttrib1fv(1,[1n]));probe('extraBigint',()=>gl.vertexAttrib1fv(1,[1,1n]));probe('stringScalar',()=>gl.vertexAttrib2f(1,'2.5',null));probe('floatArray',()=>gl.vertexAttrib2fv(1,new Float32Array([.25,.5])));probe('intArray',()=>gl.vertexAttrib2fv(1,new Int32Array([2,3])));probe('arrayLike',()=>gl.vertexAttrib2fv(1,{0:1,1:2,length:2}));probe('stringVector',()=>gl.vertexAttrib2fv(1,'12'));probe('dataView',()=>gl.vertexAttrib1fv(1,new DataView(new ArrayBuffer(4))));probe('nullVector',()=>gl.vertexAttrib1fv(1,null));probe('maxIndex',()=>gl.vertexAttrib1f(gl.getParameter(gl.MAX_VERTEX_ATTRIBS),1));probe('wrappedIndex',()=>gl.vertexAttrib1f(4294967297,7));probe('negativeIndex',()=>gl.vertexAttrib1f(-1,7));probe('bigintIndex',()=>gl.vertexAttrib1f(1n,7));probe('fractionIndex',()=>gl.vertexAttrib1f(1.9,8));probe('nanIndex',()=>gl.vertexAttrib1f(NaN,9));out.indexZeroAfterNaN=encode(gl.getVertexAttrib(0,gl.CURRENT_VERTEX_ATTRIB));
return out;
})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"defaults": {"zero": [0, 0, 0, 1], "one": [0, 0, 0, 1], "type": true, "fresh": true, "isolated": true}, "scalar1": {"error": 0, "current": [0.25, 0, 0, 1]}, "vector1": {"error": 0, "current": [0.25, 0, 0, 1]}, "missingScalar1": {"exception": "TypeError", "error": 0}, "shortVector1": {"error": 1281, "current": [0.25, 0, 0, 1]}, "missingVector1": {"exception": "TypeError", "error": 0}, "scalar2": {"error": 0, "current": [0.25, 0.5, 0, 1]}, "vector2": {"error": 0, "current": [0.25, 0.5, 0, 1]}, "missingScalar2": {"exception": "TypeError", "error": 0}, "shortVector2": {"error": 1281, "current": [0.25, 0.5, 0, 1]}, "missingVector2": {"exception": "TypeError", "error": 0}, "scalar3": {"error": 0, "current": [0.25, 0.5, 0.75, 1]}, "vector3": {"error": 0, "current": [0.25, 0.5, 0.75, 1]}, "missingScalar3": {"exception": "TypeError", "error": 0}, "shortVector3": {"error": 1281, "current": [0.25, 0.5, 0.75, 1]}, "missingVector3": {"exception": "TypeError", "error": 0}, "scalar4": {"error": 0, "current": [0.25, 0.5, 0.75, 0.5]}, "vector4": {"error": 0, "current": [0.25, 0.5, 0.75, 0.5]}, "missingScalar4": {"exception": "TypeError", "error": 0}, "shortVector4": {"error": 1281, "current": [0.25, 0.5, 0.75, 0.5]}, "missingVector4": {"exception": "TypeError", "error": 0}, "nanInfinity": {"error": 0, "current": ["NaN", "Infinity", "-Infinity", "-0"]}, "finiteOverflow": {"error": 0, "current": ["Infinity", "-Infinity", 0, "-0"]}, "bigintScalar": {"exception": "TypeError", "error": 0}, "bigintVector": {"exception": "TypeError", "error": 0}, "extraBigint": {"exception": "TypeError", "error": 0}, "stringScalar": {"error": 0, "current": [2.5, 0, 0, 1]}, "floatArray": {"error": 0, "current": [0.25, 0.5, 0, 1]}, "intArray": {"error": 0, "current": [2, 3, 0, 1]}, "arrayLike": {"exception": "TypeError", "error": 0}, "stringVector": {"exception": "TypeError", "error": 0}, "dataView": {"exception": "TypeError", "error": 0}, "nullVector": {"exception": "TypeError", "error": 0}, "maxIndex": {"error": 1281, "current": [2, 3, 0, 1]}, "wrappedIndex": {"error": 0, "current": [7, 0, 0, 1]}, "negativeIndex": {"error": 1281, "current": [7, 0, 0, 1]}, "bigintIndex": {"exception": "TypeError", "error": 0}, "fractionIndex": {"error": 0, "current": [8, 0, 0, 1]}, "nanIndex": {"error": 0, "current": [8, 0, 0, 1]}, "indexZeroAfterNaN": [9, 0, 0, 1]}"#).unwrap());
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_attribute_enable_converts_indices_before_validation_and_changes_drawing() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true}),program=gl.createProgram();for(const [kind,source]of [[gl.VERTEX_SHADER,'attribute vec2 position;void main(){gl_Position=vec4(position,0.,1.);}'],[gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}']]){const shader=gl.createShader(kind);gl.shaderSource(shader,source);gl.compileShader(shader);gl.attachShader(program,shader)}gl.bindAttribLocation(program,0,'position');gl.linkProgram(program);gl.useProgram(program);const buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);gl.vertexAttribPointer(0,2,gl.FLOAT,false,0,0);function pixel(){gl.clearColor(0,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);gl.drawArrays(gl.TRIANGLES,0,3);const data=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,data);return Array.from(data)}
gl.enableVertexAttribArray(undefined);const implicit={error:gl.getError(),enabled:gl.getVertexAttrib(0,gl.VERTEX_ATTRIB_ARRAY_ENABLED),pixel:pixel()};gl.enableVertexAttribArray(0);const explicit={error:gl.getError(),pixel:pixel()};gl.disableVertexAttribArray(undefined);const disabled={error:gl.getError(),enabled:gl.getVertexAttrib(0,gl.VERTEX_ATTRIB_ARRAY_ENABLED),pixel:pixel()};const conversions={};for(const [name,fn]of [['missingEnable',()=>gl.enableVertexAttribArray()],['missingDisable',()=>gl.disableVertexAttribArray()],['wrapped',()=>gl.enableVertexAttribArray(4294967296)],['fraction',()=>gl.disableVertexAttribArray(.9)],['null',()=>gl.enableVertexAttribArray(null)],['infinity',()=>gl.disableVertexAttribArray(Infinity)],['nan',()=>gl.enableVertexAttribArray(NaN)],['negative',()=>gl.enableVertexAttribArray(-1)],['max',()=>gl.enableVertexAttribArray(gl.getParameter(gl.MAX_VERTEX_ATTRIBS))],['bigint',()=>gl.enableVertexAttribArray(0n)],['symbol',()=>gl.disableVertexAttribArray(Symbol('x'))]]){try{fn();conversions[name]={error:gl.getError(),enabled:gl.getVertexAttrib(0,gl.VERTEX_ATTRIB_ARRAY_ENABLED)}}catch(e){conversions[name]={exception:e.name,error:gl.getError()}}}return{linked:gl.getProgramParameter(program,gl.LINK_STATUS),implicit,explicit,disabled,conversions,lost:gl.isContextLost()}})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"linked": true, "implicit": {"error": 0, "enabled": true, "pixel": [0, 255, 0, 255]}, "explicit": {"error": 0, "pixel": [0, 255, 0, 255]}, "disabled": {"error": 0, "enabled": false, "pixel": [0, 0, 0, 255]}, "conversions": {"missingEnable": {"exception": "TypeError", "error": 0}, "missingDisable": {"exception": "TypeError", "error": 0}, "wrapped": {"error": 0, "enabled": true}, "fraction": {"error": 0, "enabled": false}, "null": {"error": 0, "enabled": true}, "infinity": {"error": 0, "enabled": false}, "nan": {"error": 0, "enabled": true}, "negative": {"error": 1281, "enabled": true}, "max": {"error": 1281, "enabled": true}, "bigint": {"exception": "TypeError", "error": 0}, "symbol": {"exception": "TypeError", "error": 0}}, "lost": false}"#).unwrap());
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_framebuffer_queries_validate_slots_names_enums_and_context_loss() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl'),out={},objects=new Map();globalThis.queryGl=gl;const pnames={TYPE:gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE,NAME:gl.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,LEVEL:gl.FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL,FACE:gl.FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE};const attachments={COLOR:gl.COLOR_ATTACHMENT0,DEPTH:gl.DEPTH_ATTACHMENT,STENCIL:gl.STENCIL_ATTACHMENT,COMBINED:gl.DEPTH_STENCIL_ATTACHMENT};function query(args){try{const value=gl.getFramebufferAttachmentParameter(...args);return{value:objects.get(value)||value,error:gl.getError()}}catch(e){return{exception:e.name,error:gl.getError()}}}function capture(name){out[name]={};for(const[a,attachment]of Object.entries(attachments))for(const[p,pname]of Object.entries(pnames))out[name][a+'_'+p]=query([gl.FRAMEBUFFER,attachment,pname])}
capture('default');const f=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,f);capture('empty');const texture=gl.createTexture();objects.set(texture,'texture');gl.bindTexture(gl.TEXTURE_2D,texture);gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,4,4,0,gl.RGBA,gl.UNSIGNED_BYTE,null);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture,0);capture('texture');const depth=gl.createRenderbuffer();objects.set(depth,'depth');gl.bindRenderbuffer(gl.RENDERBUFFER,depth);gl.renderbufferStorage(gl.RENDERBUFFER,gl.DEPTH_COMPONENT16,4,4);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.DEPTH_ATTACHMENT,gl.RENDERBUFFER,depth);capture('textureAndDepth');out.errors={};for(const[name,args]of [['missing',[]],['one',[gl.FRAMEBUFFER]],['two',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0]],['badTarget',[0xdead,gl.COLOR_ATTACHMENT0,pnames.TYPE]],['badAttachment',[gl.FRAMEBUFFER,0xdead,pnames.TYPE]],['color1',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0+1,pnames.TYPE]],['badPname',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,0xdead]],['wrap',[gl.FRAMEBUFFER+4294967296,gl.COLOR_ATTACHMENT0+4294967296,pnames.TYPE+4294967296]],['fraction',[gl.FRAMEBUFFER+.9,gl.COLOR_ATTACHMENT0+.9,pnames.LEVEL+.9]],['string',[String(gl.FRAMEBUFFER),String(gl.COLOR_ATTACHMENT0),String(pnames.NAME)]],['nullTarget',[null,gl.COLOR_ATTACHMENT0,pnames.TYPE]],['undefinedAttachment',[gl.FRAMEBUFFER,undefined,pnames.TYPE]],['bigint',[BigInt(gl.FRAMEBUFFER),gl.COLOR_ATTACHMENT0,pnames.TYPE]],['symbol',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,Symbol('pname')]]])out.errors[name]=query(args);
gl.bindFramebuffer(gl.FRAMEBUFFER,null);out.defaultErrors={badTargetAndAttachment:query([0xdead,0xdead,pnames.TYPE]),badTarget:query([0xdead,gl.COLOR_ATTACHMENT0,pnames.TYPE]),badAttachment:query([gl.FRAMEBUFFER,0xdead,pnames.TYPE]),badPname:query([gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,0xdead]),both:query([gl.FRAMEBUFFER,0xdead,0xdead])};return out})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"default": {"COLOR_TYPE": {"value": null, "error": 1282}, "COLOR_NAME": {"value": null, "error": 1282}, "COLOR_LEVEL": {"value": null, "error": 1282}, "COLOR_FACE": {"value": null, "error": 1282}, "DEPTH_TYPE": {"value": null, "error": 1282}, "DEPTH_NAME": {"value": null, "error": 1282}, "DEPTH_LEVEL": {"value": null, "error": 1282}, "DEPTH_FACE": {"value": null, "error": 1282}, "STENCIL_TYPE": {"value": null, "error": 1282}, "STENCIL_NAME": {"value": null, "error": 1282}, "STENCIL_LEVEL": {"value": null, "error": 1282}, "STENCIL_FACE": {"value": null, "error": 1282}, "COMBINED_TYPE": {"value": null, "error": 1282}, "COMBINED_NAME": {"value": null, "error": 1282}, "COMBINED_LEVEL": {"value": null, "error": 1282}, "COMBINED_FACE": {"value": null, "error": 1282}}, "empty": {"COLOR_TYPE": {"value": 0, "error": 0}, "COLOR_NAME": {"value": null, "error": 1280}, "COLOR_LEVEL": {"value": null, "error": 1280}, "COLOR_FACE": {"value": null, "error": 1280}, "DEPTH_TYPE": {"value": 0, "error": 0}, "DEPTH_NAME": {"value": null, "error": 1280}, "DEPTH_LEVEL": {"value": null, "error": 1280}, "DEPTH_FACE": {"value": null, "error": 1280}, "STENCIL_TYPE": {"value": 0, "error": 0}, "STENCIL_NAME": {"value": null, "error": 1280}, "STENCIL_LEVEL": {"value": null, "error": 1280}, "STENCIL_FACE": {"value": null, "error": 1280}, "COMBINED_TYPE": {"value": 0, "error": 0}, "COMBINED_NAME": {"value": null, "error": 1280}, "COMBINED_LEVEL": {"value": null, "error": 1280}, "COMBINED_FACE": {"value": null, "error": 1280}}, "texture": {"COLOR_TYPE": {"value": 5890, "error": 0}, "COLOR_NAME": {"value": "texture", "error": 0}, "COLOR_LEVEL": {"value": 0, "error": 0}, "COLOR_FACE": {"value": 0, "error": 0}, "DEPTH_TYPE": {"value": 0, "error": 0}, "DEPTH_NAME": {"value": null, "error": 1280}, "DEPTH_LEVEL": {"value": null, "error": 1280}, "DEPTH_FACE": {"value": null, "error": 1280}, "STENCIL_TYPE": {"value": 0, "error": 0}, "STENCIL_NAME": {"value": null, "error": 1280}, "STENCIL_LEVEL": {"value": null, "error": 1280}, "STENCIL_FACE": {"value": null, "error": 1280}, "COMBINED_TYPE": {"value": 0, "error": 0}, "COMBINED_NAME": {"value": null, "error": 1280}, "COMBINED_LEVEL": {"value": null, "error": 1280}, "COMBINED_FACE": {"value": null, "error": 1280}}, "textureAndDepth": {"COLOR_TYPE": {"value": 5890, "error": 0}, "COLOR_NAME": {"value": "texture", "error": 0}, "COLOR_LEVEL": {"value": 0, "error": 0}, "COLOR_FACE": {"value": 0, "error": 0}, "DEPTH_TYPE": {"value": 36161, "error": 0}, "DEPTH_NAME": {"value": "depth", "error": 0}, "DEPTH_LEVEL": {"value": null, "error": 1280}, "DEPTH_FACE": {"value": null, "error": 1280}, "STENCIL_TYPE": {"value": 0, "error": 0}, "STENCIL_NAME": {"value": null, "error": 1280}, "STENCIL_LEVEL": {"value": null, "error": 1280}, "STENCIL_FACE": {"value": null, "error": 1280}, "COMBINED_TYPE": {"value": 0, "error": 0}, "COMBINED_NAME": {"value": null, "error": 1280}, "COMBINED_LEVEL": {"value": null, "error": 1280}, "COMBINED_FACE": {"value": null, "error": 1280}}, "errors": {"missing": {"exception": "TypeError", "error": 0}, "one": {"exception": "TypeError", "error": 0}, "two": {"exception": "TypeError", "error": 0}, "badTarget": {"value": null, "error": 1280}, "badAttachment": {"value": null, "error": 1280}, "color1": {"value": null, "error": 1280}, "badPname": {"value": null, "error": 1280}, "wrap": {"value": 5890, "error": 0}, "fraction": {"value": 0, "error": 0}, "string": {"value": "texture", "error": 0}, "nullTarget": {"value": null, "error": 1280}, "undefinedAttachment": {"value": null, "error": 1280}, "bigint": {"exception": "TypeError", "error": 0}, "symbol": {"exception": "TypeError", "error": 0}}, "defaultErrors": {"badTargetAndAttachment": {"value": null, "error": 1280}, "badTarget": {"value": null, "error": 1280}, "badAttachment": {"value": null, "error": 1280}, "badPname": {"value": null, "error": 1282}, "both": {"value": null, "error": 1280}}}"#).unwrap());
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 1);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=globalThis.queryGl;gl.clearColor(0,0,0,0);const lost=gl.isContextLost(),lossError=gl.getError(),out={};for(const[name,args]of [['valid',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE]],['badTarget',[0xdead,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE]],['badAttachment',[gl.FRAMEBUFFER,0xdead,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE]],['badPname',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,0xdead]],['missing',[]],['two',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0]],['bigint',[1n,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE]],['symbol',[gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,Symbol('pname')]]]){try{out[name]={value:gl.getFramebufferAttachmentParameter(...args),error:gl.getError()}}catch(e){out[name]={exception:e.name,error:gl.getError()}}}return {lost,lossError,out}})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"lost": true, "lossError": 37442, "out": {"valid": {"value": null, "error": 0}, "badTarget": {"value": null, "error": 0}, "badAttachment": {"value": null, "error": 0}, "badPname": {"value": null, "error": 0}, "missing": {"exception": "TypeError", "error": 0}, "two": {"exception": "TypeError", "error": 0}, "bigint": {"exception": "TypeError", "error": 0}, "symbol": {"exception": "TypeError", "error": 0}}}"#).unwrap());
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_framebuffer_attachment_queries_preserve_deleted_object_identity_and_storage() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl'),out={};const makeTexture=()=>{const t=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,t);gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,4,4,0,gl.RGBA,gl.UNSIGNED_BYTE,null);return t};const t=makeTexture(),a=gl.createFramebuffer(),b=gl.createFramebuffer();for(const f of[a,b]){gl.bindFramebuffer(gl.FRAMEBUFFER,f);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,t,0)}gl.bindFramebuffer(gl.FRAMEBUFFER,null);gl.deleteTexture(t);out.textureDeleted=!gl.isTexture(t);const name=attachment=>gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,attachment,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME);const type=attachment=>gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,attachment,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE);gl.bindFramebuffer(gl.FRAMEBUFFER,a);out.retainedA=name(gl.COLOR_ATTACHMENT0)===t;out.complete=gl.checkFramebufferStatus(gl.FRAMEBUFFER)===gl.FRAMEBUFFER_COMPLETE;gl.clearColor(0,1,0,1);gl.clear(gl.COLOR_BUFFER_BIT);const pixels=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);out.pixel=Array.from(pixels);gl.deleteTexture(t);out.repeatedDeleteRetains=name(gl.COLOR_ATTACHMENT0)===t;gl.bindTexture(gl.TEXTURE_2D,t);out.rebindDeletedError=gl.getError();gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,null,0);out.detachedType=type(gl.COLOR_ATTACHMENT0);gl.bindFramebuffer(gl.FRAMEBUFFER,b);out.retainedB=name(gl.COLOR_ATTACHMENT0)===t;const replacement=makeTexture();gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,replacement,0);out.replaced=name(gl.COLOR_ATTACHMENT0)===replacement;gl.deleteTexture(replacement);out.boundFirstDeleteDetaches=type(gl.COLOR_ATTACHMENT0)===gl.NONE;out.finalTextureError=gl.getError();
const depth=gl.createRenderbuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,depth);gl.renderbufferStorage(gl.RENDERBUFFER,gl.DEPTH_COMPONENT16,4,4);const color=makeTexture();for(const f of[a,b]){gl.bindFramebuffer(gl.FRAMEBUFFER,f);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,color,0);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.DEPTH_ATTACHMENT,gl.RENDERBUFFER,depth)}gl.bindFramebuffer(gl.FRAMEBUFFER,null);gl.deleteRenderbuffer(depth);out.depthDeleted=!gl.isRenderbuffer(depth);gl.bindFramebuffer(gl.FRAMEBUFFER,a);out.depthRetainedA=name(gl.DEPTH_ATTACHMENT)===depth;gl.clearDepth(.5);gl.clearColor(1,0,0,1);gl.clear(gl.DEPTH_BUFFER_BIT|gl.COLOR_BUFFER_BIT);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);out.depthClearPixel=Array.from(pixels);gl.deleteRenderbuffer(depth);out.depthRepeatedDeleteRetains=name(gl.DEPTH_ATTACHMENT)===depth;gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.DEPTH_ATTACHMENT,gl.RENDERBUFFER,null);out.depthDetached=type(gl.DEPTH_ATTACHMENT)===gl.NONE;gl.bindFramebuffer(gl.FRAMEBUFFER,b);out.depthRetainedB=name(gl.DEPTH_ATTACHMENT)===depth;const nextDepth=gl.createRenderbuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,nextDepth);gl.renderbufferStorage(gl.RENDERBUFFER,gl.DEPTH_COMPONENT16,4,4);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.DEPTH_ATTACHMENT,gl.RENDERBUFFER,nextDepth);out.depthReplaced=name(gl.DEPTH_ATTACHMENT)===nextDepth;gl.deleteRenderbuffer(nextDepth);out.depthBoundDeleteDetaches=type(gl.DEPTH_ATTACHMENT)===gl.NONE;gl.deleteFramebuffer(b);out.defaultAfterFramebufferDelete=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE);out.defaultError=gl.getError();out.lost=gl.isContextLost();out.finalError=gl.getError();return out})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"textureDeleted": true, "retainedA": true, "complete": true, "pixel": [0, 255, 0, 255], "repeatedDeleteRetains": true, "rebindDeletedError": 1282, "detachedType": 0, "retainedB": true, "replaced": true, "boundFirstDeleteDetaches": true, "finalTextureError": 0, "depthDeleted": true, "depthRetainedA": true, "depthClearPixel": [255, 0, 0, 255], "depthRepeatedDeleteRetains": true, "depthDetached": true, "depthRetainedB": true, "depthReplaced": true, "depthBoundDeleteDetaches": true, "defaultAfterFramebufferDelete": null, "defaultError": 1282, "lost": false, "finalError": 0}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_buffer_sub_data_updates_vertex_and_index_storage_without_changing_views() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true});const out={method:typeof gl.bufferSubData};if(out.method!=='function')return out;function shader(type,src){let s=gl.createShader(type);gl.shaderSource(s,src);gl.compileShader(s);if(!gl.getShaderParameter(s,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(s));return s}let p=gl.createProgram();gl.attachShader(p,shader(gl.VERTEX_SHADER,'attribute vec2 pos;void main(){gl_Position=vec4(pos,0.,1.);}'));gl.attachShader(p,shader(gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}'));gl.linkProgram(p);gl.useProgram(p);let v=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,v);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);let a=gl.getAttribLocation(p,'pos');gl.enableVertexAttribArray(a);gl.vertexAttribPointer(a,2,gl.FLOAT,false,0,0);let e=gl.createBuffer();gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,e);gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint8Array([0,1,2]),gl.STATIC_DRAW);function draw(){gl.clearColor(0,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);gl.drawElements(gl.TRIANGLES,3,gl.UNSIGNED_BYTE,0);let q=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,q);return {pixel:Array.from(q),error:gl.getError()}}out.initial=draw();let backing=new Float32Array([999,-1,-1,-1,-1,999]);gl.bufferSubData(gl.ARRAY_BUFFER,8,new Float32Array(backing.buffer,4,4));out.partialVertex=draw();gl.bufferSubData(gl.ARRAY_BUFFER,8,new Float32Array([3,-1,-1,3]));out.vertexRestored=draw();let bytes=new Uint8Array([99,0,99]);gl.bufferSubData(gl.ELEMENT_ARRAY_BUFFER,2,new DataView(bytes.buffer,1,1));out.partialIndex=draw();gl.bufferSubData(gl.ELEMENT_ARRAY_BUFFER,2,new Uint8Array([2]).buffer);out.indexRestored=draw();out.inputPreserved=Array.from(backing);out.errors={};function check(name,args){while(gl.getError());try{gl.bufferSubData(...args);out.errors[name]={exception:null,error:gl.getError()}}catch(e){out.errors[name]={exception:e.name,error:gl.getError()}}}const T=gl.ARRAY_BUFFER;for(let [n,args]of [['missing',[]],['two',[T,0]],['null',[T,0,null]],['undefined',[T,0,undefined]],['emptyAtEnd',[T,24,new Uint8Array(0)]],['emptyPastEnd',[T,25,new Uint8Array(0)]],['pastEnd',[T,24,new Uint8Array(1)]],['negative',[T,-1,new Uint8Array(0)]],['fraction',[T,.9,new Uint8Array(0)]],['nan',[T,NaN,new Uint8Array(0)]],['infinity',[T,Infinity,new Uint8Array(0)]],['huge',[T,2**53,new Uint8Array(0)]],['bigintOffset',[T,0n,new Uint8Array(0)]],['symbolOffset',[T,Symbol(),new Uint8Array(0)]],['bigintTarget',[BigInt(T),0,new Uint8Array(0)]],['plainArray',[T,0,[1]]],['plainObject',[T,0,{}]],['string',[T,0,'x']],['badTargetNull',[0xdead,0,null]],['badTargetNegative',[0xdead,-1,new Uint8Array(0)]],['wrapTarget',[T+2**32,0,new Uint8Array(0)]]])check(n,args);gl.bindBuffer(T,null);check('unbound',[T,0,new Uint8Array(0)]);check('unboundNull',[T,0,null]);check('unboundNegative',[T,-1,new Uint8Array(0)]);out.lost=gl.isContextLost();return out})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"method": "function", "initial": {"pixel": [0, 255, 0, 255], "error": 0}, "partialVertex": {"pixel": [0, 0, 0, 255], "error": 0}, "vertexRestored": {"pixel": [0, 255, 0, 255], "error": 0}, "partialIndex": {"pixel": [0, 0, 0, 255], "error": 0}, "indexRestored": {"pixel": [0, 255, 0, 255], "error": 0}, "inputPreserved": [999, -1, -1, -1, -1, 999], "errors": {"missing": {"exception": "TypeError", "error": 0}, "two": {"exception": "TypeError", "error": 0}, "null": {"exception": "TypeError", "error": 0}, "undefined": {"exception": "TypeError", "error": 0}, "emptyAtEnd": {"exception": null, "error": 0}, "emptyPastEnd": {"exception": null, "error": 1281}, "pastEnd": {"exception": null, "error": 1281}, "negative": {"exception": null, "error": 1281}, "fraction": {"exception": null, "error": 0}, "nan": {"exception": null, "error": 0}, "infinity": {"exception": null, "error": 0}, "huge": {"exception": null, "error": 1282}, "bigintOffset": {"exception": "TypeError", "error": 0}, "symbolOffset": {"exception": "TypeError", "error": 0}, "bigintTarget": {"exception": "TypeError", "error": 0}, "plainArray": {"exception": "TypeError", "error": 0}, "plainObject": {"exception": "TypeError", "error": 0}, "string": {"exception": "TypeError", "error": 0}, "badTargetNull": {"exception": "TypeError", "error": 0}, "badTargetNegative": {"exception": null, "error": 1280}, "wrapTarget": {"exception": null, "error": 0}, "unbound": {"exception": null, "error": 1282}, "unboundNull": {"exception": "TypeError", "error": 0}, "unboundNegative": {"exception": null, "error": 1282}}, "lost": false}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_buffer_sub_data_converts_sources_offsets_and_lost_context_arguments() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{let gl=document.getElementById('canvas').getContext('webgl');globalThis.bufferGl=gl;const o={};const T=gl.ARRAY_BUFFER;function check(n,args){while(gl.getError());try{gl.bufferSubData(...args);o[n]={exception:null,error:gl.getError()}}catch(e){o[n]={exception:e.name,error:gl.getError()}}}let b=gl.createBuffer();gl.bindBuffer(T,b);check('newBufferEmpty',[T,0,new Uint8Array(0)]);check('newBufferPast',[T,1,new Uint8Array(0)]);gl.bufferData(T,8,gl.STATIC_DRAW);let detached=new ArrayBuffer(8);let detachedView=new Uint8Array(detached);const moved=detached.transfer();if(detached.byteLength!==0||moved.byteLength!==8)throw Error("Native transfer did not detach the input");check('detachedBuffer',[T,0,detached]);check('detachedView',[T,0,detachedView]);for(const [n,v]of [['negativeFraction',-.9],['negativeInteger',-1.9],['max31',2**31-1],['overflow31',2**31],['max32',2**32-1],['wrap32',2**32],['maxSafe',Number.MAX_SAFE_INTEGER],['max63',2**63],['negative63',-(2**63)],['wrap64',2**64],['wrap64Plus4096',2**64+4096],['negativeHuge',-(2**64)],['negativeInfinity',-Infinity]])check(n,[T,v,new Uint8Array(0)]);check('extraArgs',[T,0,new Uint8Array(0),0,999]);o.sabAvailable=typeof SharedArrayBuffer==='function';if(o.sabAvailable){check('sharedBuffer',[T,0,new SharedArrayBuffer(4)]);check('sharedView',[T,0,new Uint8Array(new SharedArrayBuffer(4))]);}return o})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"newBufferEmpty": {"exception": null, "error": 0}, "newBufferPast": {"exception": null, "error": 1281}, "detachedBuffer": {"exception": null, "error": 0}, "detachedView": {"exception": null, "error": 0}, "negativeFraction": {"exception": null, "error": 0}, "negativeInteger": {"exception": null, "error": 1281}, "max31": {"exception": null, "error": 1281}, "overflow31": {"exception": null, "error": 1282}, "max32": {"exception": null, "error": 1282}, "wrap32": {"exception": null, "error": 1282}, "maxSafe": {"exception": null, "error": 1282}, "max63": {"exception": null, "error": 1281}, "negative63": {"exception": null, "error": 1281}, "wrap64": {"exception": null, "error": 0}, "wrap64Plus4096": {"exception": null, "error": 1281}, "negativeHuge": {"exception": null, "error": 0}, "negativeInfinity": {"exception": null, "error": 0}, "extraArgs": {"exception": null, "error": 0}, "sabAvailable": true, "sharedBuffer": {"exception": null, "error": 0}, "sharedView": {"exception": null, "error": 0}}"#).unwrap());
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 1);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=globalThis.bufferGl,T=gl.ARRAY_BUFFER,o={};gl.clearColor(0,0,0,0);o.initialLostError=gl.getError();for(const[n,args]of [['lostValid',[T,0,new Uint8Array(0)]],['lostMissing',[]],['lostNull',[T,0,null]],['lostBigint',[T,0n,new Uint8Array(0)]],['lostSymbol',[Symbol(),0,new Uint8Array(0)]],['lostBadTargetNegative',[0xdead,-1,new Uint8Array(0)]]]){try{gl.bufferSubData(...args);o[n]={exception:null,error:gl.getError()}}catch(e){o[n]={exception:e.name,error:gl.getError()}}}return o})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"initialLostError": 37442, "lostValid": {"exception": null, "error": 0}, "lostMissing": {"exception": "TypeError", "error": 0}, "lostNull": {"exception": "TypeError", "error": 0}, "lostBigint": {"exception": "TypeError", "error": 0}, "lostSymbol": {"exception": "TypeError", "error": 0}, "lostBadTargetNegative": {"exception": null, "error": 0}}"#).unwrap());
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_renderbuffer_queries_report_actual_storage_and_preserve_binding_on_errors() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl');globalThis.renderbufferGl=gl;const o={method:typeof gl.getRenderbufferParameter};if(o.method!=='function')return o;const p={width:gl.RENDERBUFFER_WIDTH,height:gl.RENDERBUFFER_HEIGHT,format:gl.RENDERBUFFER_INTERNAL_FORMAT,red:gl.RENDERBUFFER_RED_SIZE,green:gl.RENDERBUFFER_GREEN_SIZE,blue:gl.RENDERBUFFER_BLUE_SIZE,alpha:gl.RENDERBUFFER_ALPHA_SIZE,depth:gl.RENDERBUFFER_DEPTH_SIZE,stencil:gl.RENDERBUFFER_STENCIL_SIZE};function query(args){try{return{value:gl.getRenderbufferParameter(...args),error:gl.getError()}}catch(e){return{exception:e.name,error:gl.getError()}}}function capture(n){o[n]={};for(const[k,v]of Object.entries(p))o[n][k]=query([gl.RENDERBUFFER,v])}capture('unbound');let a=gl.createRenderbuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,a);capture('unallocated');gl.renderbufferStorage(gl.RENDERBUFFER,gl.DEPTH_COMPONENT16,3,4);capture('depth3x4');let b=gl.createRenderbuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,b);gl.renderbufferStorage(gl.RENDERBUFFER,gl.DEPTH_COMPONENT16,2,1);capture('depth2x1');gl.bindRenderbuffer(gl.RENDERBUFFER,a);capture('rebound3x4');o.errors={};for(const[n,args]of [['missing',[]],['one',[gl.RENDERBUFFER]],['badTarget',[0xdead,p.width]],['badPname',[gl.RENDERBUFFER,0xdead]],['both',[0xdead,0xdead]],['wrap',[gl.RENDERBUFFER+2**32,p.width+2**32]],['fraction',[gl.RENDERBUFFER+.8,p.height+.9]],['strings',[String(gl.RENDERBUFFER),String(p.depth)]],['bigint',[BigInt(gl.RENDERBUFFER),p.width]],['symbol',[gl.RENDERBUFFER,Symbol()]]])o.errors[n]=query(args);gl.deleteRenderbuffer(a);capture('deletedBound');o.deletedErrors={badPname:query([gl.RENDERBUFFER,0xdead]),badTarget:query([0xdead,p.width])};gl.bindRenderbuffer(gl.RENDERBUFFER,b);capture('surviving2x1');gl.bindRenderbuffer(gl.RENDERBUFFER,a);o.bindDeletedError=gl.getError();capture('afterRejectedBind');const other=document.createElement('canvas').getContext('webgl');const foreign=other.createRenderbuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,foreign);o.bindForeignError=gl.getError();capture('afterForeignBind');return o})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"method": "function", "unbound": {"width": {"value": null, "error": 1282}, "height": {"value": null, "error": 1282}, "format": {"value": null, "error": 1282}, "red": {"value": null, "error": 1282}, "green": {"value": null, "error": 1282}, "blue": {"value": null, "error": 1282}, "alpha": {"value": null, "error": 1282}, "depth": {"value": null, "error": 1282}, "stencil": {"value": null, "error": 1282}}, "unallocated": {"width": {"value": 0, "error": 0}, "height": {"value": 0, "error": 0}, "format": {"value": 32854, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 0, "error": 0}, "stencil": {"value": 0, "error": 0}}, "depth3x4": {"width": {"value": 3, "error": 0}, "height": {"value": 4, "error": 0}, "format": {"value": 33189, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 16, "error": 0}, "stencil": {"value": 0, "error": 0}}, "depth2x1": {"width": {"value": 2, "error": 0}, "height": {"value": 1, "error": 0}, "format": {"value": 33189, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 16, "error": 0}, "stencil": {"value": 0, "error": 0}}, "rebound3x4": {"width": {"value": 3, "error": 0}, "height": {"value": 4, "error": 0}, "format": {"value": 33189, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 16, "error": 0}, "stencil": {"value": 0, "error": 0}}, "errors": {"missing": {"exception": "TypeError", "error": 0}, "one": {"exception": "TypeError", "error": 0}, "badTarget": {"value": null, "error": 1280}, "badPname": {"value": null, "error": 1280}, "both": {"value": null, "error": 1280}, "wrap": {"value": 3, "error": 0}, "fraction": {"value": 4, "error": 0}, "strings": {"value": 16, "error": 0}, "bigint": {"exception": "TypeError", "error": 0}, "symbol": {"exception": "TypeError", "error": 0}}, "deletedBound": {"width": {"value": null, "error": 1282}, "height": {"value": null, "error": 1282}, "format": {"value": null, "error": 1282}, "red": {"value": null, "error": 1282}, "green": {"value": null, "error": 1282}, "blue": {"value": null, "error": 1282}, "alpha": {"value": null, "error": 1282}, "depth": {"value": null, "error": 1282}, "stencil": {"value": null, "error": 1282}}, "deletedErrors": {"badPname": {"value": null, "error": 1282}, "badTarget": {"value": null, "error": 1280}}, "surviving2x1": {"width": {"value": 2, "error": 0}, "height": {"value": 1, "error": 0}, "format": {"value": 33189, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 16, "error": 0}, "stencil": {"value": 0, "error": 0}}, "bindDeletedError": 1282, "afterRejectedBind": {"width": {"value": 2, "error": 0}, "height": {"value": 1, "error": 0}, "format": {"value": 33189, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 16, "error": 0}, "stencil": {"value": 0, "error": 0}}, "bindForeignError": 1282, "afterForeignBind": {"width": {"value": 2, "error": 0}, "height": {"value": 1, "error": 0}, "format": {"value": 33189, "error": 0}, "red": {"value": 0, "error": 0}, "green": {"value": 0, "error": 0}, "blue": {"value": 0, "error": 0}, "alpha": {"value": 0, "error": 0}, "depth": {"value": 16, "error": 0}, "stencil": {"value": 0, "error": 0}}}"#).unwrap());
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 2);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=globalThis.renderbufferGl;gl.clearColor(0,0,0,0);const o={initialLostError:gl.getError(),lost:gl.isContextLost(),queries:{}};for(const[n,args]of [['valid',[gl.RENDERBUFFER,gl.RENDERBUFFER_WIDTH]],['invalid',[0xdead,0xdead]],['missing',[]],['one',[gl.RENDERBUFFER]],['bigint',[BigInt(gl.RENDERBUFFER),gl.RENDERBUFFER_WIDTH]],['symbol',[gl.RENDERBUFFER,Symbol()]]]){try{o.queries[n]={value:gl.getRenderbufferParameter(...args),error:gl.getError()}}catch(e){o.queries[n]={exception:e.name,error:gl.getError()}}}return o})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"initialLostError": 37442, "lost": true, "queries": {"valid": {"value": null, "error": 0}, "invalid": {"value": null, "error": 0}, "missing": {"exception": "TypeError", "error": 0}, "one": {"exception": "TypeError", "error": 0}, "bigint": {"exception": "TypeError", "error": 0}, "symbol": {"exception": "TypeError", "error": 0}}}"#).unwrap());
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_typed_vertex_attributes_render_normalized_data_and_validate_pointer_state() {
    let before = children();
    let mut runtime = runtime();
    let mut actual = runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true}),o={};globalThis.pointerGl=gl;function shader(type,src){let s=gl.createShader(type);gl.shaderSource(s,src);gl.compileShader(s);if(!gl.getShaderParameter(s,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(s));return s}let p=gl.createProgram();gl.attachShader(p,shader(gl.VERTEX_SHADER,'attribute vec2 pos;attribute vec4 col;varying vec4 c;void main(){gl_Position=vec4(pos,0.,1.);c=col;}'));gl.attachShader(p,shader(gl.FRAGMENT_SHADER,'precision mediump float;varying vec4 c;void main(){gl_FragColor=c;}'));gl.linkProgram(p);gl.useProgram(p);const pos=gl.getAttribLocation(p,'pos'),col=gl.getAttribLocation(p,'col');let vb=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,vb);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);gl.vertexAttribPointer(pos,2,gl.FLOAT,false,0,0);gl.enableVertexAttribArray(pos);gl.enableVertexAttribArray(col);const cb=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,cb);o.formats={};for(const[n,C,values]of [['BYTE',Int8Array,[-128,64,127,127]],['UNSIGNED_BYTE',Uint8Array,[64,128,255,255]],['SHORT',Int16Array,[-32768,16384,32767,32767]],['UNSIGNED_SHORT',Uint16Array,[16384,32768,65535,65535]],['FLOAT',Float32Array,[.25,.5,1,1]]]){for(const norm of [false,true]){const data=new C(19);for(let i=0;i<3;i++)data.set(norm||n==='FLOAT'?values:[0,1,0,1],1+i*6);gl.bufferData(gl.ARRAY_BUFFER,data,gl.STATIC_DRAW);gl.vertexAttribPointer(col,4,gl[n],norm,6*C.BYTES_PER_ELEMENT,C.BYTES_PER_ELEMENT);const pointerError=gl.getError();gl.clearColor(0,0,0,0);gl.clear(gl.COLOR_BUFFER_BIT);gl.drawArrays(gl.TRIANGLES,0,3);let px=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,px);o.formats[n+'_'+norm]={pointerError,pixel:Array.from(px),error:gl.getError(),type:gl.getVertexAttrib(col,gl.VERTEX_ATTRIB_ARRAY_TYPE),normalized:gl.getVertexAttrib(col,gl.VERTEX_ATTRIB_ARRAY_NORMALIZED),stride:gl.getVertexAttrib(col,gl.VERTEX_ATTRIB_ARRAY_STRIDE),size:gl.getVertexAttrib(col,gl.VERTEX_ATTRIB_ARRAY_SIZE),bufferIdentity:gl.getVertexAttrib(col,gl.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING)===cb};}}o.errors={};function check(n,args){while(gl.getError());try{gl.vertexAttribPointer(...args);o.errors[n]={exception:null,error:gl.getError()}}catch(e){o.errors[n]={exception:e.name,error:gl.getError()}}}const max=gl.getParameter(gl.MAX_VERTEX_ATTRIBS);for(const[n,args]of [['missing',[]],['five',[col,4,gl.FLOAT,false,0]],['badIndex',[max,4,gl.FLOAT,false,0,0]],['negativeIndex',[-1,4,gl.FLOAT,false,0,0]],['badType',[col,4,0xdead,false,0,0]],['badSize',[col,0,gl.FLOAT,false,0,0]],['badStride',[col,4,gl.FLOAT,false,-1,0]],['tooLargeStride',[col,4,gl.FLOAT,false,256,0]],['stride255Byte',[col,4,gl.BYTE,false,255,0]],['offsetMisaligned',[col,4,gl.SHORT,false,0,1]],['strideMisaligned',[col,4,gl.SHORT,false,1,0]],['negativeOffset',[col,4,gl.FLOAT,false,0,-1]],['largeOffset',[col,4,gl.FLOAT,false,0,2**31]],['wrapOffset',[col,4,gl.FLOAT,false,0,2**64]],['fractionOffset',[col,4,gl.FLOAT,false,0,.9]],['nanOffset',[col,4,gl.FLOAT,false,0,NaN]],['infiniteOffset',[col,4,gl.FLOAT,false,0,Infinity]],['wrappedArgs',[col+2**32,4+2**32,gl.FLOAT+2**32,'yes',2**32,0]],['bigintIndex',[0n,4,gl.FLOAT,false,0,0]],['bigintOffset',[col,4,gl.FLOAT,false,0,0n]],['symbolStride',[col,4,gl.FLOAT,false,Symbol(),0]],['badIndexType',[max,4,0xdead,false,0,0]],['badSizeType',[col,0,0xdead,false,0,0]],['badStrideType',[col,4,0xdead,false,-1,0]]])check(n,args);check('offsetPastBuffer',[col,4,gl.FLOAT,false,0,128]);gl.drawArrays(gl.TRIANGLES,0,3);o.pastBufferDrawError=gl.getError();gl.bindBuffer(gl.ARRAY_BUFFER,null);for(const[n,args]of [['unbound',[col,4,gl.FLOAT,false,0,0]],['unboundBadType',[col,4,0xdead,false,0,0]],['unboundBadIndex',[max,4,gl.FLOAT,false,0,0]],['unboundBadSize',[col,0,gl.FLOAT,false,0,0]],['unboundMisaligned',[col,4,gl.FLOAT,false,0,1]]])check(n,args);gl.drawArrays(gl.TRIANGLES,0,3);o.unboundDrawError=gl.getError();o.nullBinding=gl.getVertexAttrib(col,gl.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING)===null;gl.bindBuffer(gl.ARRAY_BUFFER,cb);gl.vertexAttribPointer(col,4,gl.FLOAT,false,24,4);gl.drawArrays(gl.TRIANGLES,0,3);let restored=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,restored);o.restoredPixel=Array.from(restored);o.restoreError=gl.getError();o.lost=gl.isContextLost();return o})()"#).unwrap();
    // WebGL permits either robust fetches or INVALID_OPERATION for out-of-range attributes.
    let range_error = actual
        .as_object_mut()
        .unwrap()
        .remove("pastBufferDrawError")
        .unwrap()
        .as_u64()
        .unwrap();
    assert!(range_error == 0 || range_error == 1282);
    // Validate invalid types and sizes even when ARRAY_BUFFER is null; Chromium skips these checks.
    let mut expected = serde_json::from_str::<serde_json::Value>(r#"{"formats": {"BYTE_false": {"pointerError": 0, "pixel": [0, 255, 0, 255], "error": 0, "type": 5120, "normalized": false, "stride": 6, "size": 4, "bufferIdentity": true}, "BYTE_true": {"pointerError": 0, "pixel": [0, 129, 255, 255], "error": 0, "type": 5120, "normalized": true, "stride": 6, "size": 4, "bufferIdentity": true}, "UNSIGNED_BYTE_false": {"pointerError": 0, "pixel": [0, 255, 0, 255], "error": 0, "type": 5121, "normalized": false, "stride": 6, "size": 4, "bufferIdentity": true}, "UNSIGNED_BYTE_true": {"pointerError": 0, "pixel": [64, 128, 255, 255], "error": 0, "type": 5121, "normalized": true, "stride": 6, "size": 4, "bufferIdentity": true}, "SHORT_false": {"pointerError": 0, "pixel": [0, 255, 0, 255], "error": 0, "type": 5122, "normalized": false, "stride": 12, "size": 4, "bufferIdentity": true}, "SHORT_true": {"pointerError": 0, "pixel": [0, 128, 255, 255], "error": 0, "type": 5122, "normalized": true, "stride": 12, "size": 4, "bufferIdentity": true}, "UNSIGNED_SHORT_false": {"pointerError": 0, "pixel": [0, 255, 0, 255], "error": 0, "type": 5123, "normalized": false, "stride": 12, "size": 4, "bufferIdentity": true}, "UNSIGNED_SHORT_true": {"pointerError": 0, "pixel": [64, 128, 255, 255], "error": 0, "type": 5123, "normalized": true, "stride": 12, "size": 4, "bufferIdentity": true}, "FLOAT_false": {"pointerError": 0, "pixel": [64, 128, 255, 255], "error": 0, "type": 5126, "normalized": false, "stride": 24, "size": 4, "bufferIdentity": true}, "FLOAT_true": {"pointerError": 0, "pixel": [64, 128, 255, 255], "error": 0, "type": 5126, "normalized": true, "stride": 24, "size": 4, "bufferIdentity": true}}, "errors": {"missing": {"exception": "TypeError", "error": 0}, "five": {"exception": "TypeError", "error": 0}, "badIndex": {"exception": null, "error": 1281}, "negativeIndex": {"exception": null, "error": 1281}, "badType": {"exception": null, "error": 1280}, "badSize": {"exception": null, "error": 1281}, "badStride": {"exception": null, "error": 1281}, "tooLargeStride": {"exception": null, "error": 1281}, "stride255Byte": {"exception": null, "error": 0}, "offsetMisaligned": {"exception": null, "error": 1282}, "strideMisaligned": {"exception": null, "error": 1282}, "negativeOffset": {"exception": null, "error": 1281}, "largeOffset": {"exception": null, "error": 1282}, "wrapOffset": {"exception": null, "error": 0}, "fractionOffset": {"exception": null, "error": 0}, "nanOffset": {"exception": null, "error": 0}, "infiniteOffset": {"exception": null, "error": 0}, "wrappedArgs": {"exception": null, "error": 0}, "bigintIndex": {"exception": "TypeError", "error": 0}, "bigintOffset": {"exception": "TypeError", "error": 0}, "symbolStride": {"exception": "TypeError", "error": 0}, "badIndexType": {"exception": null, "error": 1281}, "badSizeType": {"exception": null, "error": 1280}, "badStrideType": {"exception": null, "error": 1280}, "offsetPastBuffer": {"exception": null, "error": 0}, "unbound": {"exception": null, "error": 0}, "unboundBadType": {"exception": null, "error": 1280}, "unboundBadIndex": {"exception": null, "error": 1281}, "unboundBadSize": {"exception": null, "error": 1281}, "unboundMisaligned": {"exception": null, "error": 1282}}, "unboundDrawError": 1282, "nullBinding": true, "restoredPixel": [64, 128, 255, 255], "restoreError": 0, "lost": false}"#).unwrap();
    // 64 / 127 at mediump can fall on either side of the 128.5 rounding boundary.
    // Keep exact byte comparisons for the bundled software backend.
    if std::env::var("OBSCURA_WEBGL_BACKEND").as_deref() == Ok("radv") {
        let value = actual["formats"]["BYTE_true"]["pixel"][1].as_u64().unwrap();
        assert!(matches!(value, 128 | 129), "unexpected quantization {value}");
        expected["formats"]["BYTE_true"]["pixel"][1] = json!(value);
    }
    assert_eq!(actual, expected);
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 1);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=globalThis.pointerGl;gl.clearColor(0,0,0,0);const o={lossError:gl.getError()};for(const[n,args]of [['lostValid',[0,4,gl.FLOAT,false,0,0]],['lostMissing',[]],['lostBad',[999,99,0xdead,false,-1,-1]],['lostBigint',[0n,4,gl.FLOAT,false,0,0]],['lostSymbol',[0,4,gl.FLOAT,false,0,Symbol()]]]){try{gl.vertexAttribPointer(...args);o[n]={exception:null,error:gl.getError()}}catch(e){o[n]={exception:e.name,error:gl.getError()}}}return o})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"lossError": 37442, "lostValid": {"exception": null, "error": 0}, "lostMissing": {"exception": "TypeError", "error": 0}, "lostBad": {"exception": null, "error": 0}, "lostBigint": {"exception": "TypeError", "error": 0}, "lostSymbol": {"exception": "TypeError", "error": 0}}"#).unwrap());
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_buffer_data_resolves_overloads_and_captures_native_source_bytes() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl'),out={},T=gl.ARRAY_BUFFER,U=gl.STATIC_DRAW;globalThis.bufferDataGl=gl;function run(name,args){let b=gl.createBuffer();gl.bindBuffer(T,b);try{gl.bufferData(...args);out[name]={exception:null,error:gl.getError(),size:gl.getBufferParameter(T,gl.BUFFER_SIZE)}}catch(e){out[name]={exception:e.name,error:gl.getError(),size:gl.getBufferParameter(T,gl.BUFFER_SIZE)}}gl.deleteBuffer(b)}let backing=new Uint8Array([99,1,2,3,99]);let view=backing.subarray(1,4);Object.defineProperties(view,{buffer:{value:new ArrayBuffer(64)},byteOffset:{value:0},byteLength:{value:64}});let detached=new ArrayBuffer(8);let detachedView=new Uint8Array(detached);const moved=detached.transfer();if(detached.byteLength!==0||moved.byteLength!==8)throw Error("Native transfer did not detach the input");const inputs=[['fraction',5.9],['string','5.9'],['array',[7]],['nonNumericArray',[1,2]],['objectValueOf',{valueOf(){return 9.9}}],['nonNumericObject',{}],['nan',NaN],['infinity',Infinity],['negativeFraction',-.9],['negative',-1.9],['wrap64',2**64],['negative64',2**63],['null',null],['undefined',undefined],['bigint',1n],['symbol',Symbol()],['arrayBuffer',new ArrayBuffer(3)],['subview',view],['dataView',new DataView(backing.buffer,1,3)],['detachedBuffer',detached],['detachedView',detachedView]];if(typeof SharedArrayBuffer==='function')inputs.push(['sharedBuffer',new SharedArrayBuffer(3)],['sharedView',new Uint8Array(new SharedArrayBuffer(3))]);for(const[n,x]of inputs)run(n,[T,x,U]);for(const[n,args]of [['missing',[]],['two',[T,4]],['badTargetNull',[0xdead,null,U]],['badUsageNull',[T,null,0xdead]],['badTargetBigint',[0xdead,1n,U]],['badUsageBigint',[T,1n,0xdead]],['wrappedEnums',[T+2**32,4,U+2**32]]])run(n,args);const order=[];run('coercionOrder',[{valueOf(){order.push('target');return T}},{valueOf(){order.push('data');return 4}},{valueOf(){order.push('usage');return U}}]);out.conversionOrder=order;const usageDetached=new ArrayBuffer(8);run('detachedDuringUsage',[T,usageDetached,{valueOf(){const moved=usageDetached.transfer();if(usageDetached.byteLength!==0||moved.byteLength!==8)throw Error('Detach failed');return U}}]);function sh(type,src){let s=gl.createShader(type);gl.shaderSource(s,src);gl.compileShader(s);return s}const program=gl.createProgram();gl.attachShader(program,sh(gl.VERTEX_SHADER,'attribute vec2 pos;void main(){gl_Position=vec4(pos,0.,1.);}'));gl.attachShader(program,sh(gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}'));gl.linkProgram(program);gl.useProgram(program);const loc=gl.getAttribLocation(program,'pos'),buffer=gl.createBuffer();gl.bindBuffer(T,buffer);gl.enableVertexAttribArray(loc);function draw(){gl.vertexAttribPointer(loc,2,gl.FLOAT,false,0,0);gl.clearColor(0,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);gl.drawArrays(gl.TRIANGLES,0,3);const pixels=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);return{pixel:Array.from(pixels),error:gl.getError()}}const shared=new SharedArrayBuffer(24);new Float32Array(shared).set([-1,-1,3,-1,-1,3]);gl.bufferData(T,shared,U);out.render={shared:draw()};const source=new Float32Array([99,-1,-1,3,-1,-1,3,99]),slice=new Float32Array(source.buffer,4,6);Object.defineProperties(slice,{buffer:{value:new ArrayBuffer(1)},byteOffset:{value:0},byteLength:{value:1}});gl.bufferData(T,slice,U);out.render.shadowedView=draw();const transferSource=new Float32Array([-1,-1,3,-1,-1,3]).buffer;gl.bufferData(T,transferSource,{valueOf(){const moved=transferSource.transfer();if(transferSource.byteLength!==0||moved.byteLength!==24)throw Error('Detach failed');return U}});out.render.detachedDuringUsage=draw();const mutated=new ArrayBuffer(24);gl.bufferData(T,mutated,{valueOf(){new Float32Array(mutated).set([-1,-1,3,-1,-1,3]);return U}});out.render.mutatedDuringUsage=draw();const movedMutation=new ArrayBuffer(24);gl.bufferData(T,movedMutation,{valueOf(){const moved=movedMutation.transfer();new Float32Array(moved).set([-1,-1,3,-1,-1,3]);return U}});out.render.movedMutationDuringUsage=draw();gl.bufferData(T,'24.9',U);out.render.numericCleared=draw();const liveOriginal=new Float32Array([-1,-1,3,-1,-1,3]).buffer;gl.bufferData(T,liveOriginal,{valueOf(){return U}});out.liveOriginal={byteLength:liveOriginal.byteLength,render:draw()};const throwingSource=new ArrayBuffer(24);let thrown;try{gl.bufferData(T,throwingSource,{valueOf(){throw new RangeError('usage sentinel')}})}catch(e){thrown=e.name}out.throwingUsage={exception:thrown,error:gl.getError(),byteLength:throwingSource.byteLength,previousRender:draw()};return out})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"fraction": {"exception": null, "error": 0, "size": 5}, "string": {"exception": null, "error": 0, "size": 5}, "array": {"exception": null, "error": 0, "size": 7}, "nonNumericArray": {"exception": null, "error": 0, "size": 0}, "objectValueOf": {"exception": null, "error": 0, "size": 9}, "nonNumericObject": {"exception": null, "error": 0, "size": 0}, "nan": {"exception": null, "error": 0, "size": 0}, "infinity": {"exception": null, "error": 0, "size": 0}, "negativeFraction": {"exception": null, "error": 0, "size": 0}, "negative": {"exception": null, "error": 1281, "size": 0}, "wrap64": {"exception": null, "error": 0, "size": 0}, "negative64": {"exception": null, "error": 1281, "size": 0}, "null": {"exception": null, "error": 1281, "size": 0}, "undefined": {"exception": null, "error": 1281, "size": 0}, "bigint": {"exception": "TypeError", "error": 0, "size": 0}, "symbol": {"exception": "TypeError", "error": 0, "size": 0}, "arrayBuffer": {"exception": null, "error": 0, "size": 3}, "subview": {"exception": null, "error": 0, "size": 3}, "dataView": {"exception": null, "error": 0, "size": 3}, "detachedBuffer": {"exception": null, "error": 0, "size": 0}, "detachedView": {"exception": null, "error": 0, "size": 0}, "sharedBuffer": {"exception": null, "error": 0, "size": 3}, "sharedView": {"exception": null, "error": 0, "size": 3}, "missing": {"exception": "TypeError", "error": 0, "size": 0}, "two": {"exception": "TypeError", "error": 0, "size": 0}, "badTargetNull": {"exception": null, "error": 1281, "size": 0}, "badUsageNull": {"exception": null, "error": 1281, "size": 0}, "badTargetBigint": {"exception": "TypeError", "error": 0, "size": 0}, "badUsageBigint": {"exception": "TypeError", "error": 0, "size": 0}, "wrappedEnums": {"exception": null, "error": 0, "size": 4}, "coercionOrder": {"exception": null, "error": 0, "size": 4}, "conversionOrder": ["target", "data", "usage"], "detachedDuringUsage": {"exception": null, "error": 0, "size": 8}, "render": {"shared": {"pixel": [0, 255, 0, 255], "error": 0}, "shadowedView": {"pixel": [0, 255, 0, 255], "error": 0}, "detachedDuringUsage": {"pixel": [0, 255, 0, 255], "error": 0}, "mutatedDuringUsage": {"pixel": [0, 255, 0, 255], "error": 0}, "movedMutationDuringUsage": {"pixel": [0, 255, 0, 255], "error": 0}, "numericCleared": {"pixel": [0, 0, 0, 255], "error": 0}}, "liveOriginal": {"byteLength": 24, "render": {"pixel": [0, 255, 0, 255], "error": 0}}, "throwingUsage": {"exception": "RangeError", "error": 0, "byteLength": 24, "previousRender": {"pixel": [0, 255, 0, 255], "error": 0}}}"#).unwrap());
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl'),T=gl.ARRAY_BUFFER,U=gl.STATIC_DRAW,o={};const rab=new ArrayBuffer(8,{maxByteLength:16}),gsab=new SharedArrayBuffer(8,{maxByteLength:16});o.rabSupported=rab.resizable;o.gsabSupported=gsab.growable;function check(n,data,change){let called=false,b=gl.createBuffer();gl.bindBuffer(T,b);try{gl.bufferData(T,data,change?{valueOf(){called=true;change();return U}}:U);o[n]={exception:null,error:gl.getError(),size:gl.getBufferParameter(T,gl.BUFFER_SIZE),usageCalled:called}}catch(e){o[n]={exception:e.name,error:gl.getError(),size:gl.getBufferParameter(T,gl.BUFFER_SIZE),usageCalled:called}}gl.deleteBuffer(b)}check('rab',rab);check('rabView',new Uint8Array(rab));check('rabDataView',new DataView(rab));check('rabResize',rab,()=>rab.resize(16));check('rabViewResize',new Uint8Array(rab),()=>rab.resize(4));check('gsab',gsab);check('gsabView',new Uint8Array(gsab));check('gsabGrow',gsab,()=>gsab.grow(16));const detachedRabView=new Uint8Array(rab);const fixed=rab.transferToFixedLength();check('fixedTransferred',fixed);check('detachedRab',rab);check('detachedRabView',detachedRabView);return o})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"rabSupported": true, "gsabSupported": true, "rab": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "rabView": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "rabDataView": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "rabResize": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "rabViewResize": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "gsab": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "gsabView": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "gsabGrow": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "fixedTransferred": {"exception": null, "error": 0, "size": 8, "usageCalled": false}, "detachedRab": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}, "detachedRabView": {"exception": "TypeError", "error": 0, "size": 0, "usageCalled": false}}"#).unwrap());
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 1);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=globalThis.bufferDataGl;gl.clearColor(0,0,0,0);const o={lossError:gl.getError()};for(const[n,args]of [['valid',[gl.ARRAY_BUFFER,8,gl.STATIC_DRAW]],['null',[gl.ARRAY_BUFFER,null,gl.STATIC_DRAW]],['bad',[0xdead,-1,0xdead]],['missing',[]],['bigint',[gl.ARRAY_BUFFER,1n,gl.STATIC_DRAW]],['symbol',[gl.ARRAY_BUFFER,1,Symbol()]]]){try{gl.bufferData(...args);o[n]={exception:null,error:gl.getError()}}catch(e){o[n]={exception:e.name,error:gl.getError()}}}return o})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"lossError": 37442, "valid": {"exception": null, "error": 0}, "null": {"exception": null, "error": 0}, "bad": {"exception": null, "error": 0}, "missing": {"exception": "TypeError", "error": 0}, "bigint": {"exception": "TypeError", "error": 0}, "symbol": {"exception": "TypeError", "error": 0}}"#).unwrap());
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_buffer_data_private_views_ignore_author_prototype_overrides() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true}),T=gl.ARRAY_BUFFER,U=gl.STATIC_DRAW,out={};function sh(type,src){let s=gl.createShader(type);gl.shaderSource(s,src);gl.compileShader(s);return s}const program=gl.createProgram();gl.attachShader(program,sh(gl.VERTEX_SHADER,'attribute vec2 pos;void main(){gl_Position=vec4(pos,0.,1.);}'));gl.attachShader(program,sh(gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}'));gl.linkProgram(program);gl.useProgram(program);const loc=gl.getAttribLocation(program,'pos'),buffer=gl.createBuffer();gl.bindBuffer(T,buffer);gl.enableVertexAttribArray(loc);function draw(){gl.vertexAttribPointer(loc,2,gl.FLOAT,false,0,0);gl.clearColor(0,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);gl.drawArrays(gl.TRIANGLES,0,3);const pixels=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);return{pixel:Array.from(pixels),error:gl.getError()}}gl.bufferData(T,new Float32Array([-1,-1,3,-1,-1,3]),U);out.initial=draw();const typedProto=Object.getPrototypeOf(Uint8Array.prototype),descriptors=Object.fromEntries(['length','byteLength','byteOffset','buffer','set','subarray'].map(name=>[name,Object.getOwnPropertyDescriptor(typedProto,name)])),lengthSource=new Float32Array([-1,-1,3,-1,-1,3]).buffer;let lengthException=null;try{gl.bufferData(T,lengthSource,{valueOf(){for(const name of Object.keys(descriptors))Object.defineProperty(typedProto,name,{configurable:true,get(){throw new Error('author '+name)}});return U}})}catch(e){lengthException=e.name}finally{Object.defineProperties(typedProto,descriptors)}out.lengthOverride={exception:lengthException,error:gl.getError(),size:gl.getBufferParameter(T,gl.BUFFER_SIZE),byteLength:lengthSource.byteLength,render:draw()};let throwingLengthException=null;try{gl.bufferData(T,lengthSource,{valueOf(){for(const name of Object.keys(descriptors))Object.defineProperty(typedProto,name,{configurable:true,get(){throw new Error('author '+name)}});throw new RangeError('usage sentinel')}})}catch(e){throwingLengthException=e.name}finally{Object.defineProperties(typedProto,descriptors)}out.throwingLengthOverride={exception:throwingLengthException,error:gl.getError(),size:gl.getBufferParameter(T,gl.BUFFER_SIZE),byteLength:lengthSource.byteLength,render:draw()};return out})()"#).unwrap(),serde_json::from_str::<serde_json::Value>(r#"{"initial": {"pixel": [0, 255, 0, 255], "error": 0}, "lengthOverride": {"exception": null, "error": 0, "size": 24, "byteLength": 24, "render": {"pixel": [0, 255, 0, 255], "error": 0}}, "throwingLengthOverride": {"exception": "RangeError", "error": 0, "size": 24, "byteLength": 24, "render": {"pixel": [0, 255, 0, 255], "error": 0}}}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_color_renderbuffers_report_real_formats_render_and_retain_deleted_attachments() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(()=>{const gl=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true}),o={};function shader(type,src){let s=gl.createShader(type);gl.shaderSource(s,src);gl.compileShader(s);if(!gl.getShaderParameter(s,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(s));return s}let p=gl.createProgram();gl.attachShader(p,shader(gl.VERTEX_SHADER,'attribute vec2 pos;void main(){gl_Position=vec4(pos,0.,1.);}'));gl.attachShader(p,shader(gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(.2,.4,.8,.6);}'));gl.linkProgram(p);gl.useProgram(p);let v=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,v);gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),gl.STATIC_DRAW);let a=gl.getAttribLocation(p,'pos');gl.enableVertexAttribArray(a);gl.vertexAttribPointer(a,2,gl.FLOAT,false,0,0);function pixel(){let q=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,q);return Array.from(q)}for(const n of ['RGBA4','RGB565','RGB5_A1']){const x=o[n]={},r=gl.createRenderbuffer(),f=gl.createFramebuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,r);gl.renderbufferStorage(gl.RENDERBUFFER,gl[n],4,4);x.storageError=gl.getError();x.queries={};for(const pn of ['WIDTH','HEIGHT','INTERNAL_FORMAT','RED_SIZE','GREEN_SIZE','BLUE_SIZE','ALPHA_SIZE','DEPTH_SIZE','STENCIL_SIZE'])x.queries[pn]=gl.getRenderbufferParameter(gl.RENDERBUFFER,gl['RENDERBUFFER_'+pn]);x.queryError=gl.getError();gl.bindFramebuffer(gl.FRAMEBUFFER,f);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.RENDERBUFFER,r);x.attachError=gl.getError();x.complete=gl.checkFramebufferStatus(gl.FRAMEBUFFER);x.type=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE);x.identity=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===r;x.initial=pixel();gl.clearColor(.1,.2,.3,.4);gl.clear(gl.COLOR_BUFFER_BIT);x.clear=pixel();gl.drawArrays(gl.TRIANGLES,0,3);x.draw=pixel();x.drawError=gl.getError();gl.bindFramebuffer(gl.FRAMEBUFFER,null);gl.deleteRenderbuffer(r);gl.bindFramebuffer(gl.FRAMEBUFFER,f);x.retained=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===r;x.retainedPixel=pixel();gl.deleteRenderbuffer(r);x.repeatRetained=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===r;gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.RENDERBUFFER,null);x.detachedType=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE);x.finalError=gl.getError();gl.deleteFramebuffer(f);}return o})()"#).unwrap();
    let mut expected = serde_json::from_str::<serde_json::Value>(r#"{"RGBA4": {"storageError": 0, "queries": {"WIDTH": 4, "HEIGHT": 4, "INTERNAL_FORMAT": 32854, "RED_SIZE": 4, "GREEN_SIZE": 4, "BLUE_SIZE": 4, "ALPHA_SIZE": 4, "DEPTH_SIZE": 0, "STENCIL_SIZE": 0}, "queryError": 0, "attachError": 0, "complete": 36053, "type": 36161, "identity": true, "initial": [0, 0, 0, 0], "clear": [34, 51, 68, 102], "draw": [51, 102, 204, 153], "drawError": 0, "retained": true, "retainedPixel": [51, 102, 204, 153], "repeatRetained": true, "detachedType": 0, "finalError": 0}, "RGB565": {"storageError": 0, "queries": {"WIDTH": 4, "HEIGHT": 4, "INTERNAL_FORMAT": 36194, "RED_SIZE": 5, "GREEN_SIZE": 6, "BLUE_SIZE": 5, "ALPHA_SIZE": 0, "DEPTH_SIZE": 0, "STENCIL_SIZE": 0}, "queryError": 0, "attachError": 0, "complete": 36053, "type": 36161, "identity": true, "initial": [0, 0, 0, 255], "clear": [25, 53, 74, 255], "draw": [49, 101, 206, 255], "drawError": 0, "retained": true, "retainedPixel": [49, 101, 206, 255], "repeatRetained": true, "detachedType": 0, "finalError": 0}, "RGB5_A1": {"storageError": 0, "queries": {"WIDTH": 4, "HEIGHT": 4, "INTERNAL_FORMAT": 32855, "RED_SIZE": 5, "GREEN_SIZE": 5, "BLUE_SIZE": 5, "ALPHA_SIZE": 1, "DEPTH_SIZE": 0, "STENCIL_SIZE": 0}, "queryError": 0, "attachError": 0, "complete": 36053, "type": 36161, "identity": true, "initial": [0, 0, 0, 0], "clear": [25, 49, 74, 0], "draw": [49, 99, 206, 255], "drawError": 0, "retained": true, "retainedPixel": [49, 99, 206, 255], "repeatRetained": true, "detachedType": 0, "finalError": 0}}"#).unwrap();
    // 0.1 falls halfway between the two nearest 4-bit reds. Readback expands each step to 17.
    // Keep exact byte comparisons for the bundled software backend.
    if std::env::var("OBSCURA_WEBGL_BACKEND").as_deref() == Ok("radv") {
        let value = actual["RGBA4"]["clear"][0].as_u64().unwrap();
        assert!(matches!(value, 17 | 34), "unexpected quantization {value}");
        expected["RGBA4"]["clear"][0] = json!(value);
    }
    assert_eq!(actual, expected);
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_stencil_context_options_negotiate_real_separate_buffer_capabilities() {
    let before = children();
    for alpha in [false, true] {
        for depth in [false, true] {
            for stencil in [false, true] {
                let mut runtime = runtime();
                let options = json!({"alpha": alpha, "depth": depth, "stencil": stencil});
                let script = format!(
                    r#"(() => {{const requested={options}, c=document.getElementById('canvas'), g=c.getContext('webgl',requested);if(!g)return null;const attrs=g.getContextAttributes();return {{attributes:[attrs.alpha,attrs.depth,attrs.stencil],bits:['RED_BITS','GREEN_BITS','BLUE_BITS','ALPHA_BITS','DEPTH_BITS','STENCIL_BITS'].map(n=>g.getParameter(g[n])),error:g.getError()}}}})()"#
                );
                let actual = runtime.evaluate(&script).unwrap();
                assert_eq!(
                    actual["attributes"],
                    json!([alpha, depth, stencil]),
                    "{options}: {actual}"
                );
                let bits = actual["bits"].as_array().unwrap();
                assert!(bits[..3].iter().all(|value| value.as_u64().unwrap() >= 8));
                assert_eq!(bits[3], json!(if alpha { 8 } else { 0 }));
                if depth {
                    assert!(bits[4].as_u64().unwrap() >= 16);
                } else {
                    assert_eq!(bits[4], json!(0));
                }
                assert_eq!(bits[5], json!(if stencil { 8 } else { 0 }));
                assert_eq!(actual["error"], json!(0));
                drop(runtime);
                assert_eq!(children(), before);
            }
        }
    }
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_stencil_state_and_capabilities_validate_and_preserve_front_and_back() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const r=(() => {
  function create(attributes) { const canvas=document.createElement('canvas');canvas.width=canvas.height=4;return canvas.getContext('webgl',attributes); }
  const plain=create({stencil:false,preserveDrawingBuffer:true}),gl=create({stencil:true,preserveDrawingBuffer:true});
  if(!plain||!gl)throw Error('WebGL unavailable');
  const out={negotiation:{without:{attributes:plain.getContextAttributes(),stencilBits:plain.getParameter(plain.STENCIL_BITS)},with:{attributes:gl.getContextAttributes(),stencilBits:gl.getParameter(gl.STENCIL_BITS)}},cases:{}};
  const names=['STENCIL_CLEAR_VALUE','STENCIL_FUNC','STENCIL_REF','STENCIL_VALUE_MASK','STENCIL_WRITEMASK','STENCIL_FAIL','STENCIL_PASS_DEPTH_FAIL','STENCIL_PASS_DEPTH_PASS','STENCIL_BACK_FUNC','STENCIL_BACK_REF','STENCIL_BACK_VALUE_MASK','STENCIL_BACK_WRITEMASK','STENCIL_BACK_FAIL','STENCIL_BACK_PASS_DEPTH_FAIL','STENCIL_BACK_PASS_DEPTH_PASS'];
  function state(){return Object.fromEntries(names.map(name=>[name,gl.getParameter(gl[name])]))}
  function reset(){while(gl.getError());gl.disable(gl.STENCIL_TEST);gl.clearStencil(0);gl.stencilFunc(gl.ALWAYS,0,0xffffffff);gl.stencilMask(0xffffffff);gl.stencilOp(gl.KEEP,gl.KEEP,gl.KEEP);}
  function check(name,fn){reset();let exception=null;try{fn()}catch(e){exception=e.name}out.cases[name]={exception,error:gl.getError(),state:state()};}
  check('clearNegative',()=>gl.clearStencil(-1));
  check('clearWrap',()=>gl.clearStencil(4294967297));
  check('clearFraction',()=>gl.clearStencil(-1.9));
  check('clearNaN',()=>gl.clearStencil(NaN));
  check('clearInfinity',()=>gl.clearStencil(Infinity));
  check('clearMissing',()=>gl.clearStencil());
  check('clearBigInt',()=>gl.clearStencil(1n));
  check('clearSymbol',()=>gl.clearStencil(Symbol()));
  check('funcBoth',()=>gl.stencilFunc(gl.LESS,300,0x1ff));
  check('funcFrontNegative',()=>gl.stencilFuncSeparate(gl.FRONT,gl.LESS,-1,0x1ff));
  check('funcBack',()=>gl.stencilFuncSeparate(gl.BACK,gl.GREATER,0x7fffffff,-1));
  check('funcWrap',()=>gl.stencilFuncSeparate(gl.FRONT+2**32,gl.NOTEQUAL+2**32,2**32+1,-1));
  check('funcStrings',()=>gl.stencilFuncSeparate(String(gl.FRONT_AND_BACK),String(gl.EQUAL),'3.9','-1'));
  check('funcBadFace',()=>gl.stencilFuncSeparate(0xdead,gl.ALWAYS,0,0));
  check('funcBadFunc',()=>gl.stencilFuncSeparate(gl.FRONT,0xdead,0,0));
  check('funcMissing',()=>gl.stencilFunc(gl.ALWAYS,1));
  check('funcSeparateMissing',()=>gl.stencilFuncSeparate(gl.FRONT,gl.ALWAYS,1));
  check('funcBigIntRef',()=>gl.stencilFunc(gl.ALWAYS,1n,0));
  check('funcBigIntMask',()=>gl.stencilFunc(gl.ALWAYS,1,1n));
  check('funcInvalidFaceBigIntRef',()=>gl.stencilFuncSeparate(0xdead,0xdead,1n,0));
  check('maskNegative',()=>gl.stencilMask(-1));
  check('maskWrap',()=>gl.stencilMask(2**32+3));
  check('maskFront',()=>gl.stencilMaskSeparate(gl.FRONT,0x13579bdf));
  check('maskBack',()=>gl.stencilMaskSeparate(gl.BACK,0x2468ace0));
  check('maskBoth',()=>gl.stencilMaskSeparate(gl.FRONT_AND_BACK,0));
  check('maskBadFace',()=>gl.stencilMaskSeparate(0xdead,1));
  check('maskMissing',()=>gl.stencilMask());
  check('maskSeparateMissing',()=>gl.stencilMaskSeparate(gl.FRONT));
  check('maskSymbol',()=>gl.stencilMask(Symbol()));
  check('opBoth',()=>gl.stencilOp(gl.REPLACE,gl.INCR,gl.DECR));
  check('opFront',()=>gl.stencilOpSeparate(gl.FRONT,gl.ZERO,gl.INVERT,gl.INCR_WRAP));
  check('opBack',()=>gl.stencilOpSeparate(gl.BACK,gl.DECR_WRAP,gl.KEEP,gl.REPLACE));
  check('opBadFace',()=>gl.stencilOpSeparate(0xdead,gl.KEEP,gl.KEEP,gl.KEEP));
  check('opBadFail',()=>gl.stencilOpSeparate(gl.FRONT,0xdead,gl.KEEP,gl.KEEP));
  check('opBadDepthFail',()=>gl.stencilOpSeparate(gl.FRONT,gl.KEEP,0xdead,gl.KEEP));
  check('opBadPass',()=>gl.stencilOpSeparate(gl.FRONT,gl.KEEP,gl.KEEP,0xdead));
  check('opMissing',()=>gl.stencilOp(gl.KEEP,gl.KEEP));
  check('opSeparateMissing',()=>gl.stencilOpSeparate(gl.FRONT,gl.KEEP,gl.KEEP));
  check('opWrap',()=>gl.stencilOpSeparate(gl.FRONT+2**32,gl.INCR+2**32,gl.DECR+2**32,gl.KEEP+2**32));
  check('opBigInt',()=>gl.stencilOp(gl.KEEP,gl.KEEP,1n));
  check('enable',()=>gl.enable(gl.STENCIL_TEST));out.enabled=gl.isEnabled(gl.STENCIL_TEST);
  gl.disable(gl.STENCIL_TEST);out.disabled=gl.isEnabled(gl.STENCIL_TEST);out.finalError=gl.getError();
  return out;
})();return {negotiation:[r.negotiation.without.stencilBits,r.negotiation.with.stencilBits],cases:Object.fromEntries(Object.entries(r.cases).map(([name,value])=>[name,[value.exception,value.error,Object.values(value.state)]])),enabled:r.enabled,disabled:r.disabled,error:r.finalError}})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"negotiation":[0,8],"cases":{"clearNegative":[null,0,[-1,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearWrap":[null,0,[1,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearFraction":[null,0,[-1,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearNaN":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearInfinity":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearBigInt":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"clearSymbol":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcBoth":[null,0,[0,513,255,511,4294967295,7680,7680,7680,513,255,511,4294967295,7680,7680,7680]],"funcFrontNegative":[null,0,[0,513,0,511,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcBack":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,516,255,4294967295,4294967295,7680,7680,7680]],"funcWrap":[null,0,[0,517,1,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcStrings":[null,0,[0,514,3,4294967295,4294967295,7680,7680,7680,514,3,4294967295,4294967295,7680,7680,7680]],"funcBadFace":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcBadFunc":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcSeparateMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcBigIntRef":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcBigIntMask":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"funcInvalidFaceBigIntRef":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"maskNegative":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"maskWrap":[null,0,[0,519,0,4294967295,3,7680,7680,7680,519,0,4294967295,3,7680,7680,7680]],"maskFront":[null,0,[0,519,0,4294967295,324508639,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"maskBack":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,610839776,7680,7680,7680]],"maskBoth":[null,0,[0,519,0,4294967295,0,7680,7680,7680,519,0,4294967295,0,7680,7680,7680]],"maskBadFace":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"maskMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"maskSeparateMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"maskSymbol":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opBoth":[null,0,[0,519,0,4294967295,4294967295,7681,7682,7683,519,0,4294967295,4294967295,7681,7682,7683]],"opFront":[null,0,[0,519,0,4294967295,4294967295,0,5386,34055,519,0,4294967295,4294967295,7680,7680,7680]],"opBack":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,34056,7680,7681]],"opBadFace":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opBadFail":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opBadDepthFail":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opBadPass":[null,1280,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opSeparateMissing":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opWrap":[null,0,[0,519,0,4294967295,4294967295,7682,7683,7680,519,0,4294967295,4294967295,7680,7680,7680]],"opBigInt":["TypeError",0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]],"enable":[null,0,[0,519,0,4294967295,4294967295,7680,7680,7680,519,0,4294967295,4294967295,7680,7680,7680]]},"enabled":true,"disabled":false,"error":0}"#).unwrap());
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=document.createElement('canvas').getContext('webgl',{stencil:true}),o={};function probe(n,f){try{o[n]={value:f(),error:gl.getError()}}catch(e){o[n]={exception:e.name,error:gl.getError()}}}for(const n of ['BLEND','CULL_FACE','DEPTH_TEST','DITHER','POLYGON_OFFSET_FILL','SAMPLE_ALPHA_TO_COVERAGE','SAMPLE_COVERAGE','SCISSOR_TEST','STENCIL_TEST']){const before=gl.isEnabled(gl[n]);gl.enable(gl[n]);const enabled=gl.isEnabled(gl[n]);gl.disable(gl[n]);o[n]={before,enabled,disabled:gl.isEnabled(gl[n]),error:gl.getError()}}for(const method of ['enable','disable','isEnabled']){probe(method+'Missing',()=>gl[method]());probe(method+'Undefined',()=>gl[method](undefined));probe(method+'BigInt',()=>gl[method](1n));probe(method+'Symbol',()=>gl[method](Symbol()));probe(method+'Wrapped',()=>gl[method](gl.STENCIL_TEST+2**32));}o.final=gl.isEnabled(gl.STENCIL_TEST);return o})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"BLEND":{"before":false,"enabled":true,"disabled":false,"error":0},"CULL_FACE":{"before":false,"enabled":true,"disabled":false,"error":0},"DEPTH_TEST":{"before":false,"enabled":true,"disabled":false,"error":0},"DITHER":{"before":true,"enabled":true,"disabled":false,"error":0},"POLYGON_OFFSET_FILL":{"before":false,"enabled":true,"disabled":false,"error":0},"SAMPLE_ALPHA_TO_COVERAGE":{"before":false,"enabled":true,"disabled":false,"error":0},"SAMPLE_COVERAGE":{"before":false,"enabled":true,"disabled":false,"error":0},"SCISSOR_TEST":{"before":false,"enabled":true,"disabled":false,"error":0},"STENCIL_TEST":{"before":false,"enabled":true,"disabled":false,"error":0},"enableMissing":{"exception":"TypeError","error":0},"enableUndefined":{"error":1280},"enableBigInt":{"exception":"TypeError","error":0},"enableSymbol":{"exception":"TypeError","error":0},"enableWrapped":{"error":0},"disableMissing":{"exception":"TypeError","error":0},"disableUndefined":{"error":1280},"disableBigInt":{"exception":"TypeError","error":0},"disableSymbol":{"exception":"TypeError","error":0},"disableWrapped":{"error":0},"isEnabledMissing":{"exception":"TypeError","error":0},"isEnabledUndefined":{"value":false,"error":1280},"isEnabledBigInt":{"exception":"TypeError","error":0},"isEnabledSymbol":{"exception":"TypeError","error":0},"isEnabledWrapped":{"value":false,"error":0},"final":false}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_stencil_masks_reference_clamping_and_operations_control_real_draws() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
 function setup(stencil){const c=document.createElement('canvas');c.width=c.height=4;const g=c.getContext('webgl',{stencil,antialias:false,preserveDrawingBuffer:true});if(!g)throw Error('WebGL unavailable');const p=g.createProgram();for(const [kind,source]of[[g.VERTEX_SHADER,'attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}'],[g.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}']]){const s=g.createShader(kind);g.shaderSource(s,source);g.compileShader(s);g.attachShader(p,s)}g.linkProgram(p);if(!g.getProgramParameter(p,g.LINK_STATUS))throw Error(g.getProgramInfoLog(p));g.useProgram(p);const b=g.createBuffer();g.bindBuffer(g.ARRAY_BUFFER,b);g.bufferData(g.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),g.STATIC_DRAW);const loc=g.getAttribLocation(p,'p');g.enableVertexAttribArray(loc);g.vertexAttribPointer(loc,2,g.FLOAT,false,0,0);return g}
 const out={};
 for(const stencil of[false,true]){const gl=setup(stencil),results={bits:gl.getParameter(gl.STENCIL_BITS),cases:{}};
 function reset(){while(gl.getError());gl.disable(gl.DEPTH_TEST);gl.disable(gl.SCISSOR_TEST);gl.colorMask(true,true,true,true);gl.stencilMask(0xffffffff);gl.stencilFunc(gl.ALWAYS,0,0xffffffff);gl.stencilOp(gl.KEEP,gl.KEEP,gl.KEEP);gl.clearColor(0,0,0,1);gl.clearStencil(0);gl.clear(gl.COLOR_BUFFER_BIT|gl.STENCIL_BUFFER_BIT);gl.enable(gl.STENCIL_TEST)}
 function draw(){gl.drawArrays(gl.TRIANGLES,0,3);const error=gl.getError(),px=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,px);return{error,pixel:Array.from(px),readError:gl.getError(),refs:[gl.getParameter(gl.STENCIL_REF),gl.getParameter(gl.STENCIL_BACK_REF)],valueMasks:[gl.getParameter(gl.STENCIL_VALUE_MASK),gl.getParameter(gl.STENCIL_BACK_VALUE_MASK)],writeMasks:[gl.getParameter(gl.STENCIL_WRITEMASK),gl.getParameter(gl.STENCIL_BACK_WRITEMASK)]}}
 function run(name,fn){reset();fn();const setupError=gl.getError();results.cases[name]={setupError,...draw()}}
 run('equalClear2',()=>{gl.clearStencil(2);gl.clear(gl.STENCIL_BUFFER_BIT);gl.stencilFunc(gl.EQUAL,2,0xff)});
 run('unequalClear3',()=>{gl.clearStencil(3);gl.clear(gl.STENCIL_BUFFER_BIT);gl.stencilFunc(gl.EQUAL,2,0xff)});
 run('maskedNegativeClear',()=>{gl.stencilMask(0xf);gl.clearStencil(-1);gl.clear(gl.STENCIL_BUFFER_BIT);gl.stencilMask(0xff);gl.stencilFunc(gl.EQUAL,15,0xff)});
 run('replaceThenCompare',()=>{gl.colorMask(false,false,false,false);gl.stencilFunc(gl.ALWAYS,5,0xff);gl.stencilOp(gl.KEEP,gl.KEEP,gl.REPLACE);gl.drawArrays(gl.TRIANGLES,0,3);gl.colorMask(true,true,true,true);gl.stencilOp(gl.KEEP,gl.KEEP,gl.KEEP);gl.stencilFunc(gl.EQUAL,5,0xff)});
 run('differentFunctions',()=>{gl.stencilFuncSeparate(gl.FRONT,gl.NEVER,0,0xff);gl.stencilFuncSeparate(gl.BACK,gl.ALWAYS,0,0xff)});
 run('differentReferences',()=>{gl.stencilFuncSeparate(gl.FRONT,gl.ALWAYS,1,0xff);gl.stencilFuncSeparate(gl.BACK,gl.ALWAYS,2,0xff)});
 run('clampedEqualReferences',()=>{gl.stencilFuncSeparate(gl.FRONT,gl.ALWAYS,255,0xff);gl.stencilFuncSeparate(gl.BACK,gl.ALWAYS,300,0xff)});
 run('clampedEqualNegative',()=>{gl.stencilFuncSeparate(gl.FRONT,gl.ALWAYS,-1,0xff);gl.stencilFuncSeparate(gl.BACK,gl.ALWAYS,0,0xff)});
 run('differentValueMasks',()=>{gl.stencilFuncSeparate(gl.FRONT,gl.ALWAYS,0,1);gl.stencilFuncSeparate(gl.BACK,gl.ALWAYS,0,2)});
 run('clampedEqualValueMasks',()=>{gl.stencilFuncSeparate(gl.FRONT,gl.ALWAYS,0,0xff);gl.stencilFuncSeparate(gl.BACK,gl.ALWAYS,0,0x1ff)});
 run('differentWriteMasks',()=>{gl.stencilMaskSeparate(gl.FRONT,1);gl.stencilMaskSeparate(gl.BACK,2)});
 run('clampedEqualWriteMasks',()=>{gl.stencilMaskSeparate(gl.FRONT,0xff);gl.stencilMaskSeparate(gl.BACK,0x1ff)});
 run('disabledUnequal',()=>{gl.stencilMaskSeparate(gl.FRONT,1);gl.stencilMaskSeparate(gl.BACK,2);gl.disable(gl.STENCIL_TEST)});
 out[String(stencil)]=results;
 }return out;
})()
"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"false":{"bits":0,"cases":{"equalClear2":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[2,2],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"unequalClear3":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[2,2],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"maskedNegativeClear":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[15,15],"valueMasks":[255,255],"writeMasks":[255,255]},"replaceThenCompare":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[5,5],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"differentFunctions":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"differentReferences":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[1,2],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"clampedEqualReferences":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[255,255],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"clampedEqualNegative":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"differentValueMasks":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[1,2],"writeMasks":[4294967295,4294967295]},"clampedEqualValueMasks":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[255,511],"writeMasks":[4294967295,4294967295]},"differentWriteMasks":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[4294967295,4294967295],"writeMasks":[1,2]},"clampedEqualWriteMasks":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[4294967295,4294967295],"writeMasks":[255,511]},"disabledUnequal":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[4294967295,4294967295],"writeMasks":[1,2]}}},"true":{"bits":8,"cases":{"equalClear2":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[2,2],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"unequalClear3":{"setupError":0,"error":0,"pixel":[0,0,0,255],"readError":0,"refs":[2,2],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"maskedNegativeClear":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[15,15],"valueMasks":[255,255],"writeMasks":[255,255]},"replaceThenCompare":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[5,5],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"differentFunctions":{"setupError":0,"error":0,"pixel":[0,0,0,255],"readError":0,"refs":[0,0],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"differentReferences":{"setupError":0,"error":1282,"pixel":[0,0,0,255],"readError":0,"refs":[1,2],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"clampedEqualReferences":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[255,255],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"clampedEqualNegative":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[255,255],"writeMasks":[4294967295,4294967295]},"differentValueMasks":{"setupError":0,"error":1282,"pixel":[0,0,0,255],"readError":0,"refs":[0,0],"valueMasks":[1,2],"writeMasks":[4294967295,4294967295]},"clampedEqualValueMasks":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[255,511],"writeMasks":[4294967295,4294967295]},"differentWriteMasks":{"setupError":0,"error":1282,"pixel":[0,0,0,255],"readError":0,"refs":[0,0],"valueMasks":[4294967295,4294967295],"writeMasks":[1,2]},"clampedEqualWriteMasks":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[4294967295,4294967295],"writeMasks":[255,511]},"disabledUnequal":{"setupError":0,"error":0,"pixel":[0,255,0,255],"readError":0,"refs":[0,0],"valueMasks":[4294967295,4294967295],"writeMasks":[1,2]}}}}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_stencil_attachment_slots_reject_conflicts_without_mutating_pixels() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
  const canvas=document.createElement('canvas');canvas.width=canvas.height=4;const gl=canvas.getContext('webgl',{stencil:true,preserveDrawingBuffer:true});if(!gl)throw Error('WebGL unavailable');
  const out={formats:{},conflicts:{},singleSlots:{},formatSlots:{}};
  const program=gl.createProgram();for(const[kind,source]of[[gl.VERTEX_SHADER,'void main(){gl_Position=vec4(0.,0.,0.,1.);gl_PointSize=4.;}'],[gl.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}']]){const shader=gl.createShader(kind);gl.shaderSource(shader,source);gl.compileShader(shader);gl.attachShader(program,shader)}gl.linkProgram(program);if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(program));gl.useProgram(program);
  function pixel(){const data=new Uint8Array(4);gl.readPixels(1,1,1,1,gl.RGBA,gl.UNSIGNED_BYTE,data);return Array.from(data)}
  function error(){return gl.getError()}
  function rb(format){const r=gl.createRenderbuffer();gl.bindRenderbuffer(gl.RENDERBUFFER,r);gl.renderbufferStorage(gl.RENDERBUFFER,format,4,4);return r}
  function attachment(slot,objects){const a={};for(const [key,pname]of [['type',gl.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE],['name',gl.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME],['level',gl.FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL],['face',gl.FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE]]){const v=gl.getFramebufferAttachmentParameter(gl.FRAMEBUFFER,slot,pname);a[key]={value:key==='name'?(v===null?null:objects.indexOf(v)):v,error:error()};}return a}
  for(const name of ['STENCIL_INDEX8','DEPTH_STENCIL']){const r=rb(gl[name]);const x={storageError:error(),queries:{}};for(const q of ['RENDERBUFFER_WIDTH','RENDERBUFFER_HEIGHT','RENDERBUFFER_INTERNAL_FORMAT','RENDERBUFFER_RED_SIZE','RENDERBUFFER_GREEN_SIZE','RENDERBUFFER_BLUE_SIZE','RENDERBUFFER_ALPHA_SIZE','RENDERBUFFER_DEPTH_SIZE','RENDERBUFFER_STENCIL_SIZE'])x.queries[q]={value:gl.getRenderbufferParameter(gl.RENDERBUFFER,gl[q]),error:error()};out.formats[name]=x;gl.deleteRenderbuffer(r);}
  function base(){const f=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,f);const color=rb(gl.RGBA4);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.RENDERBUFFER,color);return {f,color}}
  const slots=[['depth',gl.DEPTH_ATTACHMENT,gl.DEPTH_COMPONENT16],['stencil',gl.STENCIL_ATTACHMENT,gl.STENCIL_INDEX8],['combined',gl.DEPTH_STENCIL_ATTACHMENT,gl.DEPTH_STENCIL]];
  for(const [name,slot,format]of slots){const {f,color}=base(),r=rb(format);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,slot,gl.RENDERBUFFER,r);const x={attachError:error(),status:gl.checkFramebufferStatus(gl.FRAMEBUFFER),queries:{}};for(const [other,enumValue]of slots)x.queries[other]=attachment(enumValue,[r]);gl.clearStencil(2);gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT|gl.STENCIL_BUFFER_BIT);x.clearError=error();out.singleSlots[name]=x;gl.deleteFramebuffer(f);gl.deleteRenderbuffer(r);gl.deleteRenderbuffer(color);}
  for(let i=0;i<slots.length;i++)for(let j=0;j<slots.length;j++){if(i===j)continue;const first=slots[i],second=slots[j],{f,color}=base(),a=rb(first[2]),b=rb(second[2]);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,first[1],gl.RENDERBUFFER,a);gl.clearColor(0,0,1,1);gl.clear(gl.COLOR_BUFFER_BIT);const beforePixel=pixel();gl.framebufferRenderbuffer(gl.FRAMEBUFFER,second[1],gl.RENDERBUFFER,b);const x={attachError:error(),status:gl.checkFramebufferStatus(gl.FRAMEBUFFER),queries:{},beforePixel};for(const [name,slot]of slots)x.queries[name]=attachment(slot,[a,b]);gl.clearColor(1,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT|gl.STENCIL_BUFFER_BIT);x.clearError=error();gl.drawArrays(gl.POINTS,0,1);x.drawError=error();const pixels=new Uint8Array(4);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);x.readError=error();gl.framebufferRenderbuffer(gl.FRAMEBUFFER,second[1],gl.RENDERBUFFER,null);x.detachError=error();x.restoredStatus=gl.checkFramebufferStatus(gl.FRAMEBUFFER);x.restored=attachment(first[1],[a,b]);x.restoredPixel=pixel();x.restoredReadError=error();out.conflicts[first[0]+'Then'+second[0]]=x;gl.deleteFramebuffer(f);gl.deleteRenderbuffer(a);gl.deleteRenderbuffer(b);gl.deleteRenderbuffer(color);}
  for(const [formatName,,format]of slots)for(const [slotName,slot]of slots){const {f,color}=base(),r=rb(format);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,slot,gl.RENDERBUFFER,r);out.formatSlots[formatName+'At'+slotName]={attachError:error(),status:gl.checkFramebufferStatus(gl.FRAMEBUFFER),query:attachment(slot,[r])};gl.deleteFramebuffer(f);gl.deleteRenderbuffer(r);gl.deleteRenderbuffer(color);}
  out.finalError=error();return out;
})()
"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"formats":{"STENCIL_INDEX8":{"storageError":0,"queries":{"RENDERBUFFER_WIDTH":{"value":4,"error":0},"RENDERBUFFER_HEIGHT":{"value":4,"error":0},"RENDERBUFFER_INTERNAL_FORMAT":{"value":36168,"error":0},"RENDERBUFFER_RED_SIZE":{"value":0,"error":0},"RENDERBUFFER_GREEN_SIZE":{"value":0,"error":0},"RENDERBUFFER_BLUE_SIZE":{"value":0,"error":0},"RENDERBUFFER_ALPHA_SIZE":{"value":0,"error":0},"RENDERBUFFER_DEPTH_SIZE":{"value":0,"error":0},"RENDERBUFFER_STENCIL_SIZE":{"value":8,"error":0}}},"DEPTH_STENCIL":{"storageError":0,"queries":{"RENDERBUFFER_WIDTH":{"value":4,"error":0},"RENDERBUFFER_HEIGHT":{"value":4,"error":0},"RENDERBUFFER_INTERNAL_FORMAT":{"value":34041,"error":0},"RENDERBUFFER_RED_SIZE":{"value":0,"error":0},"RENDERBUFFER_GREEN_SIZE":{"value":0,"error":0},"RENDERBUFFER_BLUE_SIZE":{"value":0,"error":0},"RENDERBUFFER_ALPHA_SIZE":{"value":0,"error":0},"RENDERBUFFER_DEPTH_SIZE":{"value":24,"error":0},"RENDERBUFFER_STENCIL_SIZE":{"value":8,"error":0}}}},"conflicts":{"depthThenstencil":{"attachError":0,"status":36061,"queries":{"depth":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":36161,"error":0},"name":{"value":1,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"beforePixel":[0,0,255,255],"clearError":1286,"drawError":1286,"readError":1286,"detachError":0,"restoredStatus":36053,"restored":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"restoredPixel":[0,0,255,255],"restoredReadError":0},"depthThencombined":{"attachError":0,"status":36061,"queries":{"depth":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":36161,"error":0},"name":{"value":1,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"beforePixel":[0,0,255,255],"clearError":1286,"drawError":1286,"readError":1286,"detachError":0,"restoredStatus":36053,"restored":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"restoredPixel":[0,0,255,255],"restoredReadError":0},"stencilThendepth":{"attachError":0,"status":36061,"queries":{"depth":{"type":{"value":36161,"error":0},"name":{"value":1,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"beforePixel":[0,0,255,255],"clearError":1286,"drawError":1286,"readError":1286,"detachError":0,"restoredStatus":36053,"restored":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"restoredPixel":[0,0,255,255],"restoredReadError":0},"stencilThencombined":{"attachError":0,"status":36061,"queries":{"depth":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":36161,"error":0},"name":{"value":1,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"beforePixel":[0,0,255,255],"clearError":1286,"drawError":1286,"readError":1286,"detachError":0,"restoredStatus":36053,"restored":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"restoredPixel":[0,0,255,255],"restoredReadError":0},"combinedThendepth":{"attachError":0,"status":36061,"queries":{"depth":{"type":{"value":36161,"error":0},"name":{"value":1,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"beforePixel":[0,0,255,255],"clearError":1286,"drawError":1286,"readError":1286,"detachError":0,"restoredStatus":36053,"restored":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"restoredPixel":[0,0,255,255],"restoredReadError":0},"combinedThenstencil":{"attachError":0,"status":36061,"queries":{"depth":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":36161,"error":0},"name":{"value":1,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"beforePixel":[0,0,255,255],"clearError":1286,"drawError":1286,"readError":1286,"detachError":0,"restoredStatus":36053,"restored":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"restoredPixel":[0,0,255,255],"restoredReadError":0}},"singleSlots":{"depth":{"attachError":0,"status":36053,"queries":{"depth":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"clearError":0},"stencil":{"attachError":0,"status":36053,"queries":{"depth":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"clearError":0},"combined":{"attachError":0,"status":36053,"queries":{"depth":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"stencil":{"type":{"value":0,"error":0},"name":{"value":null,"error":1280},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}},"combined":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"clearError":0}},"formatSlots":{"depthAtdepth":{"attachError":0,"status":36053,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"depthAtstencil":{"attachError":0,"status":36054,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"depthAtcombined":{"attachError":0,"status":36054,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"stencilAtdepth":{"attachError":0,"status":36054,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"stencilAtstencil":{"attachError":0,"status":36053,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"stencilAtcombined":{"attachError":0,"status":36054,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"combinedAtdepth":{"attachError":0,"status":36054,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"combinedAtstencil":{"attachError":0,"status":36054,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}},"combinedAtcombined":{"attachError":0,"status":36053,"query":{"type":{"value":36161,"error":0},"name":{"value":0,"error":0},"level":{"value":null,"error":1280},"face":{"value":null,"error":1280}}}},"finalError":0}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_stencil_resize_preserves_state_and_attachment_lifetimes() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const c=document.createElement('canvas');c.width=c.height=4;const g=c.getContext('webgl',{stencil:true,antialias:false,preserveDrawingBuffer:true}),out={};function pixel(){const a=new Uint8Array(4);g.readPixels(1,1,1,1,g.RGBA,g.UNSIGNED_BYTE,a);return Array.from(a)}const p=g.createProgram();for(const [type,source] of [[g.VERTEX_SHADER,'void main(){gl_Position=vec4(0.,0.,0.,1.);gl_PointSize=4.;}'],[g.FRAGMENT_SHADER,'precision mediump float;void main(){gl_FragColor=vec4(0.,1.,0.,1.);}']]){const s=g.createShader(type);g.shaderSource(s,source);g.compileShader(s);g.attachShader(p,s)}g.linkProgram(p);g.useProgram(p);g.enable(g.STENCIL_TEST);g.stencilFunc(g.EQUAL,7,255);g.stencilMask(255);g.clearStencil(7);g.clear(g.COLOR_BUFFER_BIT|g.STENCIL_BUFFER_BIT);g.drawArrays(g.POINTS,0,1);out.beforeResize=pixel();c.width=8;out.afterResize={same:c.getContext('webgl')===g,program:g.isProgram(p),size:[g.drawingBufferWidth,g.drawingBufferHeight],state:['STENCIL_CLEAR_VALUE','STENCIL_REF','STENCIL_WRITEMASK','STENCIL_FUNC'].map(n=>g.getParameter(g[n])),enabled:g.isEnabled(g.STENCIL_TEST),initial:pixel()};g.drawArrays(g.POINTS,0,1);out.afterResize.rejectedByClearedStencil=pixel();g.clear(g.STENCIL_BUFFER_BIT);g.drawArrays(g.POINTS,0,1);out.afterResize.drawAfterClear=pixel();out.afterResize.error=g.getError();g.disable(g.STENCIL_TEST);const foreign=document.createElement('canvas').getContext('webgl').createRenderbuffer();out.attachments={};function rb(format,w=4,h=4){const r=g.createRenderbuffer();g.bindRenderbuffer(g.RENDERBUFFER,r);g.renderbufferStorage(g.RENDERBUFFER,format,w,h);return r}for(const [name,slot,format] of [['depth',g.DEPTH_ATTACHMENT,g.DEPTH_COMPONENT16],['stencil',g.STENCIL_ATTACHMENT,g.STENCIL_INDEX8],['combined',g.DEPTH_STENCIL_ATTACHMENT,g.DEPTH_STENCIL]]){const f=g.createFramebuffer();g.bindFramebuffer(g.FRAMEBUFFER,f);const color=rb(g.RGBA4),r=rb(format);g.framebufferRenderbuffer(g.FRAMEBUFFER,g.COLOR_ATTACHMENT0,g.RENDERBUFFER,color);g.framebufferRenderbuffer(g.FRAMEBUFFER,slot,g.RENDERBUFFER,r);g.clearColor(0,0,1,1);g.clear(g.COLOR_BUFFER_BIT);const x={initialStatus:g.checkFramebufferStatus(g.FRAMEBUFFER),initialPixel:pixel()};g.framebufferRenderbuffer(g.FRAMEBUFFER,slot,g.RENDERBUFFER,foreign);x.foreignError=g.getError();x.foreignPreserved=g.getFramebufferAttachmentParameter(g.FRAMEBUFFER,slot,g.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===r;g.bindFramebuffer(g.FRAMEBUFFER,null);g.deleteRenderbuffer(r);g.bindFramebuffer(g.FRAMEBUFFER,f);x.retained=g.getFramebufferAttachmentParameter(g.FRAMEBUFFER,slot,g.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===r;x.retainedStatus=g.checkFramebufferStatus(g.FRAMEBUFFER);x.retainedPixel=pixel();g.deleteRenderbuffer(r);x.repeatedRetained=g.getFramebufferAttachmentParameter(g.FRAMEBUFFER,slot,g.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===r;const replacement=rb(format);g.framebufferRenderbuffer(g.FRAMEBUFFER,slot,g.RENDERBUFFER,replacement);x.replaced=g.getFramebufferAttachmentParameter(g.FRAMEBUFFER,slot,g.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME)===replacement;g.deleteRenderbuffer(replacement);x.boundDeleteType=g.getFramebufferAttachmentParameter(g.FRAMEBUFFER,slot,g.FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE);const zero=rb(format,0,0);g.framebufferRenderbuffer(g.FRAMEBUFFER,slot,g.RENDERBUFFER,zero);x.zeroStatus=g.checkFramebufferStatus(g.FRAMEBUFFER);g.clear(g.COLOR_BUFFER_BIT);x.zeroClearError=g.getError();g.deleteRenderbuffer(zero);x.zeroDeleteStatus=g.checkFramebufferStatus(g.FRAMEBUFFER);x.error=g.getError();out.attachments[name]=x;g.deleteFramebuffer(f);g.deleteRenderbuffer(color)}return out})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"beforeResize":[0,255,0,255],"afterResize":{"same":true,"program":true,"size":[8,4],"state":[7,7,255,514],"enabled":true,"initial":[0,0,0,0],"rejectedByClearedStencil":[0,0,0,0],"drawAfterClear":[0,255,0,255],"error":0},"attachments":{"depth":{"initialStatus":36053,"initialPixel":[0,0,255,255],"foreignError":1282,"foreignPreserved":true,"retained":true,"retainedStatus":36053,"retainedPixel":[0,0,255,255],"repeatedRetained":true,"replaced":true,"boundDeleteType":0,"zeroStatus":36054,"zeroClearError":1286,"zeroDeleteStatus":36053,"error":0},"stencil":{"initialStatus":36053,"initialPixel":[0,0,255,255],"foreignError":1282,"foreignPreserved":true,"retained":true,"retainedStatus":36053,"retainedPixel":[0,0,255,255],"repeatedRetained":true,"replaced":true,"boundDeleteType":0,"zeroStatus":36054,"zeroClearError":1286,"zeroDeleteStatus":36053,"error":0},"combined":{"initialStatus":36053,"initialPixel":[0,0,255,255],"foreignError":1282,"foreignPreserved":true,"retained":true,"retainedStatus":36053,"retainedPixel":[0,0,255,255],"repeatedRetained":true,"replaced":true,"boundDeleteType":0,"zeroStatus":36054,"zeroClearError":1286,"zeroDeleteStatus":36053,"error":0}}}"#).unwrap());
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_stencil_loss_releases_resources_but_still_validates_arguments() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate("(()=>{globalThis.stencilGl=document.getElementById('canvas').getContext('webgl',{stencil:true}); return Boolean(stencilGl)})()").unwrap(), json!(true));
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 1);
    kill_helpers_and_wait(&helpers);
    assert_eq!(runtime.evaluate(r#"(()=>{const gl=globalThis.stencilGl;gl.clearColor(0,0,0,0);const out={lost:gl.isContextLost(),firstError:gl.getError(),cases:{}};for(const[name,fn]of[['clear',()=>gl.clearStencil(2)],['clearMissing',()=>gl.clearStencil()],['clearBigInt',()=>gl.clearStencil(1n)],['funcBad',()=>gl.stencilFunc(0xdead,0,0)],['funcMissing',()=>gl.stencilFunc()],['funcSymbol',()=>gl.stencilFunc(gl.ALWAYS,Symbol(),0)],['funcSeparateBad',()=>gl.stencilFuncSeparate(0xdead,0xdead,-1,0)],['funcSeparateMissing',()=>gl.stencilFuncSeparate(gl.FRONT)],['mask',()=>gl.stencilMask(3)],['maskMissing',()=>gl.stencilMask()],['maskSeparateBad',()=>gl.stencilMaskSeparate(0xdead,1)],['maskSeparateMissing',()=>gl.stencilMaskSeparate(gl.FRONT)],['opBad',()=>gl.stencilOp(0xdead,0xdead,0xdead)],['opMissing',()=>gl.stencilOp()],['opSeparateBad',()=>gl.stencilOpSeparate(0xdead,0xdead,0xdead,0xdead)],['opSeparateMissing',()=>gl.stencilOpSeparate(gl.FRONT)],['enableBad',()=>gl.enable(0xdead)],['enableMissing',()=>gl.enable()],['disableMissing',()=>gl.disable()],['queryMissing',()=>gl.isEnabled()],['storageBad',()=>gl.renderbufferStorage(0xdead,0xdead,-1,-1)],['storageMissing',()=>gl.renderbufferStorage()],['storageBigInt',()=>gl.renderbufferStorage(gl.RENDERBUFFER,gl.STENCIL_INDEX8,1n,1)],['attachmentBad',()=>gl.framebufferRenderbuffer(0xdead,0xdead,0xdead,null)],['attachmentMissing',()=>gl.framebufferRenderbuffer()],['attachmentBigInt',()=>gl.framebufferRenderbuffer(gl.FRAMEBUFFER,1n,gl.RENDERBUFFER,null)]]){let exception=null;try{fn()}catch(e){exception=e.name}out.cases[name]={exception,error:gl.getError()}}return out})()
"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"lost":true,"firstError":37442,"cases":{"clear":{"exception":null,"error":0},"clearMissing":{"exception":"TypeError","error":0},"clearBigInt":{"exception":"TypeError","error":0},"funcBad":{"exception":null,"error":0},"funcMissing":{"exception":"TypeError","error":0},"funcSymbol":{"exception":"TypeError","error":0},"funcSeparateBad":{"exception":null,"error":0},"funcSeparateMissing":{"exception":"TypeError","error":0},"mask":{"exception":null,"error":0},"maskMissing":{"exception":"TypeError","error":0},"maskSeparateBad":{"exception":null,"error":0},"maskSeparateMissing":{"exception":"TypeError","error":0},"opBad":{"exception":null,"error":0},"opMissing":{"exception":"TypeError","error":0},"opSeparateBad":{"exception":null,"error":0},"opSeparateMissing":{"exception":"TypeError","error":0},"enableBad":{"exception":null,"error":0},"enableMissing":{"exception":"TypeError","error":0},"disableMissing":{"exception":"TypeError","error":0},"queryMissing":{"exception":"TypeError","error":0},"storageBad":{"exception":null,"error":0},"storageMissing":{"exception":"TypeError","error":0},"storageBigInt":{"exception":"TypeError","error":0},"attachmentBad":{"exception":null,"error":0},"attachmentMissing":{"exception":"TypeError","error":0},"attachmentBigInt":{"exception":"TypeError","error":0}}}"#).unwrap());
    drop(runtime);
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_operation_bindings_have_native_nonconstructible_shapes_across_realms() {
    let before = children();
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const frame = document.createElement('iframe'); document.body.appendChild(frame);
        const source = frame.contentWindow.Function.prototype.toString;
        const rows = [];
        for (const [name, arity] of [['getParameter',1],['readPixels',7],['bufferData',3]]) {
            const descriptor = Object.getOwnPropertyDescriptor(WebGLRenderingContext.prototype,name);
            const fn = descriptor.value;
            const out = [fn.name,fn.length,descriptor.enumerable,descriptor.writable,descriptor.configurable,
                Object.getOwnPropertyNames(fn).sort().join(','),'prototype' in fn,
                source.call(fn) === `function ${name}() { [native code] }`];
            let error;try { Reflect.construct(fn,[]); } catch (e) { error=e.name; }
            out.push(error);
            Object.defineProperty(fn,'name',{value:'renamed'});
            out.push(source.call(fn) === `function ${name}() { [native code] }`);
            rows.push(out);
        }
        return rows;
    })()"#).unwrap(),json!([
        ["getParameter",1,true,true,true,"length,name",false,true,"TypeError",true],
        ["readPixels",7,true,true,true,"length,name",false,true,"TypeError",true],
        ["bufferData",3,true,true,true,"length,name",false,true,"TypeError",true]
    ]));
    assert_eq!(children(),before,"binding installation must not start graphics");
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_query_bindings_validate_required_arguments_and_preserve_exceptions() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const gl=document.getElementById('canvas').getContext('webgl'), rows=[];
        for (const fn of [()=>gl.getParameter(),()=>gl.readPixels()]) {
            try { fn(); rows.push('none'); } catch(e) { rows.push(e.name); }
        }
        const sentinel={};try {gl.getParameter({valueOf(){throw sentinel}})} catch(e) {rows.push(e===sentinel)}
        const poison={valueOf(){throw Error('extra argument converted')}};
        rows.push(gl.getParameter(gl.STENCIL_BITS,poison,poison,poison,poison,poison,poison,poison,poison,poison,poison)===0);
        rows.push(gl.getError()===gl.NO_ERROR);
        return rows;
    })()"#).unwrap(),json!(["TypeError","TypeError",true,true,true]));
}

#[test]
#[ignore = "requires the opt-in native helper and pinned graphics runtime"]
fn webgl_dimensions_follow_reflected_canvas_fallbacks() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const c=document.getElementById('canvas');c.width=-1;c.height=1;
        const gl=c.getContext('webgl');
        if(!gl)return {created:false,width:c.width,attribute:c.getAttribute('width')};
        const before=[c.width,c.getAttribute('width'),gl.drawingBufferWidth,gl.drawingBufferHeight];
        c.setAttribute('width','2147483648');
        return {created:true,before,after:[c.width,gl.drawingBufferWidth,gl.isContextLost(),gl.getError()]};
    })()"#).unwrap(),json!({"created":true,"before":[300,"4294967295",300,1],"after":[300,300,false,0]}));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_uniform_source_ranges_unsigned_values_and_matrix_shapes() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
        const gl = document.getElementById("canvas").getContext("webgl2");
        const p = gl.createProgram();
        for (const [type, source] of [
            [gl.VERTEX_SHADER, `#version 300 es
                uniform mat2x3 m;
                uniform mat2 s;
                void main() { gl_Position = vec4(m * s * vec2(1.), 1.); }`],
            [gl.FRAGMENT_SHADER, `#version 300 es
                precision highp float;
                precision highp int;
                uniform vec2 f[2];
                uniform ivec2 i;
                uniform uvec2 u;
                uniform uint k;
                out vec4 color;
                void main() { color = vec4(f[0] + f[1] + vec2(i), vec2(u + k)); }`],
        ]) {
            const shader = gl.createShader(type);
            gl.shaderSource(shader, source); gl.compileShader(shader);
            if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
            gl.attachShader(p, shader);
        }
        gl.linkProgram(p);
        if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
        gl.useProgram(p);
        const loc = name => gl.getUniformLocation(p, name);
        const read = name => Array.from(gl.getUniform(p, loc(name)));
        const f = loc('f'), m = loc('m'), u = loc('u');
        const data = new Float32Array(4100);
        data.set([1,2,3,4], 4096);
        Object.defineProperty(data, "length", {get() {throw Error("shadowed length")}});
        gl.uniform2fv(f, data, 4096, 0);
        gl.uniform2iv(loc('i'), [0,-5,6,0], 1, 2);
        gl.uniform2uiv(u, new Uint32Array([4,0xffffffff,0x80000000]), 1);
        gl.uniform1ui(loc('k'), -1);
        gl.uniformMatrix2x3fv(m, true, new Float32Array([0,1,2,3,4,5,6,0]), 1, 6);
        gl.uniformMatrix2fv(loc('s'), true, [0,1,2,3,4], 1);
        const result = [
            gl.getError(), read('f[0]'), read('f[1]'), read('i'),
            gl.getUniform(p, u) instanceof Uint32Array, read('u'), gl.getUniform(p, loc('k')),
            read('m'), read('s'), gl.getError()
        ];
        gl.uniform2ui(u, -1, 0x100000001);
        result.push(read('u'), gl.getError());
        for (const [offset, length] of [[-1, 1], [1, 2], [2, 0], [0, 1], [0, -1], [2**32, 2]]) {
            gl.uniform2uiv(u, [6,7], offset, length);
            result.push(gl.getError());
        }
        gl.uniformMatrix2x3fv(m, false, [1,2,3,4,5,6,7], 0, 5);
        result.push(gl.getError(), read('u'), read('m'));
        gl.uniform2fv(f, [1,2], { valueOf() { gl.linkProgram(p); return 0; } });
        result.push(gl.getError());
        const gl1 = document.createElement('canvas').getContext('webgl');
        result.push(typeof gl1.uniform1ui, typeof gl1.uniformMatrix2x3fv);
        for (const op of [
            () => gl.uniform2uiv.call(gl1, null, [1,2]),
            () => gl.uniformMatrix2x3fv.call(gl1, null, false, [1,2,3,4,5,6]),
            () => gl.getUniformLocation(null, 'f'),
            () => gl.uniform2fv(null, [1,2], 1n),
        ]) {
            try { op(); result.push("no throw"); } catch (e) { result.push(e.name); }
        }
        result.push(gl.getError(), gl1.getError());
        return result;
    })()"#).unwrap();
    assert_eq!(actual, json!([
        0, [1,2], [3,4], [-5,6], true, [4294967295u32,2147483648u32], 4294967295u32,
        [1,3,5,2,4,6], [1,3,2,4], 0, [4294967295u32,1], 0,
        1281, 1281, 1281, 1281, 1281, 1281, 1281, [4294967295u32,1], [1,3,5,2,4,6], 1282,
        "undefined", "undefined", "TypeError", "TypeError", "TypeError", "TypeError", 0, 0
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_uniform_values_reflect_native_types_and_program_lifetimes() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
    const gl = document.getElementById('canvas').getContext('webgl');
    function make(g) {
        const p = g.createProgram();
        for (const [type, src] of [
            [g.VERTEX_SHADER, 'uniform mat2 m; void main(){gl_Position=vec4(m*vec2(1.),0.,1.);}'],
            [g.FRAGMENT_SHADER, `precision mediump float;
                uniform vec4 c[2]; uniform ivec2 i; uniform bvec3 b; uniform bool enabled;
                uniform sampler2D t; uniform int n; uniform float f;
                void main(){gl_FragColor = (enabled ? c[0] : c[1]) +
                    vec4(vec3(b), float(n)) + texture2D(t, vec2(i)) * f;}`]
        ]) {
            const shader = g.createShader(type);
            g.shaderSource(shader, src); g.compileShader(shader); g.attachShader(p, shader);
        }
        g.linkProgram(p);
        if (!g.getProgramParameter(p, g.LINK_STATUS)) throw Error(g.getProgramInfoLog(p));
        return p;
    }
    const p = make(gl), q = make(gl), loc = name => gl.getUniformLocation(p, name);
    const out = [], c = loc('c'), i = loc('i');
    function read(program, location) {
        let value;
        try {
            value = gl.getUniform(program, location);
            if (value && typeof value === 'object') value = [value.constructor.name, Array.from(value)];
        } catch (e) { value = e.name; }
        out.push([value, gl.getError()]);
    }
    read(p, c);
    gl.useProgram(p);
    const data = new Float32Array([1,2,3,4,5,6,7,8]);
    Object.defineProperty(data, 'length', {get() { throw Error('shadowed length'); }});
    gl.uniform4fv(c, data);
    gl.uniform2i(i, -7, 11);
    gl.uniform3i(loc('b'), 0, 1, 2);
    gl.uniform1i(loc('enabled'), 1);
    gl.uniform1i(loc('n'), -9);
    gl.uniform1f(loc('f'), 1.25);
    gl.uniform1i(loc('t'), 3);
    gl.uniformMatrix2fv(loc('m'), false, [1, 2, 3, 4]);
    gl.useProgram(q);
    for (const name of ['c', 'c[0]', 'c[1]', 'b', 'enabled', 'i', 'n', 'f', 't', 'm']) read(p, loc(name));
    read(q, c);
    read(p, null);
    read(null, c);
    read({}, c);
    read(p, {});
    const other = document.createElement('canvas').getContext('webgl'), otherP = make(other);
    read(p, other.getUniformLocation(otherP, 'c'));
    gl.useProgram(null);
    read(p, c);
    gl.linkProgram(p);
    read(p, c);
    const fresh = loc('c');
    read(p, fresh);
    gl.useProgram(p); gl.deleteProgram(p);
    read(p, fresh);
    gl.useProgram(null);
    read(p, fresh);
    return out;
})()"#).unwrap();
    assert_eq!(
        actual,
        json!([
            [["Float32Array", [0, 0, 0, 0]], 0],
            [["Float32Array", [1, 2, 3, 4]], 0],
            [["Float32Array", [1, 2, 3, 4]], 0],
            [["Float32Array", [5, 6, 7, 8]], 0],
            [["Array", [false, true, true]], 0],
            [true, 0], [["Int32Array", [-7, 11]], 0],
            [-9, 0], [1.25, 0], [3, 0],
            [["Float32Array", [1, 2, 3, 4]], 0],
            [null, 1282], ["TypeError", 0], ["TypeError", 0],
            ["TypeError", 0], ["TypeError", 0], [null, 1282],
            [["Float32Array", [1, 2, 3, 4]], 0],
            [null, 1282],
            [["Float32Array", [0, 0, 0, 0]], 0],
            [["Float32Array", [0, 0, 0, 0]], 0],
            [null, 1281]
        ])
    );
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_shader_300_es_draws_distinct_instances() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
  const canvas = document.getElementById('canvas');
  const gl = canvas.getContext('webgl2',{preserveDrawingBuffer:true});
  if (!gl) return 'no context';
  const program = gl.createProgram();
  const compile = (type, source) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader,gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
    gl.attachShader(program,shader);
  };
  compile(gl.VERTEX_SHADER, `#version 300 es
    flat out int instance;
    void main() {
      instance = gl_InstanceID;
      float x = gl_VertexID == 1 ? 3.0 : -1.0;
      float y = gl_VertexID == 2 ? 3.0 : -1.0;
      gl_Position = vec4(x,y,0.0,1.0);
    }`);
  compile(gl.FRAGMENT_SHADER, `#version 300 es
    precision highp float;
    flat in int instance;
    out vec4 color;
    void main() {
      if ((gl_FragCoord.x < 2.0) != (instance == 0)) discard;
      color = (instance == 0) ? vec4(1,0,0,1) : vec4(0,1,0,1);
    }`);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program,gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program));
  gl.useProgram(program);
  gl.vertexAttribDivisor(1,3);
  const divisor = gl.getVertexAttrib(1,gl.VERTEX_ATTRIB_ARRAY_DIVISOR);
  gl.drawArraysInstanced(gl.TRIANGLES,0,3,2);
  const pixels = new Uint8Array(16);
  gl.readPixels(0,0,4,1,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
  const err = gl.getError();
  gl.drawArraysInstanced(gl.TRIANGLES,0,3,-1);
  const invalidCount = gl.getError();
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,gl.createBuffer());
  gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint32Array([99,0,1,2]),gl.STATIC_DRAW);
  gl.drawElementsInstanced(gl.TRIANGLES,3,gl.UNSIGNED_INT,4,2);
  const indexed = new Uint8Array(16);
  gl.readPixels(0,0,4,1,gl.RGBA,gl.UNSIGNED_BYTE,indexed);
  const indexedError = gl.getError();
  // GLintptr is a signed Web IDL long long, including on indexed draws.
  gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint32Array([0,1,2]),gl.STATIC_DRAW);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.drawElementsInstanced(gl.TRIANGLES,3,gl.UNSIGNED_INT,2**64,2);
  const wrapped = new Uint8Array(16);
  gl.readPixels(0,0,4,1,gl.RGBA,gl.UNSIGNED_BYTE,wrapped);
  if (gl.getError() || !wrapped.every((v,i)=>v===pixels[i])) throw Error('wrapped GLintptr');
  gl.drawElementsInstanced(gl.TRIANGLES,3,gl.UNSIGNED_INT,2**63,2);
  if (gl.getError() !== gl.INVALID_VALUE) throw Error('negative GLintptr');
  gl.drawElementsInstanced(gl.TRIANGLES,3,gl.UNSIGNED_INT,2,2);
  return [gl instanceof WebGL2RenderingContext, !(gl instanceof WebGLRenderingContext),
    gl === canvas.getContext('webgl2'), canvas.getContext('webgl') === null, canvas.getContext('2d') === null,
    gl.getParameter(gl.VERSION).startsWith('WebGL 2.0'), gl.getParameter(gl.SHADING_LANGUAGE_VERSION).startsWith('WebGL GLSL ES 3.00'),
    gl.getParameter(gl.MAX_DRAW_BUFFERS) >= 4, gl.getParameter(gl.MAX_COLOR_ATTACHMENTS) >= 4, divisor,
    Array.from(pixels), err, invalidCount, indexed.every((v,i)=>v===pixels[i]), indexedError, gl.getError(), gl.getError()];
})()"#).unwrap();
    assert_eq!(result, json!([
        true,true,true,true,true,true,true,true,true,3,
        [255,0,0,255,255,0,0,255,0,255,0,255,0,255,0,255],0,1281,true,0,1282,0
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn collected_unbound_framebuffer_releases_deleted_texture_storage() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = globalThis.attachmentGL = document.getElementById("canvas").getContext("webgl");
            const fb = globalThis.liveFramebuffer = g.createFramebuffer();
            const tex = g.createTexture();
            const next = g.createTexture();
            g.bindTexture(g.TEXTURE_2D, tex);
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 2048, 1024, 0, g.RGBA, g.UNSIGNED_BYTE, null);
            g.bindFramebuffer(g.FRAMEBUFFER, fb);
            g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, g.TEXTURE_2D, tex, 0);
            g.bindFramebuffer(g.FRAMEBUFFER, null);
            g.deleteTexture(tex);
            g.bindTexture(g.TEXTURE_2D, next);
            return [g.getError()];
        })()
    "#).unwrap(), json!([0]));
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = attachmentGL;
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 1, 1, 0, g.RGBA, g.UNSIGNED_BYTE, null);
            const result = [g.getError(), g.isFramebuffer(liveFramebuffer)];
            globalThis.liveFramebuffer = null;
            return result;
        })()
    "#).unwrap(), json!([1285, true]));
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = attachmentGL;
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 1, 1, 0, g.RGBA, g.UNSIGNED_BYTE, null);
            return [g.getError(), g.getParameter(g.FRAMEBUFFER_BINDING), g.isContextLost()];
        })()
    "#).unwrap(), json!([0, null, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn collected_texture_storage_is_reclaimed_on_upload_to_an_existing_texture() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = globalThis.storageGL = document.getElementById("canvas").getContext("webgl2");
            const old = globalThis.oldTexture = g.createTexture();
            const next = g.createTexture();
            g.bindTexture(g.TEXTURE_2D, old);
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 2048, 1024, 0, g.RGBA, g.UNSIGNED_BYTE, null);
            g.bindTexture(g.TEXTURE_2D, next);
            return [g.getError()];
        })()
    "#).unwrap(), json!([0]));
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = storageGL;
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 1, 1, 0, g.RGBA, g.UNSIGNED_BYTE, null);
            globalThis.oldTexture = null;
            return [g.getError(), g.isContextLost()];
        })()
    "#).unwrap(), json!([1285, false]));
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = storageGL;
            const bytes = new Uint8Array([11, 23, 31, 255]);
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 1, 1, 0, g.RGBA, g.UNSIGNED_BYTE, bytes);
            const uploadError = g.getError();
            g.bindFramebuffer(g.FRAMEBUFFER, g.createFramebuffer());
            g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, g.TEXTURE_2D,
                g.getParameter(g.TEXTURE_BINDING_2D), 0);
            bytes.fill(0);
            g.readPixels(0, 0, 1, 1, g.RGBA, g.UNSIGNED_BYTE, bytes);
            return [uploadError, Array.from(bytes), g.getError(), g.isContextLost()];
        })()
    "#).unwrap(), json!([0, [11, 23, 31, 255], 0, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn collected_texture_wrappers_release_slots_but_bindings_and_attachments_survive() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = globalThis.textureGL = document.getElementById("canvas").getContext("webgl");
            const keep = globalThis.liveTextures = Array.from({ length: 128 }, () => g.createTexture());
            g.bindTexture(g.TEXTURE_2D, keep[0]);
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, 1, 1, 0, g.RGBA, g.UNSIGNED_BYTE, null);
            g.bindFramebuffer(g.FRAMEBUFFER, g.createFramebuffer());
            g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, g.TEXTURE_2D, keep[0], 0);
            g.bindTexture(g.TEXTURE_2D, null);
            g.bindTexture(g.TEXTURE_CUBE_MAP, keep[1]);
            return [keep.every(Boolean), g.getError()];
        })()
    "#).unwrap(), json!([true, 0]));
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = textureGL;
            const full = g.createTexture() === null;
            liveTextures.length = 0;
            return [full, g.getError(), g.isContextLost()];
        })()
    "#).unwrap(), json!([true, 1285, false]));
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"
        (() => {
            const g = textureGL;
            // 126 dead entries span two cleanup batches. The only remaining
            // strong references to the first two textures are WebGL state.
            for (let i = 0; i < 126; ++i) liveTextures.push(g.createTexture());
            const cube = g.getParameter(g.TEXTURE_BINDING_CUBE_MAP);
            const attached = g.getFramebufferAttachmentParameter(g.FRAMEBUFFER,
                g.COLOR_ATTACHMENT0, g.FRAMEBUFFER_ATTACHMENT_OBJECT_NAME);
            const result = [liveTextures.every(Boolean), g.isTexture(cube), g.isTexture(attached),
                g.checkFramebufferStatus(g.FRAMEBUFFER) === g.FRAMEBUFFER_COMPLETE,
                g.getError(), g.createTexture() === null, g.getError()];
            g.deleteTexture(cube);
            result.push(!!g.createTexture(), g.getError(), g.isContextLost());
            return result;
        })()
    "#).unwrap(), json!([true, true, true, true, 0, true, 1285, true, 0, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn rgba4_premultiply_round_trips_the_four_bit_channel_and_alpha_lattice() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"
        (() => {
            const g = document.getElementById("canvas").getContext("webgl");
            const t = g.TEXTURE_2D, f = g.RGBA, type = g.UNSIGNED_SHORT_4_4_4_4;
            g.bindTexture(t, g.createTexture());
            g.bindFramebuffer(g.FRAMEBUFFER, g.createFramebuffer());
            g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, t, g.getParameter(g.TEXTURE_BINDING_2D), 0);
            const data = new Uint16Array(256);
            for (let a = 0; a < 16; ++a) for (let c = 0; c < 16; ++c)
                data[16*a+c] = (c << 12) | ((15-c) << 8) | (7 << 4) | a;
            const result = [];
            for (const mode of ["plain", "multiply", "sub"]) {
                g.pixelStorei(g.UNPACK_PREMULTIPLY_ALPHA_WEBGL, mode !== "plain");
                if (mode === "sub") {
                    g.texImage2D(t, 0, f, 16, 16, 0, f, type, null);
                    g.texSubImage2D(t, 0, 0, 0, 16, 16, f, type, data);
                } else g.texImage2D(t, 0, f, 16, 16, 0, f, type, data);
                const out = new Uint8Array(1024);
                g.readPixels(0, 0, 16, 16, f, g.UNSIGNED_BYTE, out);
                let misses = 0;
                for (let a = 0; a < 16; ++a) for (let c = 0; c < 16; ++c) {
                    const i = 4*(16*a+c);
                    const value = x => 17 * (mode === "plain" ? x : Math.floor(x*a*17 / 240));
                    const expected = [value(c), value(15-c), value(7), 17*a];
                    if (expected.some((v, j) => out[i+j] !== v)) ++misses;
                }
                result.push([misses, g.getError(), g.isContextLost()]);
            }
            return result;
        })()
    "#).unwrap();
    assert_eq!(result, json!([[0, 0, false], [0, 0, false], [0, 0, false]]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn cube_bindings_and_aligned_packed_uploads_remain_independent() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"
(() => {
 const gl=document.getElementById('canvas').getContext('webgl');
 const t=gl.TEXTURE_2D,c=gl.TEXTURE_CUBE_MAP,face=gl.TEXTURE_CUBE_MAP_POSITIVE_X;
 const plane=gl.createTexture(), cube=gl.createTexture(),f=gl.RGBA;
 gl.bindTexture(t,plane);gl.bindTexture(c,cube);
 gl.texParameteri(c,gl.TEXTURE_MIN_FILTER,gl.NEAREST);
 const out=[gl.getParameter(gl.TEXTURE_BINDING_2D)===plane,gl.getParameter(gl.TEXTURE_BINDING_CUBE_MAP)===cube,
    gl.getTexParameter(c,gl.TEXTURE_MIN_FILTER),gl.getParameter(gl.MAX_CUBE_MAP_TEXTURE_SIZE)>0,gl.getError()];
 gl.bindTexture(t,cube);out.push(gl.getError());
 gl.pixelStorei(gl.UNPACK_ALIGNMENT,8);
 for (let i=0;i<6;i++) gl.texImage2D(face+i,0,f,2,2,0,f,gl.UNSIGNED_BYTE,null);
 gl.texSubImage2D(face+5,0,0,0,2,1,f,gl.UNSIGNED_BYTE,new Uint8Array(8));
 out.push(gl.getError());
 gl.texImage2D(face,0,f,2,1,0,f,gl.UNSIGNED_BYTE,null);out.push(gl.getError());
 const fb=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,fb);
 gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,t,plane,0);
 for(const type of [gl.UNSIGNED_SHORT_4_4_4_4,gl.UNSIGNED_SHORT_5_5_5_1]){
   gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL,true);
   const data=type===gl.UNSIGNED_SHORT_4_4_4_4 ? [0xf00f,0,0,0,0x0f0f] : [0xf801,0,0,0,0x07c1];
   gl.texImage2D(t,0,f,1,2,0,f,type,new Uint16Array(data));
   gl.texSubImage2D(t,0,0,1,1,1,f,type,new Uint16Array([type===gl.UNSIGNED_SHORT_4_4_4_4?0xff:0x3f]));
   const p=new Uint8Array(8);
   gl.readPixels(0,0,1,2,f,gl.UNSIGNED_BYTE,p);
   out.push(Array.from(p),gl.getError());
   gl.texImage2D(t,0,f,1,2,0,f,type,new Uint16Array(4));out.push(gl.getError());
 }
 gl.deleteTexture(cube);out.push(gl.getParameter(gl.TEXTURE_BINDING_CUBE_MAP)===null,gl.getError());
 return out;
})()
    "#).unwrap();
    assert_eq!(result, json!([true,true,9728,true,0,1282,0,1281,
        [0,255,0,255,0,0,255,255],0,1282,[0,255,0,255,0,0,255,255],0,1282,true,0]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn texture_slot_pressure_collects_transient_wrappers_but_preserves_live_handles() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl');
        const held = [];
        function allocate(keep) {
            const texture = gl.createTexture();
            if (!texture) throw Error('allocation failed: ' + gl.getError());
            gl.bindTexture(gl.TEXTURE_2D, texture);
            if (keep) held.push(texture);
        }
        for (let i = 0; i < 384; i++) allocate(i % 48 === 0);
        const retained = held.length === 8 && held.every(t => gl.isTexture(t));
        const transientError = gl.getError();
        while (held.length < 128) allocate(true);
        const denied = gl.createTexture();
        const limit = gl.getError();
        gl.deleteTexture(held.pop());
        allocate(true);
        return [retained, transientError, denied === null, limit, held.every(t => gl.isTexture(t)),
            gl.getError(), gl.isContextLost()];
    })()"#).unwrap();
    assert_eq!(result, json!([true, 0, true, 1285, true, 0, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_vertex_arrays_preserve_bindings_and_restore_default_on_delete() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
    const g = document.getElementById('canvas').getContext('webgl2');
    const a = g.createVertexArray(), b = g.createVertexArray();
    const result = [a instanceof WebGLVertexArrayObject, g.isVertexArray(a)];
    const vertices = g.createBuffer(), indices = g.createBuffer();
    const snapshot = expected => [
      g.getParameter(g.VERTEX_ARRAY_BINDING) === expected,
      g.getParameter(g.ARRAY_BUFFER_BINDING) === vertices,
      g.getParameter(g.ELEMENT_ARRAY_BUFFER_BINDING) === indices,
      g.getVertexAttrib(2, g.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING) === vertices,
      g.getVertexAttrib(2, g.VERTEX_ATTRIB_ARRAY_ENABLED),
      g.getVertexAttrib(2, g.VERTEX_ATTRIB_ARRAY_DIVISOR),
      g.getVertexAttribOffset(2, g.VERTEX_ATTRIB_ARRAY_POINTER),
      g.getError()
    ];
    g.bindVertexArray(a);
    g.bindBuffer(g.ARRAY_BUFFER, vertices);
    g.bufferData(g.ARRAY_BUFFER, 64, g.STATIC_DRAW);
    g.vertexAttribPointer(2, 2, g.FLOAT, false, 8, 4);
    g.enableVertexAttribArray(2);
    g.vertexAttribDivisor(2, 3);
    g.bindBuffer(g.ELEMENT_ARRAY_BUFFER, indices);
    g.bufferData(g.ELEMENT_ARRAY_BUFFER, 16, g.STATIC_DRAW);
    result.push(g.isVertexArray(a), snapshot(a));
    g.bindVertexArray(b);
    result.push(snapshot(b));
    g.bindVertexArray(a);
    result.push(snapshot(a));
    g.deleteVertexArray(a);
    result.push(snapshot(null), g.isVertexArray(a));
    g.bindVertexArray(a);
    result.push(g.getError(), g.isContextLost());
    return result;
})()
"#).unwrap();
    let bound = json!([true, true, true, true, true, 3, 4, 0]);
    let empty = json!([true, true, false, false, false, 0, 0, 0]);
    assert_eq!(actual, json!([true, false, true, bound, empty, bound, empty, false, 1282, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_buffer_copy_aliases_and_class_restrictions() {
    let mut rt = runtime();
    let actual = rt.evaluate(r#"(() => {
        const g = document.getElementById('canvas').getContext('webgl2');
        const r = g.COPY_READ_BUFFER, w = g.COPY_WRITE_BUFFER;
        const a = g.ARRAY_BUFFER, e = g.ELEMENT_ARRAY_BUFFER, t = g.TRANSFORM_FEEDBACK_BUFFER;
        const from = g.createBuffer(), to = g.createBuffer(), index = g.createBuffer();
        const out = [g.getParameter(g.COPY_READ_BUFFER_BINDING), g.getParameter(g.COPY_WRITE_BUFFER_BINDING)];
        const read = target => {
            const result = new Uint8Array(6);
            g.getBufferSubData(target, 0, result);
            return Array.from(result);
        };
        g.bindBuffer(r, from);
        g.bufferData(r, new Uint8Array([1,2,3,4,5,6]), g.STATIC_COPY);
        g.bindBuffer(w, to);
        g.bufferData(w, 6, g.STREAM_READ);
        g.bufferSubData(r, 1, new Uint8Array([8,9]));
        g.copyBufferSubData(r,w,1,2,3);
        g.bindBuffer(a, to);
        out.push(g.getParameter(r)===from, g.getParameter(w)===to, g.getBufferParameter(a, g.BUFFER_SIZE),
                 g.getBufferParameter(w,g.BUFFER_USAGE)===g.STREAM_READ, read(a),g.getError());
        g.copyBufferSubData(a,w,2,0,2);
        g.copyBufferSubData(w,w,6,6,0);
        out.push(read(w),g.getError());
        g.bindBuffer(e,index);
        g.bufferData(e,6,g.DYNAMIC_DRAW);
        for (const run of [
            () => g.copyBufferSubData(a,w,0,1,2),
            () => g.copyBufferSubData(r,w,-1,0,1),
            () => g.copyBufferSubData(r,w,0,5,2),
            () => g.copyBufferSubData(r,w,0,0,-1),
            () => g.copyBufferSubData(0,w,0,0,1),
            () => g.bindBuffer(e,from),
            () => g.copyBufferSubData(e,w,0,0,1)
        ]) {run();out.push(g.getError());}
        g.bindBuffer(w,index);
        g.bindBuffer(e,g.createBuffer());
        const other=g.getParameter(g.ELEMENT_ARRAY_BUFFER_BINDING);
        g.bufferData(w,new Uint8Array([6,5,4,3,2,1]),g.STATIC_COPY);
        g.bufferData(e,6,g.STATIC_DRAW);
        g.copyBufferSubData(w,e,0,0,6);
        out.push(g.getParameter(g.ELEMENT_ARRAY_BUFFER_BINDING)===other,read(e),g.getError());
        g.bindBuffer(t,to);
        g.bufferData(t,6,g.STREAM_COPY);
        g.copyBufferSubData(r,t,0,0,6);
        out.push(read(t),g.getError());
        g.deleteBuffer(from);
        out.push(g.getParameter(r));
        g.bindBuffer(r,from);out.push(g.getError());
        g.copyBufferSubData(r,a,0,0,1);out.push(g.getError());
        g.deleteBuffer(to);g.deleteBuffer(index);
        out.push(g.getParameter(w),g.getParameter(g.ARRAY_BUFFER_BINDING),g.getError(),g.isContextLost());
        const one = document.createElement('canvas').getContext('webgl');
        one.bindBuffer(r,one.createBuffer());
        out.push(typeof one.COPY_READ_BUFFER,typeof one.copyBufferSubData,one.getError());
        return out;
    })()"#).unwrap();
    assert_eq!(actual, json!([
        null,null,true,true,6,true,[0,0,8,9,4,0],0,[8,9,8,9,4,0],0,
        1281,1281,1281,1281,1280,1282,1282,true,[6,5,4,3,2,1],0,
        [1,8,9,4,5,6],0,null,1282,1282,null,null,0,false,"undefined","undefined",1280
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_buffer_ranges_use_view_elements_and_preserve_destination_guards() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl2');
        const a = gl.ARRAY_BUFFER, e = gl.ELEMENT_ARRAY_BUFFER;
        gl.bindBuffer(a, gl.createBuffer());
        const source = new Uint16Array([99,11,22,33,44,99]).subarray(1,5);
        const guards = new Uint16Array(7).fill(77);
        const destination = guards.subarray(1,6);
        for (const view of [source, destination]) {
            for (const key of ['length','byteLength','byteOffset','buffer','BYTES_PER_ELEMENT'])
                Object.defineProperty(view, key, {get() { throw Error('author getter ' + key); }});
        }
        gl.bufferData(a, source, gl.DYNAMIC_READ, 1, 2);
        const out = [gl.getBufferParameter(a,gl.BUFFER_SIZE), gl.getBufferParameter(a,gl.BUFFER_USAGE) === gl.DYNAMIC_READ];
        gl.getBufferSubData(a, 0, destination, 2, 2);
        out.push(Array.from(guards), gl.getError());
        const extra = new Uint16Array([1,2,55]);
        gl.bufferSubData(a, 2, extra, {valueOf() { extra.buffer.transfer(); return 2; }}, 0);
        out.push(gl.getError());
        gl.bufferSubData(a, 2, new Uint16Array([55]), 2**64, 0);
        gl.getBufferSubData(a, 2, destination, 4);
        out.push(Array.from(guards), gl.getError());
        for (const call of [
            () => gl.bufferData(a, source, gl.STATIC_DRAW, 3, 2),
            () => gl.bufferSubData(a, 3, source, 1, 1),
            () => gl.getBufferSubData(a, 1, destination, 1, 2),
            () => gl.getBufferSubData(a, 0, destination, 4, 2),
            () => gl.getBufferSubData(a, 0, destination, -1),
            () => gl.bufferData(a, source, gl.STATIC_DRAW, 2**32, 1),
            () => gl.bufferSubData(a, 0, source, 2**32, 1),
            () => gl.getBufferSubData(a, 0, destination, 2**32, 1),
            () => gl.getBufferSubData(a, -1, destination, 0, 1),
            () => gl.getBufferSubData(e, 0, destination, 0, 1),
            () => gl.getBufferSubData(a, 0, new ArrayBuffer(4)),
            () => gl.bufferData(a, new ArrayBuffer(4), gl.STATIC_DRAW, 0),
            () => gl.bufferSubData(a, 0, new ArrayBuffer(4), 0),
            () => gl.bufferSubData(a, 0, source, 1n),
        ]) {
            try { call(); out.push(gl.getError()); } catch (error) { out.push(error.name); }
        }
        out.push(Array.from(guards), gl.getBufferParameter(a, gl.BUFFER_SIZE));
        gl.getBufferSubData(a, 4, destination, 5);
        gl.bufferData(a, source, gl.STATIC_DRAW, 4);
        out.push(gl.getBufferParameter(a, gl.BUFFER_SIZE), gl.getError());
        gl.bindBuffer(e, gl.createBuffer());
        gl.bufferData(e, 4, gl.STATIC_DRAW);
        const bytes = new Uint8Array([88, 1, 2, 3, 4, 88]);
        gl.bufferSubData(e, 1, new DataView(bytes.buffer, 1, 4), 1, 2);
        gl.getBufferSubData(e, 0, new DataView(bytes.buffer, 1, 4));
        out.push(Array.from(bytes), gl.getError());
        const gl1 = document.createElement('canvas').getContext('webgl');
        gl1.bindBuffer(a, gl1.createBuffer());
        gl1.bufferData(a, source, gl1.STATIC_DRAW, 1n);
        out.push(gl1.getBufferParameter(a, gl1.BUFFER_SIZE), typeof gl1.getBufferSubData,
                 gl1.getError(), gl.isContextLost());
        return out;
    })()"#).unwrap();
    let guarded = json!([77,77,77,22,33,55,77]);
    assert_eq!(result, json!([
        4, true, [77,77,77,22,33,77,77], 0, 1281, guarded, 0,
        1281,1281,1281,1281,1281,1281,1281,1281,1281,1282,"TypeError","TypeError","TypeError","TypeError",
        guarded, 4, 0, 0, [88,0,2,3,0,88], 0, 8, "undefined", 0, false
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_inactive_vao_retains_index_data_without_rebinding_a_deleted_name() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl2');
        const t = gl.ELEMENT_ARRAY_BUFFER, b = gl.createBuffer(), vao = gl.createVertexArray();
        const current = () => gl.getParameter(gl.ELEMENT_ARRAY_BUFFER_BINDING);
        gl.bindVertexArray(vao);
        gl.bindBuffer(t, b);
        gl.bufferData(t, new Uint8Array([1,2,3,4]), gl.STATIC_DRAW);
        gl.bindVertexArray(null);
        gl.deleteBuffer(b);
        const out = [current() === null, gl.isBuffer(b), gl.getError()];
        gl.bindVertexArray(vao);
        const data = new Uint8Array(4);
        gl.getBufferSubData(t, 0, data);
        out.push(current() === b, gl.isBuffer(b), gl.getBufferParameter(t, gl.BUFFER_SIZE), Array.from(data), gl.getError());
        gl.bindBuffer(t, b);
        out.push(gl.getError());
        gl.bufferSubData(t, 0, new Uint8Array([5,6]));
        gl.getBufferSubData(t, 0, data);
        out.push(Array.from(data), gl.getError());
        gl.bufferData(t, new Uint8Array([7,8,9,10,11]), gl.STATIC_DRAW);
        gl.getBufferSubData(t, 0, data);
        out.push(gl.getBufferParameter(t, gl.BUFFER_SIZE), Array.from(data), gl.getError());
        gl.bindBuffer(t, null);
        gl.bindVertexArray(null);
        gl.bindVertexArray(vao);
        gl.getBufferSubData(t, 0, data);
        out.push(current() === null, gl.getError(), Array.from(data), gl.isContextLost());
        return out;
    })()"#).unwrap();
    assert_eq!(result, json!([
        true, false, 0, true, false, 4, [1,2,3,4], 0, 1282,
        [5,6,3,4], 0, 5, [7,8,9,10], 0, true, 1282, [7,8,9,10], false
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_vertex_array_switches_drive_native_vertex_fetch() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
 const g = document.getElementById('canvas').getContext('webgl2', {preserveDrawingBuffer:true});
 if(!g)return null;
 const p = g.createProgram();
 for(const [type,src] of [
   [g.VERTEX_SHADER,'#version 300 es\nlayout(location=0) in vec2 position;void main(){gl_Position=vec4(position,0.,1.);}'],
   [g.FRAGMENT_SHADER,'#version 300 es\nprecision highp float;out vec4 c;void main(){c=vec4(1.,0.,0.,1.);}']]){
    const s=g.createShader(type);g.shaderSource(s,src);g.compileShader(s);
    if(!g.getShaderParameter(s,g.COMPILE_STATUS))throw Error(g.getShaderInfoLog(s));g.attachShader(p,s);
 }
 g.linkProgram(p);g.useProgram(p);
 function make(data){
  const a=g.createVertexArray();g.bindVertexArray(a);
  g.bindBuffer(g.ARRAY_BUFFER,g.createBuffer());g.bufferData(g.ARRAY_BUFFER,new Float32Array(data),g.STATIC_DRAW);
  g.vertexAttribPointer(0,2,g.FLOAT,false,0,0);g.enableVertexAttribArray(0);
  return a;
 }
 const a=make([-1,-1,3,-1,-1,3]), b=make([0,0,0,0,0,0]), out=[];
 for(const vao of [a,b,a]){
  g.bindVertexArray(vao);g.clearColor(0,0,1,1);g.clear(g.COLOR_BUFFER_BIT);g.drawArrays(g.TRIANGLES,0,3);
  const bytes=new Uint8Array(4);g.readPixels(1,1,1,1,g.RGBA,g.UNSIGNED_BYTE,bytes);
  out.push([...bytes,g.getError()]);
 }
 return out;
})()
"#).unwrap();
    assert_eq!(actual, json!([[255,0,0,255,0], [0,0,255,255,0], [255,0,0,255,0]]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_honors_major_performance_caveat_without_reserving_a_failed_canvas() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const canvas = document.getElementById('canvas');
        const strict = canvas.getContext('webgl2', {failIfMajorPerformanceCaveat: true});
        const gl = strict || canvas.getContext('webgl2');
        if (!gl) return 'no context';
        const info = gl.getExtension('WEBGL_debug_renderer_info');
        const renderer = gl.getParameter(info.UNMASKED_RENDERER_WEBGL);
        return [!!strict, gl.getContextAttributes().failIfMajorPerformanceCaveat,
            renderer.includes('RADV'), gl.getError()];
    })()"#).unwrap();
    match std::env::var("OBSCURA_WEBGL_BACKEND").as_deref() {
        Ok("radv") => assert_eq!(result, json!([true, true, true, 0])),
        Ok("auto") => assert!(result == json!([true, true, true, 0]) || result == json!([false, false, false, 0])),
        _ => assert_eq!(result, json!([false, false, false, 0])),
    }
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_lose_context_replaces_helper_and_invalidates_previous_objects() {
    assert_context_restoration("webgl").await;
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_lose_context_restores_webgl2_without_previous_bindings() {
    assert_context_restoration("webgl2").await;
}

async fn assert_context_restoration(version: &str) {
    let before = children();
    let mut runtime = runtime();
    runtime.evaluate(&format!("globalThis.version='{version}'")).unwrap();
    assert_eq!(runtime.evaluate(r#"(() => {
        const canvas = document.getElementById('canvas');
        const options = {preserveDrawingBuffer: true};
        const gl = canvas.getContext(version, options);
        options.preserveDrawingBuffer = false;
        const ext = gl.getExtension('webgl_LOSE_context');
        const old = gl.createBuffer(), program = gl.createProgram();
        gl.bindBuffer(gl.ARRAY_BUFFER, old);
        if (version === 'webgl2') gl.bindBuffer(gl.COPY_READ_BUFFER, old);
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
        gl.pixelStorei(gl.PACK_ALIGNMENT, 1);
        gl.clearColor(1,0,0,1);
        gl.clear(gl.COLOR_BUFFER_BIT);
        gl.getExtension('WEBGL_debug_renderer_info');
        globalThis.testGL = {gl, canvas, ext, old, program};
        ext.restoreContext();
        return [gl.getSupportedExtensions().includes('WEBGL_lose_context'), gl.isBuffer(old),
            gl.isProgram(program), gl.getError(), gl.getError()];
    })()"#).unwrap(), json!([true, true, true, 0x0502, 0]));
    let original: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(original.len(), 1);
    let result = runtime.evaluate_for_cdp(r#"(async () => {
        const {gl, canvas, ext, old, program} = testGL;
        const order = [];
        const lost = new Promise(resolve => canvas.addEventListener('webglcontextlost', e => {
            order.push('lost');
            e.preventDefault();
            ext.restoreContext(); // Dispatch has not completed.
            resolve([e instanceof WebGLContextEvent, e.cancelable, e.bubbles,
                e.target === canvas, e.defaultPrevented, gl.getError()]);
        }));
        const restored = new Promise(resolve => canvas.addEventListener('webglcontextrestored', e => {
            order.push('restored');
            resolve([e instanceof WebGLContextEvent, e.target === canvas, gl.isContextLost(), gl.getError()]);
        }));
        gl.getParameter(0xdead); // Old errors are discarded by the loss.
        ext.loseContext();
        ext.loseContext();
        const invalid = gl.createTexture();
        const immediate = [gl.isContextLost(), gl.getError(), gl.getError(), gl.getError(),
            invalid instanceof WebGLTexture, gl.isTexture(invalid), gl.checkFramebufferStatus(gl.FRAMEBUFFER),
            gl.getSupportedExtensions(), gl.getExtension('WEBGL_lose_context')];
        await Promise.resolve();
        order.push('microtask');
        const event = await lost;
        canvas.width = 6;
        ext.restoreContext();
        order.push(gl.isContextLost() ? 'pending' : 'early');
        const recovery = await restored;
        const state = [canvas.getContext(version) === gl, gl.getExtension('WEBGL_lose_context') === ext,
            gl.getContextAttributes().preserveDrawingBuffer, gl.drawingBufferWidth,
            gl.getParameter(gl.ARRAY_BUFFER_BINDING), gl.getParameter(gl.PACK_ALIGNMENT),
            gl.getParameter(gl.UNPACK_FLIP_Y_WEBGL), Array.from(gl.getParameter(gl.COLOR_CLEAR_VALUE)),
            version === 'webgl2' ? gl.getParameter(gl.COPY_READ_BUFFER_BINDING) : null,
            gl.getParameter(0x9245), gl.getError()];
        const fresh = gl.createBuffer();
        gl.bindBuffer(gl.ARRAY_BUFFER, fresh);
        gl.bindBuffer(gl.ARRAY_BUFFER, old);
        const stale = [gl.getError(), gl.getParameter(gl.ARRAY_BUFFER_BINDING) === fresh,
            gl.isBuffer(old), gl.isProgram(program), gl.getUniformLocation(program, 'u_color'), gl.getError()];
        gl.bindTexture(gl.TEXTURE_2D, invalid);
        stale.push(gl.getError());
        gl.clearColor(0,1,0,1);
        gl.clear(gl.COLOR_BUFFER_BIT);
        const pixel = new Uint8Array(4);
        gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
        return [order, immediate, event, recovery, state, stale, Array.from(pixel), gl.getError()];
    })()"#, true, true).await.unwrap().value.unwrap();
    assert_eq!(result, json!([
        ["microtask", "lost", "pending", "restored"],
        [true, 0x9242, 0x0502, 0, true, false, 0x8cdd, null, null],
        [true, true, false, true, true, 0x0502],
        [true, true, false, 0],
        [true, true, true, 6, null, 4, false, [0,0,0,0], null, null, 0x0500],
        [0x0502, true, false, false, null, 0x0502, 0x0502],
        [0,255,0,255], 0
    ]), "{version}");
    let replacement: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(replacement.len(), 1);
    assert_ne!(replacement, original);
    drop(runtime);
    assert_eq!(children(), before);
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_lose_context_rejects_uncanceled_loss() {
    assert_permanent_context_loss(false).await;
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn webgl_lose_context_cannot_restore_a_failed_helper() {
    assert_permanent_context_loss(true).await;
}

async fn assert_permanent_context_loss(native: bool) {
    let before = children();
    let mut runtime = runtime();
    runtime.evaluate(r#"(() => {
        globalThis.gl = document.getElementById('canvas').getContext('webgl');
        globalThis.ext = gl.getExtension('WEBGL_lose_context');
        return true;
    })()"#).unwrap();
    let helpers: Vec<_> = children().difference(&before).copied().collect();
    assert_eq!(helpers.len(), 1);
    if native {
        kill_helpers_and_wait(&helpers);
    }
    runtime.evaluate(&format!("globalThis.nativeFailure={native}")).unwrap();
    let result = runtime.evaluate_for_cdp(r#"(async () => {
        const events = [];
        const lost = new Promise(resolve => gl.canvas.addEventListener('webglcontextlost', e => {
            events.push(e.type);
            if (nativeFailure) e.preventDefault();
            resolve();
        }));
        gl.canvas.addEventListener('webglcontextrestored', e => events.push(e.type));
        if (nativeFailure) gl.clear(gl.COLOR_BUFFER_BIT);
        else ext.loseContext();
        await lost;
        const error = gl.getError();
        ext.restoreContext();
        await new Promise(resolve => setTimeout(resolve, 0));
        return [events, error, gl.getError(), gl.isContextLost(), gl.getError(),
            gl.canvas.getContext('webgl') === gl, gl.canvas.getContext('2d')];
    })()"#, true, true).await.unwrap().value.unwrap();
    assert_eq!(result, json!([["webglcontextlost"], 0x9242, 0x0502, true, 0, true, null]));
    assert_eq!(children(), before);
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_indexed_feedback_rejects_copy_aliases_without_modifying_buffers() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl2');
        const t = gl.TRANSFORM_FEEDBACK_BUFFER, r = gl.COPY_READ_BUFFER, w = gl.COPY_WRITE_BUFFER;
        const dst = gl.createBuffer(), out = new Uint8Array([42]);
        gl.bindBuffer(r, gl.createBuffer());
        gl.bufferData(r, new Uint8Array([9]), gl.STATIC_DRAW);
        gl.bindBufferBase(t, 0, dst);
        gl.bufferData(t, new Uint8Array([1]), gl.STREAM_READ);
        gl.bindBuffer(w, dst);
        const results = [gl.getBufferParameter(t, gl.BUFFER_SIZE), gl.getError()];
        gl.bufferData(t, 32, gl.STATIC_DRAW); results.push(gl.getError());
        gl.bufferSubData(w, 0, new Uint8Array([7])); results.push(gl.getError());
        gl.getBufferSubData(t, 0, out); results.push(gl.getError(), out[0]);
        gl.copyBufferSubData(r, t, 0, 0, 1); results.push(gl.getError());
        gl.bindBuffer(w, null);
        gl.getBufferSubData(t, 0, out);
        results.push(gl.getBufferParameter(t, gl.BUFFER_SIZE), out[0], gl.getError());
        gl.bindBufferBase(t, 0, null);
        gl.bindBuffer(t, dst);
        gl.bindBuffer(w, dst);
        gl.copyBufferSubData(r, w, 0, 0, 1);
        gl.getBufferSubData(t, 0, out);
        return [...results, out[0], gl.getError(), gl.isContextLost()];
    })()"#).unwrap();
    assert_eq!(result, json!([1, 0, 1282, 1282, 1282, 42, 1282, 1, 1, 0, 9, 0, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_transform_feedback_captures_integer_attributes_across_pause() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
    const gl = document.getElementById('canvas').getContext('webgl2');
    const p = gl.createProgram();
    for (const [kind, source] of [
        [gl.VERTEX_SHADER, '#version 300 es\nlayout(location=0) in uint x; flat out uint doubled; void main(){doubled=2u*x;}'],
        [gl.FRAGMENT_SHADER, '#version 300 es\nvoid main(){}']
    ]) {
        const shader = gl.createShader(kind);
        gl.shaderSource(shader, source);
        gl.compileShader(shader);
        if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
        gl.attachShader(p, shader);
    }
    gl.transformFeedbackVaryings(p, ['doubled'], gl.SEPARATE_ATTRIBS);
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
    const v = gl.getTransformFeedbackVarying(p, 0);
    const result = [v.name, v.type === gl.UNSIGNED_INT, v.size,
        gl.getProgramParameter(p, gl.TRANSFORM_FEEDBACK_VARYINGS),
        gl.getProgramParameter(p, gl.TRANSFORM_FEEDBACK_BUFFER_MODE) === gl.SEPARATE_ATTRIBS];
    gl.useProgram(p);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Uint32Array([5, 11, 65539]), gl.STATIC_DRAW);
    gl.vertexAttribIPointer(0, 1, gl.UNSIGNED_INT, 0, 0);
    gl.enableVertexAttribArray(0);
    const dst = gl.createBuffer(), tf = gl.createTransformFeedback();
    gl.bindBuffer(gl.COPY_WRITE_BUFFER, dst);
    gl.bufferData(gl.COPY_WRITE_BUFFER, 12, gl.STREAM_READ);
    gl.bindBuffer(gl.COPY_WRITE_BUFFER, null);
    gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK, tf);
    gl.bindBufferBase(gl.TRANSFORM_FEEDBACK_BUFFER, 0, dst);
    gl.drawBuffers([gl.NONE]);
    gl.enable(gl.RASTERIZER_DISCARD);
    gl.beginTransformFeedback(gl.POINTS);
    result.push(gl.getVertexAttrib(0, gl.VERTEX_ATTRIB_ARRAY_INTEGER),
        gl.getIndexedParameter(gl.TRANSFORM_FEEDBACK_BUFFER_BINDING, 0) === dst,
        gl.getParameter(gl.TRANSFORM_FEEDBACK_ACTIVE), gl.isEnabled(gl.RASTERIZER_DISCARD), gl.getError());
    const output = new Uint32Array(3);
    gl.getBufferSubData(gl.TRANSFORM_FEEDBACK_BUFFER, 0, output);
    result.push(gl.getError());
    gl.drawArrays(gl.POINTS, 0, 2);
    gl.pauseTransformFeedback();
    result.push(gl.getParameter(gl.TRANSFORM_FEEDBACK_PAUSED));
    gl.resumeTransformFeedback();
    gl.drawArrays(gl.POINTS, 2, 1);
    gl.endTransformFeedback();
    gl.disable(gl.RASTERIZER_DISCARD);
    gl.bindBufferBase(gl.TRANSFORM_FEEDBACK_BUFFER, 0, null);
    gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK, null);
    gl.bindBuffer(gl.COPY_READ_BUFFER, dst);
    gl.getBufferSubData(gl.COPY_READ_BUFFER, 0, output);
    result.push(Array.from(output), gl.getError(), gl.isTransformFeedback(tf));
    gl.deleteTransformFeedback(tf);
    result.push(gl.isTransformFeedback(tf), gl.isContextLost());
    return result;
})()
"#).unwrap();
    assert_eq!(actual, json!(["doubled", true, 1, 1, true, true, true, true, true,
        0, 1282, true, [10, 22, 131078], 0, true, false, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_raster_state_and_program_validation_reach_native_gles() {
    let mut runtime = runtime();
    let result = runtime.evaluate(r#"(() => {
        const gl = document.getElementById('canvas').getContext('webgl');
        const p = gl.createProgram();
        for (const [kind, source] of [
            [gl.VERTEX_SHADER, 'void main(){gl_Position=vec4(1.);}'],
            [gl.FRAGMENT_SHADER, 'precision mediump float;void main(){gl_FragColor=vec4(1.);}']
        ]) {
            const sh = gl.createShader(kind);
            gl.shaderSource(sh, source);
            gl.compileShader(sh);
            gl.attachShader(p, sh);
        }
        gl.linkProgram(p);
        gl.validateProgram(p);
        gl.depthRange(.25,.75);
        gl.hint(gl.GENERATE_MIPMAP_HINT,gl.NICEST);
        gl.lineWidth(2);
        gl.polygonOffset(-2,3);
        gl.sampleCoverage(.5,true);
        const state = [gl.getProgramParameter(p,gl.VALIDATE_STATUS),
            Array.from(gl.getParameter(gl.DEPTH_RANGE)), gl.getParameter(gl.GENERATE_MIPMAP_HINT),
            gl.getParameter(gl.LINE_WIDTH), gl.getParameter(gl.POLYGON_OFFSET_FACTOR),
            gl.getParameter(gl.POLYGON_OFFSET_UNITS), gl.getParameter(gl.SAMPLE_COVERAGE_VALUE),
            gl.getParameter(gl.SAMPLE_COVERAGE_INVERT), gl.getError()];
        gl.depthRange(.8,.2);
        gl.hint(0x8b8b,gl.FASTEST);
        gl.lineWidth(0);
        const errors = [gl.getError(),gl.getError(),gl.getError(),gl.getError()];
        gl.deleteProgram(p);
        gl.validateProgram(p);
        return [state,errors,gl.getError(),gl.isContextLost()];
    })()"#).unwrap();
    assert_eq!(result, json!([
        [true,[0.25,0.75],0x1102,2,-2,3,0.5,true,0],
        [0x0502,0x0500,0x0501,0],0x0501,false
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_texture_copy_reads_current_framebuffer_and_checks_bounds() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
    const gl = document.getElementById("canvas").getContext("webgl", {preserveDrawingBuffer:true});
    const t = gl.createTexture(), T = gl.TEXTURE_2D;
    gl.bindTexture(T, t);
    gl.clearColor(1,0,0,1); gl.clear(gl.COLOR_BUFFER_BIT);
    gl.copyTexImage2D(T,0,gl.RGBA,0,0,2,1,0);
    gl.clearColor(0,0,1,1); gl.clear(gl.COLOR_BUFFER_BIT);
    gl.copyTexSubImage2D(T,0,1,0,0,0,1,1);
    const result = [gl.getError()];
    gl.copyTexSubImage2D(T,0,2,0,0,0,1,1);
    result.push(gl.getError());
    gl.bindFramebuffer(gl.FRAMEBUFFER, gl.createFramebuffer());
    gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,T,t,0);
    const row = new Uint8Array(8);
    gl.readPixels(0,0,2,1,gl.RGBA,gl.UNSIGNED_BYTE,row);
    result.push(Array.from(row),gl.getError());
    gl.copyTexSubImage2D(T,0,0,0,0,0,1,1);
    result.push(gl.getError(), gl.isContextLost());
    return result;
})()
"#).unwrap();
    assert_eq!(actual, json!([0, 1281, [255, 0, 0, 255, 0, 0, 255, 255], 0, 1282, false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_empty_video_is_a_valid_source_without_a_frame() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
 const gl = document.getElementById("canvas").getContext("webgl");
 const video = document.createElement("video");
 gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
 const upload = src => gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,src);
 const sub = () => gl.texSubImage2D(gl.TEXTURE_2D,0,0,0,gl.RGBA,gl.UNSIGNED_BYTE,video);
 upload(video);
 const out = [gl.getError()];
 sub(); out.push(gl.getError());
 gl.getExtension("WEBGL_lose_context").loseContext();
 upload(video); sub();
 out.push(gl.getError(),gl.getError());
 try { upload(Object.create(HTMLVideoElement.prototype)); } catch (e) { out.push(e.name); }
 return out;
})()
"#).unwrap();
    assert_eq!(actual, json!([1281, 1281, 37442, 0, "TypeError"]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_uniform_blocks_reflect_std140_and_drive_fragment_output() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 2;
    const gl = canvas.getContext('webgl2');
    const p = gl.createProgram();
    for (const [type, source] of [
        [gl.VERTEX_SHADER, '#version 300 es\nvoid main(){vec2 p=vec2(gl_VertexID==1?3.:-1.,gl_VertexID==2?3.:-1.);gl_Position=vec4(p,0.,1.);}'],
        [gl.FRAGMENT_SHADER, '#version 300 es\nprecision highp float;layout(std140) uniform Colors{vec4 paint;mat2 scale;vec4 offsets[2];};uniform vec4 bias;out vec4 color;void main(){color=vec4(scale*paint.rg,paint.ba)+offsets[0]+offsets[1]+bias;}']
    ]) {
        const shader = gl.createShader(type);
        gl.shaderSource(shader, source);
        gl.compileShader(shader);
        if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
        gl.attachShader(p, shader);
    }
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
    gl.useProgram(p);
    const i = gl.getUniformBlockIndex(p, 'Colors');
    const ids = gl.getUniformIndices(p, ['paint', 'scale', 'offsets[0]', 'bias']);
    const block = name => gl.getActiveUniformBlockParameter(p, i, gl[name]);
    const members = block('UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES');
    const result = [
        gl.getProgramParameter(p, gl.ACTIVE_UNIFORM_BLOCKS), i, gl.getActiveUniformBlockName(p, i),
        gl.getUniformBlockIndex(p, 'missing') === gl.INVALID_INDEX,
        gl.getUniformIndices(p, ['missing'])[0] === gl.INVALID_INDEX, Array.isArray(ids),
        members instanceof Uint32Array, members.length, ids.slice(0, 3).every(id => members.includes(id)),
        block('UNIFORM_BLOCK_ACTIVE_UNIFORMS'), block('UNIFORM_BLOCK_DATA_SIZE'),
        block('UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER'), block('UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER'),
        block('UNIFORM_BLOCK_BINDING'), gl.getError()
    ];
    for (const name of ['UNIFORM_TYPE','UNIFORM_SIZE','UNIFORM_BLOCK_INDEX','UNIFORM_OFFSET',
            'UNIFORM_ARRAY_STRIDE','UNIFORM_MATRIX_STRIDE','UNIFORM_IS_ROW_MAJOR']) {
        const values = gl.getActiveUniforms(p, ids, gl[name]);
        result.push([Array.isArray(values), Array.from(values)]);
    }
    const U = gl.UNIFORM_BUFFER, B = gl.UNIFORM_BUFFER_BINDING;
    const data = new Float32Array(20);
    data[0]=1; data[3]=1; data[4]=1; data[9]=1; data[14]=0.5; data[18]=0.5;
    const buffer = gl.createBuffer();
    gl.bindBuffer(U, buffer);
    gl.bufferData(U, data, gl.STATIC_DRAW);
    gl.bindBufferBase(U, 2, buffer);
    gl.uniformBlockBinding(p, i, 2);
    result.push(block('UNIFORM_BLOCK_BINDING'), gl.getIndexedParameter(B,2) === buffer,
        gl.getParameter(B) === buffer, gl.getIndexedParameter(gl.UNIFORM_BUFFER_START,2),
        gl.getIndexedParameter(gl.UNIFORM_BUFFER_SIZE,2), gl.getError());
    gl.bindBuffer(U, null);
    gl.drawArrays(gl.TRIANGLES,0,3);
    const pixel = new Uint8Array(4);
    gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
    result.push(Array.from(pixel),gl.getError(),gl.getParameter(B),gl.getIndexedParameter(B,2) === buffer);
    gl.deleteBuffer(buffer);
    result.push(gl.getIndexedParameter(B,2),gl.getError(),gl.isContextLost());
    return result;
})()
"#).unwrap();
    assert_eq!(actual, json!([
        1,0,"Colors",true,true,true,true,3,true,3,80,false,true,0,0,
        [true,[35666,35674,35666,35666]], [true,[1,1,2,1]], [true,[0,0,0,-1]],
        [true,[0,16,48,-1]], [true,[0,0,16,-1]], [true,[0,16,0,-1]],
        [true,[false,false,false,false]], 2,true,true,0,0,0,[255,0,255,255],0,null,true,null,0,false
    ]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_uniform_buffer_binding_validation_and_deletion() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
    const gl = document.createElement('canvas').getContext('webgl2');
    const U = gl.UNIFORM_BUFFER, B = gl.UNIFORM_BUFFER_BINDING;
    const limit = gl.getParameter(gl.MAX_UNIFORM_BUFFER_BINDINGS);
    const buffer = gl.createBuffer();
    gl.bindBufferBase(U,0,buffer);
    gl.bindBufferBase(U,1,buffer);
    gl.bufferData(U, new Uint8Array([17]), gl.STATIC_DRAW);
    const out = [limit >= 2, gl.getParameter(B) === buffer,
        gl.getIndexedParameter(B,0) === buffer, gl.getIndexedParameter(B,1) === buffer, gl.getError()];
    gl.bindBufferBase(U,limit,null);
    out.push(gl.getError(), gl.getIndexedParameter(B,limit), gl.getError());
    const index = gl.createBuffer();
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,index);
    gl.bindBufferBase(U,0,index);
    out.push(gl.getError(),gl.getParameter(B) === buffer,gl.getIndexedParameter(B,0) === buffer);
    gl.bindBufferBase(gl.TRANSFORM_FEEDBACK_BUFFER,0,buffer);
    gl.bufferData(U,8,gl.STATIC_DRAW);
    out.push(gl.getError(),gl.getBufferParameter(U,gl.BUFFER_SIZE));
    gl.bindBufferBase(gl.TRANSFORM_FEEDBACK_BUFFER,0,null);
    gl.deleteBuffer(buffer);
    return [...out,gl.getParameter(B),gl.getIndexedParameter(B,0),gl.getIndexedParameter(B,1),
        gl.getError(),gl.isContextLost()];
})()
"#).unwrap();
    assert_eq!(actual, json!([true,true,true,true,0,1281,null,1281,1282,true,true,1282,1,null,null,null,0,false]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl2_uniform_range_queries_and_indexed_draws_follow_native_bindings() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"
(() => {
    const gl = document.getElementById('canvas').getContext('webgl2');
    const p = gl.createProgram();
    for (const [type, source] of [
        [gl.VERTEX_SHADER, '#version 300 es\nvoid main(){vec2 p=vec2(gl_VertexID==1?3.:-1.,gl_VertexID==2?3.:-1.);gl_Position=vec4(p,0.,1.);}'],
        [gl.FRAGMENT_SHADER, '#version 300 es\nprecision highp float;layout(std140) uniform Colors{vec4 paint;};out vec4 color;void main(){color=paint;}']
    ]) {
        const sh = gl.createShader(type);
        gl.shaderSource(sh, source);
        gl.compileShader(sh);
        gl.attachShader(p, sh);
    }
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
    gl.useProgram(p);
    gl.uniformBlockBinding(p, gl.getUniformBlockIndex(p,'Colors'), 1);
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array([0,1,2]), gl.STATIC_DRAW);
    gl.bindVertexArray(null);
    const U = gl.UNIFORM_BUFFER, b = gl.createBuffer();
    const a = gl.getParameter(gl.UNIFORM_BUFFER_OFFSET_ALIGNMENT);
    const start = () => gl.getIndexedParameter(gl.UNIFORM_BUFFER_START,1);
    const size = () => gl.getIndexedParameter(gl.UNIFORM_BUFFER_SIZE,1);
    const bind = (offset, length) => {
        gl.bindBufferRange(U,1,b,offset,length);
        return gl.getError();
    };
    const draw = (lo,hi) => {
        gl.drawRangeElements(gl.TRIANGLES,lo,hi,3,gl.UNSIGNED_SHORT,0);
        return gl.getError();
    };
    gl.bindBuffer(U,b);
    gl.bufferData(U,a+16,gl.STATIC_DRAW);
    gl.bufferSubData(U,a,new Float32Array([0,1,0,1]));
    const out = [gl.getError(),bind(a,16),start() === a,size(),
        gl.getIndexedParameter(gl.UNIFORM_BUFFER_BINDING,1) === b,gl.getParameter(gl.UNIFORM_BUFFER_BINDING) === b,
        bind(-a,16),bind(a,0),bind(a,2**31),bind(a+1,16),start() === a,size(),draw(0,2)];
    gl.bindVertexArray(vao);
    out.push(draw(2,1),bind(a,15),draw(0,2),bind(a,16),draw(0,2));
    const px = new Uint8Array(4);
    gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,px);
    gl.bindBufferBase(U,1,b);
    out.push(Array.from(px),start(),size(),bind(a,16));
    gl.bindBufferRange(U,1,null,0,0);
    out.push(gl.getParameter(gl.UNIFORM_BUFFER_BINDING),start(),size(),bind(a,16));
    gl.deleteBuffer(b);
    return [...out,gl.getIndexedParameter(gl.UNIFORM_BUFFER_BINDING,1),start(),size(),gl.getError(),gl.isContextLost()];
})()
"#).unwrap();
    assert_eq!(actual, json!([
        0, 0, true, 16, true, true, 1281, 1281, 1282, 1281, true, 16, 1282, 1281,
        0, 1282, 0, 0, [0,255,0,255], 0, 0, 0, null, 0, 0, 0, null, 0, 0, 0, false
    ]));
}
