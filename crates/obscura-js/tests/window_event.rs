use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<body><button id="b" onclick="probe()">x</button></body>"#,
    ));
    rt.run_page_init();
    rt
}

#[test]
fn global_event_is_visible_to_functions_called_from_inline_handlers_and_listeners() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const out = {};
        globalThis.probe = function () {
            out.free = [typeof event, event.type, event === window.event];
        };
        const b = document.getElementById('b');
        b.addEventListener('click', e => { out.listener = window.event === e; });
        b.click();
        out.after = typeof window.event;
        return out;
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!({"free": ["object", "click", true], "listener": true, "after": "undefined"})
    );
}

#[test]
fn nested_dispatch_restores_the_outer_event() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const b = document.getElementById('b'), seen = [];
        b.addEventListener('ping', () => {
            seen.push(window.event.type);
            b.dispatchEvent(new Event('pong'));
            seen.push(window.event.type);
        });
        b.addEventListener('pong', () => seen.push(window.event.type));
        b.dispatchEvent(new Event('ping'));
        seen.push(typeof window.event);
        return seen;
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!(["ping", "pong", "ping", "undefined"]));
}

#[test]
fn event_is_restored_when_a_listener_throws() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const b = document.getElementById('b');
        let during;
        b.addEventListener('boom', () => {
            during = typeof window.event;
            throw new Error('listener failure');
        });
        b.dispatchEvent(new Event('boom'));
        return [during, typeof window.event];
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!(["object", "undefined"]));
}

#[test]
fn window_event_is_replaceable() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const b = document.getElementById('b');
        let during;
        b.addEventListener('x', () => { during = [typeof window.event, window.event === 7]; });
        b.dispatchEvent(new Event('x'));
        const before = during;
        window.event = 7;
        b.dispatchEvent(new Event('x'));
        return [before, during, window.event];
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!([["object", false], ["number", true], 7]));
}

#[test]
fn event_is_not_exposed_to_listeners_inside_a_shadow_tree() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        const host = document.createElement('div');
        document.body.appendChild(host);
        const root = host.attachShadow({ mode: 'open' });
        const inner = document.createElement('span');
        root.appendChild(inner);
        const seen = {};
        inner.addEventListener('x', () => { seen.shadow = typeof window.event; });
        host.addEventListener('x', () => { seen.light = typeof window.event; });
        inner.dispatchEvent(new Event('x'));
        host.dispatchEvent(new Event('x'));
        return seen;
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!({"shadow": "undefined", "light": "object"}));
}

#[test]
fn detached_dom_dispatch_checks_the_receiver_before_the_event() {
    let mut rt = runtime();
    let result = rt
        .evaluate(
            r#"(() => {
        'use strict';
        const dispatch = Element.prototype.dispatchEvent;
        const event = new Event('probe');
        dispatch(event);
        try {
            dispatch.call(false, null);
        } catch (e) {
            return [event.target === window, e instanceof TypeError, e.message];
        }
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!([true, true, "Illegal invocation"]));
}

#[test]
fn borrowed_dispatch_follows_the_connected_elements_event_path() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const el = document.body.appendChild(document.createElement('div'));
        const phases = [];
        const record = e => phases.push(e.target === el && e.eventPhase);
        document.addEventListener('probe', record, true);
        el.addEventListener('probe', record);
        document.addEventListener('probe', record);
        for (const api of [window, EventTarget.prototype]) {
            api.dispatchEvent.call(el, new Event('probe', {bubbles:true}));
        }
        return phases;
    })()"#).unwrap();
    assert_eq!(result, json!([1, 2, 3, 1, 2, 3]));
}

#[test]
fn replacing_global_this_preserves_window_listeners_and_detached_calls() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const w = window, seen = [];
        const {addEventListener: add, removeEventListener: remove, dispatchEvent: dispatch} = w;
        const listener = e => seen.push(e.target === w);
        w.addEventListener('probe', listener);
        w.globalThis = {};
        try {
            w.dispatchEvent(new Event('probe'));
            remove('probe', listener);
            dispatch(new Event('probe'));
            add('probe', listener);
            dispatch.call(null, new Event('probe'));
        } finally {
            w.globalThis = w;
        }
        w.dispatchEvent(new Event('probe'));
        return seen;
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, true]));
}

#[test]
fn borrowed_methods_use_the_child_realms_listeners() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const frame = document.body.appendChild(document.createElement('iframe'));
        const child = frame.contentWindow;
        const target = new child.EventTarget();
        let calls = 0;
        const listener = () => calls++;
        window.addEventListener.call(target, 'probe', listener);
        target.dispatchEvent(new Event('probe'));
        window.removeEventListener.call(target, 'probe', listener);
        target.dispatchEvent(new Event('probe'));
        target.addEventListener('probe', listener);
        window.dispatchEvent.call(target, new Event('probe'));
        return [child.EventTarget !== EventTarget, calls];
    })()"#).unwrap();
    assert_eq!(result, json!([true, 2]));
}
