#![cfg(feature = "render")]

use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use obscura_browser::{BrowserContext, Page};

#[tokio::test(flavor = "current_thread")]
async fn parent_screenshot_composites_child_and_grandchild_iframes_behind_fixed_overlay() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (content_type, body) = match path {
                    "/" => (
                        "text/html; charset=utf-8",
                        format!(
                            "<!doctype html><html><head><style>\
                             html,body{{margin:0;padding:0;background:#ffffff;}}\
                             iframe{{position:absolute;left:20px;top:20px;width:200px;height:160px;border:0;}}\
                             .bar{{position:fixed;left:0;top:20px;width:400px;height:40px;background:rgb(220,20,20);z-index:100;}}\
                             </style></head><body>\
                             <iframe src=\"http://{addr}/child\"></iframe>\
                             <div class=\"bar\"></div>\
                             </body></html>"
                        ),
                    ),
                    "/child" => (
                        "text/html; charset=utf-8",
                        format!(
                            "<!doctype html><html><head><style>\
                             html,body{{margin:0;padding:0;width:200px;height:160px;background:rgb(0,200,60);}}\
                             iframe{{position:absolute;left:20px;top:70px;width:80px;height:60px;border:0;}}\
                             img{{position:absolute;left:130px;top:70px;width:40px;height:40px;display:block;}}\
                             </style></head><body>\
                             <iframe src=\"http://{addr}/grandchild\"></iframe>\
                             <img src=\"http://{addr}/tile.svg\">\
                             </body></html>"
                        ),
                    ),
                    "/tile.svg" => (
                        "image/svg+xml",
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"40\">\
                         <rect width=\"40\" height=\"40\" fill=\"rgb(255,0,255)\"/></svg>"
                            .to_string(),
                    ),
                    "/grandchild" => (
                        "text/html; charset=utf-8",
                        format!(
                            "<!doctype html><html><head><style>\
                             html,body{{margin:0;padding:0;width:80px;height:60px;background:rgb(20,80,240);}}\
                             iframe{{position:absolute;left:5px;top:5px;width:20px;height:20px;border:0;}}\
                             </style></head><body>\
                             <iframe src=\"http://{addr}/too-deep\"></iframe>\
                             </body></html>"
                        ),
                    ),
                    _ => (
                        "text/html; charset=utf-8",
                        "<!doctype html><html><body style=\"margin:0;background:rgb(250,230,0);\"></body></html>"
                            .to_string(),
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    let context = Arc::new(BrowserContext::with_storage_and_network(
        "iframe-composite-test".to_string(),
        None,
        false,
        None,
        None,
        true,
    ));
    let mut page = Page::new("iframe-composite-test".to_string(), context);
    page.set_viewport((400.0, 300.0));
    page.navigate(&format!("http://{addr}/"))
        .await
        .expect("navigate parent");
    page.settle(200).await;
    let _ = page.prepare_screenshot_resources(1_000).await;

    assert!(
        page.frames.len() >= 2,
        "expected child and grandchild frame realms, got {}",
        page.frames.len()
    );

    let png = page.screenshot((400.0, 300.0)).expect("parent png");
    assert!(
        png.starts_with(&[137, 80, 78, 71]),
        "expected valid PNG header"
    );

    let raster = page
        .screenshot_raster_with_animation_sample(
            (400.0, 300.0),
            obscura_js::AnimationSample::default(),
        )
        .expect("parent raster");
    assert_eq!(raster.dimensions(), (400, 300));
    let px = |x: u32, y: u32| -> [u8; 4] { raster.get_pixel(x, y).0 };

    // Fixed z-index: 100 red bar covers top of iframe (y=20..60).
    let fixed_px = px(100, 40);
    assert!(
        fixed_px[0] > 200 && fixed_px[1] < 40 && fixed_px[2] < 40,
        "expected fixed red overlay above iframe at (100,40), got {fixed_px:?}"
    );

    // Child iframe green body visible below the fixed overlay at (130, 120).
    let child_px = px(130, 120);
    assert!(
        child_px[1] > 170 && child_px[0] < 40 && child_px[2] < 90,
        "expected child iframe green pixels at (130,120), got {child_px:?}"
    );

    // Child iframe warmed `<img src="/tile.svg">` magenta pixels at parent (20+130+20=170, 20+70+20=110).
    let child_img_px = px(170, 110);
    assert!(
        child_img_px[0] > 200 && child_img_px[1] < 40 && child_img_px[2] > 200,
        "expected warmed child iframe magenta img at (170,110), got {child_img_px:?}"
    );

    // Grandchild iframe blue body (depth 2) visible at parent (20+20+30=70, 20+70+30=120).
    let grandchild_px = px(70, 120);
    assert!(
        grandchild_px[2] > 200 && grandchild_px[0] < 50 && grandchild_px[1] < 110,
        "expected grandchild iframe blue pixels at (70,120), got {grandchild_px:?}"
    );

    // Parent background outside the iframe remains white.
    let bg_px = px(320, 220);
    assert!(
        bg_px[0] > 240 && bg_px[1] > 240 && bg_px[2] > 240,
        "expected white parent background at (320,220), got {bg_px:?}"
    );

    server.abort();
}
