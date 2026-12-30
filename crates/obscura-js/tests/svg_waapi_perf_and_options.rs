use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn svg_geometry_element_get_total_length_and_point_at_length() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        const NS = "http://www.w3.org/2000/svg";
        const mk = (tag, attrs) => {
            const el = document.createElementNS(NS, tag);
            for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
            return el;
        };

        const line = mk("line", { x1: 0, y1: 0, x2: 30, y2: 40 });
        const lineMid = line.getPointAtLength(25);

        const rect = mk("rect", { x: 10, y: 20, width: 100, height: 50 });
        const rectEnd = rect.getPointAtLength(999);

        const roundedRect = mk("rect", { x: 0, y: 0, width: 100, height: 40, rx: 10 });

        const circle = mk("circle", { cx: 50, cy: 50, r: 10 });
        const circleQuarter = circle.getPointAtLength((Math.PI * 10) / 2);

        const ellipse = mk("ellipse", { cx: 0, cy: 0, rx: 20, ry: 10 });
        const polyline = mk("polyline", { points: "0,0 10,0 10,10" });
        const polygon = mk("polygon", { points: "0,0 3,0 3,4" });

        // Path exercising M, L, H, V, C, S, Q, T, compact A flags ("01"), and Z.
        const path = mk("path", { d: "M 0 0 L 10 0 h 10 v 10 c 0 5 5 10 10 10 s 10 -5 10 -10 q 5 -5 10 0 t 10 0 a 5 5 0 0110 0 z" });
        const pathStart = path.getPointAtLength(-5);
        const pathLen = path.getTotalLength();
        const pathEnd = path.getPointAtLength(pathLen + 50);

        return {
            lineLen: Math.round(line.getTotalLength() * 1000) / 1000,
            lineMidX: Math.round(lineMid.x * 1000) / 1000,
            lineMidY: Math.round(lineMid.y * 1000) / 1000,
            lineMidIsPoint: lineMid instanceof DOMPoint,
            rectLen: Math.round(rect.getTotalLength() * 1000) / 1000,
            rectEndX: Math.round(rectEnd.x * 1000) / 1000,
            rectEndY: Math.round(rectEnd.y * 1000) / 1000,
            roundedRectLenNear: Math.abs(roundedRect.getTotalLength() - (200 + 2 * Math.PI * 10)) < 0.05,
            circleLen: Math.round(circle.getTotalLength() * 100) / 100,
            circleQuarterX: Math.round(circleQuarter.x * 100) / 100,
            circleQuarterY: Math.round(circleQuarter.y * 100) / 100,
            ellipseLenPositive: ellipse.getTotalLength() > 95 && ellipse.getTotalLength() < 98,
            polylineLen: Math.round(polyline.getTotalLength() * 1000) / 1000,
            polygonLen: Math.round(polygon.getTotalLength() * 1000) / 1000,
            pathLenPositive: pathLen > 120,
            pathStartX: pathStart.x,
            pathStartY: pathStart.y,
            pathEndX: Math.round(pathEnd.x * 100) / 100,
            pathEndY: Math.round(pathEnd.y * 100) / 100,
        };
    })()"#,
        )
        .expect("SVGGeometryElement length APIs must evaluate cleanly");

    // Rounded rect perimeter = 2*(80 + 20) + 2*pi*10 = 262.83
    // Circle perimeter = 2*pi*10 = 62.83; quarter clockwise from (60,50) is (50,60)
    assert_eq!(
        result,
        json!({
            "lineLen": 50,
            "lineMidX": 15,
            "lineMidY": 20,
            "lineMidIsPoint": true,
            "rectLen": 300,
            "rectEndX": 10,
            "rectEndY": 20,
            "roundedRectLenNear": true,
            "circleLen": 62.83,
            "circleQuarterX": 50,
            "circleQuarterY": 60,
            "ellipseLenPositive": true,
            "polylineLen": 20,
            "polygonLen": 12,
            "pathLenPositive": true,
            "pathStartX": 0,
            "pathStartY": 0,
            "pathEndX": 0,
            "pathEndY": 0
        })
    );
}

#[test]
fn waapi_css_animation_transition_and_set_keyframes() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        const div = document.createElement("div");
        const effect = new KeyframeEffect(div, [{ opacity: 0 }, { opacity: 1 }], { duration: 200 });
        effect.setKeyframes([{ opacity: 0.25 }, { opacity: 0.75 }]);
        const updated = effect.getKeyframes();
        effect.setKeyframes(null);
        const cleared = effect.getKeyframes();

        const cssAnim = new CSSAnimation(effect, document.timeline, "fade-in");
        const cssTrans = new CSSTransition(effect, document.timeline, "opacity");

        return {
            updatedOpacities: updated.map(k => k.opacity),
            clearedCount: cleared.length,
            cssAnimIsAnimation: cssAnim instanceof Animation,
            cssAnimName: cssAnim.animationName,
            cssTransIsAnimation: cssTrans instanceof Animation,
            cssTransProp: cssTrans.transitionProperty,
            globalsExist: typeof CSSAnimation === "function" && typeof CSSTransition === "function",
        };
    })()"#,
        )
        .expect("WAAPI CSSAnimation, CSSTransition, and setKeyframes must work");

    assert_eq!(
        result,
        json!({
            "updatedOpacities": [0.25, 0.75],
            "clearedCount": 0,
            "cssAnimIsAnimation": true,
            "cssAnimName": "fade-in",
            "cssTransIsAnimation": true,
            "cssTransProp": "opacity",
            "globalsExist": true
        })
    );
}

#[test]
fn non_select_element_options_expando_and_performance_timing_globals() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(
            r#"(() => {
        "use strict";
        const video = document.createElement("video");
        video.options = { autoplay: true, muted: true };
        const div = document.createElement("div");
        div.options = "custom";

        const select = document.createElement("select");
        const opt = document.createElement("option");
        opt.value = "a";
        select.appendChild(opt);
        select.options = "ignored";

        let resErr = "";
        try { new PerformanceResourceTiming(); } catch (e) { resErr = `${e.name}: ${e.message}`; }
        let navErr = "";
        try { new PerformanceNavigationTiming(); } catch (e) { navErr = `${e.name}: ${e.message}`; }

        return {
            videoAutoplay: video.options.autoplay,
            divOptions: div.options,
            selectOptionsLen: select.options.length,
            perfResIsEntry: Object.getPrototypeOf(PerformanceResourceTiming.prototype) === PerformanceEntry.prototype,
            perfNavIsRes: Object.getPrototypeOf(PerformanceNavigationTiming.prototype) === PerformanceResourceTiming.prototype,
            resErr,
            navErr,
        };
    })()"#,
        )
        .expect("Element.options setter and Performance*Timing globals must work");

    assert_eq!(
        result,
        json!({
            "videoAutoplay": true,
            "divOptions": "custom",
            "selectOptionsLen": 1,
            "perfResIsEntry": true,
            "perfNavIsRes": true,
            "resErr": "TypeError: Illegal constructor",
            "navErr": "TypeError: Illegal constructor"
        })
    );
}
