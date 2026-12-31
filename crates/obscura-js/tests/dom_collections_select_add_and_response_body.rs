use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::{json, Value};

fn runtime_with_html(html: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html(html));
    rt.run_page_init();
    rt
}

async fn evaluate_async(html: &str, source: &str) -> Value {
    let mut rt = runtime_with_html(html);
    rt.evaluate_for_cdp(source, true, true)
        .await
        .expect("async evaluation must succeed")
        .value
        .expect("evaluation must return value")
}

#[test]
fn document_collections_return_html_collection_with_named_item() {
    let html = r#"<!doctype html><html><body>
        <form id="login-form" name="authForm"></form>
        <form id="search-form" name="searchForm"></form>
        <img id="hero-img" name="heroBanner" src="hero.png" />
        <a id="docs-link" name="docsRef" href="/docs">Docs</a>
        <a id="no-href-anchor" name="plainAnchor">No Href</a>
        <area id="map-area" name="areaRef" href="/map" />
        <script id="app-script" name="mainScript"></script>
    </body></html>"#;
    let mut rt = runtime_with_html(html);
    let value = rt
        .evaluate(
            r#"(() => {
                const forms = document.forms;
                const images = document.images;
                const links = document.links;
                const scripts = document.scripts;
                return {
                    formsIsHC: forms instanceof HTMLCollection,
                    imagesIsHC: images instanceof HTMLCollection,
                    linksIsHC: links instanceof HTMLCollection,
                    scriptsIsHC: scripts instanceof HTMLCollection,
                    formsLen: forms.length,
                    formById: forms.namedItem('login-form')?.id ?? null,
                    formByName: forms.namedItem('searchForm')?.id ?? null,
                    formProxyByName: forms['authForm']?.id ?? null,
                    formMissing: forms.namedItem('missing'),
                    imgByName: images.namedItem('heroBanner')?.id ?? null,
                    linksLen: links.length,
                    linkById: links.namedItem('docs-link')?.id ?? null,
                    areaByName: links.namedItem('areaRef')?.id ?? null,
                    noHrefExcluded: links.namedItem('plainAnchor'),
                    scriptById: scripts.namedItem('app-script')?.id ?? null,
                    scriptItem0: scripts.item(0)?.id ?? null,
                };
            })()"#,
        )
        .expect("document collections evaluation must succeed");

    assert_eq!(
        value,
        json!({
            "formsIsHC": true,
            "imagesIsHC": true,
            "linksIsHC": true,
            "scriptsIsHC": true,
            "formsLen": 2,
            "formById": "login-form",
            "formByName": "search-form",
            "formProxyByName": "login-form",
            "formMissing": null,
            "imgByName": "hero-img",
            "linksLen": 2,
            "linkById": "docs-link",
            "areaByName": "map-area",
            "noHrefExcluded": null,
            "scriptById": "app-script",
            "scriptItem0": "app-script"
        })
    );
}

#[test]
fn select_add_lives_only_on_html_select_element_prototype() {
    let html = r#"<!doctype html><html><body>
        <div id="box"></div>
        <select id="sel"><option value="b">B</option></select>
    </body></html>"#;
    let mut rt = runtime_with_html(html);
    let value = rt
        .evaluate(
            r#"(() => {
                const body = document.body;
                const box = document.getElementById('box');
                const sel = document.getElementById('sel');

                const optA = document.createElement('option');
                optA.value = 'a';
                optA.textContent = 'A';
                sel.add(optA, 0);

                const optC = document.createElement('option');
                optC.value = 'c';
                optC.textContent = 'C';
                sel.add(optC);

                const valuesAfterAdd = Array.from(sel.options).map(o => o.value);
                sel.remove(1);
                const valuesAfterRemove = Array.from(sel.options).map(o => o.value);

                let badReceiverThrew = false;
                try {
                    HTMLSelectElement.prototype.add.call(body, optC);
                } catch (e) {
                    badReceiverThrew = e instanceof TypeError;
                }

                box.remove();
                return {
                    inBody: 'add' in body,
                    inDiv: 'add' in box,
                    inElementProto: 'add' in Element.prototype,
                    inSelectProto: Object.prototype.hasOwnProperty.call(HTMLSelectElement.prototype, 'add'),
                    nativeString: Function.prototype.toString.call(HTMLSelectElement.prototype.add).includes('[native code]'),
                    valuesAfterAdd,
                    valuesAfterRemove,
                    badReceiverThrew,
                    boxRemoved: document.getElementById('box') === null,
                };
            })()"#,
        )
        .expect("select.add evaluation must succeed");

    assert_eq!(
        value,
        json!({
            "inBody": false,
            "inDiv": false,
            "inElementProto": false,
            "inSelectProto": true,
            "nativeString": true,
            "valuesAfterAdd": ["a", "b", "c"],
            "valuesAfterRemove": ["a", "c"],
            "badReceiverThrew": true,
            "boxRemoved": true
        })
    );
}

#[tokio::test(flavor = "current_thread")]
async fn response_body_getter_never_throws_after_consumption() {
    let value = evaluate_async(
        "<!doctype html><body></body>",
        r#"(async () => {
            // 1. Consuming via .text() then reading .body returns a stable closed disturbed ReadableStream.
            const r1 = new Response('payload-one');
            const text1 = await r1.text();
            const b1a = r1.body;
            const b1b = r1.body;
            const read1 = await b1a.getReader().read();
            let doubleTextRejected = false;
            try { await r1.text(); } catch (e) { doubleTextRejected = e instanceof TypeError; }
            let doubleJsonRejected = false;
            try { await r1.json(); } catch (e) { doubleJsonRejected = e instanceof TypeError; }
            let doubleBufRejected = false;
            try { await r1.arrayBuffer(); } catch (e) { doubleBufRejected = e instanceof TypeError; }
            let doubleBlobRejected = false;
            try { await r1.blob(); } catch (e) { doubleBlobRejected = e instanceof TypeError; }
            let disturbedReuseThrew = false;
            try { new Response(b1a); } catch (e) { disturbedReuseThrew = e instanceof TypeError; }

            // 2. Touching .body before .text() keeps stream identity and does not re-yield bytes.
            const r2 = new Response('payload-two');
            const b2Before = r2.body;
            const text2 = await r2.text();
            const b2After = r2.body;
            const read2 = await b2After.getReader().read();

            // 3. Reading .body stream directly then reading .body again returns the same stream without throwing.
            const r3 = new Response('payload-three');
            const b3First = r3.body;
            const rd3 = b3First.getReader();
            const chunk3 = await rd3.read();
            const end3 = await rd3.read();
            const b3Second = r3.body;

            // 4. Null-body Response still returns null before and after .text().
            const rNull = new Response(null);
            const nullBefore = rNull.body === null;
            await rNull.text();
            const nullAfter = rNull.body === null;

            return {
                text1,
                b1IsStream: b1a instanceof ReadableStream,
                b1Same: b1a === b1b,
                b1Used: r1.bodyUsed,
                read1Done: read1.done && read1.value === undefined,
                doubleTextRejected,
                doubleJsonRejected,
                doubleBufRejected,
                doubleBlobRejected,
                disturbedReuseThrew,
                text2,
                b2Same: b2Before === b2After,
                read2Done: read2.done && read2.value === undefined,
                chunk3Text: new TextDecoder().decode(chunk3.value),
                end3Done: end3.done,
                b3Same: b3First === b3Second,
                nullBefore,
                nullAfter,
            };
        })()"#,
    )
    .await;

    assert_eq!(
        value,
        json!({
            "text1": "payload-one",
            "b1IsStream": true,
            "b1Same": true,
            "b1Used": true,
            "read1Done": true,
            "doubleTextRejected": true,
            "doubleJsonRejected": true,
            "doubleBufRejected": true,
            "doubleBlobRejected": true,
            "disturbedReuseThrew": true,
            "text2": "payload-two",
            "b2Same": true,
            "read2Done": true,
            "chunk3Text": "payload-three",
            "end3Done": true,
            "b3Same": true,
            "nullBefore": true,
            "nullAfter": true
        })
    );
}
