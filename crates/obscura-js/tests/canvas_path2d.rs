use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<canvas id='canvas' width='20' height='20'></canvas>",
    ));
    runtime.run_page_init();
    runtime
}

#[test]
fn path2d_curves_draw_through_stroke_and_fill() {
    let mut runtime = runtime();
    let evaluated = runtime
        .evaluate(
            r#"(() => {
            const ctx = document.getElementById('canvas').getContext('2d');
            const pixel = (x, y) => Array.from(ctx.getImageData(x, y, 1, 1).data);

            const curve = new Path2D();
            curve.moveTo(1, 10);
            curve.bezierCurveTo(5, 0, 15, 20, 19, 10);
            ctx.strokeStyle = '#ff0000';
            ctx.lineWidth = 1;
            ctx.stroke(curve);
            let curvePixels = 0;
            const stroked = ctx.getImageData(0, 0, 20, 20).data;
            for (let i = 3; i < stroked.length; i += 4) if (stroked[i]) curvePixels++;

            const shape = new Path2D();
            shape.moveTo(2, 2);
            shape.lineTo(18, 2);
            shape.quadraticCurveTo(18, 18, 2, 18);
            shape.closePath();
            ctx.fillStyle = '#00ff00';
            ctx.fill(shape);
            const filled = pixel(9, 9);

            ctx.beginPath();
            ctx.moveTo(1, 5);
            ctx.quadraticCurveTo(10, 0, 19, 5);
            ctx.strokeStyle = '#0000ff';
            ctx.stroke();
            let directCurvePixels = 0;
            const direct = ctx.getImageData(8, 0, 5, 6).data;
            for (let i = 3; i < direct.length; i += 4) {
                if (direct[i] === 255 && direct[i - 1] === 255 && direct[i - 2] === 0) directCurvePixels++;
            }

            return {
                bezierType: typeof curve.bezierCurveTo,
                quadraticType: typeof curve.quadraticCurveTo,
                curvePixels,
                filled,
                directCurvePixels,
            };
        })()"#,
        )
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(&evaluated).unwrap();
    assert!(value["curvePixels"].as_u64().unwrap() > 10);
    assert_eq!(value["bezierType"], json!("function"));
    assert_eq!(value["quadraticType"], json!("function"));
    assert_eq!(value["filled"], json!([0, 255, 0, 255]));
    assert!(value["directCurvePixels"].as_u64().unwrap() > 0);
}
