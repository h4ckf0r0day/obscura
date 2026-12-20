//! Regression: `navigator.plugins[i][0]` must be the plugin's first `MimeType`
//! (issue #40, defect 9).
//!
//! A `Plugin` is array-like and index 0 is its first `MimeType`, so real pages
//! read `navigator.plugins[i][0].type`. Every plugin was built with an empty
//! mime-type list, so `plugin[0]` was `undefined` and the page threw
//! "Cannot read properties of undefined (reading 'type')" (the chartbeat
//! collector and the euronews bundle).
//!
//! The HTML standard keeps one pair of `MimeType` objects per window: every
//! plugin indexes the same two objects `navigator.mimeTypes` exposes, and each
//! one points back at the generic "PDF Viewer" plugin.

use obscura_dom::parse_html;
use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn setup() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html("<html><head></head><body></body></html>"));
    rt.set_url("https://example.test/page");
    rt.set_title("Test Page");
    rt.run_page_init();
    rt
}

#[tokio::test(flavor = "current_thread")]
async fn every_plugin_entry_exposes_its_mime_types() {
    let mut rt = setup();
    let result = rt
        .evaluate(
            r#"(() => {
                const plugins = navigator.plugins;
                let collectorError = null;
                let collectorFirst = null;
                try {
                    // The chartbeat read that threw on euronews.
                    collectorFirst = Array.prototype.map
                        .call(plugins, a => a.name + a.description + a.filename + a[0].type)[0];
                } catch (error) {
                    collectorError = error.message;
                }
                return {
                    names: Array.prototype.map.call(plugins, plugin => plugin.name),
                    filenames: Array.prototype.map.call(plugins, plugin => plugin.filename),
                    descriptions: Array.prototype.map.call(plugins, plugin => plugin.description),
                    lengths: Array.prototype.map.call(plugins, plugin => plugin.length),
                    firstTypes: Array.prototype.map.call(plugins, plugin => plugin[0] ? plugin[0].type : null),
                    secondTypes: Array.prototype.map.call(plugins, plugin => plugin[1] ? plugin[1].type : null),
                    firstDescriptions: Array.prototype.map.call(plugins, plugin => plugin[0] ? plugin[0].description : null),
                    firstSuffixes: Array.prototype.map.call(plugins, plugin => plugin[0] ? plugin[0].suffixes : null),
                    firstIsMimeType: Array.prototype.map.call(plugins, plugin => plugin[0] instanceof MimeType),
                    itemIsFirst: Array.prototype.map.call(plugins, plugin => plugin.item(0) === plugin[0]),
                    namedItemIsSecond: Array.prototype.map.call(plugins, plugin => plugin.namedItem('text/pdf') === plugin[1]),
                    collectorError,
                    collectorFirst,
                };
            })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!({
            "names": [
                "PDF Viewer",
                "Chrome PDF Viewer",
                "Chromium PDF Viewer",
                "Microsoft Edge PDF Viewer",
                "WebKit built-in PDF",
            ],
            "filenames": [
                "internal-pdf-viewer",
                "internal-pdf-viewer",
                "internal-pdf-viewer",
                "internal-pdf-viewer",
                "internal-pdf-viewer",
            ],
            "descriptions": [
                "Portable Document Format",
                "Portable Document Format",
                "Portable Document Format",
                "Portable Document Format",
                "Portable Document Format",
            ],
            "lengths": [2, 2, 2, 2, 2],
            "firstTypes": [
                "application/pdf",
                "application/pdf",
                "application/pdf",
                "application/pdf",
                "application/pdf",
            ],
            "secondTypes": ["text/pdf", "text/pdf", "text/pdf", "text/pdf", "text/pdf"],
            "firstDescriptions": [
                "Portable Document Format",
                "Portable Document Format",
                "Portable Document Format",
                "Portable Document Format",
                "Portable Document Format",
            ],
            "firstSuffixes": ["pdf", "pdf", "pdf", "pdf", "pdf"],
            "firstIsMimeType": [true, true, true, true, true],
            "itemIsFirst": [true, true, true, true, true],
            "namedItemIsSecond": [true, true, true, true, true],
            "collectorError": null,
            "collectorFirst": "PDF ViewerPortable Document Formatinternal-pdf-viewerapplication/pdf",
        }),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn mime_types_are_shared_with_the_plugins_and_point_at_the_pdf_viewer() {
    let mut rt = setup();
    let result = rt
        .evaluate(
            r#"(() => {
                const plugins = navigator.plugins;
                const mimeTypes = navigator.mimeTypes;
                return {
                    samePlugins: navigator.plugins === plugins,
                    sameMimeTypes: navigator.mimeTypes === mimeTypes,
                    mimeTypes: Array.prototype.map.call(mimeTypes, mimeType => mimeType.type),
                    sharedWithEveryPlugin: Array.prototype.map.call(
                        plugins,
                        plugin => plugin[0] === mimeTypes[0] && plugin[1] === mimeTypes[1],
                    ),
                    enabledPluginIsFirstPlugin: Array.prototype.map.call(
                        mimeTypes,
                        mimeType => mimeType.enabledPlugin === plugins[0],
                    ),
                    enabledPluginNames: Array.prototype.map.call(
                        mimeTypes,
                        mimeType => mimeType.enabledPlugin ? mimeType.enabledPlugin.name : null,
                    ),
                    namedItem: mimeTypes.namedItem('application/pdf') === mimeTypes[0],
                    item: mimeTypes.item(1) === mimeTypes[1],
                };
            })()"#,
        )
        .unwrap();
    assert_eq!(
        result,
        json!({
            "samePlugins": true,
            "sameMimeTypes": true,
            "mimeTypes": ["application/pdf", "text/pdf"],
            "sharedWithEveryPlugin": [true, true, true, true, true],
            "enabledPluginIsFirstPlugin": [true, true],
            "enabledPluginNames": ["PDF Viewer", "PDF Viewer"],
            "namedItem": true,
            "item": true,
        }),
    );
}
