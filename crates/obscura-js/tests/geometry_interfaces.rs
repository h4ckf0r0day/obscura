use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime(html: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(html));
    rt.run_page_init();
    rt
}

#[test]
fn rect_edges_follow_mutations_and_return_independent_snapshots() {
    let mut rt = runtime("<!doctype html><div></div>");
    let result = rt
        .evaluate(
            r#"(() => {
        const r = DOMRect.fromRect({x:'3', y:5, width:-4, height:-7});
        const copy = DOMRectReadOnly.fromRect(r);
        const saved = r.toJSON();
        r.y = '10';
        const el = document.querySelector('div');
        const list = el.getClientRects();
        const box = el.getBoundingClientRect();
        box.width = 42;
        return [r instanceof DOMRectReadOnly, r.left, r.right, r.top, r.bottom,
            copy.top, saved.top, Reflect.set(copy,'x',5), Number.isNaN(new DOMRect(0,0,NaN).left),
            box instanceof DOMRect, Object.keys(box).length, box.right === box.left + 42,
            list instanceof DOMRectList, list.item(0) === list[0], list[0] instanceof DOMRect,
            list.item(-1), [...list].length];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([true, -1, 3, 3, 10, -2, -2, false, true, true, 0, true, true, true, true, null, 1])
    );
}

#[test]
fn point_matrix_and_quad_use_homogeneous_coordinates_and_live_corners() {
    let mut rt = runtime("<!doctype html><body>");
    let result = rt
        .evaluate(
            r#"(() => {
        const p = new DOMPointReadOnly(1,2,3,2);
        const v = p.matrixTransform({a:2, e:4, m33:2, m34:.5});
        let errors = [];
        for (const m of [{a:3,m11:1}, {is2D:true,m33:2}]) {
            try { p.matrixTransform(m); } catch(e) { errors.push(e.name); }
        }
        const q = DOMQuad.fromRect({x:1, y:3, width:-8, height:6});
        const copy = DOMQuad.fromQuad(q);
        q.p1.x = 4;
        const bounds = q.getBounds();
        return [v instanceof DOMPoint, v.toJSON(), errors, bounds.x, bounds.width,
            bounds.height, copy.getBounds().width, q.p1 === q.p1];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([true, {"x":10,"y":2,"z":6,"w":3.5},
        ["TypeError","TypeError"],-7,11,6,8,true])
    );
}

#[cfg(feature = "render")]
#[test]
fn range_uses_selected_glyphs_caret_and_preserved_line_breaks() {
    let mut rt = runtime("<!doctype html><div style='white-space:pre;font:20px/28px monospace;width:350px'>ABCDEF\nGHIJKL</div>");
    let result = rt.evaluate(r#"(() => {
        const d = document.querySelector('div'), t = d.firstChild, r = document.createRange();
        r.setStart(t, 1); r.setEnd(t, 3);
        const part = r.getBoundingClientRect();
        r.collapse(true);
        const cursor = r.getClientRects();
        r.setStart(t, 3); r.setEnd(t, 11);
        const lines = r.getClientRects();
        const box = r.getBoundingClientRect();
        d.style.transform = 'translate(11px, 15px)';
        const moved = r.getBoundingClientRect();
        d.remove();
        const empty = r.getBoundingClientRect();
        return [part.width > 0 && part.width < 100, cursor.length, cursor[0].width,
            cursor[0].height > 0, lines.length, lines[1].width, lines[0].top < lines[2].top,
            box.left === lines[2].left, box.height > part.height,
            Math.round(moved.x-box.x), Math.round(moved.y-box.y), empty.width, r.getClientRects().length];
    })()"#).unwrap();
    assert_eq!(
        result,
        json!([true, 1, 0, true, 3, 0, true, true, true, 11, 15, 0, 0])
    );
}

#[cfg(feature = "render")]
#[test]
fn range_tracks_top_level_boxes_and_text_in_dom_order() {
    let mut rt = runtime("<!doctype html><main><span style='display:inline-block;width:60px;height:21px'>abc</span><b>def</b></main>");
    let result = rt
        .evaluate(
            r#"(() => {
        const main = document.querySelector('main'), r = new Range();
        r.selectNodeContents(main);
        const all = r.getClientRects();
        r.setStart(main.firstChild.firstChild, 1);
        r.setEnd(main.lastChild.firstChild, 2);
        const partial = r.getClientRects();
        return [all.length, all[0].width, all[1].width < all[0].width, partial.length,
            partial[0].width < all[1].width, partial[1].x > partial[0].x];
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!([4, 60, true, 2, true, true]));
}

#[test]
#[cfg(feature = "render")]
fn range_includes_boxes_below_boxless_ancestors() {
    let mut rt = runtime("<!doctype html><main><section style='display:contents'><div style='height:30px'>first</div><section style='display:contents'><div style='height:30px'>second</div></section></section></main>");
    let result = rt.evaluate(r#"(() => {
        const r = new Range();
        r.selectNodeContents(document.querySelector('main'));
        return [r.getBoundingClientRect().height, Array.from(r.getClientRects()).filter(b => b.height === 30).length];
    })()"#).unwrap();
    assert_eq!(result, json!([60, 2]));
}

#[test]
#[cfg(feature = "render")]
fn range_in_word_fallback_preserves_casing_expansions_and_carets() {
    let mut rt = runtime("<!doctype html><main style='font:16px monospace'><span style='display:inline-block;width:30px'></span><b style='text-transform:uppercase'>ßxy</b></main>");
    let result = rt.evaluate(r#"(() => {
        const t = document.querySelector('b').firstChild, r = new Range();
        r.setStart(t, 0);
        r.setEnd(t, 1);
        const first = r.getBoundingClientRect();
        r.collapse(false);
        const caret = r.getClientRects()[0];
        r.setEnd(t, 2);
        const second = r.getBoundingClientRect();
        return [first.width > second.width, second.width > 0, caret.width, Math.abs(caret.x - second.left) < 1];
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, 0, true]));
}

#[test]
fn range_offsets_are_converted_once_to_unsigned_longs() {
    let mut rt = runtime("<!doctype html><body></body>");
    let result = rt
        .evaluate(
            r#"(() => {
        const t = document.createTextNode('abc'), r = new Range();
        let calls = 0;
        r.selectNodeContents(t);
        r.setStart(t, {valueOf() { calls++; return 1.9; }});
        r.setEnd(t, 4294967298);
        const error = fn => { try { fn(); } catch(e) { return e.name; } };
        return [calls, r.startOffset, r.endOffset, error(() => r.setStart(t, -1)),
            error(() => r.setEnd(t, 1n)), error(() => r.setStart(t))];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!([1, 1, 2, "IndexSizeError", "TypeError", "TypeError"])
    );
}

#[cfg(feature = "render")]
#[test]
fn bounding_union_does_not_reenter_dom_rect_accessors() {
    let mut rt = runtime(
        "<!doctype html><main><div style='height:9px'></div><div style='height:19px'></div></main>",
    );
    let result = rt
        .evaluate(
            r#"(() => {
        const r = new Range();
        r.selectNodeContents(document.querySelector('main'));
        let calls = 0;
        Object.defineProperty(DOMRect.prototype, 'width', {get() { calls++; return 0; }});
        return [r.getBoundingClientRect().height, calls];
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!([28, 0]));
}

// Leaflet treats a missing createSVGRect as "no SVG support" and then has no
// vector renderer at all.
#[test]
fn svg_root_creates_detached_zero_rects() {
    let mut rt = runtime("<!doctype html><body></body>");
    let actual = rt
        .evaluate(
            r#"(() => {
        const make = tag => document.createElementNS('http://www.w3.org/2000/svg', tag);
        const svg = make('svg');
        const a = svg.createSVGRect();
        const b = svg.createSVGRect();
        a.width = 5;
        let illegal = false;
        try { SVGSVGElement.prototype.createSVGRect.call(make('g')); }
        catch (e) { illegal = e instanceof TypeError; }
        return [a instanceof DOMRect, a !== b, a.width, [b.x, b.y, b.width, b.height],
            'createSVGRect' in make('g'), illegal,
            String(SVGSVGElement.prototype.createSVGRect).includes('[native code]')];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([true, true, 5, [0, 0, 0, 0], false, true, true])
    );
}
