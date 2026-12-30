use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime_with(html: &str) -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(html));
    runtime.run_page_init();
    runtime
}

#[tokio::test]
async fn image_bitmap_brand_check_pixel_capture_and_close_semantics() {
    let mut runtime =
        runtime_with("<!doctype html><body><canvas id='c' width='2' height='2'></canvas></body>");
    let eval = runtime
        .evaluate_for_cdp(
            r#"(async () => {
                const imgData = new ImageData(2, 1);
                imgData.data.set([10, 20, 30, 255, 40, 50, 60, 255]);
                const canvas = document.getElementById('c');
                const ctx = canvas.getContext('2d');
                ctx.fillStyle = 'rgb(255, 0, 0)';
                ctx.fillRect(0, 0, 2, 2);

                const off = new OffscreenCanvas(3, 2);
                const octx = off.getContext('2d');
                octx.fillStyle = 'rgb(0, 255, 0)';
                octx.fillRect(0, 0, 3, 2);

                const empty = new ImageBitmap();
                const forged = Object.create(ImageBitmap.prototype);
                let forgedThrows = false;
                try { void forged.width; } catch (e) { forgedThrows = e instanceof TypeError; }
                let forgedCloseThrows = false;
                try { forged.close(); } catch (e) { forgedCloseThrows = e instanceof TypeError; }

                const detachedImg = new Image();
                const otherDoc = document.implementation.createHTMLDocument('other');
                const crossDocImg = otherDoc.createElement('img');

                const [bmpFromData, bmpFromCanvas, bmpFromOffscreen] = await Promise.all([
                    createImageBitmap(imgData),
                    createImageBitmap(canvas),
                    createImageBitmap(off),
                ]);
                const bmpClone = await createImageBitmap(bmpFromData);
                const beforeClose = [bmpFromData.width, bmpFromData.height];
                bmpFromData.close();
                const afterClose = [bmpFromData.width, bmpFromData.height];
                return {
                    empty: [empty.width, empty.height],
                    beforeClose,
                    afterClose,
                    canvasDims: [bmpFromCanvas.width, bmpFromCanvas.height],
                    offscreenDims: [bmpFromOffscreen.width, bmpFromOffscreen.height],
                    cloneDims: [bmpClone.width, bmpClone.height],
                    forgedThrows,
                    forgedCloseThrows,
                    detachedImgIsImg: detachedImg instanceof HTMLImageElement,
                    crossDocImgIsImg: crossDocImg instanceof HTMLImageElement,
                };
            })()"#,
            true,
            true,
        )
        .await
        .expect("evaluate async image bitmap test");
    let actual = eval.value.expect("expected resolved value");
    assert_eq!(
        actual,
        json!({
            "empty": [0, 0],
            "beforeClose": [2, 1],
            "afterClose": [0, 0],
            "canvasDims": [2, 2],
            "offscreenDims": [3, 2],
            "cloneDims": [2, 1],
            "forgedThrows": true,
            "forgedCloseThrows": true,
            "detachedImgIsImg": true,
            "crossDocImgIsImg": true,
        })
    );
}
