use obscura_dom::tree_sink::parse_html;

#[test]
fn simple_document_fast_path_parses_rich_html5_with_style_and_form_tags() {
    let html = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Catalog &amp; Demo</title>
  <style>.card { color: #112233; } .title > span { font-weight: bold; }</style>
</head>
<body>
  <header id="hdr" class="top-bar"><a href="/home">Home &lt;1&gt;</a></header>
  <main id="main-list">
    <section class="card" data-id="1" data-active="true">
      <h2 class="title">Item &quot;One&quot;</h2>
      <form action="/submit">
        <label for="qty">Qty</label>
        <input id="qty" type="number" value="2" disabled />
        <select name="tier"><optgroup label="A"><option value="1" selected>Std</option></optgroup></select>
        <button type="submit">Go</button>
      </form>
    </section>
  </main>
</body>
</html>
"#;

    let tree = parse_html(html);
    assert_eq!(tree.query_selector_all("style").unwrap().len(), 1);
    assert_eq!(tree.query_selector_all("#main-list .card h2.title").unwrap().len(), 1);
    assert_eq!(tree.query_selector_all("#main-list input[disabled]").unwrap().len(), 1);
    assert_eq!(tree.query_selector_all("#hdr a").unwrap().len(), 1);
    let title = tree.query_selector("h2.title").unwrap().expect("title");
    assert_eq!(tree.text_content(title), "Item \"One\"");
}

#[test]
fn id_scoped_complex_selectors_are_duplicate_mutation_and_quirks_safe() {
    // 1. Duplicate IDs: `#dup .item` must find items under BOTH `#dup` ancestors.
    let dup = parse_html(
        r#"<!doctype html><html><body>
            <div id="dup"><span class="item">first</span></div>
            <div id="dup"><span class="item">second</span></div>
        </body></html>"#,
    );
    let items = dup.query_selector_all("#dup .item").unwrap();
    assert_eq!(items.len(), 2);

    // 2. Quirks mode: `#CaseBox .item` matches `id="casebox"` ASCII-case-insensitively.
    let quirks = parse_html(
        r#"<html><body><div id="casebox"><span class="item">q</span></div></body></html>"#,
    );
    assert_eq!(quirks.query_selector_all("#CaseBox .item").unwrap().len(), 1);

    // 3. Runtime ID mutation via update_id_index / with_node_mut must stay exact.
    let dyn_tree = parse_html(
        r#"<!doctype html><html><body>
            <div id="box-a"><span class="leaf">a</span></div>
            <div id="box-b"><span class="leaf">b</span></div>
        </body></html>"#,
    );
    let box_b = dyn_tree.get_element_by_id("box-b").unwrap();
    dyn_tree.with_node_mut(box_b, |n| {
        n.set_attribute("id", "box-a".to_string());
    });
    dyn_tree.update_id_index(box_b, Some("box-b"), Some("box-a"));
    assert_eq!(dyn_tree.query_selector_all("#box-a .leaf").unwrap().len(), 2);
}
