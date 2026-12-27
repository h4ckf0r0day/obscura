// Include at module scope in deno_core 0.412.0 runtime/jsruntime.rs.
include!("guards.rs");

#[cold]
#[allow(clippy::print_stderr)]
fn retirement_rejected(reason: &str) -> bool {
  if std::env::var_os("OBSCURA_REALM_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")) {
    eprintln!("[realm] retirement veto: {reason}");
  }
  false
}

impl JsRuntime {
  /// Synchronous preflight on owner thread with main context still attached,
  /// isolate entered, and no scopes active. True is necessary but insufficient
  /// for reuse. The owner must separately prevent stale host callbacks, V8
  /// finalizers and microtasks from executing. Does not run JS or poll work.
  pub fn can_retire_main_realm(&mut self) -> bool {
    let inner = &mut self.inner;
    let runtime = &inner.state;
    let realm = &inner.main_realm.0;
    let state = &realm.context_state;
    let isolate: &mut v8::OwnedIsolate = &mut inner.v8_isolate;
    let Some(veto) = isolate.get_slot::<RetirementVeto>() else {
      return retirement_rejected("guards missing");
    };
    if let Some(reason) = veto.0.get() {
      return retirement_rejected(reason);
    }
    if inner.will_snapshot
      || runtime.has_inspector.get()
      || !runtime.inspector.try_borrow().is_ok_and(|i| i.is_none())
      || runtime.wait_for_inspector_disconnect_callback.is_some()
      || runtime.shared_array_buffer_store.is_some()
      || runtime.compiled_wasm_module_store.is_some()
      || runtime.custom_module_evaluation_cb.is_some()
      || runtime.validate_import_attributes_cb.is_some()
      || runtime.external_module_import_meta_cb.get().is_some()
      || runtime.next_vm_dynamic_import_callback_id.get() != 1
      || !runtime.vm_dynamic_import_callbacks.try_borrow().is_ok_and(|m| m.is_empty())
      || !runtime.eval_context_get_code_cache_cb.try_borrow().is_ok_and(|cb| cb.is_none())
      || !runtime.eval_context_code_cache_ready_cb.try_borrow().is_ok_and(|cb| cb.is_none())
    {
      return retirement_rejected("host hooks, inspector or cross-isolate store");
    }
    if runtime.tla_stall_retries.get() != 0 || !realm.module_map.retirement_idle() {
      return retirement_rejected("modules");
    }
    {
      let Ok(ops) = runtime.op_state.try_borrow() else {
        return retirement_rejected("op state borrowed");
      };
      if !ops.resource_table.is_empty()
        || !ops.unrefed_resources.is_empty()
        || ops.external_ops_tracker.has_pending_ops()
        || ops.op_stack_trace_callback.is_some()
      {
        return retirement_rejected("resources or external ops");
      }
      let Some(uv) = ops.try_borrow::<Box<uv_compat::UvLoop>>() else {
        return retirement_rejected("missing owned uv loop");
      };
      if !state.immediate_check_handle.try_borrow().is_ok_and(|h| {
        h.as_ref().is_some_and(|handle| {
          uv.retirement_idle(state.uv_loop_ptr.get(), state.uv_loop_inner.get(), handle)
        })
      }) || state.uv_timer_wake_deadline.get().is_some()
        || !state.event_loop_phases.try_borrow().is_ok_and(|p| {
          p.close_callbacks.is_empty() && p.v8_close_callbacks.is_empty()
        })
      {
        return retirement_rejected("uv handles or close callbacks");
      }
    }
    // Reject unrefed work too. EventLoopPendingState::is_pending() only
    // answers whether the ordinary event loop needs another turn.
    let exceptions = &state.exception_state;
    if exceptions.has_dispatched_exception()
      || !exceptions.pending_promise_rejections.try_borrow().is_ok_and(|q| q.is_empty())
      || !exceptions.pending_handled_promise_rejections.try_borrow().is_ok_and(|q| q.is_empty())
      || state.tick_info.iter().any(|&n| n != 0)
    {
      return retirement_rejected("exception, rejection or tick");
    }
    if state.immediate_info.iter().any(|&n| n != 0)
      || state.timer_info[0] != 0
      || state.user_timer.is_refed()
      || !state.active_timers.try_borrow().is_ok_and(|t| t.is_empty())
    {
      return retirement_rejected("timer or immediate");
    }
    if !state.unrefed_ops.try_borrow().is_ok_and(|o| o.is_empty())
      || state.pending_ops.len() != 0
      || state.external_ops_tracker.has_pending_ops()
      // ContextState and the two spawners installed in OpState.
      || Arc::strong_count(&state.task_spawner_factory) != 3
      || state.task_spawner_factory.has_pending_tasks()
    {
      return retirement_rejected("op, spawner or task");
    }
    if isolate.is_execution_terminating() || isolate.has_pending_background_tasks() {
      return retirement_rejected("termination or Wasm compile job");
    }
    {
      v8::scope!(let scope, isolate);
      let queue = realm.context().open(scope).get_microtask_queue();
      if queue.is_running_microtasks() || queue.get_microtasks_scope_depth() != 0 {
        return retirement_rejected("active microtasks");
      }
    }
    // Runtime and registered platform entry normally own one Arc each.
    // A Tokio delayed task holds a third Arc even while still sleeping.
    // Recheck under the platform registry lock when replacing the entry.
    let Ok(tasks) = runtime.foreground_tasks.try_lock() else {
      return retirement_rejected("foreground lock");
    };
    if !tasks.is_empty() {
      return retirement_rejected("pending foreground tasks");
    }
    if Arc::strong_count(&runtime.foreground_tasks) != 2 {
      return retirement_rejected("foreground queue owners or delayed tasks");
    }
    true
  }
}
