use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn reflected_idl_getters_bypass_monkey_patched_get_and_has_attribute() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        const script = document.createElement("script");
        script.setAttribute("type", "text/plain");
        script.setAttribute("src", "https://cdn.example.com/app.js");

        const input = document.createElement("input");
        input.setAttribute("type", "email");
        input.setAttribute("disabled", "");
        input.setAttribute("readonly", "");
        input.setAttribute("name", "contact");
        input.setAttribute("placeholder", "you@example.com");
        input.setAttribute("id", "email-input");
        input.setAttribute("class", "field primary");
        input.setAttribute("title", "Email");
        input.setAttribute("data-flow", "signup");

        const img = document.createElement("img");
        img.setAttribute("src", "https://cdn.example.com/logo.png");
        img.setAttribute("width", "120");
        img.setAttribute("loading", "lazy");

        const a = document.createElement("a");
        a.setAttribute("href", "https://booking.example.com/slots");
        a.setAttribute("rel", "noopener");
        a.setAttribute("target", "_blank");

        let patchedGetCalls = 0;
        let patchedHasCalls = 0;
        const origGet = Element.prototype.getAttribute;
        const origHas = Element.prototype.hasAttribute;

        // Typical script-blocker / telemetry wrapper pattern: intercepts
        // Element.prototype.getAttribute / hasAttribute and inspects reflected
        // IDL getters (`this.type`, `this.src`, `this.disabled`).
        Element.prototype.getAttribute = function(name) {
            patchedGetCalls++;
            const lc = String(name).toLowerCase();
            if (lc === "type") return this.type;
            if (lc === "src") return this.src;
            return origGet.call(this, name);
        };
        Element.prototype.hasAttribute = function(name) {
            patchedHasCalls++;
            if (String(name).toLowerCase() === "disabled") return this.disabled;
            return origHas.call(this, name);
        };

        return {
            scriptTypeViaGetAttr: script.getAttribute("type"),
            scriptSrcViaGetAttr: script.getAttribute("src"),
            inputTypeViaGetAttr: input.getAttribute("type"),
            inputDisabledViaHasAttr: input.hasAttribute("disabled"),
            inputReadOnly: input.readOnly,
            inputName: input.name,
            inputPlaceholder: input.placeholder,
            inputId: input.id,
            inputClass: input.className,
            inputClassList: input.classList.value,
            inputTitle: input.title,
            inputDataFlow: input.dataset.flow,
            imgSrcViaGetAttr: img.getAttribute("src"),
            imgWidth: img.width,
            imgLoading: img.loading,
            aHref: a.href,
            aPathname: a.pathname,
            aRel: a.rel,
            aTarget: a.target,
            patchedGetCalls,
            patchedHasCalls
        };
    })()"#,
        )
        .expect("reflected IDL getters must not recurse through monkey-patched getAttribute/hasAttribute");

    assert_eq!(
        result,
        json!({
            "scriptTypeViaGetAttr": "text/plain",
            "scriptSrcViaGetAttr": "https://cdn.example.com/app.js",
            "inputTypeViaGetAttr": "email",
            "inputDisabledViaHasAttr": true,
            "inputReadOnly": true,
            "inputName": "contact",
            "inputPlaceholder": "you@example.com",
            "inputId": "email-input",
            "inputClass": "field primary",
            "inputClassList": "field primary",
            "inputTitle": "Email",
            "inputDataFlow": "signup",
            "imgSrcViaGetAttr": "https://cdn.example.com/logo.png",
            "imgWidth": 120,
            "imgLoading": "lazy",
            "aHref": "https://booking.example.com/slots",
            "aPathname": "/slots",
            "aRel": "noopener",
            "aTarget": "_blank",
            "patchedGetCalls": 4,
            "patchedHasCalls": 1
        })
    );
}
