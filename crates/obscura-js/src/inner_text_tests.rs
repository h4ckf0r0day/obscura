use crate::runtime::ObscuraJsRuntime;
use serde_json::{json, Value};

const DOCUMENT: &str = r#"<!doctype html><html><head><title>t</title>
<style>.gone{display:none}.hid{visibility:hidden}.vis{visibility:visible}.cell{display:table-cell}
.row{display:table-row}.flex{display:flex}.grid{display:grid}.ib{display:inline-block}</style>
<script>var ignored = "script text";</script></head><body>
<h1>Heading   with   spaces</h1><p>Para one<br>after break</p><p>Para two</p>
<div>block <span>inline</span> <b>bold</b><i> italic </i>tail</div>
<div class="gone">hidden <span>entirely</span></div>
<div class="hid">invisible <span class="vis">but this shows</span> again<br>invisible</div>
<table><tr><td>a1</td><td>b1</td></tr><tr><td>a2</td><td>b2</td></tr></table>
<div class="row"><span class="cell">c1</span><span class="cell">c2</span></div>
<ul><li>one</li><li>two <ul><li>nested</li></ul></li></ul>
<pre>  pre   formatted
  text  </pre>
<div class="flex"><div>f1</div><div>f2</div></div><div class="grid"><div>g1</div></div>
<span class="ib">inline-block</span><span>adjacent</span>
<!-- a comment --><template><p>template content</p></template>
<select><option>opt1</option></select><textarea>ta text</textarea><button>Btn</button>
<svg width="10" height="10"><text>svg text</text></svg>
<div hidden>hidden attribute</div><div style="display:none">inline none</div>
<div style="visibility:hidden">inline hidden</div><p></p><div><div><div>deep</div></div></div>
&amp; entity &lt;tag&gt; caf&eacute; &#x4e2d;<span>
</span><span>	</span><b>  </b>end
</body></html>"#;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(DOCUMENT));
    rt.set_url("http://text.test/");
    rt.run_page_init();
    rt
}

fn evaluate(rt: &mut ObscuraJsRuntime, script: &str) -> Value {
    rt.evaluate(script).unwrap()
}

/// The native walk and the script it mirrors must agree on every element.
#[test]
fn inner_text_matches_the_script_implementation() {
    let mut rt = runtime();
    let result = evaluate(&mut rt, r#"(() => {
        const ops = globalThis.__obscura_test_ops;
        const native = ops.op_inner_text;
        const read = () => Array.from(document.querySelectorAll('*'), element => element.innerText);
        let nativeCalls = 0;
        ops.op_inner_text = (...args) => { nativeCalls++; return native(...args); };
        const fromNative = read();
        ops.op_inner_text = undefined;
        const fromScript = read();
        ops.op_inner_text = native;
        const differing = fromNative.findIndex((text, index) => text !== fromScript[index]);
        return {
            usedNative: nativeCalls > 0,
            elements: fromNative.length,
            differing,
            native: differing < 0 ? null : fromNative[differing],
            script: differing < 0 ? null : fromScript[differing],
        };
    })()"#);
    assert_eq!(result["usedNative"], json!(true), "the native path must be the one under test");
    assert!(result["elements"].as_u64().unwrap() > 40);
    assert_eq!(result["differing"], json!(-1), "native {:?} vs script {:?}", result["native"], result["script"]);
}

#[test]
fn inner_text_applies_rendering_rules() {
    let mut rt = runtime();
    let result = evaluate(&mut rt, r#"(() => {
        const text = selector => document.querySelector(selector).innerText;
        return {
            heading: text('h1'),
            lineBreak: text('p'),
            inline: text('body > div'),
            hiddenSubtree: text('.gone'),
            visibleInsideHidden: text('.hid'),
            table: text('table'),
            list: text('ul'),
            body: document.body.innerText,
        };
    })()"#);
    assert_eq!(result["heading"], json!("Heading with spaces"));
    assert_eq!(result["lineBreak"], json!("Para one\nafter break"));
    assert_eq!(result["inline"], json!("block inline bold italic tail"));
    // A display:none element reports its text content instead.
    assert_eq!(result["hiddenSubtree"], json!("hidden entirely"));
    // Read on the hidden element itself, its own text nodes count as visible:
    // only descendants take an ancestor's visibility.
    assert_eq!(result["visibleInsideHidden"], json!("invisible but this shows againinvisible"));
    let body = result["body"].as_str().unwrap();
    for present in ["Heading with spaces", "but this shows", "a1", "nested", "deep", "caf\u{e9}", "\u{4e2d}"] {
        assert!(body.contains(present), "{present:?} missing from {body:?}");
    }
    for absent in ["hidden entirely", "script text", "template content", "inline none", "hidden attribute", "invisible"] {
        assert!(!body.contains(absent), "{absent:?} leaked into {body:?}");
    }
    assert_eq!(body, body.trim(), "the result is trimmed");
    assert!(!body.contains("  "), "runs of spaces are collapsed: {body:?}");
    assert!(result["table"].as_str().unwrap().contains("a1"));
    assert!(result["list"].as_str().unwrap().starts_with("one\ntwo"));
}
