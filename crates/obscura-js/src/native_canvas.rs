use super::*;
use crate::ops::{
    CanvasBackingSurface, CanvasPixels, MAX_CANVAS_SURFACE_BYTES, TrackedGlObject, canvas_paint_damage,
};
use anyhow::{Context as _, Result, bail, ensure};
use deno_core::OpState;
use obscura_webgl::{
    BatchResult, Session, WebGlAttributes,
    protocol::{Batch, Command, MAX_FRAMEBUFFERS, MAX_SYNCS, MAX_TEXTURES},
};
use std::{path::Path, time::Duration};

impl ObscuraJsRuntime {
    /// Rust-only native canvas qualification; JavaScript contexts use the opt-in ops.
    pub fn create_native_canvas(
        &self,
        node: NodeId,
        helper: &Path,
        runtime: &Path,
        width: u32,
        height: u32,
        timeout: Duration,
    ) -> Result<()> {
        create_native_canvas(
            &self.state,
            node,
            helper,
            runtime,
            width,
            height,
            timeout,
            None,
            false,
            false,
            false,
        )
    }
    pub fn execute_native_canvas(
        &self,
        node: NodeId,
        batch: &Batch,
        timeout: Duration,
    ) -> Result<BatchResult> {
        execute_native_canvas(&self.state, node, batch, timeout)
    }
    pub fn present_native_canvas(&self, node: NodeId, timeout: Duration) -> Result<()> {
        present_native_canvas(&self.state, node, timeout)
    }
}

/// Native canvas qualification. Paths belong to the trusted installation.
/// This does not enable JavaScript WebGL or its context attributes.
/// At most four native contexts are retained per document in this qualification path.
fn create_native_canvas(
    shared: &crate::ops::SharedState,
    node: NodeId,
    helper: &Path,
    runtime: &Path,
    width: u32,
    height: u32,
    timeout: Duration,
    webgl_attributes: Option<WebGlAttributes>,
    webgl2: bool,
    require_hardware: bool,
    restoring: bool,
) -> Result<()> {
    let bytes = Batch {
        width,
        height,
        commands: vec![],
    }
    .pixel_bytes()?;
    {
        let state = shared.borrow();
        let canvas = state
            .dom
            .as_ref()
            .and_then(|dom| dom.get_node(node))
            .context("canvas does not belong to this document")?;
        ensure!(
            canvas
                .as_element()
                .is_some_and(|name| name.local.as_ref() == "canvas"
                    && name.ns.as_ref() == "http://www.w3.org/1999/xhtml"),
            "node is not a canvas"
        );
        let intrinsic = (
            canvas_dimension(canvas.get_attribute("width"), 300),
            canvas_dimension(canvas.get_attribute("height"), 150),
        );
        let intrinsic = if webgl_attributes.is_some() {
            (intrinsic.0.max(1), intrinsic.1.max(1))
        } else {
            intrinsic
        };
        ensure!(
            (width, height) == intrinsic,
            "native canvas dimensions differ from its element"
        );
        if restoring {
            // Only a lost WebGL canvas is replaceable. It has no session or
            // retained pixels, so the full creation budgets still apply.
            ensure!(
                matches!(
                    state.canvas_surfaces.get(&node).map(|surface| &surface.pixels),
                    Some(CanvasPixels::Native {
                        session: None,
                        presentation: Some(_),
                        ..
                    })
                ),
                "canvas does not have a lost WebGL context"
            );
        } else {
            ensure!(
                !state.canvas_surfaces.contains_key(&node),
                "canvas already has a context"
            );
        }
        ensure!(
            state
                .canvas_surfaces
                .values()
                .filter(|surface| matches!(surface.pixels, CanvasPixels::Native { session: Some(_), .. }))
                .count()
                < 4,
            "native canvas context limit exceeded"
        );
        let retained = state
            .canvas_surfaces
            .values()
            .try_fold(bytes, |total, surface| {
                total.checked_add(surface.pixels.as_ref().len())
            });
        ensure!(
            retained.is_some_and(|bytes| bytes <= MAX_CANVAS_SURFACE_BYTES),
            "canvas surface budget exceeded"
        );
    }
    let session = if let Some(attributes) = webgl_attributes {
        Session::start_webgl_context(helper, runtime, [width, height], timeout, attributes, webgl2, require_hardware)?
    } else {
        Session::start(helper, runtime, width, height, timeout)?
    };
    ensure!(!require_hardware || session.hardware_accelerated(), "software graphics backend");
    let mut pixels = vec![0; bytes];
    if webgl_attributes.is_some_and(|attributes| !attributes.alpha) {
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    let mut state = shared.borrow_mut();
    state.canvas_surfaces.insert(
        node,
        CanvasBackingSurface {
            width,
            height,
            pixels: CanvasPixels::Native {
                bytes: pixels,
                session: Some(session),
                gl_handles: HashMap::new(),
                gl_last_pressure_gc: None,
                presentation: None,
                resize_pending: false,
                composited: std::cell::Cell::new(false),
                dirty: false,
            },
        },
    );
    if webgl_attributes.is_some() {
        canvas_paint_damage(&mut state, node);
    }
    Ok(())
}

/// Execute bounded private commands. GL errors retain the context; malformed
/// commands or transport failure close it, preserving the last presented image.
fn execute_native_canvas(
    shared: &crate::ops::SharedState,
    node: NodeId,
    batch: &Batch,
    timeout: Duration,
) -> Result<BatchResult> {
    ensure!(!timeout.is_zero(), "graphics deadline must be positive");
    let mut session = {
        let mut state = shared.borrow_mut();
        let surface = state
            .canvas_surfaces
            .get_mut(&node)
            .context("native canvas is unavailable")?;
        ensure!(
            (surface.width, surface.height) == (batch.width, batch.height),
            "native canvas dimensions differ"
        );
        let CanvasPixels::Native { session, .. } = &mut surface.pixels else {
            bail!("canvas belongs to a different context")
        };
        session.take().context("native canvas context is lost")?
    };
    let result = session.execute_with_status(batch, timeout);
    if result.is_ok() {
        if let Some(surface) = shared.borrow_mut().canvas_surfaces.get_mut(&node) {
            if let CanvasPixels::Native { session: slot, .. } = &mut surface.pixels {
                *slot = Some(session);
            }
        }
    }
    result
}

/// Present bottom-up native RGBA through the canvas painter. JavaScript
/// contexts retain their negotiated alpha representation without conversion.
fn present_native_canvas(
    shared: &crate::ops::SharedState,
    node: NodeId,
    timeout: Duration,
) -> Result<()> {
    let (width, height) = {
        let state = shared.borrow();
        let surface = state
            .canvas_surfaces
            .get(&node)
            .context("native canvas is unavailable")?;
        (surface.width, surface.height)
    };
    let batch = Batch {
        width,
        height,
        commands: vec![Command::ReadDrawingBuffer],
    };
    let expected = batch.pixel_bytes()?;
    let mut result = execute_native_canvas(shared, node, &batch, timeout)?;
    ensure!(
        result.errors.is_empty(),
        "drawing buffer readback failed: {:?}",
        result.errors
    );
    ensure!(
        result.replies.len() == 1 && result.replies[0].len() == expected,
        "invalid drawing buffer readback"
    );
    let mut pixels = result.replies.pop().unwrap();
    let stride = (width as usize)
        .checked_mul(4)
        .context("canvas stride overflow")?;
    for row in 0..height as usize / 2 {
        let opposite = (height as usize - 1 - row) * stride;
        let (top, bottom) = pixels.split_at_mut(opposite);
        top[row * stride..(row + 1) * stride].swap_with_slice(&mut bottom[..stride]);
    }
    let mut state = shared.borrow_mut();
    let surface = state
        .canvas_surfaces
        .get_mut(&node)
        .context("native canvas is unavailable")?;
    ensure!(
        matches!(surface.pixels, CanvasPixels::Native { .. }),
        "canvas belongs to a different context"
    );
    let CanvasPixels::Native {
        bytes,
        composited,
        dirty,
        ..
    } = &mut surface.pixels
    else {
        unreachable!()
    };
    *bytes = pixels;
    composited.set(false);
    *dirty = false;
    canvas_paint_damage(&mut state, node);
    Ok(())
}
fn canvas_dimension(value: Option<&str>, fallback: u32) -> u32 {
    let Some(value) = value else { return fallback };
    let value = value.trim_start_matches(|ch| matches!(ch, '\t' | '\n' | '\x0c' | '\r' | ' '));
    let sign = usize::from(value.starts_with('+') || value.starts_with('-'));
    let end = sign + value[sign..].bytes().take_while(u8::is_ascii_digit).count();
    value[..end].parse::<i64>().ok()
        .filter(|value| (0..=i32::MAX as i64).contains(value))
        .map_or(fallback, |value| value as u32)
}

impl ObscuraState {
    pub(crate) fn native_canvas_usage(&self) -> (usize, usize) {
        self.canvas_surfaces
            .values()
            .fold((0, 0), |(count, bytes), surface| {
                (
                    count + usize::from(matches!(surface.pixels, CanvasPixels::Native { session: Some(_), .. })),
                    bytes + surface.pixels.as_ref().len(),
                )
            })
    }

    pub(crate) fn discard_native_canvases(&mut self) {
        self.canvas_surfaces
            .retain(|_, surface| matches!(surface.pixels, CanvasPixels::JavaScript(_)));
    }

    pub(crate) fn reset_native_canvas_for_attribute(
        &mut self,
        command: &str,
        target: &str,
        argument: &str,
    ) {
        if self.canvas_surfaces.is_empty() {
            return;
        }
        let (name, remove) = match command {
            "set_attribute" => (
                argument
                    .split_once('\0')
                    .map(|(name, _)| name)
                    .unwrap_or(""),
                false,
            ),
            "remove_attribute" => (argument, true),
            "set_attribute_ns" => {
                let Some(rest) = argument.strip_prefix('\0') else {
                    return;
                };
                (
                    rest.split_once('\0').map(|(name, _)| name).unwrap_or(""),
                    false,
                )
            }
            "remove_attribute_ns" => {
                let Some(name) = argument.strip_prefix('\0') else {
                    return;
                };
                (name, true)
            }
            _ => return,
        };
        if !matches!(name, "width" | "height") {
            return;
        }
        let Ok(node) = target.parse::<u32>() else {
            return;
        };
        let node = NodeId::new(node);
        if !self
            .canvas_surfaces
            .get(&node)
            .is_some_and(|surface| matches!(surface.pixels, CanvasPixels::Native { .. }))
        {
            return;
        }
        if remove
            && !self.dom.as_ref().is_some_and(|dom| {
                dom.with_node(node, |node| node.get_attribute(name).is_some())
                    .unwrap_or(false)
            })
        {
            return;
        }
        canvas_paint_damage(self, node);
        if let Some(surface) = self.canvas_surfaces.get_mut(&node) {
            if let CanvasPixels::Native {
                presentation: Some((_, _, alpha)),
                resize_pending,
                bytes,
                composited,
                dirty,
                ..
            } = &mut surface.pixels
            {
                *resize_pending = true;
                *dirty = false;
                bytes.fill(0);
                if !*alpha {
                    for pixel in bytes.chunks_exact_mut(4) {
                        pixel[3] = 255;
                    }
                }
                composited.set(false);
                return;
            }
        }
        self.canvas_surfaces.remove(&node);
    }
}

const WEBGL_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) const fn declarations() -> &'static [deno_core::OpDecl] {
    const OPS: &[deno_core::OpDecl] = &[
        op_native_webgl_create(),
        op_native_webgl_execute(),
        op_native_webgl_present(),
        op_native_webgl_status(),
        op_native_webgl_resize(),
        op_native_webgl_destroy(),
        op_native_webgl_mark_dirty(),
        op_native_webgl_buffer_source(),
        op_native_webgl_release_buffer(),
        op_native_webgl_bind_function(),
        op_native_webgl_bind_prototype(),
        op_native_webgl_metadata(),
    ];
    OPS
}

fn webgl_metadata_key<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    kind: u32,
) -> Result<v8::Local<'s, v8::Private>, deno_error::JsErrorBox> {
    let name = match kind {
        0 => "obscura.WebGLRenderingContext.state",
        1 => "obscura.WebGLResource.state",
        _ => return Err(deno_error::JsErrorBox::type_error("Invalid WebGL metadata kind")),
    };
    let name = v8::String::new(scope, name)
        .ok_or_else(|| deno_error::JsErrorBox::generic("Could not create WebGL metadata key"))?;
    // Only these two fixed isolate keys are retained; their values follow ordinary V8 GC.
    Ok(v8::Private::for_api(scope, Some(name)))
}

#[deno_core::op2]
fn op_native_webgl_metadata<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    initial: v8::Local<'s, v8::Value>,
    kind: u32,
) -> Result<v8::Local<'s, v8::Value>, deno_error::JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let key = webgl_metadata_key(scope, kind)?;
        let undefined: v8::Local<v8::Value> = v8::undefined(scope).into();
        if value.is_proxy() || !value.is_object() {
            return if initial.is_undefined() { Ok(undefined) }
                else { Err(deno_error::JsErrorBox::type_error("Invalid WebGL metadata receiver")) };
        }
        let object = v8::Local::<v8::Object>::try_from(value)
            .map_err(|_| deno_error::JsErrorBox::type_error("Invalid WebGL metadata receiver"))?;
        if initial.is_undefined() {
            return Ok(object.get_private(scope, key).unwrap_or(undefined));
        }
        if initial.is_proxy() || !initial.is_object() {
            return Err(deno_error::JsErrorBox::type_error("Invalid WebGL metadata record"));
        }
        if kind == 0 {
            let state = v8::Local::<v8::Object>::try_from(initial)
                .map_err(|_| deno_error::JsErrorBox::type_error("Invalid WebGL context record"))?;
            let canvas = v8::String::new(scope, "canvas")
                .ok_or_else(|| deno_error::JsErrorBox::generic("Could not validate WebGL canvas"))?;
            let descriptor = state.get_own_property_descriptor(scope, canvas.into())
                .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
                .ok_or_else(|| deno_error::JsErrorBox::type_error("WebGL context has no own canvas"))?;
            let value = v8::String::new(scope, "value")
                .ok_or_else(|| deno_error::JsErrorBox::generic("Could not validate WebGL canvas"))?;
            if descriptor.has_own_property(scope, value.into()) != Some(true) {
                return Err(deno_error::JsErrorBox::type_error("WebGL canvas must be a data property"));
            }
            let canvas = descriptor.get(scope, value.into())
                .ok_or_else(|| deno_error::JsErrorBox::type_error("Invalid WebGL canvas"))?;
            if canvas.is_proxy() || !canvas.is_object() {
                return Err(deno_error::JsErrorBox::type_error("Invalid WebGL canvas"));
            }
        }
        if object.set_private(scope, key, initial) != Some(true) {
            return Err(deno_error::JsErrorBox::generic("Could not register WebGL metadata"));
        }
        Ok(initial)
    })).unwrap_or_else(|_| Err(deno_error::JsErrorBox::generic("WebGL metadata operation panicked")))
}

fn native_webgl_call(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let implementation = v8::Local::<v8::Function>::try_from(args.data())
            .map_err(|_| "Invalid native WebGL operation")?;
        let count = args.length() as usize;
        let empty: v8::Local<v8::Value> = v8::undefined(scope).into();
        let mut stack = [empty; 9];
        let mut overflow = Vec::new();
        let values = if count <= stack.len() {
            &mut stack[..count]
        } else {
            overflow.try_reserve_exact(count)
                .map_err(|_| "Could not allocate WebGL arguments")?;
            overflow.resize(count, empty);
            overflow.as_mut_slice()
        };
        for (index, value) in values.iter_mut().enumerate() {
            *value = args.get(index as i32);
        }
        if let Some(value) = implementation.call(scope, args.this().into(), values) {
            rv.set(value);
        }
        Ok::<(), &'static str>(())
    }));
    let error = match result {
        Ok(Ok(())) => return,
        Ok(Err(error)) => error,
        Err(_) => "Native WebGL operation panicked",
    };
    if let Some(message) = v8::String::new(scope, error) {
        let exception = v8::Exception::error(scope, message);
        scope.throw_exception(exception);
    }
}

fn build_native_webgl_function<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    implementation: v8::Local<'s, v8::Function>,
    name: v8::Local<'s, v8::String>,
    arity: i32,
) -> Result<v8::Local<'s, v8::Function>, deno_error::JsErrorBox> {
    if arity < 0 {
        return Err(deno_error::JsErrorBox::type_error("Invalid WebGL operation arity"));
    }
    let realm = implementation
        .get_creation_context(scope)
        .ok_or_else(|| deno_error::JsErrorBox::type_error("Invalid WebGL operation realm"))?;
    let scope = &mut v8::ContextScope::new(scope, realm);
    // Callback data keeps the implementation traced without retaining a native registry.
    let function = v8::Function::builder(native_webgl_call)
        .data(implementation.into())
        .length(arity)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .ok_or_else(|| deno_error::JsErrorBox::generic("Could not create WebGL operation"))?;
    function.set_name(name);
    Ok(function)
}

#[deno_core::op2(reentrant)]
fn op_native_webgl_bind_function<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    implementation: v8::Local<'s, v8::Function>,
    #[string] name: &str,
    arity: i32,
) -> Result<v8::Local<'s, v8::Function>, deno_error::JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let name = v8::String::new(scope, name)
            .ok_or_else(|| deno_error::JsErrorBox::generic("Could not name WebGL operation"))?;
        build_native_webgl_function(scope, implementation, name, arity)
    }))
    .unwrap_or_else(|_| Err(deno_error::JsErrorBox::generic("WebGL binding creation panicked")))
}

/// Batch-bind all named methods and accessors on a WebGL/Canvas prototype in
/// a single V8->Rust FFI crossing instead of ~350 individual op calls per page.
#[deno_core::op2(nofast, reentrant)]
fn op_native_webgl_bind_prototype<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    prototype: v8::Local<'s, v8::Object>,
    names: v8::Local<'s, v8::Array>,
    arities: v8::Local<'s, v8::Value>,
) -> Result<(), deno_error::JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let overrides = v8::Local::<v8::Object>::try_from(arities).ok();
        let Some(k_value) = v8::String::new(scope, "value") else {
            return Ok(());
        };
        let Some(k_get) = v8::String::new(scope, "get") else {
            return Ok(());
        };
        let Some(k_set) = v8::String::new(scope, "set") else {
            return Ok(());
        };
        let Some(k_writable) = v8::String::new(scope, "writable") else {
            return Ok(());
        };
        let Some(k_configurable) = v8::String::new(scope, "configurable") else {
            return Ok(());
        };
        let Some(k_length) = v8::String::new(scope, "length") else {
            return Ok(());
        };
        let len = names.length();
        for i in 0..len {
            let Some(name_val) = names.get_index(scope, i) else {
                continue;
            };
            let Ok(name_str) = v8::Local::<v8::String>::try_from(name_val) else {
                continue;
            };
            let name_key: v8::Local<v8::Name> = name_str.into();
            let Some(desc_val) = prototype.get_own_property_descriptor(scope, name_key) else {
                continue;
            };
            let Ok(desc_obj) = v8::Local::<v8::Object>::try_from(desc_val) else {
                continue;
            };
            let configurable = desc_obj
                .get(scope, k_configurable.into())
                .is_some_and(|v| v.boolean_value(scope));
            if let Some(Ok(func)) = desc_obj
                .get(scope, k_value.into())
                .map(v8::Local::<v8::Function>::try_from)
            {
                let arity = overrides
                    .and_then(|map| map.get(scope, name_str.into()))
                    .filter(|v| v.is_number())
                    .and_then(|v| v.int32_value(scope))
                    .or_else(|| {
                        func.get(scope, k_length.into())
                            .and_then(|v| v.int32_value(scope))
                    })
                    .unwrap_or(0);
                let bound = build_native_webgl_function(scope, func, name_str, arity)?;
                let writable = desc_obj
                    .get(scope, k_writable.into())
                    .is_some_and(|v| v.boolean_value(scope));
                let mut pd = v8::PropertyDescriptor::new_from_value_writable(bound.into(), writable);
                pd.set_enumerable(true);
                pd.set_configurable(configurable);
                let _ = prototype.define_property(scope, name_key, &pd);
            } else {
                let raw_get = desc_obj.get(scope, k_get.into());
                let raw_set = desc_obj.get(scope, k_set.into());
                let has_get = raw_get.as_ref().is_some_and(|v| v.is_function());
                let has_set = raw_set.as_ref().is_some_and(|v| v.is_function());
                if !has_get && !has_set {
                    continue;
                }
                let rust_name = name_str.to_rust_string_lossy(scope);
                let bound_get: v8::Local<v8::Value> = if let Some(Ok(g)) =
                    raw_get.map(v8::Local::<v8::Function>::try_from)
                {
                    let gname = v8::String::new(scope, &format!("get {rust_name}"))
                        .ok_or_else(|| {
                            deno_error::JsErrorBox::generic("Could not name WebGL getter")
                        })?;
                    build_native_webgl_function(scope, g, gname, 0)?.into()
                } else {
                    v8::undefined(scope).into()
                };
                let bound_set: v8::Local<v8::Value> = if let Some(Ok(s)) =
                    raw_set.map(v8::Local::<v8::Function>::try_from)
                {
                    let sname = v8::String::new(scope, &format!("set {rust_name}"))
                        .ok_or_else(|| {
                            deno_error::JsErrorBox::generic("Could not name WebGL setter")
                        })?;
                    build_native_webgl_function(scope, s, sname, 1)?.into()
                } else {
                    v8::undefined(scope).into()
                };
                let mut pd = v8::PropertyDescriptor::new_from_get_set(bound_get, bound_set);
                pd.set_enumerable(true);
                pd.set_configurable(configurable);
                let _ = prototype.define_property(scope, name_key, &pd);
            }
        }
        Ok(())
    }))
    .unwrap_or_else(|_| Err(deno_error::JsErrorBox::generic("WebGL prototype binding panicked")))
}

#[deno_core::op2]
fn op_native_webgl_buffer_source<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    pin: bool,
) -> Result<v8::Local<'s, v8::Value>, deno_error::JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (buffer, store, offset, length): (v8::Local<v8::Value>, _, _, _) =
            if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
                let buffer = view.buffer(scope).ok_or_else(||
                    deno_error::JsErrorBox::type_error("BufferSource has no backing buffer"))?;
                (buffer.into(), buffer.get_backing_store(), view.byte_offset(), view.byte_length())
            } else if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
                (buffer.into(), buffer.get_backing_store(), 0, buffer.byte_length())
            } else if let Ok(buffer) = v8::Local::<v8::SharedArrayBuffer>::try_from(value) {
                (buffer.into(), buffer.get_backing_store(), 0, buffer.byte_length())
            } else {
                return Ok(v8::null(scope).into());
            };
        if store.is_resizable_by_user_javascript() {
            return Err(deno_error::JsErrorBox::type_error("Resizable buffers are not accepted by WebGL"));
        }
        if offset.checked_add(length).is_none_or(|end| end > store.byte_length()) {
            return Err(deno_error::JsErrorBox::type_error("BufferSource is out of bounds"));
        }
        // A private alias keeps the real bytes alive across argument coercion and transfer.
        let buffer = if pin && length != 0 && !store.is_shared() {
            v8::ArrayBuffer::with_backing_store(scope, &store).into()
        } else {
            buffer
        };
        let offset = v8::Number::new(scope, if length == 0 { 0.0 } else { offset as f64 }).into();
        let length = v8::Number::new(scope, length as f64).into();
        Ok(v8::Array::new_with_elements(scope, &[buffer, offset, length]).into())
    })).unwrap_or_else(|_| Err(deno_error::JsErrorBox::generic("WebGL buffer validation panicked")))
}

#[deno_core::op2(fast)]
fn op_native_webgl_release_buffer<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Result<(), deno_error::JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let view = v8::Local::<v8::ArrayBufferView>::try_from(value)
            .map_err(|_| deno_error::JsErrorBox::type_error("Expected private buffer view"))?;
        if let Some(buffer) = view.buffer(scope) {
            if !buffer.get_backing_store().is_shared() {
                let _ = buffer.detach(None);
            }
        }
        Ok(())
    })).unwrap_or_else(|_| Err(deno_error::JsErrorBox::generic("WebGL buffer release panicked")))
}

fn guarded<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("native graphics operation panicked")))
}

pub(crate) fn flush_for_capture(shared: &crate::ops::SharedState) {
    let pending: Vec<NodeId> = shared
        .borrow()
        .canvas_surfaces
        .iter()
        .filter_map(|(node, surface)| {
            matches!(
                surface.pixels,
                CanvasPixels::Native {
                    presentation: Some(_),
                    dirty: true,
                    ..
                } | CanvasPixels::Native {
                    presentation: Some(_),
                    resize_pending: true,
                    ..
                }
            )
            .then_some(*node)
        })
        .collect();
    for node in pending {
        let result = guarded(|| {
            synchronize_size(shared, node)?;
            let dirty = shared
                .borrow()
                .canvas_surfaces
                .get(&node)
                .is_some_and(|surface| {
                    matches!(surface.pixels, CanvasPixels::Native { dirty: true, .. })
                });
            if dirty {
                present_native_canvas(shared, node, WEBGL_TIMEOUT)?;
            }
            Ok(())
        });
        if result.is_err() {
            lose_context(shared, node);
        }
    }
}

fn webgl_state(state: &OpState, frame_id: u32) -> Result<crate::ops::SharedState> {
    if frame_id == 0 {
        return Ok(state.borrow::<crate::ops::SharedState>().clone());
    }
    state
        .try_borrow::<Rc<RefCell<crate::ops::RealmStates>>>()
        .and_then(|registry| registry.borrow().by_frame_id(frame_id))
        .context("graphics realm was retired")
}

fn check_page_budget(
    op_state: &OpState,
    shared: &crate::ops::SharedState,
    node: NodeId,
    creating: bool,
) -> Result<()> {
    let previous = {
        let state = shared.borrow();
        if creating {
            0
        } else {
            let surface = state
                .canvas_surfaces
                .get(&node)
                .context("native canvas unavailable")?;
            if !matches!(
                surface.pixels,
                CanvasPixels::Native {
                    resize_pending: true,
                    ..
                }
            ) {
                return Ok(());
            }
            surface.pixels.as_ref().len()
        }
    };
    let (width, height) = native_dimensions(shared, node)?;
    let requested = Batch {
        width,
        height,
        commands: vec![],
    }
    .pixel_bytes()?;
    let root = op_state.borrow::<crate::ops::SharedState>();
    let (mut count, mut bytes) = root.borrow().native_canvas_usage();
    if let Some(registry) = op_state.try_borrow::<Rc<RefCell<crate::ops::RealmStates>>>() {
        let usage = registry.borrow().native_canvas_usage_excluding(root);
        count += usage.0;
        bytes += usage.1;
    }
    ensure!(
        count + usize::from(creating) <= 4,
        "page graphics context limit exceeded"
    );
    ensure!(
        bytes
            .checked_sub(previous)
            .and_then(|bytes| bytes.checked_add(requested))
            .is_some_and(|bytes| bytes <= MAX_CANVAS_SURFACE_BYTES),
        "page canvas surface budget exceeded"
    );
    Ok(())
}

fn native_dimensions(shared: &crate::ops::SharedState, node: NodeId) -> Result<(u32, u32)> {
    let state = shared.borrow();
    let canvas = state
        .dom
        .as_ref()
        .and_then(|dom| dom.get_node(node))
        .context("canvas no longer belongs to this document")?;
    Ok((
        canvas_dimension(canvas.get_attribute("width"), 300).max(1),
        canvas_dimension(canvas.get_attribute("height"), 150).max(1),
    ))
}

fn lose_context(shared: &crate::ops::SharedState, node: NodeId) {
    let mut state = shared.borrow_mut();
    if let Some(surface) = state.canvas_surfaces.get_mut(&node) {
        if let CanvasPixels::Native { bytes, session, dirty, resize_pending, composited, gl_handles, .. } = &mut surface.pixels {
            gl_handles.clear();
            session.take();
            *bytes = Vec::new();
            *dirty = false;
            *resize_pending = false;
            composited.set(false);
        }
    }
    canvas_paint_damage(&mut state, node);
}

fn synchronize_size(shared: &crate::ops::SharedState, node: NodeId) -> Result<()> {
    let pending = {
        let state = shared.borrow();
        let surface = state
            .canvas_surfaces
            .get(&node)
            .context("native canvas is unavailable")?;
        let CanvasPixels::Native {
            session,
            resize_pending,
            ..
        } = &surface.pixels
        else {
            bail!("canvas belongs to a different context")
        };
        ensure!(session.is_some(), "native canvas context is lost");
        *resize_pending
    };
    if !pending {
        let mut state = shared.borrow_mut();
        let surface = state
            .canvas_surfaces
            .get_mut(&node)
            .context("native canvas unavailable")?;
        if let CanvasPixels::Native {
            session,
            presentation: Some((_, preserve, _)),
            composited,
            ..
        } = &mut surface.pixels
        {
            if !*preserve && composited.get() {
                session
                    .as_mut()
                    .context("native canvas context is lost")?
                    .execute(
                        &Batch {
                            width: surface.width,
                            height: surface.height,
                            commands: vec![Command::ResetDrawingBuffer],
                        },
                        WEBGL_TIMEOUT,
                    )?;
                composited.set(false);
            }
        }
        return Ok(());
    }
    let (width, height) = native_dimensions(shared, node)?;
    let bytes = Batch {
        width,
        height,
        commands: vec![],
    }
    .pixel_bytes()?;
    let mut state = shared.borrow_mut();
    let old_bytes = state.canvas_surfaces[&node].pixels.as_ref().len();
    let total: usize = state
        .canvas_surfaces
        .values()
        .map(|surface| surface.pixels.as_ref().len())
        .sum();
    ensure!(
        total - old_bytes + bytes <= MAX_CANVAS_SURFACE_BYTES,
        "canvas surface budget exceeded"
    );
    let surface = state
        .canvas_surfaces
        .get_mut(&node)
        .context("native canvas is unavailable")?;
    if let CanvasPixels::Native {
        session,
        bytes: pixels,
        resize_pending,
        presentation,
        composited,
        ..
    } = &mut surface.pixels
    {
        session
            .as_mut()
            .context("native canvas context is lost")?
            .resize(width, height, WEBGL_TIMEOUT)?;
        pixels.resize(bytes, 0);
        pixels.fill(0);
        if matches!(presentation, Some((_, _, false))) {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel[3] = 255;
            }
        }
        composited.set(false);
        *resize_pending = false;
        surface.width = width;
        surface.height = height;
    }
    canvas_paint_damage(&mut state, node);
    Ok(())
}

#[deno_core::op2]
#[serde]
fn op_native_webgl_create(
    state: &OpState,
    nid: u32,
    frame_id: u32,
    #[string] attributes: &str,
    restoring: bool,
) -> serde_json::Value {
    let result = guarded(|| {
        ensure!(
            std::env::var("OBSCURA_WEBGL_ENABLE").as_deref() == Ok("1"),
            "native WebGL is disabled"
        );
        ensure!(attributes.len() <= 4096, "context attributes exceed budget");
        let requested: serde_json::Value = serde_json::from_str(attributes)?;
        let flag = |name: &str, default| {
            requested
                .get(name)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(default)
        };
        let require_hardware = flag("failIfMajorPerformanceCaveat", false);
        if require_hardware {
            ensure!(
                matches!(std::env::var("OBSCURA_WEBGL_BACKEND").as_deref(), Ok("auto" | "radv")),
                "software graphics backend"
            );
        }
        let helper =
            std::env::var_os("OBSCURA_WEBGL_HELPER").context("graphics helper not configured")?;
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR")
            .context("graphics runtime not configured")?;
        let shared = webgl_state(state, frame_id)?;
        let node = NodeId::new(nid);
        let (width, height) = native_dimensions(&shared, node)?;
        check_page_budget(state, &shared, node, true)?;
        create_native_canvas(
            &shared,
            node,
            Path::new(&helper),
            Path::new(&runtime),
            width,
            height,
            WEBGL_TIMEOUT,
            Some(WebGlAttributes {
                alpha: flag("alpha", true),
                depth: flag("depth", true),
                stencil: flag("stencil", false),
            }),
            flag("webgl2", false),
            require_hardware,
            restoring,
        )?;
        let properties = execute_native_canvas(
            &shared,
            node,
            &Batch {
                width,
                height,
                commands: vec![
                    Command::GetParameter(0x0d56),
                    Command::GetParameter(0x0d57),
                    Command::GetParameter(0x80a9),
                    Command::GetParameter(0x0d55),
                ],
            },
            WEBGL_TIMEOUT,
        );
        let properties = match properties {
            Ok(properties) if properties.errors.is_empty() && properties.replies.len() == 4 => {
                properties
            }
            _ => {
                shared.borrow_mut().canvas_surfaces.remove(&node);
                bail!("graphics attributes unavailable")
            }
        };
        let integer = |index: usize| -> Result<u32> {
            let bytes = properties.replies[index]
                .get(8..12)
                .context("invalid native capability")?;
            Ok(u32::from_le_bytes(bytes.try_into()?))
        };
        let depth = integer(0)? > 0;
        let stencil = integer(1)? > 0;
        let antialias = integer(2)? > 1;
        let alpha = integer(3)? > 0;
        if alpha != flag("alpha", true)
            || (!flag("depth", true) && depth)
            || (!flag("stencil", false) && stencil)
        {
            shared.borrow_mut().canvas_surfaces.remove(&node);
            bail!("requested context attributes unavailable");
        }
        let premultiplied = flag("premultipliedAlpha", true);
        let preserve = flag("preserveDrawingBuffer", false);
        if let Some(surface) = shared.borrow_mut().canvas_surfaces.get_mut(&node) {
            if let CanvasPixels::Native { presentation, .. } = &mut surface.pixels {
                *presentation = Some((premultiplied, preserve, alpha));
            }
        }
        Ok(
            serde_json::json!({"ok":true,"width":width,"height":height,"caps":{},"attributes":{
                "alpha":alpha,"depth":depth,"stencil":stencil,"antialias":antialias,
                "premultipliedAlpha":premultiplied,"preserveDrawingBuffer":preserve,
                "powerPreference":"default","failIfMajorPerformanceCaveat":require_hardware,"desynchronized":false
            }}),
        )
    });
    match result {
        Ok(result) => result,
        Err(error) => serde_json::json!({"ok":false,"message":error.to_string()}),
    }
}

// No callbacks into JS or the helper during GC. A later allocation sweeps
// weak handles that V8 has already cleared. The helper still enforces both
// the live object cap and the byte budget, even when GC has not run.
fn release_collected_gl_objects(
    shared: &crate::ops::SharedState,
    node: NodeId,
    batch: &Batch,
) -> Result<usize> {
    let dead = {
        let state = shared.borrow();
        let CanvasPixels::Native { gl_handles, .. } = &state.canvas_surfaces[&node].pixels else {
            bail!("canvas belongs to a different context")
        };
        gl_handles.iter().filter_map(|(&id, handle)| handle.is_empty().then_some(id))
            .collect::<Vec<_>>()
    };
    // Protocol batches contain at most 64 commands. A transport failure
    // discards the whole session, including the weak handle table.
    for ids in dead.chunks(64) {
        let cleanup = Batch {
            width: batch.width,
            height: batch.height,
            commands: ids.iter().map(|object| match *object {
                TrackedGlObject::Texture(id) => Command::DeleteTexture(id),
                TrackedGlObject::Framebuffer(id) => Command::DeleteFramebuffer(id),
                TrackedGlObject::Sync(id) => Command::DeleteSync(id),
            }).collect(),
        };
        let result = execute_native_canvas(shared, node, &cleanup, WEBGL_TIMEOUT)?;
        ensure!(result.errors.is_empty(), "collected graphics object cleanup failed");
        let mut state = shared.borrow_mut();
        if let Some(CanvasBackingSurface { pixels: CanvasPixels::Native { gl_handles, .. }, .. }) =
            state.canvas_surfaces.get_mut(&node)
        {
            for id in ids {
                gl_handles.remove(id);
            }
        }
    }
    Ok(dead.len())
}

// Small JS wrappers can exhaust the helper's object table before V8 has
// reason to collect anything. Collect before issuing a create command because
// the helper retains any GL error until the next getError call.
fn reclaim_gl_slots(
    scope: &mut v8::PinScope<'_, '_>,
    shared: &crate::ops::SharedState,
    node: NodeId,
    batch: &Batch,
) -> Result<()> {
    {
        let state = shared.borrow();
        let CanvasPixels::Native { gl_handles, gl_last_pressure_gc, .. } = &state.canvas_surfaces[&node].pixels else {
            bail!("canvas belongs to a different context")
        };
        let full = match batch.commands.as_slice() {
            [Command::CreateTexture(_)] if gl_handles.len() >= MAX_TEXTURES =>
                gl_handles.keys().filter(|id| matches!(id, TrackedGlObject::Texture(_))).count() >= MAX_TEXTURES,
            [Command::CreateFramebuffer(_)] if gl_handles.len() >= MAX_FRAMEBUFFERS =>
                gl_handles.keys().filter(|id| matches!(id, TrackedGlObject::Framebuffer(_))).count() >= MAX_FRAMEBUFFERS,
            [Command::FenceSync(_)] if gl_handles.len() >= MAX_SYNCS =>
                gl_handles.keys().filter(|id| matches!(id, TrackedGlObject::Sync(_))).count() >= MAX_SYNCS,
            _ => false,
        };
        if !full || gl_last_pressure_gc.is_some_and(|last| last.elapsed() < Duration::from_millis(100)) {
            return Ok(());
        }
    }
    // Drop every page-state borrow before running V8's weak callbacks.
    let isolate: &mut v8::Isolate = scope.as_mut();
    isolate.low_memory_notification();
    let released = release_collected_gl_objects(shared, node, batch)?;
    let mut state = shared.borrow_mut();
    if let Some(CanvasBackingSurface { pixels: CanvasPixels::Native { gl_last_pressure_gc, .. }, .. }) =
        state.canvas_surfaces.get_mut(&node)
    {
        // Throttle retries under sustained pressure from mostly live objects.
        *gl_last_pressure_gc = (released < 32).then(std::time::Instant::now);
    }
    Ok(())
}

#[deno_core::op2]
#[buffer]
fn op_native_webgl_execute<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    nid: u32,
    frame_id: u32,
    #[buffer] payload: &[u8],
    wrapper: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, deno_error::JsErrorBox> {
    let shared = webgl_state(state, frame_id)
        .map_err(|error| deno_error::JsErrorBox::generic(error.to_string()))?;
    let node = NodeId::new(nid);
    let result = guarded(|| {
        check_page_budget(state, &shared, node, false)?;
        synchronize_size(&shared, node)?;
        let batch = Batch::decode(payload)?;
        let commands = batch.commands.as_slice();
        // Existing wrappers can allocate new storage without a create call.
        // Sub-image updates only replace pixels in already charged storage.
        if matches!(
            commands,
            [Command::CreateTexture(_)
                | Command::CreateFramebuffer(_)
                | Command::FenceSync(_)
                | Command::TextureAllocate2D { .. }
                | Command::TextureImage2D { .. }
                | Command::CubeAllocate { .. }
                | Command::CubeImage { .. }
                | Command::GenerateMipmap(_)]
        ) {
            release_collected_gl_objects(&shared, node, &batch)?;
        }
        if matches!(commands, [Command::CreateTexture(_) | Command::CreateFramebuffer(_) | Command::FenceSync(_)]) {
            reclaim_gl_slots(scope, &shared, node, &batch)?;
        }
        let result = execute_native_canvas(&shared, node, &batch, WEBGL_TIMEOUT)?;
        // JS retains bound framebuffers and their attachments. Once an
        // unbound framebuffer is collected, delete it to release any native
        // attachments, including textures already flagged for deletion.
        let change = match commands {
            [Command::CreateTexture(id)] => Some((TrackedGlObject::Texture(*id), true)),
            [Command::DeleteTexture(id)] => Some((TrackedGlObject::Texture(*id), false)),
            [Command::CreateFramebuffer(id)] => Some((TrackedGlObject::Framebuffer(*id), true)),
            [Command::DeleteFramebuffer(id)] => Some((TrackedGlObject::Framebuffer(*id), false)),
            [Command::FenceSync(id)] => Some((TrackedGlObject::Sync(*id), true)),
            [Command::DeleteSync(id)] => Some((TrackedGlObject::Sync(*id), false)),
            _ => None,
        };
        if let Some((key, create)) = change.filter(|_| result.errors.is_empty()) {
            let mut state = shared.borrow_mut();
            let surface = state.canvas_surfaces.get_mut(&node).context("native canvas unavailable")?;
            let CanvasPixels::Native { gl_handles, .. } = &mut surface.pixels else {
                bail!("canvas belongs to a different context")
            };
            if create {
                let object = v8::Local::<v8::Object>::try_from(wrapper)
                    .map_err(|_| anyhow::anyhow!("missing graphics wrapper"))?;
                gl_handles.insert(key, v8::Weak::new(scope, object));
            } else {
                gl_handles.remove(&key);
            }
        }
        let mut output = Vec::with_capacity(
            8 + result.errors.len() * 8 + result.replies.iter().map(|r| 4 + r.len()).sum::<usize>(),
        );
        output.extend((result.errors.len() as u32).to_le_bytes());
        for error in result.errors {
            output.extend((error.command_index as u32).to_le_bytes());
            output.extend(error.code.to_le_bytes());
        }
        output.extend((result.replies.len() as u32).to_le_bytes());
        for reply in result.replies {
            output.extend((reply.len() as u32).to_le_bytes());
            output.extend(reply);
        }
        Ok(output)
    });
    result.map_err(|error| {
        lose_context(&shared, node);
        deno_error::JsErrorBox::generic(error.to_string())
    })
}

#[deno_core::op2(fast)]
fn op_native_webgl_present(state: &OpState, nid: u32, frame_id: u32) -> bool {
    let Ok(shared) = webgl_state(state, frame_id) else {
        return false;
    };
    let node = NodeId::new(nid);
    let result = guarded(|| {
        check_page_budget(state, &shared, node, false)?;
        synchronize_size(&shared, node)?;
        let dirty = shared
            .borrow()
            .canvas_surfaces
            .get(&node)
            .is_some_and(|surface| {
                matches!(surface.pixels, CanvasPixels::Native { dirty: true, .. })
            });
        if dirty {
            present_native_canvas(&shared, node, WEBGL_TIMEOUT)?;
        }
        Ok(())
    });
    if result.is_err() {
        lose_context(&shared, node);
    }
    result.is_ok()
}

fn webgl_status(state: &OpState, nid: u32, frame_id: u32) -> bool {
    let Ok(shared) = webgl_state(state, frame_id) else {
        return false;
    };
    let node = NodeId::new(nid);
    let result = guarded(|| {
        check_page_budget(state, &shared, node, false)?;
        synchronize_size(&shared, node)
    });
    if result.is_err() {
        lose_context(&shared, node);
    }
    result.is_ok()
}

#[deno_core::op2(fast)]
fn op_native_webgl_status(state: &OpState, nid: u32, frame_id: u32) -> bool {
    webgl_status(state, nid, frame_id)
}

#[deno_core::op2(fast)]
fn op_native_webgl_resize(state: &OpState, nid: u32, frame_id: u32) -> bool {
    webgl_status(state, nid, frame_id)
}

#[deno_core::op2(fast)]
fn op_native_webgl_destroy(state: &OpState, nid: u32, frame_id: u32) {
    let Ok(shared) = webgl_state(state, frame_id) else {
        return;
    };
    let node = NodeId::new(nid);
    lose_context(&shared, node);
}

#[deno_core::op2(fast)]
fn op_native_webgl_mark_dirty(state: &OpState, nid: u32, frame_id: u32) -> bool {
    guarded(|| {
        let shared = webgl_state(state, frame_id)?;
        let mut state = shared.borrow_mut();
        let surface = state
            .canvas_surfaces
            .get_mut(&NodeId::new(nid))
            .context("native canvas unavailable")?;
        if let CanvasPixels::Native {
            dirty,
            session: Some(_),
            ..
        } = &mut surface.pixels
        {
            *dirty = true;
            Ok(())
        } else {
            bail!("native canvas is lost")
        }
    })
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use obscura_webgl::protocol::Command;

    const PAGE: &str = "<html style='margin:0'><body style='margin:0;background:#0000ff'><canvas id='native' width='2' height='2' style='display:block;width:20px;height:20px'></canvas></body></html>";

    fn runtime() -> ObscuraJsRuntime {
        let mut runtime = ObscuraJsRuntime::new();
        runtime.set_dom(obscura_dom::parse_html(PAGE));
        runtime.set_viewport(20., 20.);
        runtime.run_page_init();
        runtime
    }

    fn node(runtime: &ObscuraJsRuntime) -> NodeId {
        runtime
            .state
            .borrow()
            .dom
            .as_ref()
            .unwrap()
            .get_element_by_id("native")
            .unwrap()
    }

    fn capture(runtime: &ObscuraJsRuntime, x: u32, y: u32) -> [u8; 4] {
        let mut state = runtime.state.borrow_mut();
        ensure_resolved_scroll(&mut state).unwrap();
        let ObscuraState {
            dom,
            prepared_render,
            render_resources,
            resolved_scroll,
            canvas_surfaces,
            ..
        } = &mut *state;
        let (_, scroll) = resolved_scroll.as_ref().unwrap();
        let surfaces = RuntimeCanvasSurfaceSource(canvas_surfaces);
        let image =
            obscura_render::paint_prepared_with_scroll_and_surface_color_and_canvas_surfaces(
                dom.as_ref().unwrap(),
                prepared_render.as_mut().unwrap(),
                render_resources,
                scroll,
                [255; 4],
                &surfaces,
            )
            .unwrap();
        let pixel = image.pixel(x, y).unwrap();
        [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_HELPER and OBSCURA_WEBGL_RUNTIME_DIR"]
    fn native_canvas_is_document_owned_and_does_not_replace_canvas2d() {
        let helper = std::env::var_os("OBSCURA_WEBGL_HELPER").unwrap();
        let libraries = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let timeout = Duration::from_secs(10);
        let mut first = runtime();
        let canvas = node(&first);
        first
            .execute_script(
                "2d",
                "document.getElementById('native').getContext('2d').fillRect(0, 0, 2, 2)",
            )
            .unwrap();
        assert!(
            first
                .create_native_canvas(
                    canvas,
                    Path::new(&helper),
                    Path::new(&libraries),
                    2,
                    2,
                    timeout
                )
                .is_err()
        );
        assert_eq!(capture(&first, 5, 5), [0, 0, 0, 255]);
        first.set_dom(obscura_dom::parse_html(PAGE));
        let canvas = node(&first);
        first
            .create_native_canvas(
                canvas,
                Path::new(&helper),
                Path::new(&libraries),
                2,
                2,
                timeout,
            )
            .unwrap();
        first
            .execute_native_canvas(
                canvas,
                &Batch {
                    width: 2,
                    height: 2,
                    commands: vec![Command::Clear([1., 0., 0., 1.])],
                },
                timeout,
            )
            .unwrap();
        first.present_native_canvas(canvas, timeout).unwrap();
        let second = runtime();
        assert_eq!(node(&second), canvas);
        assert_eq!(capture(&second, 5, 5), [0, 0, 255, 255]);
        assert!(second.present_native_canvas(canvas, timeout).is_err());
        let frame = crate::frame::FrameRealm::new(&mut first, 77, 0, "about:blank", PAGE).unwrap();
        let child = first.realm_states().borrow().by_frame_id(77).unwrap();
        let child_canvas = child
            .borrow()
            .dom
            .as_ref()
            .unwrap()
            .get_element_by_id("native")
            .unwrap();
        let surface = first
            .state
            .borrow_mut()
            .canvas_surfaces
            .remove(&canvas)
            .unwrap();
        child
            .borrow_mut()
            .canvas_surfaces
            .insert(child_canvas, surface);
        drop(frame);
        assert!(
            child.borrow().canvas_surfaces.is_empty(),
            "retired frame retained its native session"
        );
        first
            .create_native_canvas(
                canvas,
                Path::new(&helper),
                Path::new(&libraries),
                2,
                2,
                timeout,
            )
            .unwrap();
        first.take_dom().unwrap();
        assert!(first.state.borrow().canvas_surfaces.is_empty());
        first.set_dom(obscura_dom::parse_html(PAGE));
        first
            .create_native_canvas(
                node(&first),
                Path::new(&helper),
                Path::new(&libraries),
                2,
                2,
                timeout,
            )
            .unwrap();
        let retained = first.state.clone();
        drop(first);
        assert!(retained.borrow().canvas_surfaces.is_empty());
        assert_eq!(capture(&second, 5, 5), [0, 0, 255, 255]);
    }
    #[test]
    fn batch_webgl_prototype_binding_preserves_native_method_and_accessor_shapes() {
        let mut rt = ObscuraJsRuntime::new();
        rt.set_dom(obscura_dom::parse_html("<!doctype html><html><body></body></html>"));
        rt.run_page_init();
        let res = rt
            .evaluate(
                r#"(() => {
                    const checks = [];
                    for (const [proto, name, arity] of [
                        [WebGLRenderingContext.prototype, 'getParameter', 1],
                        [WebGLRenderingContext.prototype, 'texImage2D', 6],
                        [WebGL2RenderingContext.prototype, 'texSubImage2D', 7],
                        [HTMLCanvasElement.prototype, 'getContext', 1],
                    ]) {
                        const d = Object.getOwnPropertyDescriptor(proto, name);
                        let ctorErr = null;
                        try { Reflect.construct(d.value, []); } catch (e) { ctorErr = e.name; }
                        checks.push([name, d.value.name, d.value.length, d.enumerable, ctorErr]);
                    }
                    const wd = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, 'width');
                    checks.push(['width', wd.get.name, wd.get.length, wd.set.name, wd.set.length, wd.enumerable]);
                    return checks;
                })()"#,
            )
            .unwrap();
        assert_eq!(
            res,
            serde_json::json!([
                ["getParameter", "getParameter", 1, true, "TypeError"],
                ["texImage2D", "texImage2D", 6, true, "TypeError"],
                ["texSubImage2D", "texSubImage2D", 7, true, "TypeError"],
                ["getContext", "getContext", 1, true, "TypeError"],
                ["width", "get width", 0, "set width", 1, true]
            ])
        );
    }
}
