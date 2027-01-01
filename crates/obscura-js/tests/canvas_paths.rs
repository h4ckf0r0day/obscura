use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::Value;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><canvas id='c' width='160' height='80'></canvas>",
    ));
    runtime.run_page_init();
    runtime
}

const PIXEL_HELPERS: &str = r#"
    const c = document.getElementById('c');
    const x = c.getContext('2d');
    const ink = (draw, paint) => {
      x.setTransform(1,0,0,1,0,0);
      x.clearRect(0,0,160,80);
      x.fillStyle = '#fff';
      x.fillRect(0,0,160,80);
      x.fillStyle = '#f00';
      x.strokeStyle = '#f00';
      x.lineWidth = 2;
      x.beginPath();
      draw();
      if (paint === 'stroke') x.stroke();
      else if (paint) x.fill(paint);
      else x.fill();
      const d = x.getImageData(0,0,160,80).data;
      let k = 0;
      for (let i = 0; i < d.length; i += 4)
        if (d[i] > 200 && d[i+1] < 80 && d[i+2] < 80) k++;
      return k;
    };
"#;

fn value_ink(value: &Value, key: &str) -> i64 {
    value[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} is not an integer pixel count: {value}"))
}

#[test]
fn canvas_round_rect_arc_to_and_ellipse_paint_ink() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(&format!(
            r#"(() => {{
            {PIXEL_HELPERS}
            const arcToPath = () => {{
              x.moveTo(30, 20);
              x.arcTo(140, 20, 140, 60, 10);
              x.arcTo(140, 60, 20, 60, 10);
              x.arcTo(20, 60, 20, 20, 10);
              x.closePath();
            }};
            return {{
              roundRectFill: ink(() => x.roundRect(20, 20, 120, 40, 10)),
              arcToFill: ink(arcToPath),
              ellipseFill: ink(() => x.ellipse(80, 40, 30, 15, 0, 0, Math.PI * 2)),
              roundRectStroke: ink(() => x.roundRect(20, 20, 120, 40, 10), 'stroke'),
              arcToStroke: ink(arcToPath, 'stroke'),
              ellipseStroke: ink(() => x.ellipse(80, 40, 30, 15, 0, 0, Math.PI * 2), 'stroke'),
            }};
        }})()"#
        ))
        .unwrap();
    let round_rect = value_ink(&result, "roundRectFill");
    assert!((4000..=5000).contains(&round_rect), "roundRect fill ink: {result}");
    let arc_to = value_ink(&result, "arcToFill");
    assert!((4000..=5000).contains(&arc_to), "arcTo fill ink: {result}");
    let ellipse = value_ink(&result, "ellipseFill");
    assert!((1200..=1650).contains(&ellipse), "ellipse fill ink: {result}");
    for key in ["roundRectStroke", "arcToStroke", "ellipseStroke"] {
        let stroke = value_ink(&result, key);
        assert!(stroke > 200, "{key} ink: {result}");
    }
}

#[test]
fn canvas_round_rect_supports_radii_forms_and_clamping() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(&format!(
            r#"(() => {{
            {PIXEL_HELPERS}
            return {{
              squareClamped: ink(() => x.roundRect(0, 0, 40, 40, 100)),
              twoRadii: ink(() => x.roundRect(0, 0, 100, 40, [0, 20])),
              pointRadii: ink(() => x.roundRect(0, 0, 100, 40, {{ x: 10, y: 20 }})),
              threeRadii: ink(() => x.roundRect(0, 0, 100, 40, [10, 0, 20])),
              negativeRadius: ink(() => x.roundRect(0, 0, 100, 40, -5)),
              negativeWidth: ink(() => x.roundRect(0, 0, -100, 40, 10)),
              nonFinite: ink(() => x.roundRect(0, 0, 100, NaN, 10)),
            }};
        }})()"#
        ))
        .unwrap();
    let square = value_ink(&result, "squareClamped");
    assert!((1180..=1320).contains(&square), "clamped radii ink: {result}");
    let two = value_ink(&result, "twoRadii");
    assert!((3700..=3950).contains(&two), "two radii ink: {result}");
    let point = value_ink(&result, "pointRadii");
    assert!((3700..=3950).contains(&point), "point radii ink: {result}");
    let three = value_ink(&result, "threeRadii");
    assert!((3750..=4000).contains(&three), "three radii ink: {result}");
    for key in ["negativeRadius", "negativeWidth", "nonFinite"] {
        assert_eq!(value_ink(&result, key), 0, "{key} should paint nothing: {result}");
    }
}

#[test]
fn canvas_ellipse_honors_rotation_sweeps_and_transform() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(&format!(
            r#"(() => {{
            {PIXEL_HELPERS}
            return {{
              full: ink(() => x.ellipse(80, 40, 40, 10, 0, 0, Math.PI * 2)),
              rotated: ink(() => x.ellipse(80, 40, 40, 10, Math.PI / 4, 0, Math.PI * 2)),
              half: ink(() => x.ellipse(80, 40, 40, 20, 0, 0, Math.PI)),
              threeQuarters: ink(() => x.ellipse(80, 40, 40, 20, 0, 0, Math.PI / 2, true)),
              translated: ink(() => {{ x.translate(80, 40); x.ellipse(0, 0, 40, 10, 0, 0, Math.PI * 2); }}),
              negativeRadius: ink(() => x.ellipse(80, 40, -10, 10, 0, 0, Math.PI * 2)),
              nonFinite: ink(() => x.ellipse(80, 40, 10, 10, 0, 0, Infinity)),
            }};
        }})()"#
        ))
        .unwrap();
    let full = value_ink(&result, "full");
    assert!((1150..=1350).contains(&full), "full ellipse ink: {result}");
    let rotated = value_ink(&result, "rotated");
    assert!((1150..=1350).contains(&rotated), "rotated ellipse ink: {result}");
    let half = value_ink(&result, "half");
    assert!((1100..=1400).contains(&half), "half ellipse ink: {result}");
    let three_quarters = value_ink(&result, "threeQuarters");
    assert!((2150..=2400).contains(&three_quarters), "three-quarter ellipse ink: {result}");
    let translated = value_ink(&result, "translated");
    assert!((1150..=1350).contains(&translated), "translated ellipse ink: {result}");
    assert_eq!(value_ink(&result, "negativeRadius"), 0, "negative radius: {result}");
    assert_eq!(value_ink(&result, "nonFinite"), 0, "non-finite ellipse: {result}");
}

#[test]
fn canvas_arc_to_follows_spec_corners_and_degenerate_cases() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(&format!(
            r#"(() => {{
            {PIXEL_HELPERS}
            return {{
              roundedCorner: ink(() => {{
                x.moveTo(20, 20);
                x.arcTo(140, 20, 140, 60, 20);
                x.lineTo(140, 60);
                x.lineTo(20, 60);
                x.closePath();
              }}),
              zeroRadius: ink(() => {{
                x.moveTo(20, 20);
                x.arcTo(80, 20, 80, 60, 0);
                x.lineTo(80, 60);
                x.lineTo(20, 60);
                x.closePath();
              }}),
              collinear: ink(() => {{
                x.moveTo(20, 20);
                x.arcTo(50, 20, 80, 20, 10);
                x.lineTo(80, 20);
                x.lineTo(80, 60);
                x.lineTo(20, 60);
                x.closePath();
              }}),
              emptyPath: ink(() => x.arcTo(80, 40, 120, 40, 10)),
              negativeRadius: ink(() => {{
                x.moveTo(20, 20);
                x.arcTo(100, 20, 100, 60, -5);
              }}),
              nonFinite: ink(() => {{
                x.moveTo(20, 20);
                x.arcTo(NaN, 20, 100, 60, 10);
              }}),
            }};
        }})()"#
        ))
        .unwrap();
    let rounded = value_ink(&result, "roundedCorner");
    assert!((4550..=4850).contains(&rounded), "rounded corner ink: {result}");
    let zero = value_ink(&result, "zeroRadius");
    assert!((2300..=2500).contains(&zero), "zero radius ink: {result}");
    let collinear = value_ink(&result, "collinear");
    assert!((2300..=2500).contains(&collinear), "collinear ink: {result}");
    for key in ["emptyPath", "negativeRadius", "nonFinite"] {
        assert_eq!(value_ink(&result, key), 0, "{key} should paint nothing: {result}");
    }
}

#[test]
fn canvas_round_rect_clip_and_evenodd_respect_the_arcs() {
    let mut runtime = runtime();
    let result = runtime
        .evaluate(&format!(
            r#"(() => {{
            {PIXEL_HELPERS}
            const clipped = (() => {{
              x.save();
              x.setTransform(1,0,0,1,0,0);
              x.clearRect(0,0,160,80);
              x.fillStyle = '#fff';
              x.fillRect(0,0,160,80);
              x.beginPath();
              x.roundRect(10, 10, 60, 30, 10);
              x.clip();
              x.fillStyle = '#f00';
              x.fillRect(0, 0, 160, 80);
              const d = x.getImageData(0,0,160,80).data;
              let k = 0;
              for (let i = 0; i < d.length; i += 4)
                if (d[i] > 200 && d[i+1] < 80 && d[i+2] < 80) k++;
              x.restore();
              return k;
            }})();
            return {{
              clipped,
              evenOdd: ink(() => {{
                x.roundRect(10, 10, 100, 60, 10);
                x.roundRect(30, 25, 60, 30, 6);
              }}, 'evenodd'),
            }};
        }})()"#
        ))
        .unwrap();
    let clipped = value_ink(&result, "clipped");
    assert!((1600..=1800).contains(&clipped), "clipped ink: {result}");
    let even_odd = value_ink(&result, "evenOdd");
    assert!((3900..=4400).contains(&even_odd), "evenodd ink: {result}");
}
