use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn nullish_event_target_receiver_coerces_to_global_this() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        "use strict";
        const log = [];
        const onCustom = function(ev) {
            log.push({
                label: "unbound",
                thisIsWindow: this === window,
                targetIsWindow: ev.target === window,
                currentTargetIsWindow: ev.currentTarget === window,
            });
        };
        const onNullCall = function(ev) {
            log.push({
                label: "null-call",
                thisIsWindow: this === window,
                targetIsWindow: ev.target === window,
                currentTargetIsWindow: ev.currentTarget === window,
            });
        };

        const add = window.addEventListener;
        const remove = window.removeEventListener;
        const dispatch = window.dispatchEvent;

        add("custom", onCustom);
        EventTarget.prototype.addEventListener.call(null, "custom", onNullCall);

        const first = dispatch(new Event("custom"));
        EventTarget.prototype.removeEventListener.call(undefined, "custom", onNullCall);
        const second = EventTarget.prototype.dispatchEvent.call(null, new Event("custom"));
        remove("custom", onCustom);
        const third = Element.prototype.dispatchEvent.call(undefined, new Event("custom"));

        return {
            first,
            second,
            third,
            log,
        };
    })()"#,
        )
        .expect("nullish EventTarget receivers must bind to globalThis");

    assert_eq!(
        result,
        json!({
            "first": true,
            "second": true,
            "third": true,
            "log": [
                {
                    "label": "unbound",
                    "thisIsWindow": true,
                    "targetIsWindow": true,
                    "currentTargetIsWindow": true
                },
                {
                    "label": "null-call",
                    "thisIsWindow": true,
                    "targetIsWindow": true,
                    "currentTargetIsWindow": true
                },
                {
                    "label": "unbound",
                    "thisIsWindow": true,
                    "targetIsWindow": true,
                    "currentTargetIsWindow": true
                }
            ]
        })
    );
}

#[test]
fn primitive_event_target_receiver_throws_illegal_invocation() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        "use strict";
        const check = (fn) => {
            try {
                fn();
                return "no-throw";
            } catch (err) {
                return `${err.name}: ${err.message}`;
            }
        };
        const noop = () => {};
        return {
            addNumber: check(() => EventTarget.prototype.addEventListener.call(42, "custom", noop)),
            addNullCbNumber: check(() => EventTarget.prototype.addEventListener.call(42, "custom", null)),
            addString: check(() => window.addEventListener.call("bad", "custom", noop)),
            addSymbol: check(() => EventTarget.prototype.addEventListener.call(Symbol("k"), "custom", noop)),
            removeNumber: check(() => EventTarget.prototype.removeEventListener.call(42, "custom", noop)),
            dispatchNumber: check(() => EventTarget.prototype.dispatchEvent.call(42, new Event("custom"))),
            domDispatchBool: check(() => Element.prototype.dispatchEvent.call(true, new Event("custom"))),
        };
    })()"#,
        )
        .expect("primitive EventTarget receivers must throw TypeError('Illegal invocation')");

    assert_eq!(
        result,
        json!({
            "addNumber": "TypeError: Illegal invocation",
            "addNullCbNumber": "TypeError: Illegal invocation",
            "addString": "TypeError: Illegal invocation",
            "addSymbol": "TypeError: Illegal invocation",
            "removeNumber": "TypeError: Illegal invocation",
            "dispatchNumber": "TypeError: Illegal invocation",
            "domDispatchBool": "TypeError: Illegal invocation"
        })
    );
}
