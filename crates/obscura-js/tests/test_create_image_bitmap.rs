use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<html><body></body></html>"));
    runtime.run_page_init();
    runtime
}

#[test]
fn create_image_bitmap_resolves_png_dimensions_from_blob() {
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(async () => {
                    // Minimal valid 4x2 PNG: signature + IHDR + IDAT + IEND
                    const sig = [0x89,0x50,0x4E,0x47,0x0D,0x0A,0x1A,0x0A];
                    // IHDR: length=13, 'IHDR', width=4(BE), height=2(BE), bit-depth=8, color=2(RGB), rest zeros, CRC placeholder
                    const ihdr = [0,0,0,13, 0x49,0x48,0x44,0x52, 0,0,0,4, 0,0,0,2, 8,2,0,0,0, 0,0,0,0];
                    const bytes = new Uint8Array([...sig, ...ihdr]);
                    const blob = new Blob([bytes], { type: 'image/png' });
                    const bmp = await createImageBitmap(blob);
                    return { w: bmp.width, h: bmp.height };
                })()"#,
            )
            .unwrap(),
        json!({"w": 4, "h": 2})
    );
}

#[test]
fn create_image_bitmap_resolves_gif_dimensions_from_blob() {
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(async () => {
                    // GIF89a header: signature + width(LE) + height(LE) + packed + bg + aspect
                    const bytes = new Uint8Array([
                        0x47,0x49,0x46,0x38,0x39,0x61, // GIF89a
                        0x1E,0x01, // width = 286 (0x011E LE)
                        0x76,0x00, // height = 118 (0x0076 LE)
                        0x00, 0x00, 0x00 // packed, bg, aspect
                    ]);
                    const blob = new Blob([bytes], { type: 'image/gif' });
                    const bmp = await createImageBitmap(blob);
                    return { w: bmp.width, h: bmp.height };
                })()"#,
            )
            .unwrap(),
        json!({"w": 286, "h": 118})
    );
}

#[test]
fn create_image_bitmap_from_image_data_uses_width_and_height() {
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(async () => {
                    const data = new ImageData(10, 20);
                    const bmp = await createImageBitmap(data);
                    return { w: bmp.width, h: bmp.height };
                })()"#,
            )
            .unwrap(),
        json!({"w": 10, "h": 20})
    );
}

#[test]
fn create_image_bitmap_crop_overrides_source_dimensions() {
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(async () => {
                    const data = new ImageData(100, 200);
                    const bmp = await createImageBitmap(data, 10, 10, 50, 60);
                    return { w: bmp.width, h: bmp.height };
                })()"#,
            )
            .unwrap(),
        json!({"w": 50, "h": 60})
    );
}

#[test]
fn create_image_bitmap_close_zeros_dimensions() {
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(async () => {
                    const data = new ImageData(5, 5);
                    const bmp = await createImageBitmap(data);
                    const before = { w: bmp.width, h: bmp.height };
                    bmp.close();
                    const after = { w: bmp.width, h: bmp.height };
                    return { before, after };
                })()"#,
            )
            .unwrap(),
        json!({"before": {"w": 5, "h": 5}, "after": {"w": 0, "h": 0}})
    );
}

#[test]
fn create_image_bitmap_unknown_blob_resolves_to_zero() {
    let mut runtime = runtime();
    assert_eq!(
        runtime
            .evaluate(
                r#"(async () => {
                    const blob = new Blob(['hello'], { type: 'text/plain' });
                    const bmp = await createImageBitmap(blob);
                    return { w: bmp.width, h: bmp.height };
                })()"#,
            )
            .unwrap(),
        json!({"w": 0, "h": 0})
    );
}
