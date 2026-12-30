use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn dom_token_list_put_forwards_setters_update_content_attributes() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        "use strict";
        const div = document.createElement("div");
        div.classList = "alpha beta";

        const link = document.createElement("link");
        link.relList = "noopener noreferrer";
        link.sizes = "32x32 64x64";

        const iframe = document.createElement("iframe");
        iframe.sandbox = "allow-scripts allow-same-origin";

        const output = document.createElement("output");
        output.htmlFor = "field-a field-b";

        const label = document.createElement("label");
        label.htmlFor = "field-a";

        // Non-matching elements must not throw when assigning PutForwards setters.
        div.relList = "ignored";
        div.sandbox = "ignored";
        div.sizes = "ignored";

        return {
            divClass: div.getAttribute("class"),
            divContainsBeta: div.classList.contains("beta"),
            linkRel: link.getAttribute("rel"),
            linkSizes: link.getAttribute("sizes"),
            iframeSandbox: iframe.getAttribute("sandbox"),
            iframeAllowsScripts: iframe.sandbox.contains("allow-scripts"),
            outputFor: output.getAttribute("for"),
            outputHasFieldB: output.htmlFor.contains("field-b"),
            labelFor: label.getAttribute("for"),
        };
    })()"#,
        )
        .expect("DOMTokenList [PutForwards=value] setters must succeed in strict mode");

    assert_eq!(
        result,
        json!({
            "divClass": "alpha beta",
            "divContainsBeta": true,
            "linkRel": "noopener noreferrer",
            "linkSizes": "32x32 64x64",
            "iframeSandbox": "allow-scripts allow-same-origin",
            "iframeAllowsScripts": true,
            "outputFor": "field-a field-b",
            "outputHasFieldB": true,
            "labelFor": "field-a"
        })
    );
}

#[test]
fn audio_context_state_is_prototype_getter_and_lifecycle_survives_getter_override() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        "use strict";
        const desc = Object.getOwnPropertyDescriptor(AudioContext.prototype, "state");
        const ctx = new AudioContext();
        const ownState = Object.prototype.hasOwnProperty.call(ctx, "state");
        const initial = ctx.state;
        ctx.suspend();
        const afterSuspend = ctx.state;
        ctx.resume();
        const afterResume = ctx.state;
        ctx.close();
        const afterClose = ctx.state;

        // Override AudioContext.prototype.state with a getter-only descriptor
        // (matching preload/polyfilled environments) and verify close/resume/suspend
        // never throw "Cannot set property state which has only a getter".
        Object.defineProperty(AudioContext.prototype, "state", {
            get() { return "suspended"; },
            configurable: true,
        });
        const ctx2 = new AudioContext();
        ctx2.suspend();
        ctx2.resume();
        ctx2.close();

        return {
            protoHasGetter: typeof desc?.get === "function",
            protoHasSetter: typeof desc?.set === "function",
            ownState,
            initial,
            afterSuspend,
            afterResume,
            afterClose,
            overriddenRead: ctx2.state,
        };
    })()"#,
        )
        .expect("AudioContext lifecycle methods must not assign to getter-only prototype state");

    assert_eq!(
        result,
        json!({
            "protoHasGetter": true,
            "protoHasSetter": false,
            "ownState": false,
            "initial": "running",
            "afterSuspend": "suspended",
            "afterResume": "running",
            "afterClose": "closed",
            "overriddenRead": "suspended"
        })
    );
}
