use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn reflected_idl_setters_bypass_monkey_patched_set_and_remove_attribute() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        let patchedSetCalls = 0;
        let patchedRemoveCalls = 0;
        const origSet = Element.prototype.setAttribute;
        const origRemove = Element.prototype.removeAttribute;

        // Typical consent-manager / script-blocker wrapper pattern: intercepts
        // Element.prototype.setAttribute and assigns reflected IDL setters
        // (`this.type = ...`, `this.src = ...`) on the receiver.
        Element.prototype.setAttribute = function(name, value) {
            patchedSetCalls++;
            const lc = String(name).toLowerCase();
            if (lc === "type") {
                this.type = value;
                return;
            }
            if (lc === "src") {
                this.src = value;
                return;
            }
            return origSet.call(this, name, value);
        };
        Element.prototype.removeAttribute = function(name) {
            patchedRemoveCalls++;
            if (String(name).toLowerCase() === "disabled") {
                this.disabled = false;
                return;
            }
            return origRemove.call(this, name);
        };

        const script = document.createElement("script");
        script.setAttribute("type", "text/plain");
        script.setAttribute("src", "https://cdn.example.com/app.js");

        const input = document.createElement("input");
        input.setAttribute("type", "email");
        input.disabled = true;
        input.removeAttribute("disabled");
        input.name = "contact";
        input.placeholder = "you@example.com";
        input.id = "email-input";
        input.className = "field";
        input.classList.add("active");
        input.title = "Email";
        input.dataset.flow = "signup";
        input.dataset.temp = "remove-me";
        delete input.dataset.temp;

        const img = document.createElement("img");
        img.setAttribute("src", "https://cdn.example.com/logo.png");
        img.loading = "lazy";
        img.width = 120;

        const a = document.createElement("a");
        a.href = "https://booking.example.com/slots";
        a.pathname = "/updated";
        a.rel = "noopener";
        a.target = "_blank";

        const canvas = document.createElement("canvas");
        canvas.width = 64;
        canvas.height = 32;

        return {
            scriptType: script.getAttribute("type"),
            scriptSrc: script.getAttribute("src"),
            inputType: input.getAttribute("type"),
            inputDisabled: input.hasAttribute("disabled"),
            inputName: input.getAttribute("name"),
            inputPlaceholder: input.getAttribute("placeholder"),
            inputId: input.getAttribute("id"),
            inputClass: input.getAttribute("class"),
            inputTitle: input.getAttribute("title"),
            inputDataFlow: input.getAttribute("data-flow"),
            inputDataTemp: input.hasAttribute("data-temp"),
            imgSrc: img.getAttribute("src"),
            imgLoading: img.getAttribute("loading"),
            imgWidth: img.getAttribute("width"),
            aHref: a.getAttribute("href"),
            aRel: a.getAttribute("rel"),
            aTarget: a.getAttribute("target"),
            canvasWidth: canvas.getAttribute("width"),
            canvasHeight: canvas.getAttribute("height"),
            patchedSetCalls,
            patchedRemoveCalls
        };
    })()"#,
        )
        .expect("reflected IDL setters must not recurse through monkey-patched setAttribute");

    assert_eq!(
        result,
        json!({
            "scriptType": "text/plain",
            "scriptSrc": "https://cdn.example.com/app.js",
            "inputType": "email",
            "inputDisabled": false,
            "inputName": "contact",
            "inputPlaceholder": "you@example.com",
            "inputId": "email-input",
            "inputClass": "field active",
            "inputTitle": "Email",
            "inputDataFlow": "signup",
            "inputDataTemp": false,
            "imgSrc": "https://cdn.example.com/logo.png",
            "imgLoading": "lazy",
            "imgWidth": "120",
            "aHref": "https://booking.example.com/updated",
            "aRel": "noopener",
            "aTarget": "_blank",
            "canvasWidth": "64",
            "canvasHeight": "32",
            "patchedSetCalls": 4,
            "patchedRemoveCalls": 1
        })
    );
}
