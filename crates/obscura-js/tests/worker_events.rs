use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();
    rt
}

#[tokio::test(flavor = "current_thread")]
async fn worker_options_are_converted_once_and_name_is_local() {
    let mut rt = runtime();
    rt.execute_script("worker-options", r#"
        globalThis.trace = [];
        globalThis.name = 'page';
        const source = "self.name = 'changed'; postMessage([name, self.name, globalThis.name]);";
        const url = URL.createObjectURL(new Blob([source]));
        for (const invalid of [1, {credentials:'invalid'}, {type:'invalid'}, {name:Symbol()}]) {
            try { new Worker(url, invalid); } catch (error) { trace.push(error.name); }
        }
        const options = {
            get credentials() { trace.push('credentials'); return 'same-origin'; },
            get name() { trace.push('name'); return {toString() { trace.push('convert'); return 'nested'; }}; },
            get type() { trace.push('type'); return 'classic'; }
        };
        const named = new Worker(url, options);
        const unnamed = new Worker(url);
        named.onmessage = e => globalThis.namedResult = e.data;
        unnamed.onmessage = e => globalThis.unnamedResult = e.data;
    "#).unwrap();
    rt.run_event_loop_bounded(500).await.unwrap();
    assert_eq!(
        rt.evaluate("[trace, namedResult, unnamedResult, globalThis.name]").unwrap(),
        json!([
            ["TypeError", "TypeError", "TypeError", "TypeError", "credentials", "name", "convert", "type"],
            ["nested", "nested", "nested"], ["", "", ""], "page"
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_fetch_failures_never_evaluate_the_body() {
    let mut rt = runtime();
    rt.execute_script(
        "worker-fetch-errors",
        r#"
        globalThis.trace = [];
        const original = fetch;
        globalThis.fetch = async url => {
            if (url.endsWith('offline')) throw new TypeError('offline');
            return {ok:false, status:404, text:async () => { trace.push('read body'); return ''; }};
        };
        for (const path of ['missing','offline','cancel']) {
            const worker = new Worker('https://example.org/' + path);
            worker.onerror = e => {
                trace.push([path, e.constructor.name, e.type, e.cancelable,
                    e.target === worker, e.currentTarget === worker]);
                e.preventDefault();
            };
            worker.addEventListener('error', e => trace.push([path, e.defaultPrevented]));
            worker.postMessage(1);
            if (path === 'cancel') worker.terminate();
        }
        globalThis.fetch = original;
    "#,
    )
    .unwrap();
    rt.run_event_loop_bounded(100).await.unwrap();
    assert_eq!(
        rt.evaluate("trace").unwrap(),
        json!([
            ["missing", "Event", "error", true, true, true],
            ["missing", true],
            ["offline", "Event", "error", true, true, true],
            ["offline", true]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn opaque_origin_worker_defers_storage_error_until_access() {
    let mut rt = runtime();
    rt.execute_script("worker-storage", r#"
        globalThis.trace = [];
        const source = `postMessage('ready');
            try { self.indexedDB; } catch (error) { postMessage(error.name); }`;
        const worker = new Worker(URL.createObjectURL(new Blob([source])));
        worker.onmessage = e => trace.push(e.data);
    "#).unwrap();
    rt.run_event_loop_bounded(500).await.unwrap();
    assert_eq!(rt.evaluate("trace").unwrap(), json!(["ready", "SecurityError"]));
}

#[tokio::test(flavor = "current_thread")]
async fn worker_message_events_and_listener_order_survive_handler_errors() {
    let mut rt = runtime();
    rt.execute_script("worker-listeners", r#"
        globalThis.trace = [];
        const source = `onmessage = e => {
            if (e.data === 0) throw new Error('handler failure');
            postMessage([e.data, e instanceof MessageEvent, e.target === self]);
        }`;
        const url = URL.createObjectURL(new Blob([source], {type:'text/javascript'}));
        const worker = new Worker(url);
        worker.addEventListener('message', e => trace.push('first'), {once:true});
        worker.onmessage = () => trace.push('replaced');
        worker.addEventListener('message', () => trace.push('last'));
        worker.onmessage = e => trace.push([e instanceof MessageEvent, e.target === worker, ...e.data]);
        worker.onerror = e => { trace.push([e instanceof ErrorEvent, e.message]); e.preventDefault(); };
        worker.addEventListener('error', {handleEvent(e) {trace.push(e.defaultPrevented);}});
        for (const value of [1,0,2]) worker.postMessage(value);
    "#).unwrap();
    rt.run_event_loop_bounded(100).await.unwrap();
    assert_eq!(
        rt.evaluate("trace").unwrap(),
        json!([
            "first",
            [true, true, 1, true, true],
            "last",
            [true, "handler failure"],
            true,
            [true, true, 2, true, true],
            "last"
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_errors_stay_local_until_propagated() {
    let mut rt = runtime();
    rt.execute_script(
        "worker-errors",
        r#"
        globalThis.trace = [];
        const previous = globalThis.onerror;
        const source = `onerror = function (message, url, line, column, error) {
            postMessage(['inner', this === self, url === location.href, error]);
            return error === 0;
        };
        addEventListener('error', e => {
            postMessage(['observed', e.target === self, e.error, e.defaultPrevented]);
        });
        onmessage = e => { throw e.data; };
        throw 'initial';`;
        const url = URL.createObjectURL(new Blob([source], {type:'text/javascript'}));
        const worker = new Worker(url);
        worker.onmessage = e => trace.push(e.data);
        worker.onerror = e => {
            trace.push(['outer', e.filename === url, e.error, globalThis.onerror === previous]);
            e.preventDefault();
        };
        worker.postMessage(0);
    "#,
    )
    .unwrap();
    rt.run_event_loop_bounded(100).await.unwrap();
    assert_eq!(
        rt.evaluate("trace").unwrap(),
        json!([
            ["inner", true, true, "initial"],
            ["observed", true, "initial", false],
            ["outer", true, null, true],
            ["inner", true, true, 0],
            ["observed", true, 0, true]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_parse_failures_are_distinct_from_runtime_syntax_errors() {
    let mut rt = runtime();
    rt.execute_script("worker-error-phases", r#"
        globalThis.outcomes = [];
        [
            'postMessage("should not execute"); 1 + ;',
            'import value from "./unreachable.js";',
            'return 1;',
            'eval("1 + ;")',
            'JSON.parse("!")',
            'throw new SyntaxError("worker code ran");'
        ].forEach((source, i) => {
            const url = URL.createObjectURL(new Blob([source], {type:"text/javascript"}));
            const worker = new Worker(url);
            worker.onmessage = () => outcomes.push("unexpected message");
            worker.onerror = event => {
                event.preventDefault();
                outcomes[i] = [event.constructor === Event, event instanceof ErrorEvent,
                    event.target === worker, event.cancelable, event.bubbles];
            };
            worker.postMessage(null);
        });
    "#).unwrap();
    rt.run_event_loop_bounded(1000).await.unwrap();
    let parse = json!([true, false, true, true, false]);
    let runtime = json!([false, true, true, true, false]);
    assert_eq!(rt.evaluate("outcomes").unwrap(), json!([parse, parse, parse, runtime, runtime, runtime]));
}

#[tokio::test(flavor = "current_thread")]
async fn worker_reports_source_locations_for_initial_and_handler_throws() {
    let mut rt = runtime();
    rt.execute_script("worker-error-locations", r#"
        globalThis.trace = [];
        const source = [
            'onerror = (message, file, line, column) => {',
            '  postMessage([file === location.href, line, column]);',
            '};',
            'onmessage = () => {',
            '    throw 0;',
            '};',
            'throw {message:"initial", stack:"bogus:77:88", lineNumber:77};'
        ].join("\n");
        const url = URL.createObjectURL(new Blob([source], {type:"text/javascript"}));
        const worker = new Worker(url);
        worker.onmessage = e => trace.push(e.data);
        worker.onerror = e => {
            e.preventDefault();
            trace.push([e.filename === url, e.lineno, e.colno, e.error]);
        };
        worker.postMessage(null);
    "#).unwrap();
    rt.run_event_loop_bounded(1000).await.unwrap();
    assert_eq!(
        rt.evaluate("trace").unwrap(),
        json!([[true, 7, 1], [true, 7, 1, null], [true, 5, 5], [true, 5, 5, null]])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_scope_dispatch_continues_after_listener_exception() {
    let mut rt = runtime();
    rt.execute_script("worker-scope-dispatch", r#"
        globalThis.trace = [];
        const source = `
            const controller = new AbortController();
            const listener = {handleEvent(e) {
                postMessage(['first',this === listener,e.target === self,e.currentTarget === self,e.eventPhase]);
                controller.abort();
                throw 17;
            }};
            addEventListener('message', listener, {once:true});
            addEventListener('message', listener);
            addEventListener('message', () => postMessage('aborted'), {signal:controller.signal});
            onmessage = () => postMessage('replaced');
            addEventListener('message', e => postMessage(['last',e.data]));
            onmessage = function(e) {
                postMessage(['handler',this === self,e.data]);
                if (e.data === 2) e.stopImmediatePropagation();
            };
            onerror = (message, file, line, column, error) => {
                postMessage(['inner',error]);
                return true;
            };
        `;
        const worker = new Worker(URL.createObjectURL(new Blob([source], {type:'text/javascript'})));
        worker.onmessage = e => trace.push(e.data);
        worker.onerror = e => { trace.push('uncaught'); e.preventDefault(); };
        worker.postMessage(1);
        worker.postMessage(2);
    "#).unwrap();
    rt.run_event_loop_bounded(1000).await.unwrap();
    assert_eq!(
        rt.evaluate("trace").unwrap(),
        json!([
            ["first", true, true, true, 2],
            ["inner", 17],
            ["handler", true, 1],
            ["last", 1],
            ["handler", true, 2]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_scope_dispatches_custom_events_on_its_own_target() {
    let mut rt = runtime();
    rt.execute_script("worker-scope-custom", r#"
        globalThis.trace = [];
        const source = `
            const stale = () => postMessage('stale');
            addEventListener('tick', stale);
            removeEventListener('tick', stale);
            addEventListener('tick', function(e) {
                postMessage([this === self,e.target === self,e.currentTarget === self,e.detail]);
                e.preventDefault();
            }, {once:true});
            const e = new CustomEvent('tick', {detail:123,cancelable:true});
            postMessage([dispatchEvent(e),e.defaultPrevented,e.currentTarget === null,e.eventPhase]);
            postMessage(dispatchEvent(new Event('tick')));
        `;
        const worker = new Worker(URL.createObjectURL(new Blob([source], {type:'text/javascript'})));
        worker.onmessage = e => trace.push(e.data);
    "#).unwrap();
    rt.run_event_loop_bounded(1000).await.unwrap();
    assert_eq!(
        rt.evaluate("trace").unwrap(),
        json!([[true, true, true, 123], [false, true, true, 0], true])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_termination_cancels_entry_fetch_and_drops_late_source() {
    let mut rt = runtime();
    rt.execute_script("worker-entry-lifetime", r#"
        globalThis.events = [];
        const original = fetch;
        let finishBody;
        globalThis.fetch = async (url, {signal} = {}) => {
            const name = url.split('/').pop();
            signal?.addEventListener('abort', () => events.push(name));
            if (name === 'start') return {ok:true, text:() => 'postMessage(1)'};
            return {ok:true, text:() => new Promise(resolve => {finishBody = resolve;})};
        };
        const a = new Worker('https://example.org/start');
        const b = new Worker('https://example.org/body');
        globalThis.fetch = original;
        a.onmessage = b.onmessage = () => events.push('late');
        a.onerror = b.onerror = () => events.push('error');
        a.terminate();
        setTimeout(() => {
            b.terminate();
            b.terminate();
            finishBody('postMessage(2)');
        }, 0);
    "#).unwrap();
    rt.run_event_loop_bounded(500).await.unwrap();
    assert_eq!(rt.evaluate("events").unwrap(), json!(["start", "body"]));
    assert_eq!(rt.evaluate("b._code === undefined").unwrap(), json!(true));
}

#[tokio::test(flavor = "current_thread")]
async fn worker_close_and_terminate_cancel_only_owned_timers() {
    let mut rt = runtime();
    rt.execute_script("worker-timer-lifetime", r#"
        globalThis.events = [];
        const channel = new BroadcastChannel('worker-lifetime');
        channel.onmessage = e => events.push(e.data);
        const source = `
            const peer = new BroadcastChannel('worker-lifetime');
            const id = setInterval(() => {
                clearInterval(id);
                peer.postMessage('late interval');
            }, 0);
            setTimeout(() => peer.postMessage('late timeout'), 0);
        `;
        for (const stop of ['close()', 'postMessage("ready")']) {
            const url = URL.createObjectURL(new Blob([source, stop]));
            const w = new Worker(url);
            URL.revokeObjectURL(url);
            w.onmessage = () => w.terminate();
        }
        const url = URL.createObjectURL(new Blob([`
            const id = setInterval(function (value) {
                clearTimeout(id);
                postMessage([this === self, value]);
            }, 0, 42);
        `]));
        const live = new Worker(url);
        URL.revokeObjectURL(url);
        live.onmessage = e => { events.push(e.data); live.terminate(); };
    "#).unwrap();
    rt.run_event_loop_bounded(500).await.unwrap();
    assert_eq!(rt.evaluate("events").unwrap(), json!([[true, 42]]));
}

#[tokio::test(flavor = "current_thread")]
async fn worker_timers_report_exceptions_and_run_strings_in_the_worker_scope() {
    let mut rt = runtime();
    rt.execute_script("worker-timer-errors", r#"
        globalThis.events = [];
        const url = URL.createObjectURL(new Blob([`
            setTimeout(() => { throw new Error('timer failed'); }, 0);
            self.source = 'postMessage(99)';
            setTimeout("postMessage(self === globalThis)", 0);
        `]));
        const worker = new Worker(url);
        URL.revokeObjectURL(url);
        worker.onerror = event => {
            events.push([event.message, event.filename === url, event.lineno > 0]);
            event.preventDefault();
        };
        worker.onmessage = event => events.push(event.data);
    "#).unwrap();
    rt.run_event_loop_bounded(500).await.unwrap();
    assert_eq!(rt.evaluate("events").unwrap(), json!([["timer failed", true, true], true]));
}

#[tokio::test(flavor = "current_thread")]
async fn worker_snapshots_messages_at_send_time_and_preserves_view_aliases() {
    let mut rt = runtime();
    rt.execute_script("worker-clone", r#"
        globalThis.replies = [];
        globalThis.reads = 0;
        const source = `onmessage = ({data}) => {
            const output = {value:data.value, bytes:data.bytes, view:data.view,
                buffer:data.buffer, cycle:data === data.self};
            postMessage(output);
            output.bytes[0] = 99;
            output.value = -1;
        }`;
        const worker = new Worker(URL.createObjectURL(new Blob([source])));
        const buffer = new ArrayBuffer(16);
        const bytes = new Uint8Array(buffer, 3, 5);
        const input = {get value(){return ++reads}, buffer, bytes, view:new DataView(buffer, 3, 2)};
        input.self = input;
        worker.onmessage = ({data}) => replies.push(data);
        bytes[0] = 7;
        worker.postMessage(input);
        bytes[0] = 8;
        worker.postMessage(input);
        bytes[0] = 9;
        for (const bad of [()=>1, {x:Symbol()}, Promise.resolve(), document.body]) {
            try { worker.postMessage(bad); throw Error('missing DataCloneError'); }
            catch (e) { if (e.name !== 'DataCloneError') throw e; }
        }
    "#).unwrap();
    rt.run_event_loop_bounded(300).await.unwrap();
    assert_eq!(
        rt.evaluate(r#"[reads, ...replies.map(d=>[d.value, d.bytes[0], d.view.getUint8(0),
            d.bytes.byteOffset, d.view.byteLength, d.bytes.buffer===d.buffer,
            d.view.buffer===d.buffer, d.cycle])]"#).unwrap(),
        json!([2, [1, 7, 7, 3, 2, true, true, true], [2, 8, 8, 3, 2, true, true, true]])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_clones_foreign_errors_and_views_in_the_recipient_realm() {
    let mut rt = runtime();
    rt.set_url("http://example.com/");
    let frame = obscura_js::frame::FrameRealm::new(
        &mut rt, 77, 0, "http://example.com/frame", "<body></body>",
    ).unwrap();
    frame.evaluate(&mut rt, r#"(() => {
        const error = new RangeError('limits');
        error.cause = error;
        globalThis.childPayload = {error, view:new Uint16Array([44, 55])};
        return true;
    })()"#).unwrap();
    rt.execute_script("worker-foreign-clone", r#"
        const source = `onmessage = e => {
            try { postMessage({bad(){}}); }
            catch (error) { postMessage([error.name, e.data]); }
        }`;
        const worker = new Worker(URL.createObjectURL(new Blob([source])));
        const payload = __obscura_frameObjects[77].window.childPayload;
        worker.onmessage = ({data:[name,d]}) => {
            globalThis.result = [name, d.error instanceof RangeError, d.error.message,
                d.error.cause === d.error, d.view instanceof Uint16Array, d.view[0]];
        };
        worker.postMessage(payload);
        payload.view[0] = 99;
    "#).unwrap();
    rt.run_event_loop_bounded(300).await.unwrap();
    assert_eq!(
        rt.evaluate("result").unwrap(),
        json!(["DataCloneError", true, "limits", true, true, 44])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_global_inherits_worker_interfaces_and_dispatches_events() {
    let mut rt = runtime();
    rt.execute_script("worker-global-prototypes", r#"
        const source = `
            let calls = 0, illegal = 0;
            const target = new EventTarget();
            target.addEventListener('test', () => calls++);
            target.dispatchEvent(new Event('test'));
            for (const ctor of [WorkerGlobalScope, DedicatedWorkerGlobalScope]) {
                try { new ctor(); } catch (e) { if (e instanceof TypeError) illegal++; }
            }
            postMessage([self instanceof WorkerGlobalScope,
                globalThis instanceof DedicatedWorkerGlobalScope, self instanceof EventTarget,
                Object.getPrototypeOf(self) === DedicatedWorkerGlobalScope.prototype,
                Object.getPrototypeOf(DedicatedWorkerGlobalScope.prototype) === WorkerGlobalScope.prototype,
                self.constructor === DedicatedWorkerGlobalScope, Object.prototype.toString.call(self),
                typeof self.appendChild, typeof self.document, calls, illegal]);
        `;
        const w = new Worker(URL.createObjectURL(new Blob([source])));
        w.onmessage = e => { globalThis.result = e.data; w.terminate(); };
    "#).unwrap();
    rt.run_event_loop_bounded(300).await.unwrap();
    assert_eq!(
        rt.evaluate("result").unwrap(),
        json!([true, true, true, true, true, true, "[object DedicatedWorkerGlobalScope]",
            "undefined", "undefined", 1, 2])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transfers_buffers_in_both_directions_and_preserves_shared_views() {
    let mut rt = runtime();
    rt.execute_script("worker-transfer", r#"
        const source = `
            onmessage = ({data}) => {
                const {buffer, bytes, view} = data;
                bytes[0]++;
                postMessage(data, {transfer:[buffer]});
                postMessage([buffer.byteLength, bytes.byteLength, view.buffer.detached]);
            };
        `;
        const w = new Worker(URL.createObjectURL(new Blob([source])));
        globalThis.results = [];
        w.onmessage = ({data}) => {
            if (Array.isArray(data)) { results.push(data); w.terminate(); return; }
            results.push([data.buffer === data.bytes.buffer, data.buffer === data.view.buffer,
                data.bytes.byteOffset, data.bytes.length, data.view.getUint8(0), data.last]);
        };
        const buffer = new ArrayBuffer(8), extra = new ArrayBuffer(4);
        const bytes = new Uint8Array(buffer, 2, 3), view = new DataView(buffer, 2, 1);
        let reads = 0;
        w.postMessage({buffer, bytes, view, get last() { bytes[0] = 20; return ++reads; }},
            [buffer, extra]);
        results.push([buffer.detached, bytes.length, extra.detached, reads]);
    "#).unwrap();
    rt.run_event_loop_bounded(300).await.unwrap();
    assert_eq!(
        rt.evaluate("results").unwrap(),
        json!([[true, 0, true, 1], [true, true, 2, 3, 21, 1], [0, 0, true]])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_rejects_invalid_transfers_without_detaching_other_buffers() {
    let mut rt = runtime();
    rt.execute_script("worker-invalid-transfers", r#"
        const w = new Worker(URL.createObjectURL(new Blob([''])));
        const first = new ArrayBuffer(4);
        const detached = new ArrayBuffer(0);
        detached.transfer();
        const wasm = new WebAssembly.Memory({initial:1});
        globalThis.errors = [];
        for (const other of [first, detached, wasm.buffer, new Uint8Array(2), {}]) {
            try { w.postMessage(null, [first, other]); } catch(e) { errors.push(e.name); }
        }
        try { w.postMessage({first, bad(){}}, {transfer:[first]}); }
        catch (e) { errors.push(e.name); }
        const later = new ArrayBuffer(1);
        try { w.postMessage({get x(){ later.transfer(); return 1; }}, [first, later]); }
        catch (e) { errors.push(e.name); }
        errors.push(first.byteLength);
        w.terminate();
    "#).unwrap();
    assert_eq!(
        rt.evaluate("errors").unwrap(),
        json!(["DataCloneError", "DataCloneError", "DataCloneError", "DataCloneError",
            "DataCloneError", "DataCloneError", "DataCloneError", 4])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transfers_a_raw_buffer_with_one_transfer_iterator_lookup() {
    let mut rt = runtime();
    rt.execute_script("worker-direct-buffer", r#"
        const source = `onmessage = ({data}) => postMessage(data, [data])`;
        const w = new Worker(URL.createObjectURL(new Blob([source])));
        const bytes = new Uint8Array([3, 5, 7]);
        let reads = 0;
        const transfer = { get [Symbol.iterator]() {
            reads++;
            return function*() { yield bytes.buffer; };
        }};
        globalThis.results = [];
        w.onmessage = ({data}) => { results.push(...new Uint8Array(data)); w.terminate(); };
        w.postMessage(bytes.buffer, transfer);
        results.push(reads, bytes.byteLength);
    "#).unwrap();
    rt.run_event_loop_bounded(300).await.unwrap();
    assert_eq!(rt.evaluate("results").unwrap(), json!([1, 0, 3, 5, 7]));
}

#[tokio::test(flavor = "current_thread")]
async fn event_target_receivers_use_the_realm_global() {
    let mut rt = runtime();
    rt.execute_script("event-target-receivers", r#"
        function probeReceivers() {
            'use strict';
            const seen = [];
            function listener(e) {
                seen.push(this === globalThis && e.target === globalThis && e.currentTarget === globalThis);
            }
            for (const api of [globalThis, EventTarget.prototype]) {
                const {addEventListener: add, removeEventListener: remove, dispatchEvent: dispatch} = api;
                add('probe', listener);
                dispatch.call(null, new Event('probe'));
                remove.call(null, 'probe', listener);
                dispatch(new Event('probe'));
                add.call(null, 'probe', listener);
                dispatch(new Event('probe'));
                remove('probe', listener);
                globalThis.dispatchEvent(new Event('probe'));

                class Derived extends EventTarget {}
                const target = new Derived();
                let calls = 0;
                add.call(target, 'probe', () => calls++);
                dispatch.call(target, new Event('probe'));
                if (calls !== 1) return 'subclass rejected';

                for (const receiver of [0, '', false, Symbol(), 1n, Object.create(null),
                    Object(1), () => {}, Object.create(EventTarget.prototype), new Proxy(target, {})]) {
                    for (const method of [add, remove, dispatch]) {
                        try {
                            method.call(receiver, 'probe', null);
                            return 'accepted invalid receiver';
                        } catch (e) {
                            if (!(e instanceof TypeError) || e.message !== 'Illegal invocation') return String(e);
                        }
                    }
                }
            }
            return seen;
        }
        globalThis.pageResult = probeReceivers();
        const source = 'postMessage((' + probeReceivers.toString() + ')())';
        const worker = new Worker(URL.createObjectURL(new Blob([source])));
        worker.onmessage = e => globalThis.workerResult = e.data;
    "#).unwrap();
    rt.run_event_loop_bounded(500).await.unwrap();
    let expected = json!([true, true, true, true]);
    assert_eq!(rt.evaluate("pageResult").unwrap(), expected);
    assert_eq!(rt.evaluate("workerResult").unwrap(), expected);
}
