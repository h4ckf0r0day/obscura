#![cfg(feature = "render")]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<!doctype html><canvas width=128 height=64></canvas>",
    ));
    rt.run_page_init();
    rt
}

#[test]
fn canvas_text_metrics_use_live_font_state_and_readonly_snapshots() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const c = document.querySelector('canvas').getContext('2d');
        c.font = '20px sans-serif';
        const m = c.measureText('Agjp');
        const width = Object.getOwnPropertyDescriptor(TextMetrics.prototype, 'width');
        const throws = fn => { try { fn(); } catch (e) { return e.name === 'TypeError'; } };
        const advance = s => c.measureText(s).width;
        const checks = [
            Object.prototype.toString.call(m) === '[object TextMetrics]',
            m instanceof TextMetrics, !width.set && width.get.call(m) === m.width,
            throws(() => width.get.call({})), throws(() => new TextMetrics()),
            throws(() => c.measureText()), throws(() => c.measureText(Symbol())),
            throws(() => c.measureText.call({}, 'x')),
            advance('WWWW') > advance('iiii') * 3,
            advance('AV') < advance('A') + advance('V'),
            advance('A\tV') === advance('A V'),
            advance('e\u0301') === advance('é'),
            m.actualBoundingBoxAscent > 0 && m.actualBoundingBoxDescent > 0
        ];
        c.save();
        c.direction = 'rtl';
        c.textAlign = 'start';
        c.textBaseline = 'top';
        const top = c.measureText('Agjp');
        c.scale(2, 3);
        checks.push(top.width === m.width && advance('Agjp') === m.width,
            top.alphabeticBaseline < 0, top.actualBoundingBoxLeft > m.actualBoundingBoxLeft);
        c.restore();
        checks.push(c.direction === 'inherit' && c.measureText('Agjp').alphabeticBaseline === 0);
        c.font = 'bold 20px sans-serif';
        checks.push(advance('Agjp') > m.width);
        return checks;
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!(vec![true; 18]));
}

#[test]
fn canvas_text_paints_antialiased_outlines_with_max_width_transform_and_clip() {
    let result = runtime()
        .evaluate(
            r#"(() => {
        const c = document.querySelector('canvas').getContext('2d');
        c.font = '40px sans-serif';
        function ink() {
            const data = c.getImageData(0, 0, 128, 64).data;
            let count = 0, faint = 0, left = 128, right = -1;
            for (let i = 0; i < data.length; i += 4) {
                const alpha = data[i+3];
                if (!alpha) continue;
                const x = i/4 % 128;
                left = Math.min(x, left); right = Math.max(x, right);
                count++;
                if (alpha < 255) faint++;
            }
            c.clearRect(0, 0, 128, 64);
            return {count, faint, left, right};
        }
        c.fillText(' ', 5, 45);
        const space = ink();
        c.fillText('O', 5, 45);
        const full = ink();
        c.strokeText('O', 5, 45);
        const outline = ink();
        c.fillText('O', 5, 45, 10);
        const fitted = ink();
        c.save();
        c.beginPath(); c.rect(42, 0, 15, 64); c.clip();
        c.translate(35, 0);
        c.fillText('O', 5, 45);
        c.restore();
        const clip = ink();
        c.fillText('O', 5, 45, 0);
        const invalid = ink();
        return [space.count === 0, full.count > 0, full.faint > 0,
                outline.count > 0 && outline.count !== full.count,
                fitted.count > 0 && fitted.right <= 15 && fitted.right < full.right,
                clip.count > 0 && clip.left >= 42 && clip.right < 57, invalid.count === 0];
    })()"#,
        )
        .unwrap();
    assert_eq!(result, json!(vec![true; 7]));
}

#[test]
fn canvas_logical_alignment_inherits_direction_and_font_sizes_freeze_on_assignment() {
    let result = runtime().evaluate(r#"(() => {
        const canvas = document.querySelector('canvas'), ctx = canvas.getContext('2d');
        const measure = () => ctx.measureText('Agjp');
        ctx.font = '20px sans-serif';
        ctx.textAlign = 'start';
        canvas.style.direction = 'ltr';
        const left = measure();
        canvas.style.direction = 'rtl';
        const right = measure();
        ctx.textAlign = 'end';
        const end = measure();
        ctx.textAlign = 'start';
        ctx.direction = 'ltr';
        const explicit = measure();
        canvas.style.fontSize = '30px';
        ctx.font = '1em sans-serif';
        const em = measure().width;
        canvas.style.fontSize = '20px';
        const saved = measure().width;
        ctx.font = '150% sans-serif';
        const percent = measure().width;
        ctx.font = 'nonsense';
        return [
            Math.abs(right.actualBoundingBoxLeft-left.actualBoundingBoxLeft-left.width) < .01,
            end.actualBoundingBoxRight === left.actualBoundingBoxRight,
            explicit.actualBoundingBoxLeft === left.actualBoundingBoxLeft,
            Math.abs(em-left.width*1.5) < .01,
            saved === em, percent === em, ctx.font, measure().width === em
        ];
    })()"#).unwrap();
    assert_eq!(result, json!([true,true,true,true,true,true,"30px sans-serif",true]));
}

#[test]
fn canvas_single_face_tracks_late_direction_and_font_rules() {
    let got = runtime().evaluate(r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        ctx.font = '20px Arial';
        const first = ctx.measureText('AV 30');
        const style = document.createElement('style');
        style.textContent = 'body { direction: rtl }';
        document.head.appendChild(style);
        const right = ctx.measureText('AV 30');
        style.textContent = "@font-face {font-family:Arial;src:local('Liberation Mono')}";
        const mono = ctx.measureText('WW').width === ctx.measureText('ii').width;
        style.remove();
        const last = ctx.measureText('AV 30');
        return [right.width === first.width,
                Math.abs(right.actualBoundingBoxLeft - first.actualBoundingBoxLeft - first.width) < .01,
                mono, last.actualBoundingBoxLeft === first.actualBoundingBoxLeft,
                last.width === first.width];
    })()"#).unwrap();
    assert_eq!(got, json!([true, true, true, true, true]));
}

#[test]
fn detached_canvas_refreshes_fonts_after_stylesheet_changes() {
    let got = runtime()
        .evaluate(
            r#"(() => {
            const source = document.createElement('canvas');
            const ctx = source.getContext('2d');
            ctx.font = '20px Alias';
            const mono = () => ctx.measureText('WW').width === ctx.measureText('ii').width;
            const before = mono();
            const style = document.createElement('style');
            style.textContent = "@font-face {font-family:Alias;src:local('Liberation Mono')}";
            document.head.appendChild(style);
            const styled = mono();
            style.remove();
            const restored = mono();
            source.style.direction = 'rtl';
            document.body.appendChild(source);
            return [before, styled, restored, ctx.measureText('WW').actualBoundingBoxLeft > 20];
        })()"#,
        )
        .unwrap();
    assert_eq!(got, json!([false, true, false, true]));
}

#[test]
fn canvas_spacing_changes_advances_ink_and_saved_state() {
    let mut rt = runtime();
    let result = rt.evaluate(r#"(() => {
        const canvas = document.querySelector("canvas");
        const c = canvas.getContext("2d");
        c.font = "20px sans-serif";
        const measure = t => c.measureText(t).width;
        const width = measure("X Y");
        const paint = () => {
            c.clearRect(0, 0, 128, 64);
            c.fillText("X Y", 0, 32);
            const data = c.getImageData(0, 0, 128, 64).data;
            let right = -1;
            for (let i = 3; i < data.length; i += 4) {
                if (data[i]) right = Math.max(right, (i >> 2) % 128);
            }
            return right;
        };
        const right = paint();
        c.save();
        c.letterSpacing = "4px";
        c.wordSpacing = "0.5em";
        c.wordSpacing = "30%";
        const delta = measure("X Y") - width;
        const shift = paint() - right;
        const saved = [c.letterSpacing, c.wordSpacing];
        c.restore();
        return [right > 0, Math.abs(delta - 22) < 0.01, shift === 18,
            saved, c.letterSpacing, c.wordSpacing, measure("X Y") === width];
    })()"#).unwrap();
    assert_eq!(result, json!([true, true, true, ["4px","0.5em"], "0px","0px", true]));
}

#[test]
fn solid_glyph_coverage_matches_the_constant_gradient_painter() {
    let mut rt = runtime();
    let value = rt.evaluate(r#"(() => {
        function pixels(useGradient) {
            const c = document.createElement('canvas');
            c.width = 140; c.height = 56;
            const ctx = c.getContext('2d');
            ctx.fillStyle = '#6a847955';
            ctx.fillRect(36, 8, 49, 32);
            ctx.beginPath(); ctx.rect(6, 0, 112, 51); ctx.clip();
            ctx.font = '21px sans-serif';
            for (const color of ['#475ab8', '#475ab8', '#e0413413', '#00000001']) {
                const g = ctx.createLinearGradient(0, 0, 93, 51);
                g.addColorStop(0, color); g.addColorStop(1, color);
                ctx.fillStyle = ctx.strokeStyle = useGradient ? g : color;
                ctx.globalAlpha = .68;
                ctx.fillText('Quartz AV 29', -2.4, 23.2);
                ctx.strokeText('Quartz AV 29', 3.2, 45.4);
            }
            return ctx.getImageData(0, 0, c.width, c.height).data;
        }
        const solid = pixels(false), gradient = pixels(true);
        return solid.some(x => x) && solid.every((x,i) => x === gradient[i]);
    })()"#).unwrap();
    assert_eq!(value, json!(true));
}
