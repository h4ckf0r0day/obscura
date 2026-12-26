#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;

#[test]
fn synchronous_insertions_share_a_start_and_live_style_advances_next_task() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(r#"<!doctype html><style>
        @keyframes fade { from { opacity:0 } to { opacity:1 } }
        .fade { animation:fade 1000ms linear both }
    </style><body></body>"#));
    rt.set_viewport(400.0, 200.0);
    rt.run_page_init();
    let initial = rt.evaluate_script(r#"
        function addFade() {
            const el = document.createElement('div');
            el.className = 'fade';
            return document.body.appendChild(el);
        }
        const one = addFade();
        const until = Date.now() + 60;
        while (Date.now() < until) {}
        const two = addFade();
        const saved = getComputedStyle(two);
        [Number(getComputedStyle(one).opacity), Number(saved.opacity)]
    "#).unwrap();
    for value in initial.as_array().unwrap() {
        assert!(value.as_f64().unwrap() < 0.01, "first frame {initial}");
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
    let later = rt.evaluate_script(
        "[Number(saved.opacity), Number(getComputedStyle(two).opacity)]",
    ).unwrap();
    assert!(later[0].as_f64().unwrap() >= 0.05, "stale style {later}");
    assert_eq!(later[0], later[1]);
}
