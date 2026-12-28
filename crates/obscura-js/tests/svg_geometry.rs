#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime(svg: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(&format!(
        r#"<!doctype html><body><svg width="600" height="300" viewBox="0 0 200 100">
            <g transform="translate(11 17)">{svg}</g></svg></body>"#
    )));
    rt.set_viewport(800.0, 600.0);
    rt.run_page_init();
    rt
}

#[test]
fn svg_bbox_measures_shapes_in_local_user_units() {
    let mut rt = runtime(
        r#"
        <rect x="8.5" y="-2.5" width="5.25" height="4.75"/>
        <rect x="5%" y="10%" width="10%" height="50%"/>
        <line x1="-5" y1="2" x2="15" y2="2"/>
        <circle cx="45.125" cy="50" r="7" transform="translate(30)"/>
        <ellipse cx="22" cy="15" rx="4" ry="6"/>
        <polygon points="1,2 8,3 4,9 -3,5"/>
        <polyline points="1,2 8,3 4,9 -3,5"/>
    "#,
    );
    let actual = rt
        .evaluate(
            r#"Array.from(document.querySelectorAll('g > *'), el => {
        const r = el.getBBox();
        return [r.x, r.y, r.width, r.height];
    })"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            [8.5, -2.5, 5.25, 4.75],
            [10, 10, 20, 50],
            [-5, 2, 20, 0],
            [38.125, 43, 14, 14],
            [18, 9, 8, 12],
            [-3, 2, 11, 7],
            [-3, 2, 11, 7],
        ])
    );
}

#[test]
fn svg_bbox_uses_curve_extrema_and_tracks_edits_and_detachment() {
    let mut rt = runtime(
        r#"
        <path id="p" d="M0 0 C0 100 100 100 100 0" stroke="black" stroke-width="10"
              fill="none" transform="scale(2)"/>
    "#,
    );
    let actual = rt
        .evaluate(
            r#"(() => {
        const p = document.getElementById('p');
        function bounds() {
            const r = p.getBBox();
            return [r.x, r.y, r.width, r.height].map(v => Math.round(v * 1000) / 1000);
        }
        const boxes = [bounds()];
        for (const d of ['M0 0 Q50 100 100 0', 'M20 20 a20 10 0 0 1 40 0', 'M10 15 L8 20']) {
            p.setAttribute('d', d);
            boxes.push(bounds());
        }
        p.remove();
        boxes.push(bounds());
        return boxes;
    })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            [0, 0, 100, 75],
            [0, 0, 100, 50],
            [20, 10, 40, 10],
            [8, 15, 2, 5],
            [0, 0, 0, 0],
        ])
    );
}

#[test]
fn svg_bbox_is_limited_to_graphics_elements() {
    let mut rt = runtime("");
    let actual = rt
        .evaluate(
            r#"(() => {
        const getBBox = SVGGraphicsElement.prototype.getBBox;
        let error;
        try { getBBox.call(document.body); } catch (e) { error = e.name; }
        return [typeof document.body.getBBox, typeof getBBox, error];
    })()"#,
        )
        .unwrap();
    assert_eq!(actual, json!(["undefined", "function", "TypeError"]));
}
