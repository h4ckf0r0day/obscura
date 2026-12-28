use std::mem::size_of;

use obscura_dom::{parse_html, Node, NodeData, NodeId};

#[test]
fn node_and_optional_node_id_stay_compact_on_64_bit_targets() {
    assert_eq!(size_of::<NodeId>(), 4);
    assert_eq!(size_of::<Option<NodeId>>(), 4);
    if size_of::<usize>() == 8 {
        assert!(
            size_of::<Node>() <= 88,
            "expected Node <= 88 B, got {} B",
            size_of::<Node>()
        );
        assert!(
            size_of::<Option<Node>>() <= 88,
            "expected Option<Node> <= 88 B, got {} B",
            size_of::<Option<Node>>()
        );
    }

    assert_eq!(NodeId::new(0).raw(), 0);
    assert_eq!(NodeId::new(0).index(), 0);
    assert_eq!(NodeId::new(42).raw(), 42);
    assert_eq!(NodeId::new(u32::MAX).raw(), u32::MAX - 1);
    assert_eq!(format!("{}", NodeId::new(7)), "NodeId(7)");
    assert_eq!(format!("{:?}", NodeId::new(7)), "NodeId(7)");
}

#[test]
fn boxed_doctype_preserves_fields_and_serialization() {
    let tree = parse_html("<!DOCTYPE html><html><body><p>ok</p></body></html>");
    let mut found = false;
    for child in tree.children(tree.document()) {
        if let Some(node) = tree.get_node(child) {
            if let NodeData::Doctype(dt) = &node.data {
                assert_eq!(dt.name, "html");
                assert!(dt.public_id.is_empty());
                assert!(dt.system_id.is_empty());
                found = true;
            }
        }
    }
    assert!(found, "expected boxed doctype child on document");
    assert!(tree.outer_html(tree.document()).starts_with("<!DOCTYPE html>"));
}
