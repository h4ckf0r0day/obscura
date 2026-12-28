use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<canvas width='1' height='1'></canvas>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn canvas_rgb_colors_clamp_components_before_painting() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx=document.querySelector('canvas').getContext('2d');
        return ['rgba(12,34,56,255)','rgba(12,34,56,1)',
            'rgba(255,0,0,.5)','rgba(12,34,56,-1)',
            'rgba(12,34,56,150%)','rgba(255,0,0,50%)',
            'rgb(300,34,56)','rgb(-1,34,56)',
            'rgba(100%,0%,0%,50%)','rgba(255,0,0,5e-1)'].map(color=>{
            ctx.clearRect(0,0,1,1);ctx.fillStyle=color;ctx.fillRect(0,0,1,1);
            return Array.from(ctx.getImageData(0,0,1,1).data);
        });
    })()"#).unwrap(), json!([
        [12,34,56,255],[12,34,56,255],[255,0,0,128],[0,0,0,0],
        [12,34,56,255],[255,0,0,128],[255,34,56,255],[0,34,56,255],
        [255,0,0,128],[255,0,0,128]
    ]));
}

#[test]
fn canvas_composites_straight_pixels_with_source_and_destination_alpha() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx=document.querySelector('canvas').getContext('2d'),out=[];
        const pixel=()=>out.push(Array.from(ctx.getImageData(0,0,1,1).data));
        ctx.fillStyle='blue';ctx.fillRect(0,0,1,1);
        ctx.fillStyle='rgba(255,0,0,.5)';ctx.fillRect(0,0,1,1);pixel();
        ctx.clearRect(0,0,1,1);ctx.globalCompositeOperation='multiply';
        ctx.fillRect(0,0,1,1);pixel();
        ctx.globalCompositeOperation='source-over';ctx.clearRect(0,0,1,1);
        ctx.globalAlpha=.5;ctx.fillStyle='red';ctx.fillRect(0,0,1,1);pixel();
        ctx.globalAlpha=1;ctx.fillStyle='transparent';ctx.fillRect(0,0,1,1);pixel();
        ctx.clearRect(0,0,1,1);ctx.fillStyle='white';ctx.fillRect(0,0,1,1);
        ctx.globalCompositeOperation='multiply';ctx.fillStyle='red';ctx.fillRect(0,0,1,1);pixel();
        ctx.clearRect(0,0,1,1);ctx.globalCompositeOperation='source-over';
        const image=ctx.createImageData(1,1);image.data.set([0,0,255,128]);ctx.putImageData(image,0,0);
        ctx.fillStyle='rgba(255,0,0,.5)';ctx.fillRect(0,0,1,1);pixel();
        return out;
    })()"#).unwrap(),json!([
        [128,0,127,255],[255,0,0,128],[255,0,0,128],
        [255,0,0,128],[255,0,0,255],[170,0,85,192]
    ]));
}

#[test]
fn canvas_hsl_colors_parse_comma_space_and_angle_forms() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx=document.querySelector('canvas').getContext('2d');
        const pixel=color=>{
            ctx.clearRect(0,0,1,1);ctx.fillStyle=color;ctx.fillRect(0,0,1,1);
            return Array.from(ctx.getImageData(0,0,1,1).data);
        };
        return [
            pixel('hsl(120 100% 50%)'),
            pixel('hsl(120, 100%, 50%)'),
            pixel('hsla(120, 100%, 50%, .5)'),
            pixel('hsl(120 100% 50% / 50%)'),
            pixel('hsl(0 100% 50%)'),
            pixel('hsl(240, 100%, 50%)'),
            pixel('hsl(0.5turn 100% 50%)'),
            pixel('hsl(200grad 100% 50%)'),
        ];
    })()"#).unwrap(), json!([
        [0,255,0,255],[0,255,0,255],[0,255,0,128],[0,255,0,128],
        [255,0,0,255],[0,0,255,255],[0,255,255,255],[0,255,255,255]
    ]));
}

#[test]
fn canvas_hsl_rejects_javascript_numeric_literals() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const ctx=document.querySelector('canvas').getContext('2d');
        const pixel=color=>{
            ctx.clearRect(0,0,1,1);ctx.fillStyle=color;ctx.fillRect(0,0,1,1);
            return Array.from(ctx.getImageData(0,0,1,1).data);
        };
        return [
            pixel('hsl(0x78 100% 50%)'),
            pixel('hsl(0b1111000, 100%, 50%)'),
            pixel('hsl(0o170 100% 50%)'),
            pixel('hsla(120, 100%, 50%, 0x1)'),
        ];
    })()"#).unwrap(), json!([
        [0,0,0,255],[0,0,0,255],[0,0,0,255],[0,0,0,255]
    ]));
}
