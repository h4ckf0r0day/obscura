use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

// Issue #1887: a frame realm owns a separate DOM tree, so inserting a node
// created by the parent document into the frame document (or the reverse) must
// adopt it into the target document instead of using its node id in the wrong
// tree.
#[test]
fn parent_document_nodes_can_be_inserted_into_iframe_document() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<html><head></head><body></body></html>"));
    rt.set_url("http://example.com/test");
    rt.run_page_init();
    let result = rt.evaluate(r#"(() => {
      const r = {};
      const step = (name, fn) => { try { r[name] = fn(); } catch (e) { r[name] = "throws " + e.name + ": " + e.message; } };
      const f = document.createElement("iframe");
      document.body.appendChild(f);
      const d = f.contentDocument;
      d.open();
      d.write("<!DOCTYPE html><html><body><div id='box'></div></body></html>");
      d.close();
      const box = d.getElementById("box");
      step("own", () => { const s = d.createElement("span"); s.id = "own"; box.appendChild(s); return !!d.getElementById("own"); });
      const el = document.createElement("span");
      el.id = "fromParent";
      step("fromParent", () => { box.appendChild(el); return !!d.getElementById("fromParent"); });
      step("fromParentIdentity", () => d.getElementById("fromParent") === el);
      step("fromParentOwner", () => el.ownerDocument === d);
      step("fromParentParent", () => el.parentNode === box);
      step("fromParentChildNodes", () => el.childNodes.length === 0);
      step("text", () => { const fr = d.createDocumentFragment(); fr.appendChild(document.createTextNode("hello")); box.appendChild(fr); return box.textContent; });
      step("importOwner", () => d.importNode(document.createElement("i"), true).ownerDocument === d);
      step("adoptOwner", () => d.adoptNode(document.createElement("b")).ownerDocument === d);
      step("reverse", () => {
        const fromFrame = d.createElement("em");
        fromFrame.id = "fromFrame";
        document.body.appendChild(fromFrame);
        return [fromFrame.parentNode === document.body, fromFrame.ownerDocument === document,
                document.getElementById("fromFrame") === fromFrame];
      });
      step("blankFrame", () => {
        const f2 = document.createElement("iframe");
        document.body.appendChild(f2);
        const p = document.createElement("p");
        f2.contentDocument.body.appendChild(p);
        return p.parentNode === f2.contentDocument.body;
      });
      step("boxHTML", () => box.innerHTML);
      return r;
    })()"#).unwrap();
    assert_eq!(result, json!({
        "own": true,
        "fromParent": true,
        "fromParentIdentity": true,
        "fromParentOwner": true,
        "fromParentParent": true,
        "fromParentChildNodes": true,
        "text": "hello",
        "importOwner": true,
        "adoptOwner": true,
        "reverse": [true, true, true],
        "blankFrame": true,
        "boxHTML": "<span id=\"own\"></span><span id=\"fromParent\"></span>hello"
    }));
}
