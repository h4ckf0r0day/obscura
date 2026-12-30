// Include at module scope in deno_core 0.412.0 uv_compat.rs.
impl uv_loop_t {
  pub(crate) fn retirement_idle(
    &self,
    registered: Option<*mut uv_loop_t>,
    inner: Option<*const UvLoopInner>,
    immediate: &ImmediateCheckHandle,
  ) -> bool {
    if registered != Some(std::ptr::from_ref(self).cast_mut())
      || inner != Some(self.internal.cast::<UvLoopInner>().cast_const())
      || self.internal.is_null()
      || self.data.is_null()
      || self.stop_flag.get()
    {
      return false;
    }
    // SAFETY: borrow of the owning Box in OpState prevents loop destruction
    // here. uv_loop_init installed this private pointer, uv_loop_close nulls
    // it, and callers must hold this runtime quiescent on its owner thread.
    let uv = unsafe { &*self.internal.cast::<UvLoopInner>() };
    // uv_check_start always registers one unrefed setImmediate check. Its
    // paired idle handle starts stopped. Inspect membership without touching
    // any externally owned handle pointers.
    uv.check_handles.try_borrow().is_ok_and(|v| v.as_slice() == [immediate.check_handle])
      && uv.timers.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.timer_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.idle_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.prepare_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.tcp_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.pipe_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.tty_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && uv.closing_handles.try_borrow().is_ok_and(|v| v.is_empty())
      && std::sync::Arc::strong_count(&uv.shared) == 1
      && uv.shared.ready_tcp.try_lock().is_ok_and(|v| v.is_empty())
      && uv.shared.ready_pipe.try_lock().is_ok_and(|v| v.is_empty())
      && uv.shared.ready_tty.try_lock().is_ok_and(|v| v.is_empty())
  }
}
