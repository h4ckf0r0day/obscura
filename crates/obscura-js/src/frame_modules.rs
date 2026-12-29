use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::task::Poll;

use deno_core::v8;
use deno_core::{ModuleSpecifier, OpState, op2};
use deno_error::JsErrorBox;

use crate::module_loader::{FetchedModule, fetch_module_for_frame};
use crate::ops::{ObscuraState, RealmStates, SharedState, document_base_url, is_url_blocked};
use crate::runtime::{ObscuraJsRuntime, exception_text};

/// Hard cap on compiled ES modules per child frame realm.
pub(crate) const MAX_FRAME_MODULES: usize = 256;

/// Hard cap on static/dynamic ES module import depth per child frame realm.
pub(crate) const MAX_FRAME_MODULE_DEPTH: usize = 32;

/// Wall-clock deadline (in milliseconds) shared across a child frame's
/// deferred/module script batch and across a dynamic `import()` graph load.
pub(crate) const FRAME_MODULE_BATCH_BUDGET_MS: u64 = 10_000;

/// Stored in `OpState` so dynamic-import trampoline callbacks can be built in
/// the isolate's main context rather than inside a child `FrameRealm` context.
/// Because `deno_core::register_vm_dynamic_import_callback` retains callbacks
/// for the isolate's lifetime, allocating the trampoline in the main context
/// guarantees zero retained references to dropped child `v8::Context`s.
pub(crate) struct MainRealmContext(pub(crate) v8::Global<v8::Context>);

/// Strictly per-frame ES module state owned by that frame's `ObscuraState`.
///
/// Never shared across distinct `frame_id`s or with the main frame's
/// `ModuleMap`, and dropped automatically when the owning `FrameRealm` drops.
#[derive(Default)]
pub(crate) struct FrameModuleState {
    modules: HashMap<String, v8::Global<v8::Module>>,
    instantiated: HashSet<String>,
    url_aliases: HashMap<String, String>,
    module_urls: Vec<(i32, v8::Global<v8::Module>, String)>,
    dynamic_import_callbacks: HashMap<String, u32>,
    dynamic_import_fn: Option<v8::Global<v8::Function>>,
    pending_sources: HashMap<String, String>,
    compiled_count: usize,
}

impl FrameModuleState {
    pub(crate) fn lookup_module_url<'s, 'm>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        module: v8::Local<'m, v8::Module>,
    ) -> Option<String> {
        let hash = module.get_identity_hash().get();
        for (entry_hash, handle, url) in &self.module_urls {
            if *entry_hash == hash && v8::Local::new(scope, handle) == module {
                return Some(url.clone());
            }
        }
        None
    }

    fn canonical_url<'a>(&'a self, requested: &'a str) -> &'a str {
        self.url_aliases.get(requested).map(String::as_str).unwrap_or(requested)
    }

    fn get_compiled(&self, url: &str) -> Option<v8::Global<v8::Module>> {
        self.modules.get(self.canonical_url(url)).cloned()
    }

    fn is_instantiated(&self, url: &str) -> bool {
        self.instantiated.contains(self.canonical_url(url))
    }

    fn mark_instantiated(&mut self, canonical_url: &str) {
        self.instantiated.insert(canonical_url.to_string());
    }

    fn register_module(
        &mut self,
        scope: &mut v8::PinScope<'_, '_>,
        canonical_url: String,
        requested_url: Option<&str>,
        module: v8::Local<'_, v8::Module>,
        cache_by_url: bool,
    ) {
        let hash = module.get_identity_hash().get();
        let global = v8::Global::new(scope, module);
        self.module_urls.push((hash, global.clone(), canonical_url.clone()));
        if cache_by_url {
            if let Some(req) = requested_url.filter(|r| *r != canonical_url) {
                self.url_aliases.insert(req.to_string(), canonical_url.clone());
            }
            self.modules.insert(canonical_url, global);
        }
        self.compiled_count = self.compiled_count.saturating_add(1);
    }

    fn remove_errored_module(&mut self, canonical_url: &str) {
        self.modules.remove(canonical_url);
        self.instantiated.remove(canonical_url);
    }
}

/// Isolate-wide fallback invoked by `deno_core` whenever `import.meta` is
/// evaluated inside a `v8::Module` not tracked by the main realm's `ModuleMap`.
///
/// Must never throw into V8.
pub(crate) fn external_module_import_meta_cb<'s, 'i, 'm, 'o>(
    scope: &mut v8::PinScope<'s, 'i>,
    module: v8::Local<'m, v8::Module>,
    meta: v8::Local<'o, v8::Object>,
) {
    let op_state = deno_core::JsRuntime::op_state_from(scope);
    let realms = {
        let Ok(borrowed) = op_state.try_borrow() else { return; };
        let Some(realms) = borrowed.try_borrow::<Rc<RefCell<RealmStates>>>() else { return; };
        realms.clone()
    };
    let found_url = realms
        .try_borrow()
        .ok()
        .and_then(|r| r.lookup_external_module_url(scope, module));
    let Some(canonical_url) = found_url else { return; };
    let (Some(key), Some(val)) = (v8::String::new(scope, "url"), v8::String::new(scope, &canonical_url)) else {
        return;
    };
    let _ = meta.create_data_property(scope, key.into(), val.into());
}

/// Returns a `v8::ScriptOrigin` host-defined options value that routes dynamic
/// `import(specifier)` from `frame_id` / `referrer_url` strictly into that
/// child frame's isolated module loader.
///
/// For any `frame_id != 0`, this NEVER returns `None`: on retired frames,
/// callback-cap exhaustion, or internal allocation errors, it returns
/// `VM_DYNAMIC_IMPORT_MISSING` so V8/deno_core fails closed instead of falling
/// through to the main realm's `ModuleMap`.
pub(crate) fn host_defined_options_for_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    frame_id: u32,
    referrer_url: &str,
) -> Option<v8::Local<'s, v8::Data>> {
    if frame_id == 0 {
        return None;
    }
    let fail_closed = |scope: &mut v8::PinScope<'s, '_>| {
        Some(deno_core::create_host_defined_options_with_kind(
            scope,
            deno_core::host_defined_options_kind::VM_DYNAMIC_IMPORT_MISSING,
        ))
    };
    let op_state = deno_core::JsRuntime::op_state_from(scope);
    let (frame_shared, main_ctx_global) = {
        let borrowed = op_state.borrow();
        let realms = borrowed.borrow::<Rc<RefCell<RealmStates>>>();
        let Some((_, frame_shared)) = realms.borrow().live_frame(frame_id) else {
            return fail_closed(scope);
        };
        let Some(main_ctx) = borrowed.try_borrow::<MainRealmContext>() else {
            return fail_closed(scope);
        };
        (frame_shared, main_ctx.0.clone())
    };

    let existing_key = frame_shared
        .borrow()
        .frame_modules
        .borrow()
        .dynamic_import_callbacks
        .get(referrer_url)
        .copied();
    let cb_key = if let Some(key) = existing_key {
        key
    } else {
        if frame_shared.borrow().frame_modules.borrow().dynamic_import_callbacks.len()
            >= MAX_FRAME_MODULES + 16
        {
            return fail_closed(scope);
        }
        // Build the trampoline in the main context so `deno_core`'s isolate-wide
        // callback table never retains a dropped child `FrameRealm`'s `v8::Context`.
        let key_opt = {
            let main_ctx = v8::Local::new(scope, &main_ctx_global);
            let main_scope = &mut v8::ContextScope::new(scope, main_ctx);
            let data = v8::Array::new(main_scope, 2);
            let frame_val = v8::Integer::new_from_unsigned(main_scope, frame_id);
            v8::String::new(main_scope, referrer_url).and_then(|ref_val| {
                data.set_index(main_scope, 0, frame_val.into());
                data.set_index(main_scope, 1, ref_val.into());
                v8::Function::builder(frame_dynamic_import_trampoline)
                    .data(data.into())
                    .build(main_scope)
                    .map(|cb| deno_core::register_vm_dynamic_import_callback(main_scope, cb))
            })
        };
        let Some(key) = key_opt else {
            return fail_closed(scope);
        };
        frame_shared
            .borrow()
            .frame_modules
            .borrow_mut()
            .dynamic_import_callbacks
            .insert(referrer_url.to_string(), key);
        key
    };

    Some(deno_core::create_host_defined_options_with_kind_and_key(
        scope,
        deno_core::host_defined_options_kind::VM_DYNAMIC_IMPORT_CALLBACK,
        cb_key,
    ))
}

fn make_rejected_type_error<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    message: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let resolver = v8::PromiseResolver::new(scope)?;
    if let Some(msg) = v8::String::new(scope, message) {
        let err = v8::Exception::type_error(scope, msg);
        let _ = resolver.reject(scope, err);
    }
    Some(resolver.get_promise(scope).into())
}

/// V8 callback invoked by `deno_core`'s `VM_DYNAMIC_IMPORT_CALLBACK` dispatch
/// whenever a child-frame ES module or classic script executes `import(...)`.
fn frame_dynamic_import_trampoline(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_>,
) {
    let Ok(data) = v8::Local::<v8::Array>::try_from(args.data()) else {
        if let Some(p) = make_rejected_type_error(scope, "Invalid frame dynamic import context") {
            rv.set(p);
        }
        return;
    };
    let Some(frame_id) = data.get_index(scope, 0).and_then(|v| v.uint32_value(scope)) else {
        if let Some(p) = make_rejected_type_error(scope, "Invalid frame dynamic import id") {
            rv.set(p);
        }
        return;
    };
    let referrer_url = data
        .get_index(scope, 1)
        .map(|v| v.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let specifier = args.get(0).to_rust_string_lossy(scope);

    let op_state = deno_core::JsRuntime::op_state_from(scope);
    let lookup = {
        let borrowed = op_state.borrow();
        let realms = borrowed.borrow::<Rc<RefCell<RealmStates>>>().borrow();
        realms.live_frame(frame_id).and_then(|(ctx, shared)| {
            shared
                .borrow()
                .frame_modules
                .borrow()
                .dynamic_import_fn
                .clone()
                .map(|func| (ctx, func))
        })
    };

    let Some((child_ctx_global, importer_global)) = lookup else {
        if let Some(p) = make_rejected_type_error(scope, "Frame was retired") {
            rv.set(p);
        }
        return;
    };

    let result_global = {
        let child_ctx = v8::Local::new(scope, &child_ctx_global);
        let child_scope = &mut v8::ContextScope::new(scope, child_ctx);
        v8::tc_scope!(let tc_scope, child_scope);
        let importer = v8::Local::new(tc_scope, &importer_global);
        let recv = v8::undefined(tc_scope).into();
        let val = match (
            v8::String::new(tc_scope, &referrer_url),
            v8::String::new(tc_scope, &specifier),
        ) {
            (Some(ref_str), Some(spec_str)) => {
                match importer.call(tc_scope, recv, &[ref_str.into(), spec_str.into()]) {
                    Some(promise_val) => Some(promise_val),
                    None => {
                        let msg = exception_text(tc_scope);
                        make_rejected_type_error(tc_scope, &msg)
                    }
                }
            }
            _ => make_rejected_type_error(tc_scope, "Dynamic import specifier too large"),
        };
        val.map(|v| v8::Global::new(tc_scope, v))
    };
    if let Some(global) = result_global {
        rv.set(v8::Local::new(scope, &global));
    }
}

/// V8 callback invoked synchronously by `v8::Module::instantiate_module` to
/// link static `import` / `export ... from` edges inside a child frame.
fn resolve_frame_module_callback<'s>(
    context: v8::Local<'s, v8::Context>,
    specifier: v8::Local<'s, v8::String>,
    _import_attributes: v8::Local<'s, v8::FixedArray>,
    referrer: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    // SAFETY: `context` is the active V8 context passed by V8 into the
    // `ResolveModuleCallback` trampoline.
    v8::callback_scope!(unsafe scope, context);

    let specifier_str = specifier.to_rust_string_lossy(scope);
    let op_state = deno_core::JsRuntime::op_state_from(scope);
    let frame_shared = {
        let borrowed = op_state.borrow();
        let realms = borrowed.borrow::<Rc<RefCell<RealmStates>>>().borrow();
        let ctx_global = v8::Global::new(scope, context);
        realms.state_for_context(&ctx_global)?
    };
    let referrer_url = frame_shared.borrow().frame_modules.borrow().lookup_module_url(scope, referrer)?;
    let resolved = resolve_specifier_for_frame(&frame_shared, &specifier_str, &referrer_url, true).ok()?;
    let target_global = frame_shared.borrow().frame_modules.borrow().get_compiled(resolved.as_str())?;
    Some(v8::Local::new(scope, &target_global))
}

fn frame_document_url(state: &ObscuraState) -> String {
    document_base_url(state)
        .filter(|url| !url.is_empty() && url != "about:blank" && url != "about:srcdoc")
        .unwrap_or_else(|| state.url.clone())
}

fn resolve_specifier_for_frame(
    frame_shared: &SharedState,
    specifier: &str,
    referrer_url: &str,
    use_import_map: bool,
) -> Result<ModuleSpecifier, String> {
    let base_str = if referrer_url.is_empty()
        || referrer_url.starts_with('<')
        || referrer_url == "about:blank"
        || referrer_url == "about:srcdoc"
    {
        frame_document_url(&frame_shared.borrow())
    } else {
        referrer_url.to_string()
    };
    let base = ModuleSpecifier::parse(&base_str)
        .map_err(|e| format!("Invalid frame module base URL {base_str}: {e}"))?;
    if !use_import_map {
        return base.join(specifier).map_err(|e| format!("Invalid frame module URL {specifier}: {e}"));
    }
    let import_map = frame_shared.borrow().import_map.clone();
    let mut import_map = import_map
        .try_borrow_mut()
        .map_err(|_| "Frame import map is already borrowed".to_string())?;
    import_map.resolve(specifier, &base)
}

fn is_frame_module_scheme_allowed(doc_scheme: Option<&str>, target_scheme: &str) -> bool {
    match target_scheme {
        "http" | "https" | "data" => true,
        "file" => matches!(doc_scheme, Some("file")),
        _ => false,
    }
}

fn validate_frame_module_target(
    frame_shared: &SharedState,
    target: &ModuleSpecifier,
) -> Result<(), String> {
    let (doc_url, blocked_urls) = {
        let state = frame_shared.borrow();
        (frame_document_url(&state), state.blocked_urls.clone())
    };
    let doc_scheme = ModuleSpecifier::parse(&doc_url).ok().map(|u| u.scheme().to_string());
    if !is_frame_module_scheme_allowed(doc_scheme.as_deref(), target.scheme()) {
        return Err(format!(
            "Blocked cross-scheme frame ES module load from '{}' to '{}'",
            doc_scheme.as_deref().unwrap_or("unknown"),
            target.scheme()
        ));
    }
    if is_url_blocked(&blocked_urls, target.as_str()) {
        return Err(format!("Blocked frame ES module URL {}", target.as_str()));
    }
    Ok(())
}

fn collect_missing_deps<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    frame_shared: &SharedState,
    canonical_url: &str,
    module: v8::Local<'_, v8::Module>,
) -> Result<Vec<(String, String)>, String> {
    let requests = module.get_module_requests();
    let mut missing = Vec::new();
    for idx in 0..requests.length() {
        let Some(req_data) = requests.get(scope, idx) else { continue; };
        let Ok(req) = v8::Local::<v8::ModuleRequest>::try_from(req_data) else { continue; };
        let spec = req.get_specifier().to_rust_string_lossy(scope);
        let resolved = resolve_specifier_for_frame(frame_shared, &spec, canonical_url, true)?;
        let already = frame_shared.borrow().frame_modules.borrow().get_compiled(resolved.as_str()).is_some();
        if !already {
            missing.push((canonical_url.to_string(), spec));
        }
    }
    Ok(missing)
}

type CompiledFrameModule = (v8::Global<v8::Module>, Vec<(String, String)>);

fn compile_module_in_child_scope<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    frame_id: u32,
    frame_shared: &SharedState,
    canonical_url: &str,
    requested_url: Option<&str>,
    source: &str,
    cache_by_url: bool,
) -> Result<CompiledFrameModule, String> {
    v8::tc_scope!(let tc_scope, scope);
    if cache_by_url {
        if let Some(existing) = frame_shared.borrow().frame_modules.borrow().get_compiled(canonical_url) {
            let local = v8::Local::new(tc_scope, &existing);
            let missing = if local.get_status() == v8::ModuleStatus::Uninstantiated {
                collect_missing_deps(tc_scope, frame_shared, canonical_url, local)?
            } else {
                Vec::new()
            };
            return Ok((existing, missing));
        }
    }
    if frame_shared.borrow().frame_modules.borrow().compiled_count >= MAX_FRAME_MODULES {
        return Err(format!("Frame module limit exceeded ({MAX_FRAME_MODULES})"));
    }

    let host_options = host_defined_options_for_frame(tc_scope, frame_id, canonical_url);
    let name = v8::String::new(tc_scope, canonical_url).ok_or("Module URL too large")?;
    let origin = v8::ScriptOrigin::new(
        tc_scope, name.into(), 0, 0, false, 0, None, false, false, true, host_options,
    );
    let code = v8::String::new(tc_scope, source).ok_or("Module source too large")?;
    let mut script_source = v8::script_compiler::Source::new(code, Some(&origin));
    let Some(module) = v8::script_compiler::compile_module(tc_scope, &mut script_source) else {
        return Err(exception_text(tc_scope));
    };

    let missing_deps = collect_missing_deps(tc_scope, frame_shared, canonical_url, module)?;
    let module_global = v8::Global::new(tc_scope, module);
    frame_shared.borrow().frame_modules.borrow_mut().register_module(
        tc_scope,
        canonical_url.to_string(),
        requested_url,
        module,
        cache_by_url,
    );
    Ok((module_global, missing_deps))
}

enum ModuleEvalStatus {
    Fulfilled,
    Pending(v8::Global<v8::Promise>),
    Rejected(String),
}

fn instantiate_and_evaluate_module<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    frame_shared: &SharedState,
    canonical_url: &str,
    module_global: &v8::Global<v8::Module>,
) -> Result<ModuleEvalStatus, String> {
    v8::tc_scope!(let tc_scope, scope);
    let module = v8::Local::new(tc_scope, module_global);
    if module.get_status() == v8::ModuleStatus::Errored {
        return Err(module.get_exception().to_rust_string_lossy(tc_scope));
    }
    if module.get_status() == v8::ModuleStatus::Uninstantiated {
        if module.instantiate_module(tc_scope, resolve_frame_module_callback).is_none() {
            frame_shared.borrow().frame_modules.borrow_mut().remove_errored_module(canonical_url);
            return Err(exception_text(tc_scope));
        }
        frame_shared.borrow().frame_modules.borrow_mut().mark_instantiated(canonical_url);
    }
    if module.get_status() == v8::ModuleStatus::Evaluated {
        return Ok(ModuleEvalStatus::Fulfilled);
    }
    let Some(result) = module.evaluate(tc_scope) else {
        return Err(exception_text(tc_scope));
    };
    if let Ok(promise) = v8::Local::<v8::Promise>::try_from(result) {
        match promise.state() {
            v8::PromiseState::Fulfilled => Ok(ModuleEvalStatus::Fulfilled),
            v8::PromiseState::Rejected => {
                promise.mark_as_handled();
                Ok(ModuleEvalStatus::Rejected(promise.result(tc_scope).to_rust_string_lossy(tc_scope)))
            }
            v8::PromiseState::Pending => Ok(ModuleEvalStatus::Pending(v8::Global::new(tc_scope, promise))),
        }
    } else {
        Ok(ModuleEvalStatus::Fulfilled)
    }
}

/// Executes an initial HTML `<script type="module">` (external or inline)
/// strictly inside the child frame's `v8::Context`, with recursive static
/// dependency fetching, SSRF/blocked-URL enforcement, `MAX_FRAME_MODULES` /
/// `MAX_FRAME_MODULE_DEPTH` bounds, and a shared `deadline`.
pub(crate) async fn run_frame_module_script_async(
    parent: &mut ObscuraJsRuntime,
    frame_id: u32,
    realm: &v8::Global<v8::Context>,
    frame_shared: &SharedState,
    root_url: Option<String>,
    inline_source: Option<String>,
    deadline: tokio::time::Instant,
) -> Result<(), String> {
    let doc_url = frame_document_url(&frame_shared.borrow());
    let network_state = parent.root_state_weak();

    let (root_canonical, root_requested, root_source, cache_root) =
        if let Some(src_url) = root_url {
            let target = resolve_specifier_for_frame(frame_shared, &src_url, &doc_url, false)?;
            validate_frame_module_target(frame_shared, &target)?;
            let existing_instantiated = {
                let st = frame_shared.borrow();
                let fm = st.frame_modules.borrow();
                if fm.is_instantiated(target.as_str()) {
                    fm.get_compiled(target.as_str())
                } else {
                    None
                }
            };
            if let Some(existing) = existing_instantiated {
                return evaluate_and_drive_module(parent, realm, frame_shared, target.as_str(), &existing, deadline).await;
            }
            let fetched = fetch_with_deadline(
                target.as_str(), &doc_url, &doc_url, frame_shared, Some(network_state.clone()), deadline,
            ).await?;
            (fetched.found.to_string(), Some(target.to_string()), fetched.code.to_string(), true)
        } else {
            (doc_url.clone(), None, inline_source.unwrap_or_default(), false)
        };

    let (root_module, initial_deps) = compile_in_realm(
        parent, frame_id, realm, frame_shared, &root_canonical, root_requested.as_deref(), &root_source, cache_root,
    )?;

    let mut queue: VecDeque<(String, String, usize)> = initial_deps
        .into_iter()
        .map(|(referrer, spec)| (referrer, spec, 1))
        .collect();
    let mut visited_urls: HashSet<String> = HashSet::new();
    if cache_root {
        visited_urls.insert(root_canonical.clone());
    }

    while let Some((referrer_url, specifier, depth)) = queue.pop_front() {
        if depth > MAX_FRAME_MODULE_DEPTH {
            return Err(format!("Frame module import depth exceeded ({MAX_FRAME_MODULE_DEPTH})"));
        }
        let target = resolve_specifier_for_frame(frame_shared, &specifier, &referrer_url, true)?;
        validate_frame_module_target(frame_shared, &target)?;
        let target_str = target.to_string();
        if visited_urls.contains(&target_str)
            || frame_shared.borrow().frame_modules.borrow().is_instantiated(&target_str)
        {
            continue;
        }
        if frame_shared.borrow().frame_modules.borrow().compiled_count >= MAX_FRAME_MODULES {
            return Err(format!("Frame module limit exceeded ({MAX_FRAME_MODULES})"));
        }
        visited_urls.insert(target_str.clone());

        let fetched = fetch_with_deadline(
            &target_str, &doc_url, &referrer_url, frame_shared, Some(network_state.clone()), deadline,
        ).await?;
        let found_str = fetched.found.to_string();
        visited_urls.insert(found_str.clone());

        let (_dep_mod, next_deps) = compile_in_realm(
            parent, frame_id, realm, frame_shared, &found_str, Some(&target_str), &fetched.code, true,
        )?;
        for (dep_ref, dep_spec) in next_deps {
            queue.push_back((dep_ref, dep_spec, depth + 1));
        }
    }

    evaluate_and_drive_module(parent, realm, frame_shared, &root_canonical, &root_module, deadline).await
}

async fn fetch_with_deadline(
    target_url: &str,
    document_url: &str,
    referrer_url: &str,
    frame_shared: &SharedState,
    network_state: Option<std::rc::Weak<RefCell<ObscuraState>>>,
    deadline: tokio::time::Instant,
) -> Result<FetchedModule, String> {
    let remaining = deadline
        .checked_duration_since(tokio::time::Instant::now())
        .ok_or_else(|| {
            format!("Frame module batch exceeded {FRAME_MODULE_BATCH_BUDGET_MS}ms deadline while fetching {target_url}")
        })?;
    tokio::time::timeout(
        remaining,
        fetch_module_for_frame(target_url, document_url, referrer_url, frame_shared, network_state),
    )
    .await
    .map_err(|_| format!("Frame module fetch timed out after {FRAME_MODULE_BATCH_BUDGET_MS}ms: {target_url}"))?
}

#[allow(clippy::too_many_arguments)]
fn compile_in_realm(
    parent: &mut ObscuraJsRuntime,
    frame_id: u32,
    realm: &v8::Global<v8::Context>,
    frame_shared: &SharedState,
    canonical_url: &str,
    requested_url: Option<&str>,
    source: &str,
    cache_by_url: bool,
) -> Result<CompiledFrameModule, String> {
    let mut entered = parent.enter_runtime();
    let isolate = entered.v8_isolate();
    v8::scope!(let scope, isolate);
    let context = v8::Local::new(scope, realm);
    let scope = &mut v8::ContextScope::new(scope, context);
    compile_module_in_child_scope(scope, frame_id, frame_shared, canonical_url, requested_url, source, cache_by_url)
}

async fn evaluate_and_drive_module(
    parent: &mut ObscuraJsRuntime,
    realm: &v8::Global<v8::Context>,
    frame_shared: &SharedState,
    canonical_url: &str,
    module_global: &v8::Global<v8::Module>,
    deadline: tokio::time::Instant,
) -> Result<(), String> {
    let eval_status = {
        let mut entered = parent.enter_runtime();
        let isolate = entered.v8_isolate();
        v8::scope!(let scope, isolate);
        let context = v8::Local::new(scope, realm);
        let scope = &mut v8::ContextScope::new(scope, context);
        instantiate_and_evaluate_module(scope, frame_shared, canonical_url, module_global)?
    };
    let pending_promise = match eval_status {
        ModuleEvalStatus::Fulfilled => return Ok(()),
        ModuleEvalStatus::Rejected(err) => return Err(err),
        ModuleEvalStatus::Pending(promise) => promise,
    };

    let remaining = deadline
        .checked_duration_since(tokio::time::Instant::now())
        .ok_or_else(|| format!("Frame module {canonical_url} exceeded {FRAME_MODULE_BATCH_BUDGET_MS}ms evaluation deadline"))?;

    tokio::time::timeout(
        remaining,
        std::future::poll_fn(|cx| {
            let mut entered = parent.enter_runtime();
            let loop_poll = entered.poll_event_loop(cx, deno_core::PollEventLoopOptions::default());
            let isolate = entered.v8_isolate();
            v8::scope!(let scope, isolate);
            let context = v8::Local::new(scope, realm);
            let scope = &mut v8::ContextScope::new(scope, context);
            let promise = v8::Local::new(scope, &pending_promise);
            match promise.state() {
                v8::PromiseState::Fulfilled => Poll::Ready(Ok(())),
                v8::PromiseState::Rejected => {
                    promise.mark_as_handled();
                    Poll::Ready(Err(promise.result(scope).to_rust_string_lossy(scope)))
                }
                v8::PromiseState::Pending => match loop_poll {
                    Poll::Ready(Ok(())) => Poll::Ready(Err(format!(
                        "Frame module {canonical_url} top-level await did not settle"
                    ))),
                    Poll::Ready(Err(err)) => Poll::Ready(Err(err.to_string())),
                    Poll::Pending => Poll::Pending,
                },
            }
        }),
    )
    .await
    .map_err(|_| format!("Frame module {canonical_url} evaluation timed out after {FRAME_MODULE_BATCH_BUDGET_MS}ms"))?
}

/// Registers the child realm's private `_frameDynamicImport` closure so the
/// isolate-level `VM_DYNAMIC_IMPORT_CALLBACK` trampoline can dispatch into the
/// child realm without exposing any global property.
#[op2(fast)]
pub(crate) fn op_frame_register_dynamic_importer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &OpState,
    frame_id: u32,
    importer: v8::Local<'s, v8::Function>,
) {
    if frame_id == 0 {
        return;
    }
    let Some(frame_shared) = state
        .borrow::<Rc<RefCell<RealmStates>>>()
        .borrow()
        .by_frame_id(frame_id)
    else {
        return;
    };
    frame_shared.borrow().frame_modules.borrow_mut().dynamic_import_fn =
        Some(v8::Global::new(scope, importer));
}

/// Fetches a single module for a child frame's dynamic `import()` or
/// dynamically inserted `<script type="module">`, enforcing frame liveness,
/// import-map resolution, SSRF scheme policy, blocked URLs, and `MAX_FRAME_MODULES`.
#[op2]
#[string]
pub(crate) async fn op_frame_fetch_module(
    state: Rc<RefCell<OpState>>,
    frame_id: u32,
    #[string] referrer_url: String,
    #[string] specifier: String,
    use_import_map: bool,
) -> Result<String, JsErrorBox> {
    let (realms, frame_shared, network_state) = {
        let op_state = state.borrow();
        let realms = op_state.borrow::<Rc<RefCell<RealmStates>>>().clone();
        let Some((_, frame_shared)) = realms.borrow().live_frame(frame_id) else {
            return Err(JsErrorBox::type_error("Frame was retired"));
        };
        let root_state = op_state.borrow::<SharedState>().clone();
        (realms, frame_shared, Rc::downgrade(&root_state))
    };

    let target = resolve_specifier_for_frame(&frame_shared, &specifier, &referrer_url, use_import_map)
        .map_err(JsErrorBox::type_error)?;
    validate_frame_module_target(&frame_shared, &target).map_err(JsErrorBox::type_error)?;

    let target_str = target.to_string();
    {
        let st = frame_shared.borrow();
        let fm = st.frame_modules.borrow();
        if fm.is_instantiated(&target_str) {
            return Ok(serde_json::json!({
                "canonicalUrl": fm.canonical_url(&target_str),
                "cached": true,
            })
            .to_string());
        }
        if fm.get_compiled(&target_str).is_some() {
            return Ok(serde_json::json!({
                "canonicalUrl": fm.canonical_url(&target_str),
                "cached": false,
            })
            .to_string());
        }
        if fm.compiled_count >= MAX_FRAME_MODULES {
            return Err(JsErrorBox::type_error(format!(
                "Frame module limit exceeded ({MAX_FRAME_MODULES})"
            )));
        }
    }

    let doc_url = frame_document_url(&frame_shared.borrow());
    let effective_referrer = if referrer_url.is_empty()
        || referrer_url == "about:blank"
        || referrer_url == "about:srcdoc"
    {
        doc_url.clone()
    } else {
        referrer_url
    };
    let fetch_fut = fetch_module_for_frame(
        &target_str,
        &doc_url,
        &effective_referrer,
        &frame_shared,
        Some(network_state),
    );
    let fetched = if tokio::runtime::Handle::try_current().is_ok() {
        tokio::time::timeout(
            std::time::Duration::from_millis(FRAME_MODULE_BATCH_BUDGET_MS),
            fetch_fut,
        )
        .await
        .map_err(|_| {
            JsErrorBox::type_error(format!(
                "Frame module fetch timed out after {FRAME_MODULE_BATCH_BUDGET_MS}ms: {target_str}"
            ))
        })?
        .map_err(JsErrorBox::type_error)?
    } else if target.scheme() == "data" {
        fetch_fut.await.map_err(JsErrorBox::type_error)?
    } else {
        return Err(JsErrorBox::type_error(
            "Async runtime unavailable for frame module fetch",
        ));
    };

    if realms.borrow().live_frame(frame_id).is_none() {
        return Err(JsErrorBox::type_error("Frame was retired"));
    }

    let canonical = fetched.found.to_string();
    {
        let st = frame_shared.borrow();
        let mut fm = st.frame_modules.borrow_mut();
        if canonical != target_str {
            fm.url_aliases.insert(target_str, canonical.clone());
        }
        if fm.is_instantiated(&canonical) {
            return Ok(serde_json::json!({ "canonicalUrl": canonical, "cached": true }).to_string());
        }
        fm.pending_sources.insert(canonical.clone(), fetched.code.to_string());
    }

    Ok(serde_json::json!({ "canonicalUrl": canonical, "cached": false }).to_string())
}

/// Compiles a previously fetched module strictly inside the child frame's
/// `v8::Context`, returning a JSON array of missing `[referrerUrl, specifier]`
/// static dependency pairs.
#[op2(reentrant)]
#[string]
pub(crate) fn op_frame_compile_module<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    frame_id: u32,
    #[string] canonical_url: String,
    depth: u32,
) -> Result<String, JsErrorBox> {
    if (depth as usize) > MAX_FRAME_MODULE_DEPTH {
        return Err(JsErrorBox::type_error(format!(
            "Frame module import depth exceeded ({MAX_FRAME_MODULE_DEPTH})"
        )));
    }
    let (child_ctx_global, frame_shared) = {
        let op_state = state.borrow();
        let realms = op_state.borrow::<Rc<RefCell<RealmStates>>>().borrow();
        let Some(pair) = realms.live_frame(frame_id) else {
            return Err(JsErrorBox::type_error("Frame was retired"));
        };
        pair
    };

    let already_compiled = frame_shared.borrow().frame_modules.borrow().get_compiled(&canonical_url).is_some();
    let source = if already_compiled {
        String::new()
    } else {
        let Some(src) = frame_shared.borrow().frame_modules.borrow_mut().pending_sources.remove(&canonical_url) else {
            return Err(JsErrorBox::type_error(format!("Missing staged source for frame module {canonical_url}")));
        };
        src
    };

    let child_ctx = v8::Local::new(scope, &child_ctx_global);
    let child_scope = &mut v8::ContextScope::new(scope, child_ctx);
    let (_module, missing) = compile_module_in_child_scope(
        child_scope, frame_id, &frame_shared, &canonical_url, None, &source, true,
    )
    .map_err(JsErrorBox::type_error)?;
    serde_json::to_string(&missing).map_err(|e| JsErrorBox::type_error(e.to_string()))
}

/// Instantiates and evaluates a compiled child-frame module strictly inside
/// the child frame's `v8::Context`, returning `[evalPromiseOrNull, namespace]`.
#[op2(reentrant)]
pub(crate) fn op_frame_eval_module<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    frame_id: u32,
    #[string] canonical_url: String,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let (child_ctx_global, frame_shared) = {
        let op_state = state.borrow();
        let realms = op_state.borrow::<Rc<RefCell<RealmStates>>>().borrow();
        let Some(pair) = realms.live_frame(frame_id) else {
            return Err(JsErrorBox::type_error("Frame was retired"));
        };
        pair
    };
    let Some(module_global) = frame_shared.borrow().frame_modules.borrow().get_compiled(&canonical_url) else {
        return Err(JsErrorBox::type_error(format!("Frame module not compiled: {canonical_url}")));
    };

    let tuple_global = {
        let child_ctx = v8::Local::new(scope, &child_ctx_global);
        let child_scope = &mut v8::ContextScope::new(scope, child_ctx);
        v8::tc_scope!(let tc_scope, child_scope);

        let module = v8::Local::new(tc_scope, &module_global);
        if module.get_status() == v8::ModuleStatus::Errored {
            return Err(JsErrorBox::type_error(module.get_exception().to_rust_string_lossy(tc_scope)));
        }
        if module.get_status() == v8::ModuleStatus::Uninstantiated {
            if module.instantiate_module(tc_scope, resolve_frame_module_callback).is_none() {
                frame_shared.borrow().frame_modules.borrow_mut().remove_errored_module(&canonical_url);
                return Err(JsErrorBox::type_error(exception_text(tc_scope)));
            }
            frame_shared.borrow().frame_modules.borrow_mut().mark_instantiated(&canonical_url);
        }

        let eval_promise_val: v8::Local<'_, v8::Value> =
            if module.get_status() == v8::ModuleStatus::Evaluated {
                v8::null(tc_scope).into()
            } else {
                let Some(val) = module.evaluate(tc_scope) else {
                    return Err(JsErrorBox::type_error(exception_text(tc_scope)));
                };
                val
            };
        let namespace = module.get_module_namespace();
        let tuple = v8::Array::new(tc_scope, 2);
        tuple.set_index(tc_scope, 0, eval_promise_val);
        tuple.set_index(tc_scope, 1, namespace);
        v8::Global::new(tc_scope, v8::Local::<v8::Value>::from(tuple))
    };
    Ok(v8::Local::new(scope, &tuple_global))
}
