// Scoped to this embedder. Install ONCE after fresh isolate creation and
// before context creation, only with the default Wasm and counter policies.
struct RetirementVeto(Cell<Option<&'static str>>);

fn install_retirement_guards(isolate: &mut v8::Isolate) {
  if isolate.get_slot::<RetirementVeto>().is_some() {
    return;
  }
  isolate.set_slot(RetirementVeto(Cell::new(None)));
  isolate.set_allow_wasm_code_generation_callback(record_wasm_use);
  // SAFETY: the pinned rusty_v8 binding.cc:306 forwards a C++ Isolate*
  // verbatim. Use its raw C ABI here. A Rust &mut v8::Isolate would instead
  // point to a wrapper containing that pointer and cannot be dereferenced.
  unsafe {
    install_feature_counter(isolate.as_raw_isolate_ptr(), record_feature_use);
  }
}

unsafe extern "C" {
  #[link_name = "v8__Isolate__SetUseCounterCallback"]
  fn install_feature_counter(
    isolate: v8::UnsafeRawIsolatePtr,
    cb: unsafe extern "C" fn(v8::UnsafeRawIsolatePtr, v8::UseCounterFeature),
  );
}

unsafe extern "C" fn record_feature_use(
  isolate: v8::UnsafeRawIsolatePtr,
  feature: v8::UseCounterFeature,
) {
  use v8::UseCounterFeature as Feature;
  let reason = match feature {
    Feature::kAtomicsWaitAsync => "Atomics.waitAsync",
    Feature::kSharedArrayBufferConstructed => "SharedArrayBuffer",
    Feature::kWasmModuleCompilation | Feature::kWasmJavaScriptPromiseIntegration => "Wasm",
    _ => return,
  };
  // SAFETY: V8 supplies the live, currently entered isolate for the duration
  // of the feature counter callback. No handle or reference escapes.
  let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr(&isolate) };
  if let Some(veto) = isolate.get_slot::<RetirementVeto>() {
    veto.0.set(Some(reason));
  }
}

unsafe extern "C" fn record_wasm_use(
  context: v8::Local<v8::Context>,
  _source: v8::Local<v8::String>,
) -> bool {
  // SAFETY: callback entered from V8 with the requesting context alive.
  v8::callback_scope!(unsafe scope, context);
  if let Some(veto) = scope.get_slot::<RetirementVeto>() {
    veto.0.set(Some("Wasm code generation"));
  }
  // src/wasm/wasm-module.cc::IsWasmCodegenAllowed returns true with
  // no callback installed. Never replace a custom Wasm policy with this.
  true
}
