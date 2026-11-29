#![cfg(all(feature = "native-webgl", target_os = "linux"))]

use obscura_dom::NodeId;
use obscura_js::runtime::ObscuraJsRuntime;
use obscura_webgl::protocol::{Batch, Command};
use std::{path::Path, time::Duration};

const PAGE: &str = "<html style='margin:0'><body style='margin:0;background:#0000ff'><canvas id='native' width='2' height='2' style='display:block;width:20px;height:20px'></canvas></body></html>";

fn runtime() -> (ObscuraJsRuntime, NodeId) {
    let mut runtime = ObscuraJsRuntime::new();
    let dom = obscura_dom::parse_html(PAGE);
    let node = dom.get_element_by_id("native").unwrap();
    runtime.set_dom(dom);
    runtime.set_viewport(20., 20.);
    runtime.run_page_init();
    (runtime, node)
}

fn capture(runtime: &ObscuraJsRuntime, x: u32, y: u32) -> [u8; 4] {
    let region = obscura_js::CaptureRegion::new(0., 0., 20., 20., 1.);
    let (width, height, pixels) = runtime
        .screenshot_prepared_region_raster_with_surface_color(region, [255; 4])
        .unwrap();
    assert_eq!((width, height), (20, 20));
    let offset = (y * width + x) as usize * 4;
    pixels[offset..offset + 4].try_into().unwrap()
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_HELPER and OBSCURA_WEBGL_RUNTIME_DIR"]
fn native_canvas_presents_rows_alpha_and_preserves_pixels_after_failed_readback() {
    let helper = std::env::var_os("OBSCURA_WEBGL_HELPER").unwrap();
    let libraries = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = Duration::from_secs(10);
    let (mut runtime, canvas) = runtime();
    runtime
        .create_native_canvas(
            canvas,
            Path::new(&helper),
            Path::new(&libraries),
            2,
            2,
            timeout,
        )
        .unwrap();
    runtime
        .execute_native_canvas(
            canvas,
            &Batch {
                width: 2,
                height: 2,
                commands: vec![
                    Command::Clear([0.; 4]),
                    Command::ScissorTest(true),
                    Command::Scissor {
                        x: 0,
                        y: 0,
                        width: 2,
                        height: 1,
                    },
                    Command::Clear([1., 0., 0., 0.5]),
                ],
            },
            timeout,
        )
        .unwrap();
    runtime.present_native_canvas(canvas, timeout).unwrap();
    assert_eq!(capture(&runtime, 5, 3), [0, 0, 255, 255]);
    let lower = capture(&runtime, 5, 17);
    assert!(
        (127..=129).contains(&lower[0]) && lower[1] == 0 && (126..=128).contains(&lower[2]),
        "{lower:?}"
    );
    let rejected = runtime
        .execute_native_canvas(
            canvas,
            &Batch {
                width: 2,
                height: 2,
                commands: vec![
                    Command::CreateFramebuffer(1),
                    Command::BindFramebuffer(1),
                    Command::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(rejected.errors[0].code, 0x0506);
    assert_eq!(capture(&runtime, 5, 17), lower);
    runtime.present_native_canvas(canvas, timeout).unwrap();
    assert_eq!(capture(&runtime, 5, 17), lower);
    let still_bound = runtime
        .execute_native_canvas(
            canvas,
            &Batch {
                width: 2,
                height: 2,
                commands: vec![Command::ReadPixels],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(still_bound.errors[0].code, 0x0506);
    runtime
        .execute_native_canvas(
            canvas,
            &Batch {
                width: 2,
                height: 2,
                commands: vec![
                    Command::BindFramebuffer(0),
                    Command::ScissorTest(false),
                    Command::Clear([0., 1., 0., 1.]),
                ],
            },
            timeout,
        )
        .unwrap();
    runtime.present_native_canvas(canvas, timeout).unwrap();
    assert_eq!(capture(&runtime, 5, 17), [0, 255, 0, 255]);
    runtime
        .execute_script(
            "namespace",
            "document.getElementById('native').setAttributeNS('urn:test', 'test:width', '9');",
        )
        .unwrap();
    runtime.present_native_canvas(canvas, timeout).unwrap();
    assert_eq!(capture(&runtime, 5, 17), [0, 255, 0, 255]);
    assert_eq!(
        runtime
            .evaluate("document.getElementById('native').getContext('webgl')")
            .unwrap(),
        serde_json::Value::Null
    );
    assert_eq!(
        runtime
            .evaluate("document.getElementById('native').getContext('2d')")
            .unwrap(),
        serde_json::Value::Null
    );
    assert!(runtime
        .execute_native_canvas(
            canvas,
            &Batch {
                width: 2,
                height: 2,
                commands: vec![Command::UseProgram(99)]
            },
            timeout
        )
        .is_err());
    assert!(runtime.present_native_canvas(canvas, timeout).is_err());
    assert_eq!(capture(&runtime, 5, 17), [0, 255, 0, 255]);
    runtime
        .execute_script("resize", "document.getElementById('native').setAttribute('WIDTH', '2');")
        .unwrap();
    assert_eq!(capture(&runtime, 5, 17), [0, 0, 255, 255]);
    assert!(runtime.present_native_canvas(canvas, timeout).is_err());
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_HELPER and OBSCURA_WEBGL_RUNTIME_DIR"]
fn native_canvas_rejects_intrinsic_dimension_mismatch_before_claiming_ownership() {
    let helper = std::env::var_os("OBSCURA_WEBGL_HELPER").unwrap();
    let libraries = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = Duration::from_secs(10);
    let (runtime, canvas) = runtime();
    assert!(runtime
        .create_native_canvas(
            canvas,
            Path::new(&helper),
            Path::new(&libraries),
            3,
            2,
            timeout
        )
        .is_err());
    assert!(runtime
        .create_native_canvas(
            canvas,
            Path::new(&helper),
            Path::new(&libraries),
            0,
            2,
            timeout
        )
        .is_err());
    runtime
        .create_native_canvas(
            canvas,
            Path::new(&helper),
            Path::new(&libraries),
            2,
            2,
            timeout,
        )
        .unwrap();
    assert!(runtime
        .create_native_canvas(
            canvas,
            Path::new(&helper),
            Path::new(&libraries),
            2,
            2,
            timeout
        )
        .is_err());
}
