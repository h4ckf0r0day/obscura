use std::rc::Rc;

use obscura_dom::tree_sink::parse_html;
use obscura_render::css::CustomPropertyMap;
use obscura_render::{layout_dom, LayoutStyle};

#[test]
fn layout_style_remains_compact_and_cold_groups_start_unallocated() {
    assert!(
        std::mem::size_of::<LayoutStyle>() <= 560,
        "LayoutStyle grew to {} B; keep cold property groups boxed",
        std::mem::size_of::<LayoutStyle>()
    );
    let style = LayoutStyle::default();
    assert!(style.background_layers.is_none());
    assert!(style.transforms.is_none());
    assert!(style.animation.is_none());
    assert!(style.border_model.is_none());
    assert!(style.size_exprs.is_none());
    assert!(style.extras.is_none());
}

#[test]
fn custom_property_map_chains_shadowing_tombstones_and_pointer_safe_differs_from() {
    let mut root = CustomPropertyMap::default();
    for i in 0..512 {
        root.insert(format!("--token-{i}"), format!("{i}px"));
    }
    let root = Rc::new(root);

    let mut child = CustomPropertyMap::from_parent(Rc::clone(&root));
    assert!(!child.differs_from(&root));

    // Override a single inherited property without cloning the root map.
    child.insert("--token-7".to_string(), "99px".to_string());
    assert!(child.differs_from(&root));
    assert_eq!(child.get("--token-7"), Some("99px"));
    assert_eq!(child.get("--token-511"), Some("511px"));

    // Tombstones hide inherited keys without mutating the parent layer.
    child.remove("--token-3");
    assert_eq!(child.get("--token-3"), None);
    assert_eq!(root.get("--token-3"), Some("3px"));
    assert!(child.all_values_satisfy(|v| v.ends_with("px")));
    let flat = child.to_hash_map();
    assert_eq!(flat.len(), 511);
    assert!(!flat.contains_key("--token-3"));
    assert_eq!(flat.get("--token-7").map(String::as_str), Some("99px"));

    // `differs_from` against an unrelated empty map must never falsely report
    // equality even when `own` is empty and the child only inherits via parent.
    let empty_chain = CustomPropertyMap::from_parent(Rc::clone(&root));
    let unrelated = CustomPropertyMap::default();
    assert!(empty_chain.differs_from(&unrelated));
    assert!(!empty_chain.differs_from(&root));
}

#[test]
fn layout_dom_resolves_chained_custom_properties_and_reuses_taffy_scratch() {
    let html = r#"<!doctype html>
<html>
<head>
<style>
  :root {
    --outer-w: 240px;
    --card-h: 64px;
    --pad: 12px;
  }
  .scope {
    --card-h: 96px;
    width: var(--outer-w);
    padding: var(--pad);
    box-sizing: border-box;
  }
  .card {
    height: var(--card-h);
    width: 100%;
  }
</style>
</head>
<body>
  <div id="scope" class="scope">
    <div id="card" class="card">hello</div>
  </div>
</body>
</html>"#;

    let tree = parse_html(html);
    let card_id = tree.get_element_by_id("card").expect("card element");

    // Repeated layouts exercise thread-local ScratchTaffyGuard reuse and must
    // produce identical geometry across invocations.
    let first = layout_dom(&tree, (800.0, 600.0));
    let second = layout_dom(&tree, (800.0, 600.0));

    let first_box = first.rects.get(&card_id).expect("first card box");
    let second_box = second.rects.get(&card_id).expect("second card box");

    assert!((first_box.width - 216.0).abs() < 0.5, "got {}", first_box.width);
    assert!((first_box.height - 96.0).abs() < 0.5, "got {}", first_box.height);
    assert_eq!(first_box.width, second_box.width);
    assert_eq!(first_box.height, second_box.height);
    assert_eq!(first_box.x, second_box.x);
    assert_eq!(first_box.y, second_box.y);
}
