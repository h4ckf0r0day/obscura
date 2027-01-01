use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(
        "<!doctype html><canvas width=4 height=2></canvas>",
    ));
    rt.run_page_init();
    rt
}

#[test]
fn image_data_dimensions_copy_and_validation() {
    let actual = runtime()
        .evaluate(
            r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const bytes = new Uint8ClampedArray([1,2,3,255,4,5,6,255]);
        const data = new ImageData(bytes, 2);
        const copy = ctx.createImageData(data);
        const errors = [
            () => ctx.getImageData(0,0,0,1), () => new ImageData(0,1),
            () => new ImageData(new Uint8ClampedArray(9),1),
            () => new ImageData(bytes,1,1), () => new ImageData(bytes),
            () => ctx.putImageData({data:bytes,width:2,height:1},0,0)
        ].map(fn => { try { fn(); } catch (e) { return e.name; } });
        return [data.data === bytes, data.colorSpace, copy instanceof ImageData,
            copy.width, copy.height, copy.data.every(x => x === 0),
            ctx.createImageData(-2,-1).width, errors];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            true,
            "srgb",
            true,
            2,
            1,
            true,
            2,
            [
                "IndexSizeError",
                "IndexSizeError",
                "InvalidStateError",
                "IndexSizeError",
                "TypeError",
                "TypeError"
            ]
        ])
    );
}

#[test]
fn dirty_rectangles_clip_both_buffers_and_ignore_the_current_transform() {
    let actual = runtime()
        .evaluate(
            r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const data = new ImageData(new Uint8ClampedArray([
            1,2,3,255,4,5,6,255,7,8,9,255,10,11,12,255
        ]),2,2);
        ctx.translate(100,100);
        ctx.putImageData(data,1,0,2,1,-1,-1);
        const dirty = ctx.getImageData(1,0,2,2);
        ctx.putImageData(data,-1,1);
        return [dirty instanceof ImageData, Array.from(dirty.data),
            Array.from(ctx.getImageData(1,2,-2,-1).data),
            Array.from(ctx.getImageData(2.9,.9,1,1).data)];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([
            true,
            [0, 0, 0, 0, 4, 5, 6, 255, 0, 0, 0, 0, 0, 0, 0, 0],
            [0, 0, 0, 0, 4, 5, 6, 255],
            [4, 5, 6, 255]
        ])
    );
}

#[test]
fn pixel_operations_reject_nonfinite_coordinates_and_use_the_original_view() {
    let actual = runtime()
        .evaluate(
            r#"(() => {
        const ctx = document.querySelector('canvas').getContext('2d');
        const pixels = new Uint8ClampedArray([0,0,0,0,4,5,6,255]).subarray(4);
        Object.defineProperty(pixels, 'buffer', {value:null});
        pixels.subarray = () => { throw Error('unexpected method call'); };
        const img = new ImageData(pixels,1);
        ctx.putImageData(img,0,0);
        const errors = [
            () => ctx.createImageData(NaN,1), () => ctx.getImageData(Infinity,0,1,1),
            () => ctx.putImageData(img,0,0,undefined,0,1,1)
        ].map(fn => { try { fn(); } catch (e) { return e.name; } });
        return [Array.from(ctx.getImageData(0,0,1,1).data), errors];
    })()"#,
        )
        .unwrap();
    assert_eq!(
        actual,
        json!([[4, 5, 6, 255], ["TypeError", "TypeError", "TypeError"]])
    );
}
