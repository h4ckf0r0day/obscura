use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<canvas width='16' height='16'></canvas>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn canvas_transform_composes_and_returns_independent_snapshots() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const matrix = () => {
            const {a,b,c,d,e,f} = ctx.getTransform();
            return [a,b,c,d,e,f];
        };
        ctx.translate(4, 5);
        ctx.save();
        ctx.scale(2, 3);
        ctx.transform(1, 2, 3, 4, 5, 6);
        ctx.translate(Infinity, 0);
        ctx.setTransform(1, 0, 0, NaN, 0, 0);
        const m = ctx.getTransform(), point = m.transformPoint({x:1,y:1});
        m.m41 = 99;
        const composed = matrix();
        ctx.restore();
        const restored = matrix();
        ctx.setTransform({m11:2, m22:4, e:8});
        const copied = ctx.getTransform();
        ctx.setTransform(copied);
        copied.a = 100;
        let conflict = false;
        try { ctx.setTransform({a:1,m11:2}); } catch (e) { conflict = e instanceof TypeError; }
        const after = matrix(), local = ctx.getTransform().inverse().transformPoint({x:10,y:8});
        ctx.setTransform();
        const reset = ctx.getTransform().isIdentity;
        ctx.translate(7, 8);
        ctx.save();
        ctx.canvas.width = 16;
        ctx.restore();
        return [m instanceof DOMMatrix, composed, [point.x, point.y], restored, conflict,
                after, [local.x,local.y], reset, ctx.getTransform().isIdentity];
    })()"#).unwrap(), json!([
        true, [2,6,6,12,14,23], [22,41], [1,0,0,1,4,5], true,
        [2,0,0,4,8,0], [1,2], true, true
    ]));
}

#[test]
fn dom_matrix_aliases_share_slots_without_invoking_author_accessors() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        ctx.setTransform(2, 0, 0, 3, 4, 5);
        const matrix = ctx.getTransform(), saved = DOMMatrixReadOnly.fromMatrix(matrix);
        const trap = {get(){ throw Error('getter'); }, set(){ throw Error('setter'); }};
        Object.defineProperty(matrix, 'a', trap);
        Object.defineProperty(saved, 'm41', trap);
        matrix.m11 = 7;
        const moved = saved.translate(2, 3);
        matrix.m13 = -0;
        const signed = matrix.is2D && Object.is(matrix.m13, -0);
        matrix.m13 = 2;
        matrix.m13 = 0;
        return [matrix.m11, ctx.getTransform().a, saved.e, moved.e, moved.f, signed,
                matrix.is2D, moved instanceof DOMMatrix, saved instanceof DOMMatrix];
    })()"#).unwrap();
    assert_eq!(actual, json!([7, 2, 4, 8, 14, true, false, true, false]));
}

#[test]
fn dom_matrix_inversion_and_composition_preserve_3d_coordinates() {
    let mut runtime = runtime();
    let actual = runtime.evaluate(r#"(() => {
        const m = new DOMMatrix().translate(1, 2, 3).scale(2, 3, 4).rotate(90);
        const p = m.transformPoint({x:1, y:2, z:3});
        const restored = m.inverse().transformPoint(p);
        const copy = m.toFloat64Array();
        copy[14] = 0;
        const left = m.preMultiplySelf({a:2});
        const singular = new DOMMatrix().scale(1, 0).invertSelf();
        return [Math.round(p.x), Math.round(p.y), p.z,
                Math.abs(restored.x - 1) < 1e-9 && Math.abs(restored.y - 2) < 1e-9,
                restored.z, left === m, m.e, m.m43, m.is2D, singular.is2D,
                singular.toFloat32Array().every(Number.isNaN),
                singular.toFloat64Array().every(Number.isNaN)];
    })()"#).unwrap();
    assert_eq!(actual, json!([-3, 5, 15, true, 3, true, 2, 3, false, false, true, true]));
}

#[test]
fn canvas_rotates_rectangles_and_captures_path_coordinates_when_added() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const alpha = (x,y) => ctx.getImageData(x,y,1,1).data[3];
        ctx.save();
        ctx.translate(8,8);
        ctx.rotate(Math.PI/4);
        ctx.fillRect(-4,-4,8,8);
        ctx.rect(-2,-2,4,4);
        ctx.restore();
        const diamond = [alpha(8,8),alpha(8,4),alpha(4,4),alpha(0,0)];
        ctx.save();
        ctx.clip();
        ctx.clearRect(0,0,16,16);
        ctx.restore();
        const clipped = [alpha(8,8),alpha(8,4),alpha(5,6)];
        ctx.clearRect(0,0,16,16);
        ctx.beginPath();
        ctx.translate(12,3);
        ctx.scale(-2,2);
        ctx.rect(1,1,2,2);
        ctx.resetTransform();
        ctx.fill();
        ctx.beginPath();
        ctx.moveTo(1,1);
        ctx.translate(4,0);
        ctx.lineTo(1,1);
        ctx.lineTo(1,5);
        ctx.fill();
        ctx.setTransform(0,0,0,1,0,0);
        ctx.fillRect(0,0,16,16);
        return [diamond,clipped,alpha(7,6),alpha(2,4),alpha(3,1),alpha(11,6),alpha(0,0)];
    })()"#).unwrap(), json!([[255,255,0,0],[0,255,255],255,0,255,0,0]));
}

#[test]
fn canvas_image_sampling_and_pixel_writes_use_distinct_coordinate_spaces() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const source = document.createElement('canvas');
        source.width = 2; source.height = 1;
        const src = source.getContext('2d');
        src.fillStyle = 'red'; src.fillRect(0,0,1,1);
        src.fillStyle = 'blue'; src.fillRect(1,0,1,1);
        ctx.translate(10,4);
        ctx.rotate(Math.PI/2);
        ctx.scale(2,2);
        ctx.drawImage(source,1,1);
        ctx.drawImage(source,1,0,1,1,1,3,1,1);
        ctx.putImageData(src.getImageData(0,0,1,1),0,0);
        const pixel = (x,y) => Array.from(ctx.getImageData(x,y,1,1).data);
        return [pixel(0,0), pixel(6,6), pixel(7,9), pixel(2,7), pixel(1,1)];
    })()"#).unwrap(), json!([
        [255,0,0,255],[255,0,0,255],[0,0,255,255],[0,0,255,255],[0,0,0,0]
    ]));
}

#[test]
fn canvas_scales_strokes_and_clips_large_transformed_segments() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const alpha = (x,y) => ctx.getImageData(x,y,1,1).data[3];
        ctx.save();
        ctx.translate(8,8);
        ctx.scale(2,2);
        ctx.lineWidth = 2;
        ctx.arc(0,0,3,0,2*Math.PI);
        ctx.stroke();
        ctx.restore();
        const ring = [alpha(8,8),alpha(8,2),alpha(13,8),alpha(0,0)];
        ctx.clearRect(0,0,16,16);
        ctx.beginPath();
        ctx.translate(4,4);
        ctx.scale(2,2);
        ctx.moveTo(-1e5,0);
        ctx.lineTo(1e5,0);
        ctx.stroke();
        ctx.resetTransform();
        ctx.lineWidth = 2;
        ctx.strokeRect(4,9,6,4);
        return [ring,alpha(1,3),alpha(1,4),alpha(1,5),alpha(3,10),alpha(6,11)];
    })()"#).unwrap(), json!([[0,255,255,0],255,255,0,255,0]));
}
