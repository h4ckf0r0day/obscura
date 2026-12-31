#![cfg(feature = "render")]

use obscura_dom::parse_html;
use obscura_js::runtime::ObscuraJsRuntime;

#[test]
fn pending_render_image_urls_preserves_document_order_and_deduplicates() {
    let rt = ObscuraJsRuntime::new();
    rt.set_url("https://example.test/page");
    rt.set_dom(parse_html(
        "<!doctype html><html><body>\
         <img src='https://assets.test/z_first.png'>\
         <img src='https://assets.test/a_second.png'>\
         <img src='https://assets.test/z_first.png'>\
         <img src='https://assets.test/m_third.png'>\
         </body></html>",
    ));
    let urls: Vec<String> = rt
        .pending_render_image_urls()
        .into_iter()
        .map(|(url, _)| url)
        .collect();
    assert_eq!(
        urls,
        vec![
            "https://assets.test/z_first.png",
            "https://assets.test/a_second.png",
            "https://assets.test/m_third.png",
        ]
    );
}
