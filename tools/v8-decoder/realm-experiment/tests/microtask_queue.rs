use deno_core::v8;

#[test]
fn drop_explicit_queues_before_isolate_disposal() {
    let platform = v8::new_default_platform(0, false).make_shared();
    v8::V8::initialize_platform(platform);
    v8::V8::initialize();
    let isolate = &mut v8::Isolate::new(Default::default());

    // Keep several queues linked while others are removed. Run under
    // Memcheck to distinguish a destructor call from freeing the allocation.
    let mut queues = Vec::new();
    for _ in 0..64 {
        let queue = v8::MicrotaskQueue::new(isolate, v8::MicrotasksPolicy::Explicit);
        queue.perform_checkpoint(isolate);
        assert!(!queue.is_running_microtasks());
        queues.push(queue);
    }
    while !queues.is_empty() {
        drop(queues.swap_remove(queues.len() / 2));
    }
}
