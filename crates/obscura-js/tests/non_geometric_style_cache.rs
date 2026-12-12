#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn computed_style_and_check_visibility_serve_expanded_non_geometric_properties_without_layout() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        r#"<html><head><style>
            :root { --accent: #165dff; --CamelSheet: 20px; }
            .wrap { overflow-x: auto; overflow-y: hidden; box-sizing: border-box; }
            .box {
                display: flex; flex-direction: column; overflow: inherit;
                border-top: 1px solid rgb(12, 34, 56);
            }
            .gone { display: none; }
        </style></head><body>
            <div class="wrap"><div id="target" class="box" style="--myVar: 10px">hello</div></div>
            <div class="gone"><span id="hidden">no</span></div>
        </body></html>"#,
    ));
    rt.run_page_init();

    let result = rt
        .evaluate(
            r#"(() => {
                const el = document.getElementById('target');
                const hidden = document.getElementById('hidden');
                // Mutate inline style before reading to ensure stale-render cascade path is used.
                el.style.backgroundColor = 'rgb(240, 245, 255)';
                const cs = getComputedStyle(el);
                return {
                    overflow: cs.overflow,
                    overflowX: cs.overflowX,
                    overflowY: cs.overflowY,
                    boxSizing: cs.boxSizing,
                    flexDirection: cs.flexDirection,
                    borderTopStyle: cs.borderTopStyle,
                    borderTopColor: cs.borderTopColor,
                    accent: cs.getPropertyValue('--accent'),
                    camelInline: cs.getPropertyValue('--myVar'),
                    camelSheet: cs.getPropertyValue('--CamelSheet'),
                    missing: cs.getPropertyValue('--does-not-exist'),
                    targetVisible: el.checkVisibility(),
                    hiddenVisible: hidden.checkVisibility(),
                };
            })()"#,
        )
        .unwrap();

    assert_eq!(
        result,
        json!({
            "overflow": "auto hidden",
            "overflowX": "auto",
            "overflowY": "hidden",
            "boxSizing": "content-box",
            "flexDirection": "column",
            "borderTopStyle": "solid",
            "borderTopColor": "rgb(12, 34, 56)",
            "accent": "#165dff",
            "camelInline": "10px",
            "camelSheet": "20px",
            "missing": "",
            "targetVisible": true,
            "hiddenVisible": false,
        })
    );
}
