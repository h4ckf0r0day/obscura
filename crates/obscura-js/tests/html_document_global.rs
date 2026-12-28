use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[test]
fn html_document_global_aliases_document_with_webidl_descriptor() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.run_page_init();

    let result = rt
        .evaluate(
            r#"(function() {
                const desc = Object.getOwnPropertyDescriptor(globalThis, 'HTMLDocument');
                const detached = document.implementation.createHTMLDocument('detached');
                const xml = document.implementation.createDocument(null, 'root', null);
                return {
                    typeof_html_document: typeof HTMLDocument,
                    aliases_document: globalThis.HTMLDocument === globalThis.Document,
                    doc_instanceof: document instanceof HTMLDocument,
                    detached_instanceof: detached instanceof HTMLDocument,
                    xml_instanceof_xml: xml instanceof XMLDocument,
                    to_string_tag: Object.prototype.toString.call(document),
                    writable: desc ? desc.writable : null,
                    enumerable: desc ? desc.enumerable : null,
                    configurable: desc ? desc.configurable : null
                };
            })()"#,
        )
        .unwrap();

    assert_eq!(
        result,
        json!({
            "typeof_html_document": "function",
            "aliases_document": true,
            "doc_instanceof": true,
            "detached_instanceof": true,
            "xml_instanceof_xml": true,
            "to_string_tag": "[object HTMLDocument]",
            "writable": true,
            "enumerable": false,
            "configurable": true
        })
    );
}
