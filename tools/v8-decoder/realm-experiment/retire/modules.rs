// Include at module scope in deno_core 0.412.0 modules/map.rs.
impl ModuleMap {
  pub(crate) fn retirement_idle(&self) -> bool {
    // The public pending-work tests omit code cache futures, TLA waiters
    // and synchronous evaluations. Internal snapshot modules may exist.
    !self.will_snapshot
      && !self.loading_internal_modules.get()
      && !self.evaluating_top_level.get()
      && !self.pending_mod_evaluation.get()
      && !self.preparing_dynamic_imports.is_pending()
      && !self.pending_dynamic_imports.is_pending()
      && !self.pending_dyn_mod_evaluations.is_pending()
      && !self.code_cache_ready_futs.is_pending()
      && self.dyn_module_evaluate_idle_counter.get() == 0
      && self.dynamic_import_map.try_borrow().is_ok_and(|m| m.is_empty())
      && self.pending_tla_waiters.try_borrow().is_ok_and(|m| m.is_empty())
      && self.import_sync_eval_stack.try_borrow().is_ok_and(|s| s.is_empty())
      && self.data.try_borrow().is_ok_and(|d| {
        d.main_module_id.is_none()
          && d.main_module_callbacks.is_empty()
          && d.lazy_script_loading.try_borrow().is_ok_and(|s| s.is_empty())
      })
  }
}
