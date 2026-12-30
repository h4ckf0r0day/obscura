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
fn canvas_solid_spans_match_per_pixel_blends_across_clip_and_byte_edges() {
    let result = runtime().evaluate(r#"(() => {
        const canvas = document.querySelector('canvas');
        const g = canvas.getContext('2d');
        function draw(mode, gradient, color) {
            canvas.width = 37; canvas.height = 5;
            g.fillStyle = 'rgba(22,51,199,.75)';
            g.fillRect(0,0,37,5);
            const strip = g.createImageData(4,1);
            strip.data.set([11,100,66,32,11,100,66,32,11,100,66,91,0,0,0,0]);
            g.putImageData(strip,13,2);
            g.beginPath(); g.rect(1,1,35,3); g.clip();
            g.globalCompositeOperation = mode;
            g.globalAlpha = .71;
            if (gradient) {
                const flat = g.createLinearGradient(0,0,37,0);
                flat.addColorStop(0,color); flat.addColorStop(1,color);
                g.fillStyle = flat;
            } else g.fillStyle = color;
            g.fillRect(3,0,29,3);
            return g.getImageData(0,0,37,5).data;
        }
        for (const mode of ['source-over','source-in','source-out','destination-in',
            'destination-atop','copy','overlay','soft-light','hue','multiply']) {
            for (const color of ['rgba(189,51,25,.5)','transparent']) {
                const solid = draw(mode,false,color), reference = draw(mode,true,color);
                if (solid.some((v,i) => v !== reference[i])) return [mode,color];
            }
        }
        return true;
    })()"#).unwrap();
    assert_eq!(result, json!(true));
}

#[test]
fn canvas_mixed_channel_results_match_per_pixel_blends() {
    let result = runtime().evaluate(r#"(() => {
        const c = document.querySelector('canvas');
        c.width = 263; c.height = 6;
        const g = c.getContext('2d'), im = g.createImageData(c.width,c.height);
        for (let i=0;i<im.data.length;i++) im.data[i]=(i*37+(i>>6)*71)&255;
        const flat = g.createLinearGradient(0,0,c.width,0);
        flat.addColorStop(0,'#11f092bd'); flat.addColorStop(1,'#11f092bd');
        function draw(mode,style) {
            g.putImageData(im,0,0);
            g.globalCompositeOperation=mode; g.globalAlpha=.71; g.fillStyle=style;
            g.fillRect(2,0,c.width-3,c.height);
            return g.getImageData(0,0,c.width,c.height).data;
        }
        for (const mode of ['multiply','screen','overlay','darken','lighten','color-dodge',
            'color-burn','hard-light','soft-light','difference','exclusion']) {
            const fast=draw(mode,'#11f092bd'), scalar=draw(mode,flat);
            if (fast.some((v,i)=>v!==scalar[i])) return mode;
        }
        return true;
    })()"#).unwrap();
    assert_eq!(result, json!(true));
}

#[test]
fn canvas_copy_clears_only_inside_clip_and_preserves_valid_state() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const c=document.querySelector('canvas');
        c.width=4;
        const g=c.getContext('2d');
        g.fillStyle='red'; g.fillRect(0,0,4,1);
        g.beginPath(); g.rect(1,0,2,1); g.clip();
        g.globalAlpha=0.5; g.globalAlpha=1.1; g.globalAlpha=NaN;
        g.globalCompositeOperation='copy'; g.globalCompositeOperation='bogus';
        g.fillStyle='blue'; g.fillRect(1,0,1,1);
        const result=[g.globalAlpha,g.globalCompositeOperation,Array.from(g.getImageData(0,0,4,1).data)];
        g.fillStyle='transparent'; g.fillRect(1,0,1,1);
        return [...result,Array.from(g.getImageData(1,0,1,1).data)];
    })()"#).unwrap(),json!([0.5,"copy",[255,0,0,255,0,0,255,128,0,0,0,0,255,0,0,255],[0,0,0,0]]));
}

#[test]
fn canvas_blends_separable_and_nonseparable_channels() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const g=document.querySelector('canvas').getContext('2d');
        return ['screen','difference','hue','saturation','color','luminosity'].map(mode=>{
            g.globalCompositeOperation='source-over';
            g.fillStyle='rgb(64,64,64)';g.fillRect(0,0,1,1);
            g.globalCompositeOperation=mode;
            g.fillStyle='rgb(192,192,192)';g.fillRect(0,0,1,1);
            return [g.globalCompositeOperation,...g.getImageData(0,0,1,1).data];
        });
    })()"#).unwrap(),json!([["screen",208,208,208,255],["difference",128,128,128,255],
        ["hue",64,64,64,255],["saturation",64,64,64,255],["color",64,64,64,255],
        ["luminosity",192,192,192,255]]));
}

#[test]
fn canvas_interpolates_premultiplied_color_and_restores_smoothing() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const c=document.querySelector('canvas'),src=document.createElement('canvas');
        src.width=2;src.height=1;c.width=4;
        const g=c.getContext('2d'),s=src.getContext('2d');
        s.fillStyle='red';s.fillRect(0,0,1,1);
        g.save();g.imageSmoothingEnabled=false;g.drawImage(src,0,0,4,1);
        const left=Array.from(g.getImageData(1,0,1,1).data);
        g.restore();g.clearRect(0,0,4,1);g.drawImage(src,0,0,4,1);
        return [left,g.imageSmoothingEnabled,Array.from(g.getImageData(1,0,2,1).data)];
    })()"#).unwrap(),json!([[255,0,0,255],true,[255,0,0,191,255,0,0,64]]));
}

#[cfg(feature = "render")]
#[tokio::test]
async fn draw_image_reads_decoded_png_with_translucent_color() {
    let mut runtime = runtime();
    let result = runtime.evaluate_for_cdp(r#"(async () => {
        const image = new Image();
        image.src='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAACCAYAAACZgbYnAAAAEklEQVR4nGM4ocHVwCAS8MEBAA74Aw89gdiZAAAAAElFTkSuQmCC';
        await image.decode();
        const ctx=document.querySelector('canvas').getContext('2d');
        ctx.drawImage(image,0,0);
        return Array.from(ctx.getImageData(0,0,1,1).data);
    })()"#, true, true).await.unwrap().value.unwrap();
    assert_eq!(result, json!([200,40,10,128]));
}

#[test]
fn offscreen_canvas_is_a_persistent_draw_image_source() {
    let got = runtime().evaluate(r#"(() => {
        const source = new OffscreenCanvas(2, 1);
        const ctx = source.getContext('2d');
        const dest = document.querySelector('canvas').getContext('2d');
        ctx.fillStyle = '#1050aa';
        ctx.fillRect(1, 0, 1, 1);
        dest.drawImage(source, 1,0,1,1, 0,0,1,1);
        const before = Array.from(dest.getImageData(0,0,1,1).data);
        source.width = 2;
        dest.globalCompositeOperation = 'copy';
        dest.drawImage(source, -1, 0);
        const after = Array.from(dest.getImageData(0,0,1,1).data);
        let rejected = 0;
        for (const bad of [-1, NaN, Infinity, 2**53]) {
            try { source.width = bad; }
            catch (e) { if (e instanceof TypeError) rejected++; }
        }
        return [ctx.canvas === source, ctx === source.getContext('2d'),
            source.width, before, after, rejected];
    })()"#).unwrap();
    assert_eq!(got, json!([true, true, 2, [16,80,170,255], [0,0,0,0], 4]));
}
