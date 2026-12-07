use html5ever::{LocalName, Namespace, Prefix, QualName};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub(crate) u32);

impl NodeId {
    pub fn new(val: u32) -> Self {
        NodeId(val)
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn raw(self) -> u32 {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.0)
    }
}

/// The encapsulation mode recorded by a native shadow root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShadowRootMode {
    Open,
    Closed,
}

/// Stable metadata for a shadow-root node in this tree.
///
/// A shadow root owns an ordinary child list, but is not an ordinary child of
/// its host. The separate host edge keeps `parentNode`-style walks scoped to
/// one tree while still allowing composed-tree operations to cross explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShadowRoot {
    pub id: NodeId,
    pub host: NodeId,
    pub mode: ShadowRootMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachShadowError {
    HostIsNotElement,
    HostAlreadyHasShadowRoot,
    InvalidShadowRoot,
}

impl fmt::Display for AttachShadowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::HostIsNotElement => "shadow host is not an element",
            Self::HostAlreadyHasShadowRoot => "shadow host already has a shadow root",
            Self::InvalidShadowRoot => "shadow root is not a detached fragment node",
        };
        f.write_str(message)
    }
}

impl std::error::Error for AttachShadowError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: QualName,
    pub value: String,
}

impl Attribute {
    pub fn qualified_name(&self) -> String {
        match &self.name.prefix {
            Some(prefix) => format!("{}:{}", prefix, self.name.local),
            None => self.name.local.to_string(),
        }
    }

    pub fn qualified_name_eq(&self, name: &str) -> bool {
        match &self.name.prefix {
            Some(prefix) => {
                name.len() == prefix.len() + self.name.local.len() + 1
                    && name.starts_with(prefix.as_ref())
                    && name.as_bytes().get(prefix.len()) == Some(&b':')
                    && &name[prefix.len() + 1..] == self.name.local.as_ref()
            }
            None => self.name.local.as_ref() == name,
        }
    }
}

#[derive(Clone, Debug)]
pub enum NodeData {
    Document,
    Doctype {
        name: String,
        public_id: String,
        system_id: String,
    },
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
        template_contents: Option<NodeId>,
        mathml_annotation_xml_integration_point: bool,
    },
    Text {
        contents: String,
    },
    Comment {
        contents: String,
    },
    ProcessingInstruction {
        target: String,
        data: String,
    },
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: NodeId,
    /// Shadow-including document connectivity, maintained incrementally on
    /// insertion/removal so hot DOM mutation paths do not walk every ancestor.
    pub connected: bool,
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub prev_sibling: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub data: NodeData,
}

impl Node {
    pub fn is_document(&self) -> bool {
        matches!(self.data, NodeData::Document)
    }

    pub fn is_element(&self) -> bool {
        matches!(self.data, NodeData::Element { .. })
    }

    pub fn is_text(&self) -> bool {
        matches!(self.data, NodeData::Text { .. })
    }

    pub fn as_element(&self) -> Option<&QualName> {
        match &self.data {
            NodeData::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn attrs(&self) -> Option<&[Attribute]> {
        match &self.data {
            NodeData::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    pub fn attrs_mut(&mut self) -> Option<&mut Vec<Attribute>> {
        match &mut self.data {
            NodeData::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    /// The element's `id` attribute value, if it has one.
    pub fn element_id(&self) -> Option<&str> {
        self.get_attribute("id")
    }

    pub fn get_attribute(&self, name: &str) -> Option<&str> {
        self.attrs()?.iter().find_map(|a| {
            if a.qualified_name_eq(name) {
                Some(a.value.as_str())
            } else {
                None
            }
        })
    }

    pub fn set_attribute(&mut self, name: &str, value: String) {
        if let NodeData::Element { attrs, .. } = &mut self.data {
            // Match by qualified name, consistent with get_attribute and the
            // remove_attribute op. A parsed namespaced attribute is stored with
            // a separate prefix (e.g. xlink:href -> prefix="xlink", local="href");
            // matching on local name alone would miss it and push a duplicate.
            if let Some(attr) = attrs.iter_mut().find(|a| a.qualified_name_eq(name)) {
                attr.value = value;
            } else {
                attrs.push(Attribute {
                    name: QualName::new(None, Namespace::default(), LocalName::from(name)),
                    value,
                });
            }
        }
    }

    // Read a namespaced attribute by (namespace, localName).
    pub fn get_attribute_ns(&self, ns: &str, local: &str) -> Option<&str> {
        self.attrs()?.iter().find_map(|a| {
            if a.name.ns.as_ref() == ns && a.name.local.as_ref() == local {
                Some(a.value.as_str())
            } else {
                None
            }
        })
    }

    // Set a namespaced attribute using a proper QualName: prefix and local name
    // remain separate while qualified-name APIs and serialization reconstruct
    // `prefix:local` when needed.
    pub fn set_attribute_ns(&mut self, ns: &str, qualified: &str, value: String) {
        if let NodeData::Element { attrs, .. } = &mut self.data {
            let (prefix, local) = match qualified.split_once(':') {
                Some((prefix, local)) => (Some(Prefix::from(prefix)), local),
                None => (None, qualified),
            };
            if let Some(attr) = attrs
                .iter_mut()
                .find(|a| a.name.ns.as_ref() == ns && a.name.local.as_ref() == local)
            {
                attr.name.prefix = prefix;
                attr.value = value;
            } else {
                attrs.push(Attribute {
                    name: QualName::new(prefix, Namespace::from(ns), LocalName::from(local)),
                    value,
                });
            }
        }
    }

    pub fn remove_attribute_ns(&mut self, ns: &str, local: &str) {
        if let NodeData::Element { attrs, .. } = &mut self.data {
            attrs.retain(|a| {
                !(a.name.ns.as_ref() == ns && a.name.local.as_ref() == local)
            });
        }
    }

    pub fn text_content_of_text_node(&self) -> Option<&str> {
        match &self.data {
            NodeData::Text { contents } => Some(contents),
            _ => None,
        }
    }
}

#[derive(PartialEq, Eq)]
struct FormOwnershipKey {
    tag: Option<QualName>,
    id: Option<String>,
    form: Option<String>,
    connected: bool,
    links: [Option<NodeId>; 5],
}

impl FormOwnershipKey {
    fn of(node: &Node) -> Self {
        Self {
            tag: node.as_element().cloned(),
            id: node.get_attribute("id").map(str::to_owned),
            form: node.get_attribute("form").map(str::to_owned),
            connected: node.connected,
            links: [node.parent, node.first_child, node.last_child, node.prev_sibling, node.next_sibling],
        }
    }
}

pub struct DomTree {
    inner: RefCell<DomTreeInner>,
    form_id_cache: RefCell<HashMap<NodeId, HashMap<String, NodeId>>>,
    form_controls_cache: RefCell<HashMap<NodeId, Vec<NodeId>>>,
    form_cache_generation: Arc<AtomicU64>,
    form_cache_observers: RefCell<Vec<Weak<dyn Fn(u64) + Send + Sync>>>,
    // Only the last parser parent/child pair is cached; external tree changes
    // invalidate it rather than maintaining depths across DOM reparenting.
    pub(crate) parser_depth_cache: Cell<Option<(NodeId, usize, NodeId, usize)>>,
}

/// Host-fetched author CSS kept outside the page-visible DOM.
///
/// A linked stylesheet may participate in rendering even when the response is
/// not origin-clean. Keeping those bytes here prevents a synthetic `<style>`
/// node from exposing them through ordinary DOM APIs.
#[derive(Clone, Debug, Default)]
pub struct ExternalStylesheet {
    pub sources: Vec<Arc<str>>,
    pub origin_clean: bool,
    /// CSSOM edits are rule-owned, never mutations of the owner's DOM text.
    pub cssom_rules: Option<Vec<Arc<str>>>,
}

/// Live control state is separate from content attributes and serialization.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormControlState {
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub indeterminate: bool,
}

#[derive(Default)]
struct NodeAllocationGenerations {
    reused: HashMap<NodeId, u64>,
    next: u64,
    // EOF state shares this rare allocation without enlarging ordinary DOM storage.
    parser_started_scripts: HashSet<NodeId>,
    incomplete_document: bool,
}

pub(crate) struct DomTreeInner {
    pub(crate) nodes: Vec<Option<Node>>,
    pub(crate) free_list: Vec<u32>,
    node_generations: Option<Box<NodeAllocationGenerations>>,
    pub(crate) document: NodeId,
    /// Every live element whose `id` attribute has the key value, connected or
    /// not, in no particular order. Creation, attribute edits (all of which go
    /// through `new_node` or `with_node_mut`) and arena frees keep it complete,
    /// so a lookup never needs to scan the document.
    pub(crate) id_index: HashMap<String, Vec<NodeId>>,
    /// Every element local name this arena has ever allocated. It only grows,
    /// so a name missing here cannot be in the tree: selector queries use it
    /// to skip scanning for a tag the document never contained.
    element_names: HashSet<LocalName>,
    form_controls: HashMap<NodeId, FormControlState>,
    // Only parser-associated controls outside their form subtree need records.
    parser_form_owners: HashMap<NodeId, NodeId>,
    external_stylesheets: HashMap<NodeId, ExternalStylesheet>,
    external_stylesheet_generation: u64,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    /// Shadow roots are arena nodes with their own child list. They are kept
    /// outside the ordinary parent links so light-tree traversal never crosses
    /// into a shadow tree by accident.
    shadow_roots: HashMap<NodeId, ShadowRoot>,
    shadow_roots_by_host: HashMap<NodeId, NodeId>,
    /// Full-document HTML parsing enables declarative shadow roots. Fragment
    /// parsing (including innerHTML) deliberately leaves this false.
    pub(crate) allow_declarative_shadow_roots: bool,
    // Whether the document was parsed in (full) quirks mode. In quirks mode CSS
    // class and id selectors match ASCII-case-insensitively.
    pub(crate) quirks: bool,
}

impl DomTree {
    pub fn new() -> Self {
        let doc_node = Node {
            id: NodeId(0),
            connected: true,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            data: NodeData::Document,
        };
        DomTree {
            parser_depth_cache: Cell::new(None),
            form_id_cache: RefCell::new(HashMap::new()),
            form_controls_cache: RefCell::new(HashMap::new()),
            form_cache_generation: Arc::new(AtomicU64::new(0)),
            form_cache_observers: RefCell::new(Vec::new()),
            inner: RefCell::new(DomTreeInner {
                nodes: vec![Some(doc_node)],
                free_list: Vec::new(),
                node_generations: None,
                document: NodeId(0),
                id_index: HashMap::new(),
                element_names: HashSet::new(),
                form_controls: HashMap::new(),
                parser_form_owners: HashMap::new(),
                external_stylesheets: HashMap::new(),
                external_stylesheet_generation: 0,
                hovered: None,
                focused: None,
                shadow_roots: HashMap::new(),
                shadow_roots_by_host: HashMap::new(),
                allow_declarative_shadow_roots: false,
                quirks: false,
            }),
        }
    }

    pub fn document(&self) -> NodeId {
        self.inner.borrow().document
    }

    pub fn replace_external_stylesheet(
        &self,
        owner: NodeId,
        source: String,
        origin_clean: bool,
    ) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner
            .nodes
            .get(owner.index())
            .and_then(Option::as_ref)
            .is_none()
        {
            return false;
        }
        inner.external_stylesheets.insert(
            owner,
            ExternalStylesheet {
                sources: vec![Arc::from(source)],
                origin_clean,
                cssom_rules: None,
            },
        );
        inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
        true
    }

    pub fn append_external_stylesheet(
        &self,
        owner: NodeId,
        source: String,
        origin_clean: bool,
    ) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner
            .nodes
            .get(owner.index())
            .and_then(Option::as_ref)
            .is_none()
        {
            return false;
        }
        let sheet = inner
            .external_stylesheets
            .entry(owner)
            .or_insert_with(|| ExternalStylesheet {
                sources: Vec::new(),
                origin_clean: true,
                cssom_rules: None,
            });
        sheet.sources.push(Arc::from(source));
        sheet.origin_clean &= origin_clean;
        inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
        true
    }

    pub fn remove_external_stylesheet(&self, owner: NodeId) -> bool {
        let mut inner = self.inner.borrow_mut();
        let removed = inner.external_stylesheets.remove(&owner).is_some();
        if removed {
            inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
        }
        removed
    }

    pub fn external_stylesheet_generation(&self) -> u64 {
        self.inner.borrow().external_stylesheet_generation
    }

    pub fn has_cssom_stylesheet(&self, owner: NodeId) -> bool {
        self.inner.borrow().external_stylesheets.get(&owner)
            .is_some_and(|sheet| sheet.cssom_rules.is_some())
    }

    pub fn update_cssom_stylesheet(
        &self, owner: NodeId, index: usize, delete_count: usize,
        rules: Vec<String>, reset: bool,
    ) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(element) = inner.nodes.get(owner.index()).and_then(Option::as_ref)
            .and_then(Node::as_element) else { return false };
        if element.local.as_ref() != "style" { return false; }
        let sheet = inner.external_stylesheets.entry(owner).or_insert_with(|| ExternalStylesheet {
            origin_clean: true, ..ExternalStylesheet::default()
        });
        // Only inline owners reach this path. A cross-origin @import is kept
        // in sources, but does not make the owner's own CSS rules opaque.
        if reset {
            sheet.cssom_rules = Some(rules.into_iter().map(Arc::from).collect());
        } else {
            let Some(existing) = sheet.cssom_rules.as_mut() else { return false };
            if index > existing.len() || delete_count > existing.len() - index { return false; }
            existing.splice(index..index + delete_count, rules.into_iter().map(Arc::from));
        }
        true
    }

    pub fn clear_cssom_stylesheet(&self, owner: NodeId) -> bool {
        Self::clear_cssom_stylesheet_inner(&mut self.inner.borrow_mut(), owner)
    }

    fn clear_cssom_stylesheet_inner(inner: &mut DomTreeInner, owner: NodeId) -> bool {
        let removed = inner.external_stylesheets.get_mut(&owner)
            .is_some_and(|sheet| sheet.cssom_rules.take().is_some());
        if removed {
            inner.external_stylesheet_generation = inner.external_stylesheet_generation.wrapping_add(1);
            if inner.external_stylesheets.get(&owner).is_some_and(|sheet| sheet.sources.is_empty()) {
                inner.external_stylesheets.remove(&owner);
            }
        }
        removed
    }

    fn invalidate_cssom_source(inner: &mut DomTreeInner, node: NodeId) {
        if inner.external_stylesheets.is_empty() { return; }
        let mut current = Some(node);
        for _ in 0..inner.nodes.len() {
            let Some(id) = current else { break };
            Self::clear_cssom_stylesheet_inner(inner, id);
            current = inner.nodes.get(id.index()).and_then(Option::as_ref).and_then(|node| node.parent);
        }
    }

    pub fn external_stylesheet(&self, owner: NodeId) -> Option<ExternalStylesheet> {
        self.inner
            .borrow()
            .external_stylesheets
            .get(&owner)
            .cloned()
    }

    pub fn external_stylesheets(&self) -> HashMap<NodeId, ExternalStylesheet> {
        self.inner.borrow().external_stylesheets.clone()
    }

    pub fn form_control_state(&self, node: NodeId) -> Option<FormControlState> {
        self.inner.borrow().form_controls.get(&node).cloned()
    }

    pub fn form_control_value_matches(&self, node: NodeId, value: &str) -> bool {
        self.inner
            .borrow()
            .form_controls
            .get(&node)
            .and_then(|control| control.value.as_deref())
            == Some(value)
    }

    pub fn form_control_checked(&self, node: NodeId) -> Option<bool> {
        self.inner
            .borrow()
            .form_controls
            .get(&node)
            .and_then(|control| control.checked)
    }

    pub fn form_control_indeterminate(&self, node: NodeId) -> bool {
        self.inner
            .borrow()
            .form_controls
            .get(&node)
            .is_some_and(|control| control.indeterminate)
    }

    pub fn set_hovered(&self, node: Option<NodeId>) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.hovered == node {
            return false;
        }
        inner.hovered = node;
        true
    }

    pub fn is_hovered(&self, node: NodeId) -> bool {
        let inner = self.inner.borrow();
        let mut current = inner.hovered;
        while let Some(id) = current {
            if id == node {
                return true;
            }
            current = inner.nodes.get(id.index())
                .and_then(|entry| entry.as_ref())
                .and_then(|entry| entry.parent);
        }
        false
    }

    pub fn set_focused(&self, node: Option<NodeId>) -> bool {
        let mut inner = self.inner.borrow_mut();
        let node = node.filter(|id| inner.nodes.get(id.index())
            .and_then(Option::as_ref).is_some_and(|node| node.connected));
        if inner.focused == node { return false; }
        inner.focused = node;
        true
    }

    pub fn is_focused(&self, node: NodeId) -> bool {
        let inner = self.inner.borrow();
        inner.focused == Some(node) && inner.nodes.get(node.index())
            .and_then(Option::as_ref).is_some_and(|node| node.connected)
    }

    pub fn focused_node(&self) -> Option<NodeId> {
        let inner = self.inner.borrow();
        inner.focused.filter(|id| inner.nodes.get(id.index())
            .and_then(Option::as_ref).is_some_and(|node| node.connected))
    }

    pub fn update_form_control_state(&self, node: NodeId, update: impl FnOnce(&mut FormControlState)) {
        let mut inner = self.inner.borrow_mut();
        if inner.nodes.get(node.index()).is_some_and(|entry| entry.as_ref().is_some_and(Node::is_element)) {
            update(inner.form_controls.entry(node).or_default());
        }
    }

    /// Record whether the document was parsed in (full) quirks mode.
    pub fn set_quirks(&self, quirks: bool) {
        self.inner.borrow_mut().quirks = quirks;
    }

    /// Whether the document is in (full) quirks mode, in which CSS class and id
    /// selectors match ASCII-case-insensitively.
    pub fn is_quirks(&self) -> bool {
        self.inner.borrow().quirks
    }

    /// EOF in script text makes the element already started, even before a
    /// JavaScript realm is installed. This state follows the node, not its markup.
    pub fn parser_script_already_started(&self, node: NodeId) -> bool {
        self.inner.borrow().node_generations.as_ref()
            .is_some_and(|metadata| metadata.parser_started_scripts.contains(&node))
    }

    pub fn has_parser_started_scripts(&self) -> bool {
        self.inner.borrow().node_generations.as_ref()
            .is_some_and(|metadata| !metadata.parser_started_scripts.is_empty())
    }

    pub fn is_document_incomplete(&self) -> bool {
        self.inner.borrow().node_generations.as_ref()
            .is_some_and(|metadata| metadata.incomplete_document)
    }

    pub fn mark_document_incomplete(&self, incomplete: bool) {
        let mut inner = self.inner.borrow_mut();
        if incomplete {
            inner.node_generations.get_or_insert_with(|| Box::new(NodeAllocationGenerations::default()))
                .incomplete_document = true;
        } else if let Some(metadata) = inner.node_generations.as_mut() {
            metadata.incomplete_document = false;
        }
    }

    pub(crate) fn mark_parser_script_started(&self, node: NodeId) {
        self.inner.borrow_mut().node_generations
            .get_or_insert_with(|| Box::new(NodeAllocationGenerations::default()))
            .parser_started_scripts.insert(node);
    }

    pub(crate) fn set_allow_declarative_shadow_roots(&self, allow: bool) {
        self.inner.borrow_mut().allow_declarative_shadow_roots = allow;
    }

    pub(crate) fn allows_declarative_shadow_roots(&self) -> bool {
        self.inner.borrow().allow_declarative_shadow_roots
    }

    pub(crate) fn borrow_inner(&self) -> std::cell::Ref<'_, DomTreeInner> {
        self.inner.borrow()
    }


    /// Create and attach a native shadow-root node to `host`.
    pub fn attach_shadow_root(
        &self,
        host: NodeId,
        mode: ShadowRootMode,
    ) -> Result<NodeId, AttachShadowError> {
        {
            let inner = self.inner.borrow();
            let host_is_element = inner
                .nodes
                .get(host.index())
                .and_then(|node| node.as_ref())
                .is_some_and(Node::is_element);
            if !host_is_element {
                return Err(AttachShadowError::HostIsNotElement);
            }
            if inner.shadow_roots_by_host.contains_key(&host) {
                return Err(AttachShadowError::HostAlreadyHasShadowRoot);
            }
        }

        let root = self.new_node(NodeData::Document);
        // A freshly allocated document-fragment backing node satisfies every
        // invariant below. If this ever fails, remove it so the arena does not
        // retain an unreachable allocation.
        if let Err(error) = self.attach_shadow_root_node(host, root, mode) {
            self.remove(root);
            return Err(error);
        }
        Ok(root)
    }

    /// Attach an existing detached fragment node as a shadow root. html5ever's
    /// declarative-shadow hook supplies the template-contents fragment through
    /// this path, but the hook remains disabled until style/layout integration
    /// is ready.
    pub(crate) fn attach_shadow_root_node(
        &self,
        host: NodeId,
        root: NodeId,
        mode: ShadowRootMode,
    ) -> Result<(), AttachShadowError> {
        let mut inner = self.inner.borrow_mut();
        let host_is_element = inner
            .nodes
            .get(host.index())
            .and_then(|node| node.as_ref())
            .is_some_and(Node::is_element);
        if !host_is_element {
            return Err(AttachShadowError::HostIsNotElement);
        }
        if inner.shadow_roots_by_host.contains_key(&host) {
            return Err(AttachShadowError::HostAlreadyHasShadowRoot);
        }

        let valid_root = root != inner.document
            && !inner.shadow_roots.contains_key(&root)
            && inner
                .nodes
                .get(root.index())
                .and_then(|node| node.as_ref())
                .is_some_and(|node| {
                    matches!(node.data, NodeData::Document)
                        && node.parent.is_none()
                        && node.prev_sibling.is_none()
                        && node.next_sibling.is_none()
                });
        if !valid_root {
            return Err(AttachShadowError::InvalidShadowRoot);
        }

        self.invalidate_form_caches();
        let info = ShadowRoot {
            id: root,
            host,
            mode,
        };
        inner.shadow_roots.insert(root, info);
        inner.shadow_roots_by_host.insert(host, root);
        let connected = inner
            .nodes
            .get(host.index())
            .and_then(|node| node.as_ref())
            .is_some_and(|node| node.connected);
        Self::set_subtree_connected(&mut inner, root, connected);
        Ok(())
    }

    /// Return the native root hosted by `host`, including closed roots. Web API
    /// visibility is intentionally left to the caller.
    pub fn shadow_root(&self, host: NodeId) -> Option<NodeId> {
        self.inner.borrow().shadow_roots_by_host.get(&host).copied()
    }

    /// Whether any native shadow roots exist, including detached roots.
    pub fn has_shadow_roots(&self) -> bool {
        !self.inner.borrow().shadow_roots.is_empty()
    }

    pub fn shadow_root_info(&self, root: NodeId) -> Option<ShadowRoot> {
        self.inner.borrow().shadow_roots.get(&root).copied()
    }

    pub fn is_shadow_root(&self, node: NodeId) -> bool {
        self.inner.borrow().shadow_roots.contains_key(&node)
    }

    /// Return the root of `node`'s local tree scope. This follows ordinary
    /// parent links only, so a shadow descendant resolves to its ShadowRoot and
    /// a light descendant resolves to its document or detached subtree root.
    pub fn tree_scope_root(&self, node: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let mut current = node;
        for _ in 0..=inner.nodes.len() {
            let current_node = inner.nodes.get(current.index())?.as_ref()?;
            match current_node.parent {
                Some(parent) => current = parent,
                None => return Some(current),
            }
        }
        None
    }

    pub fn containing_shadow_root(&self, node: NodeId) -> Option<NodeId> {
        let root = self.tree_scope_root(node)?;
        self.is_shadow_root(root).then_some(root)
    }

    /// Return the topmost root after crossing ShadowRoot-to-host edges. This is
    /// the native counterpart of `getRootNode({ composed: true })`.
    pub fn shadow_including_root(&self, node: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let mut current = node;
        for _ in 0..=inner.nodes.len() {
            let current_node = inner.nodes.get(current.index())?.as_ref()?;
            if let Some(parent) = current_node.parent {
                current = parent;
            } else if let Some(root) = inner.shadow_roots.get(&current) {
                current = root.host;
            } else {
                return Some(current);
            }
        }
        None
    }

    /// Constant-time shadow-including connectivity. The bit is propagated over
    /// ordinary children and hosted shadow roots whenever a subtree moves.
    pub fn is_connected(&self, node: NodeId) -> bool {
        self.inner
            .borrow()
            .nodes
            .get(node.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|node| node.connected)
    }

    fn set_subtree_connected(inner: &mut DomTreeInner, root: NodeId, connected: bool) {
        // Fresh parser/framework insertions are overwhelmingly leaves. Avoid
        // allocating traversal state for the one-node case.
        let is_leaf = inner
            .nodes
            .get(root.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|node| node.first_child.is_none())
            && !inner.shadow_roots_by_host.contains_key(&root);
        if is_leaf {
            if !connected { Self::clear_cssom_stylesheet_inner(inner, root); }
            if let Some(Some(node)) = inner.nodes.get_mut(root.index()) {
                node.connected = connected;
            }
            return;
        }

        let mut stack = vec![root];
        let mut seen = HashSet::new();
        while let Some(node_id) = stack.pop() {
            if !seen.insert(node_id) {
                continue;
            }
            if !connected { Self::clear_cssom_stylesheet_inner(inner, node_id); }
            let (mut child, shadow_root) = match inner
                .nodes
                .get_mut(node_id.index())
                .and_then(|entry| entry.as_mut())
            {
                Some(node) => {
                    node.connected = connected;
                    (node.first_child, inner.shadow_roots_by_host.get(&node_id).copied())
                }
                None => continue,
            };
            if let Some(root) = shadow_root {
                stack.push(root);
            }
            // Valid trees terminate naturally. The bound is defense in depth
            // against a corrupt sibling cycle, which must not spin here.
            for _ in 0..=inner.nodes.len() {
                let Some(child_id) = child else { break };
                stack.push(child_id);
                child = inner
                    .nodes
                    .get(child_id.index())
                    .and_then(|entry| entry.as_ref())
                    .and_then(|node| node.next_sibling);
            }
        }
    }

    fn host_including_parent(inner: &DomTreeInner, node: NodeId) -> Option<NodeId> {
        inner
            .nodes
            .get(node.index())
            .and_then(|entry| entry.as_ref())
            .and_then(|entry| entry.parent)
            .or_else(|| inner.shadow_roots.get(&node).map(|root| root.host))
    }

    /// Whether `ancestor` is an inclusive ancestor of `node` through ordinary
    /// parent links only (a shadow root ends the walk), as MutationObserver
    /// subtree matching requires. Bounded like the other ancestor walks.
    /// Whether `node` is in `descendants(ancestor)`, answered by walking up
    /// from `node` instead of collecting the subtree.
    pub fn is_descendant(&self, ancestor: NodeId, node: NodeId) -> bool {
        let exists = self.inner.borrow().nodes.get(ancestor.index()).is_some_and(Option::is_some);
        exists && node != ancestor && self.is_inclusive_ancestor(ancestor, node)
    }

    pub fn is_inclusive_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        let inner = self.inner.borrow();
        let mut current = Some(node);
        for _ in 0..=inner.nodes.len() {
            let Some(id) = current else { return false };
            if id == ancestor {
                return true;
            }
            current = inner
                .nodes
                .get(id.index())
                .and_then(|entry| entry.as_ref())
                .and_then(|entry| entry.parent);
        }
        false
    }

    /// Whether `ancestor` is a host-including inclusive ancestor of `node`, the
    /// DOM pre-insertion check that stops a node from being inserted into its
    /// own subtree. Uses the same bounded walk as the reparenting guards.
    pub fn is_host_including_inclusive_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        if ancestor == node {
            return true;
        }
        let inner = self.inner.borrow();
        Self::would_create_host_including_cycle(&inner, node, ancestor)
    }

    /// DOM insertion rejects a node when it is a host-including inclusive
    /// ancestor of the destination parent. Ordinary parent links are not enough
    /// for this check because a ShadowRoot's parent is intentionally null.
    fn would_create_host_including_cycle(
        inner: &DomTreeInner,
        parent: NodeId,
        child: NodeId,
    ) -> bool {
        let child_can_be_ancestor = inner
            .nodes
            .get(child.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|entry| entry.first_child.is_some())
            || inner.shadow_roots_by_host.contains_key(&child);
        if !child_can_be_ancestor {
            return false;
        }

        let mut current = Some(parent);
        for _ in 0..=inner.nodes.len() {
            let node = match current {
                Some(node) => node,
                None => return false,
            };
            if node == child {
                return true;
            }
            current = Self::host_including_parent(inner, node);
        }

        // A valid host-including chain cannot be longer than the arena. Refuse
        // mutation if pre-existing corruption ever violates that invariant.
        true
    }

    /// Whether an element with this local name was ever allocated in this
    /// tree. `false` is exact; `true` may refer to a detached or freed node.
    pub fn may_contain_element_named(&self, local: &LocalName) -> bool {
        self.inner.borrow().element_names.contains(local)
    }

    pub fn new_node(&self, data: NodeData) -> NodeId {
        let mut inner = self.inner.borrow_mut();
        let id = if let Some(slot) = inner.free_list.pop() {
            let generations = inner.node_generations
                .get_or_insert_with(|| Box::new(NodeAllocationGenerations::default()));
            generations.next = generations.next.wrapping_add(1).max(1);
            let generation = generations.next;
            generations.reused.insert(NodeId(slot), generation);
            NodeId(slot)
        } else {
            let idx = inner.nodes.len() as u32;
            inner.nodes.push(None);
            NodeId(idx)
        };

        if let NodeData::Element { ref name, .. } = data {
            if !inner.element_names.contains(&name.local) {
                inner.element_names.insert(name.local.clone());
            }
        }

        inner.nodes[id.index()] = Some(Node {
            id,
            connected: false,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            data,
        });
        if let Some(value) = inner.nodes[id.index()].as_ref().and_then(Node::element_id) {
            let value = value.to_string();
            Self::index_element_id(&mut inner, id, &value);
        }
        id
    }

    /// Identity of this allocation of an arena slot. Appended slots need no
    /// generation entry; reuse changes only the reused slot's identity.
    pub fn node_allocation_generation(&self, id: NodeId) -> Option<u64> {
        let inner = self.inner.borrow();
        inner.nodes.get(id.index())?.as_ref()?;
        Some(inner.node_generations.as_ref()
            .and_then(|generations| generations.reused.get(&id)).copied().unwrap_or(0))
    }

    fn index_element_id(inner: &mut DomTreeInner, node: NodeId, value: &str) {
        let entry = inner.id_index.entry(value.to_string()).or_default();
        if !entry.contains(&node) {
            entry.push(node);
        }
    }

    fn unindex_element_id(inner: &mut DomTreeInner, node: NodeId, value: &str) {
        if let Some(entry) = inner.id_index.get_mut(value) {
            entry.retain(|&candidate| candidate != node);
            if entry.is_empty() {
                inner.id_index.remove(value);
            }
        }
    }

    pub fn get_node(&self, id: NodeId) -> Option<Node> {
        self.inner.borrow().nodes.get(id.index())?.clone()
    }

    /// Read a node without copying its text or attributes. Drop the guard
    /// before mutating this tree; use `get_node` when an owned snapshot is needed.
    pub fn borrow_node(&self, id: NodeId) -> Option<std::cell::Ref<'_, Node>> {
        std::cell::Ref::filter_map(self.inner.borrow(), |inner| {
            inner.nodes.get(id.index())?.as_ref()
        }).ok()
    }

    pub fn with_node<F, R>(&self, id: NodeId, f: F) -> Option<R>
    where
        F: FnOnce(&Node) -> R,
    {
        let inner = self.inner.borrow();
        inner.nodes.get(id.index())?.as_ref().map(f)
    }

    pub fn with_node_mut<F, R>(&self, id: NodeId, f: F) -> Option<R>
    where
        F: FnOnce(&mut Node) -> R,
    {
        self.parser_depth_cache.set(None);
        let form_cache_active = Arc::strong_count(&self.form_cache_generation) > 1
            || !self.form_cache_observers.borrow().is_empty()
            || !self.form_id_cache.borrow().is_empty()
            || !self.form_controls_cache.borrow().is_empty();
        let mut inner = self.inner.borrow_mut();
        if inner.nodes.get(id.index()).and_then(Option::as_ref)
            .is_some_and(|node| matches!(node.data, NodeData::Text { .. })) {
            Self::invalidate_cssom_source(&mut inner, id);
        }
        let old_key = if form_cache_active {
            inner.nodes.get(id.index()).and_then(Option::as_ref).map(FormOwnershipKey::of)
        } else { None };
        let old_form = if !inner.parser_form_owners.is_empty() && inner.parser_form_owners.contains_key(&id) {
            inner.nodes.get(id.index())?.as_ref()?.get_attribute("form").map(str::to_owned)
        } else {
            None
        };
        let old_element_id = inner.nodes.get(id.index())?.as_ref()?.element_id().map(str::to_owned);
        let result = inner.nodes.get_mut(id.index())?.as_mut().map(f);
        let new_element_id = inner.nodes.get(id.index()).and_then(Option::as_ref).and_then(Node::element_id);
        if new_element_id != old_element_id.as_deref() {
            let new_element_id = new_element_id.map(str::to_owned);
            if let Some(old) = &old_element_id {
                Self::unindex_element_id(&mut inner, id, old);
            }
            if let Some(new) = &new_element_id {
                Self::index_element_id(&mut inner, id, new);
            }
        }
        if !inner.parser_form_owners.is_empty() && inner.parser_form_owners.contains_key(&id)
            && inner.nodes.get(id.index())?.as_ref()?.get_attribute("form") != old_form.as_deref() {
            inner.parser_form_owners.remove(&id);
        }
        let ownership_changed = form_cache_active
            && inner.nodes.get(id.index()).and_then(Option::as_ref).map(FormOwnershipKey::of) != old_key;
        drop(inner);
        if ownership_changed { self.invalidate_form_caches(); }
        result
    }

    pub fn append_child(&self, parent_id: NodeId, child_id: NodeId) {
        self.parser_depth_cache.set(None);
        // Per DOM spec, appending a node to itself is a HierarchyRequestError;
        // here we treat it as a no-op rather than panic. Without this the
        // sibling-pointer fixup below sets the node's prev_sibling to itself
        // and every later child-walk loops forever (same failure mode that
        // insert_before's self-cycle guard was added to prevent).
        if parent_id == child_id {
            return;
        }
        // A ShadowRoot is never itself an ordinary child, and moving a host
        // below its own root would create a cycle even though the root's parent
        // pointer is null. Follow both ordinary parents and root-to-host edges.
        let (parent_connected, child_connected) = {
            let inner = self.inner.borrow();
            let parent_exists = inner
                .nodes
                .get(parent_id.index())
                .is_some_and(Option::is_some);
            let child_exists = inner
                .nodes
                .get(child_id.index())
                .is_some_and(Option::is_some);
            // A leaf which is not a shadow host cannot be an inclusive
            // ancestor of the destination parent. Detached framework tree
            // construction appends thousands of freshly-created leaves; doing
            // a complete parent walk for each one makes a deep chain O(n²).
            // Non-leaves and shadow hosts retain the full host-including cycle
            // check, where reparenting really can create a cycle.
            let child_can_be_ancestor = inner
                .nodes
                .get(child_id.index())
                .and_then(|entry| entry.as_ref())
                .is_some_and(|child| child.first_child.is_some())
                || inner.shadow_roots_by_host.contains_key(&child_id);
            if !parent_exists
                || !child_exists
                || inner.shadow_roots.contains_key(&child_id)
                || (child_can_be_ancestor
                    && Self::would_create_host_including_cycle(&inner, parent_id, child_id))
            {
                return;
            }
            let parent_connected = inner
                .nodes
                .get(parent_id.index())
                .and_then(|entry| entry.as_ref())
                .is_some_and(|parent| parent.connected);
            let child_connected = inner
                .nodes
                .get(child_id.index())
                .and_then(|entry| entry.as_ref())
                .is_some_and(|child| child.connected);
            (parent_connected, child_connected)
        };
        self.detach_for_reparent(child_id, child_connected && !parent_connected);

        let mut inner = self.inner.borrow_mut();
        Self::invalidate_cssom_source(&mut inner, parent_id);

        let old_last = inner.nodes.get(parent_id.index())
            .and_then(|n| n.as_ref())
            .and_then(|n| n.last_child);

        if let Some(Some(child)) = inner.nodes.get_mut(child_id.index()) {
            child.parent = Some(parent_id);
            child.prev_sibling = old_last;
            child.next_sibling = None;
        }

        if let Some(old_last_id) = old_last {
            if let Some(Some(old_last_node)) = inner.nodes.get_mut(old_last_id.index()) {
                old_last_node.next_sibling = Some(child_id);
            }
        }

        if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
            if parent.first_child.is_none() {
                parent.first_child = Some(child_id);
            }
            parent.last_child = Some(child_id);
        }
        if parent_connected && !child_connected {
            Self::set_subtree_connected(&mut inner, child_id, true);
        }
    }

    pub fn insert_before(&self, existing_id: NodeId, new_sibling_id: NodeId) {
        self.parser_depth_cache.set(None);
        // Per DOM spec: if the node being inserted IS the reference node,
        // the operation is a no-op (the node is already in its target
        // position). Without this, the linked-list fixup below sets the
        // node's prev_sibling and next_sibling to itself, creating a cycle
        // -- every later traversal (childNodes, querySelectorAll, etc) then
        // loops forever and the test page hangs while obscura burns RAM.
        if existing_id == new_sibling_id {
            return;
        }
        let (parent_id, parent_connected) = {
            let inner = self.inner.borrow();
            match inner.nodes.get(existing_id.index()).and_then(|n| n.as_ref()).and_then(|n| n.parent) {
                Some(parent) => {
                    let connected = inner
                        .nodes
                        .get(parent.index())
                        .and_then(|entry| entry.as_ref())
                        .is_some_and(|node| node.connected);
                    (parent, connected)
                }
                None => return,
            }
        };

        // Apply the same host-including cycle and root-node constraints as
        // append_child. A leaf host still needs this check because its hosted
        // root is not present in the ordinary child list.
        {
            let inner = self.inner.borrow();
            let new_exists = inner
                .nodes
                .get(new_sibling_id.index())
                .is_some_and(Option::is_some);
            if !new_exists
                || inner.shadow_roots.contains_key(&new_sibling_id)
                || Self::would_create_host_including_cycle(&inner, parent_id, new_sibling_id)
            {
                return;
            }
        }

        let child_connected = self.is_connected(new_sibling_id);
        self.detach_for_reparent(
            new_sibling_id,
            child_connected && !parent_connected,
        );

        // Read existing's prev AFTER detaching new. If new was existing's
        // immediate previous sibling, detach moved that pointer; using the
        // pre-detach value would splice new.next_sibling = new (a self-cycle)
        // and hang every later sibling walk. This is what hung ebay.com.
        let prev_id = {
            let inner = self.inner.borrow();
            inner.nodes.get(existing_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.prev_sibling)
        };

        let mut inner = self.inner.borrow_mut();

        if let Some(Some(node)) = inner.nodes.get_mut(new_sibling_id.index()) {
            node.parent = Some(parent_id);
            node.prev_sibling = prev_id;
            node.next_sibling = Some(existing_id);
        }
        Self::invalidate_cssom_source(&mut inner, parent_id);

        if let Some(Some(node)) = inner.nodes.get_mut(existing_id.index()) {
            node.prev_sibling = Some(new_sibling_id);
        }

        if let Some(prev) = prev_id {
            if let Some(Some(node)) = inner.nodes.get_mut(prev.index()) {
                node.next_sibling = Some(new_sibling_id);
            }
        } else if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
            parent.first_child = Some(new_sibling_id);
        }
        if parent_connected && !child_connected {
            Self::set_subtree_connected(&mut inner, new_sibling_id, true);
        }
    }

    pub fn detach(&self, node_id: NodeId) {
        self.detach_for_reparent(node_id, true);
    }

    fn detach_for_reparent(&self, node_id: NodeId, disconnect: bool) {
        self.parser_depth_cache.set(None);
        self.invalidate_form_caches();
        let mut inner = self.inner.borrow_mut();

        // The document and registered ShadowRoots have no ordinary parent and
        // cannot be detached through light-tree mutation APIs.
        if node_id == inner.document || inner.shadow_roots.contains_key(&node_id) {
            return;
        }

        let (parent_id, prev_id, next_id) = match inner.nodes.get(node_id.index()).and_then(|n| n.as_ref()) {
            Some(node) => (node.parent, node.prev_sibling, node.next_sibling),
            None => return,
        };
        Self::invalidate_cssom_source(&mut inner, node_id);
        if parent_id.is_some() && !inner.parser_form_owners.is_empty() {
            let inner = &mut *inner;
            let nodes = &inner.nodes;
            inner.parser_form_owners.retain(|control, form| {
                !Self::ordinary_ancestor(nodes, node_id, *control)
                    && !Self::ordinary_ancestor(nodes, node_id, *form)
            });
        }
        if disconnect && inner
            .nodes
            .get(node_id.index())
            .and_then(|entry| entry.as_ref())
            .is_some_and(|node| node.connected)
        {
            if inner.focused.is_some_and(|focused|
                Self::ordinary_ancestor(&inner.nodes, node_id, focused)) {
                inner.focused = None;
            }
            Self::set_subtree_connected(&mut inner, node_id, false);
        }

        if let Some(prev) = prev_id {
            if let Some(Some(node)) = inner.nodes.get_mut(prev.index()) {
                node.next_sibling = next_id;
            }
        } else if let Some(parent_id) = parent_id {
            if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
                parent.first_child = next_id;
            }
        }

        if let Some(next) = next_id {
            if let Some(Some(node)) = inner.nodes.get_mut(next.index()) {
                node.prev_sibling = prev_id;
            }
        } else if let Some(parent_id) = parent_id {
            if let Some(Some(parent)) = inner.nodes.get_mut(parent_id.index()) {
                parent.last_child = prev_id;
            }
        }

        if let Some(Some(node)) = inner.nodes.get_mut(node_id.index()) {
            node.parent = None;
            node.prev_sibling = None;
            node.next_sibling = None;
        }
    }

    /// Detach a node from its parent. Unlike `remove()`, this does NOT free
    /// the nodes: the JS side may still hold references to the wrappers. The
    /// id index keeps the detached elements; lookups only return connected
    /// ones, so a later reinsertion is found again.
    pub fn remove_child(&self, node_id: NodeId) {
        self.detach(node_id);
    }

    pub fn remove(&self, node_id: NodeId) {
        let nodes_to_remove = self.inclusive_owned_subtrees(node_id);
        if nodes_to_remove.is_empty() {
            return;
        }
        self.detach(node_id);
        let mut inner = self.inner.borrow_mut();

        let mut ids_to_remove = Vec::new();
        for &id in &nodes_to_remove {
            if let Some(Some(node)) = inner.nodes.get(id.index()) {
                if let Some(id_val) = node.element_id() {
                    ids_to_remove.push((id, id_val.to_string()));
                }
            }
        }

        for (node, id_str) in ids_to_remove {
            Self::unindex_element_id(&mut inner, node, &id_str);
        }

        // Remove both directions before freeing any arena slot. Otherwise a
        // reused NodeId could inherit an old host/root relationship.
        for &id in &nodes_to_remove {
            if let Some(root) = inner.shadow_roots.remove(&id) {
                if inner.shadow_roots_by_host.get(&root.host) == Some(&id) {
                    inner.shadow_roots_by_host.remove(&root.host);
                }
            }
            if let Some(root_id) = inner.shadow_roots_by_host.remove(&id) {
                inner.shadow_roots.remove(&root_id);
            }
        }

        // Only free slots that are currently live. Freeing an out-of-range id
        // would panic on direct indexing, and freeing an already-freed slot
        // would push it onto the free list a second time — later handing the
        // same NodeId to two live nodes (aliasing).
        if !inner.parser_form_owners.is_empty() {
            let freed: HashSet<_> = nodes_to_remove.iter().copied().collect();
            inner.parser_form_owners.retain(|control, form| {
                !freed.contains(control) && !freed.contains(form)
            });
        }
        for id in nodes_to_remove {
            if matches!(inner.nodes.get(id.index()), Some(Some(_))) {
                inner.form_controls.remove(&id);
                if let Some(metadata) = inner.node_generations.as_mut() {
                    metadata.parser_started_scripts.remove(&id);
                }
                inner.nodes[id.index()] = None;
                inner.free_list.push(id.0);
            }
        }
    }

    /// Collect an ordinary subtree plus every shadow tree owned by a host in
    /// that subtree. This is used only by the arena-freeing path; normal DOM
    /// traversal must remain tree-scoped and therefore never follows host edges.
    fn inclusive_owned_subtrees(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        if !inner
            .nodes
            .get(node_id.index())
            .is_some_and(Option::is_some)
        {
            return Vec::new();
        }

        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![node_id];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            let Some(node) = inner
                .nodes
                .get(current.index())
                .and_then(|entry| entry.as_ref())
            else {
                continue;
            };
            result.push(current);

            if let Some(root) = inner.shadow_roots_by_host.get(&current) {
                stack.push(*root);
            }

            let mut children = Vec::new();
            let mut child = node.first_child;
            while let Some(child_id) = child {
                children.push(child_id);
                if children.len() > inner.nodes.len() {
                    break;
                }
                child = inner
                    .nodes
                    .get(child_id.index())
                    .and_then(|entry| entry.as_ref())
                    .and_then(|entry| entry.next_sibling);
            }
            stack.extend(children.into_iter().rev());
        }
        result
    }

    /// Find an immediate child without allocating a child-list snapshot.
    pub fn find_child(&self, parent: NodeId, mut matches: impl FnMut(&Node) -> bool) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let mut child = inner.nodes.get(parent.index())?.as_ref()?.first_child;
        // Keep the same corrupt-sibling backstop as children().
        for _ in 0..inner.nodes.len() {
            let id = child?;
            let node = inner.nodes.get(id.index())?.as_ref()?;
            if matches(node) { return Some(id); }
            child = node.next_sibling;
        }
        None
    }

    pub fn children(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let mut result = Vec::new();
        let mut current = inner.nodes.get(node_id.index())
            .and_then(|n| n.as_ref())
            .and_then(|n| n.first_child);
        while let Some(child_id) = current {
            result.push(child_id);
            // Defense in depth: a valid sibling chain is at most nodes.len()
            // long. Exceeding that means next_sibling forms a cycle (which the
            // append_child / insert_before guards prevent); stop rather than
            // loop forever. On a valid tree this bound is never reached.
            if result.len() > inner.nodes.len() {
                break;
            }
            current = inner.nodes.get(child_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.next_sibling);
        }
        result
    }

    /// HTML table rows: header sections first, body/direct rows in tree order,
    /// and footer sections last. Nested tables do not contribute rows.
    pub fn table_rows(&self, table: NodeId) -> Option<Vec<NodeId>> {
        let html_tag = |id| self.html_element_local_name(id);
        if html_tag(table).as_ref().map(|tag| tag.as_ref()) != Some("table") {
            return None;
        }
        let mut head = Vec::new();
        let mut body = Vec::new();
        let mut foot = Vec::new();
        for child in self.children(table) {
            let Some(tag) = html_tag(child) else { continue };
            let rows = match tag.as_ref() {
                "tr" => { body.push(child); continue; }
                "thead" => &mut head,
                "tbody" => &mut body,
                "tfoot" => &mut foot,
                _ => continue,
            };
            rows.extend(self.children(child).into_iter().filter(|row| {
                html_tag(*row).as_ref().map(|tag| tag.as_ref()) == Some("tr")
            }));
        }
        head.extend(body);
        head.extend(foot);
        Some(head)
    }

    fn html_named_children(&self, parent: NodeId, parents: &[&str], children: &[&str]) -> Option<Vec<NodeId>> {
        let tag = self.html_element_local_name(parent)?;
        if !parents.contains(&tag.as_ref()) { return None; }
        Some(self.children(parent).into_iter().filter(|child| {
            self.html_element_local_name(*child).is_some_and(|tag| children.contains(&tag.as_ref()))
        }).collect())
    }

    pub fn table_interface(&self, node: NodeId) -> Option<&'static str> {
        match self.html_element_local_name(node)?.as_ref() {
            "table" => Some("HTMLTableElement"),
            "thead" | "tbody" | "tfoot" => Some("HTMLTableSectionElement"),
            "tr" => Some("HTMLTableRowElement"),
            "td" | "th" => Some("HTMLTableCellElement"),
            _ => None,
        }
    }

    pub fn table_sections(&self, table: NodeId, section: &str) -> Option<Vec<NodeId>> {
        if !["thead", "tbody", "tfoot"].contains(&section) { return None; }
        self.html_named_children(table, &["table"], &[section])
    }

    pub fn table_section_rows(&self, section: NodeId) -> Option<Vec<NodeId>> {
        self.html_named_children(section, &["thead", "tbody", "tfoot"], &["tr"])
    }

    pub fn table_row_cells(&self, row: NodeId) -> Option<Vec<NodeId>> {
        self.html_named_children(row, &["tr"], &["td", "th"])
    }

    pub fn table_row_index(&self, row: NodeId, section_only: bool) -> Option<isize> {
        if self.html_element_local_name(row)?.as_ref() != "tr" { return None; }
        let Some(parent) = self.with_node(row, |node| node.parent).flatten() else { return Some(-1) };
        let rows = match self.html_element_local_name(parent).as_ref().map(|tag| tag.as_ref()) {
            Some("table") => self.table_rows(parent),
            Some("thead" | "tbody" | "tfoot") if section_only => self.table_section_rows(parent),
            Some("thead" | "tbody" | "tfoot") => {
                self.with_node(parent, |node| node.parent).flatten().and_then(|table| self.table_rows(table))
            }
            _ => None,
        };
        Some(rows.and_then(|rows| rows.iter().position(|candidate| *candidate == row))
            .map(|index| index as isize).unwrap_or(-1))
    }

    pub fn table_cell_index(&self, cell: NodeId) -> Option<isize> {
        let tag = self.html_element_local_name(cell)?;
        if !["td", "th"].contains(&tag.as_ref()) { return None; }
        let cells = self.with_node(cell, |node| node.parent).flatten()
            .and_then(|row| self.table_row_cells(row));
        Some(cells.and_then(|cells| cells.iter().position(|candidate| *candidate == cell))
            .map(|index| index as isize).unwrap_or(-1))
    }

    fn html_element_local_name(&self, id: NodeId) -> Option<LocalName> {
        self.with_node(id, |node| {
            node.as_element().filter(|name| {
                name.ns.as_ref() == "http://www.w3.org/1999/xhtml"
            }).map(|name| name.local.clone())
        }).flatten()
    }

    fn ordinary_ancestor(nodes: &[Option<Node>], ancestor: NodeId, node: NodeId) -> bool {
        let mut current = Some(node);
        for _ in 0..=nodes.len() {
            let Some(id) = current else { return false };
            if id == ancestor { return true; }
            current = nodes.get(id.index()).and_then(Option::as_ref).and_then(|node| node.parent);
        }
        eprintln!("obscura: form-owner ancestor cap hit - tree has a cycle");
        false
    }

    fn invalidate_form_caches(&self) {
        let generation = self.form_cache_generation.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.form_cache_observers.borrow_mut().retain(|observer| {
            if let Some(observer) = observer.upgrade() {
                observer(generation);
                true
            } else { false }
        });
        self.form_id_cache.borrow_mut().clear();
        self.form_controls_cache.borrow_mut().clear();
    }

    pub fn form_cache_generation_handle(&self) -> Arc<AtomicU64> {
        self.form_cache_generation.clone()
    }

    pub fn watch_form_cache_generation(&self, observer: Weak<dyn Fn(u64) + Send + Sync>) {
        self.form_cache_observers.borrow_mut().push(observer);
    }

    fn ordinary_root(inner: &DomTreeInner, node: NodeId) -> Option<NodeId> {
        let mut current = node;
        for _ in 0..=inner.nodes.len() {
            let node = inner.nodes.get(current.index())?.as_ref()?;
            match node.parent {
                Some(parent) => current = parent,
                None => return Some(current),
            }
        }
        eprintln!("obscura: form-owner root cap hit - tree has a cycle");
        None
    }

    fn html_tag(node: &Node) -> Option<&str> {
        node.as_element().filter(|name| name.ns.as_ref() == "http://www.w3.org/1999/xhtml")
            .map(|name| name.local.as_ref())
    }

    fn is_listed_control(node: &Node) -> bool {
        matches!(Self::html_tag(node), Some("button" | "fieldset" | "input" | "object" | "output" | "select" | "textarea"))
    }

    // One borrowed preorder walk, carrying the nearest form rather than doing
    // a DOM op and ancestor walk for every control. Shadow trees stay separate.
    fn visit_form_tree(
        inner: &DomTreeInner, root: NodeId,
        mut visit: impl FnMut(NodeId, &Node, Option<NodeId>) -> bool,
    ) -> Option<()> {
        let mut next = Some((root, None));
        let mut siblings = Vec::new();
        let mut remaining = inner.nodes.len();
        while let Some((id, owner)) = next.take() {
            if remaining == 0 {
                eprintln!("obscura: form-controls traversal cap hit - tree has a cycle");
                return None;
            }
            remaining -= 1;
            let node = inner.nodes.get(id.index())?.as_ref()?;
            if !visit(id, node, owner) { return Some(()); }
            let sibling = if id == root { None } else { node.next_sibling.map(|id| (id, owner)) };
            if let Some(child) = node.first_child {
                if let Some(sibling) = sibling { siblings.push(sibling); }
                next = Some((child, if Self::html_tag(node) == Some("form") { Some(id) } else { owner }));
            } else {
                next = sibling.or_else(|| siblings.pop());
            }
        }
        Some(())
    }

    pub fn set_parser_form_owner(&self, control: NodeId, form: NodeId, parent: NodeId) {
        if self.is_inclusive_ancestor(form, parent) { return; }
        self.invalidate_form_caches();
        self.inner.borrow_mut().parser_form_owners.insert(control, form);
    }

    /// Resolve explicit, parser and ancestor ownership within one ordinary tree.
    pub fn form_owner(&self, control: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let node = inner.nodes.get(control.index())?.as_ref()?;
        if Self::is_listed_control(node) {
            if let Some(id) = node.get_attribute("form").filter(|_| node.connected) {
                if id.is_empty() { return None; }
                let root = Self::ordinary_root(&inner, control)?;
                if let Some(ids) = self.form_id_cache.borrow().get(&root) {
                    return ids.get(id).copied().filter(|nid| {
                        inner.nodes.get(nid.index()).and_then(Option::as_ref)
                            .is_some_and(|node| Self::html_tag(node) == Some("form"))
                    });
                }
                let mut ids = HashMap::new();
                Self::visit_form_tree(&inner, root, |nid, node, _| {
                    if node.is_element() {
                        if let Some(id) = node.get_attribute("id") { ids.entry(id.to_owned()).or_insert(nid); }
                    }
                    true
                })?;
                let found = ids.get(id).copied().filter(|nid| {
                    inner.nodes.get(nid.index()).and_then(Option::as_ref)
                        .is_some_and(|node| Self::html_tag(node) == Some("form"))
                });
                self.form_id_cache.borrow_mut().insert(root, ids);
                return found;
            }
            if let Some(owner) = inner.parser_form_owners.get(&control).copied() {
                if Self::ordinary_root(&inner, owner).is_some_and(|root| {
                    Some(root) == Self::ordinary_root(&inner, control)
                }) {
                    return Some(owner);
                }
            }
        }
        let mut parent = node.parent;
        for _ in 0..=inner.nodes.len() {
            let id = parent?;
            let node = inner.nodes.get(id.index())?.as_ref()?;
            if Self::html_tag(node) == Some("form") { return Some(id); }
            parent = node.parent;
        }
        eprintln!("obscura: form-owner ancestor cap hit - tree has a cycle");
        None
    }

    /// Listed controls owned by a form, in tree order, without selector parsing
    /// or per-control JavaScript ownership checks.
    pub fn form_controls(&self, form: NodeId) -> Option<Vec<NodeId>> {
        let inner = self.inner.borrow();
        let node = inner.nodes.get(form.index())?.as_ref()?;
        if Self::html_tag(node) != Some("form") { return None; }
        if let Some(controls) = self.form_controls_cache.borrow().get(&form) {
            return Some(controls.clone());
        }
        let id = node.get_attribute("id").filter(|id| !id.is_empty());
        let has_parser_controls = inner.parser_form_owners.values().any(|owner| *owner == form);
        let root = if (node.connected && id.is_some()) || has_parser_controls {
            Self::ordinary_root(&inner, form)?
        } else { form };
        let mut first_id = None;
        let mut candidates = Vec::new();
        Self::visit_form_tree(&inner, root, |nid, node, ancestor_form| {
            if first_id.is_none() && id.is_some() && node.is_element() && node.get_attribute("id") == id {
                first_id = Some(nid);
            }
            if Self::is_listed_control(node) {
                if let Some(attribute) = node.get_attribute("form").filter(|_| node.connected) {
                    if Some(attribute) == id { candidates.push((nid, true)); }
                } else {
                    let owner = inner.parser_form_owners.get(&nid).copied().or(ancestor_form);
                    if owner == Some(form) { candidates.push((nid, false)); }
                }
            }
            true
        })?;
        let controls: Vec<_> = candidates.into_iter().filter_map(|(nid, explicit)| {
            (!explicit || first_id == Some(form)).then_some(nid)
        }).collect();
        self.form_controls_cache.borrow_mut().insert(form, controls.clone());
        Some(controls)
    }

    /// Options owned by this select, excluding nested select, datalist and
    /// option subtrees rather than treating every descendant as an option.
    pub fn select_options(&self, select: NodeId) -> Option<Vec<NodeId>> {
        if self.html_element_local_name(select).as_ref().map(|name| name.as_ref()) != Some("select") {
            return None;
        }
        let mut options = Vec::new();
        let mut pending: Vec<_> = self.children(select).into_iter().rev().collect();
        let mut remaining = self.node_slot_count();
        while let Some(node) = pending.pop() {
            if remaining == 0 {
                eprintln!("obscura: select-options traversal cap hit - tree has a cycle");
                return None;
            }
            remaining -= 1;
            match self.html_element_local_name(node).as_ref().map(|name| name.as_ref()) {
                Some("option") => options.push(node),
                Some("select" | "datalist") => {},
                _ => pending.extend(self.children(node).into_iter().rev()),
            }
        }
        Some(options)
    }

    pub fn option_index(&self, option: NodeId) -> Option<usize> {
        if self.html_element_local_name(option).as_ref().map(|name| name.as_ref()) != Some("option") {
            return None;
        }
        let mut parent = self.with_node(option, |node| node.parent).flatten();
        let mut remaining = self.node_slot_count();
        while let Some(node) = parent {
            if remaining == 0 {
                eprintln!("obscura: option-index traversal cap hit - tree has a cycle");
                return None;
            }
            remaining -= 1;
            match self.html_element_local_name(node).as_ref().map(|name| name.as_ref()) {
                Some("select") => return self.select_options(node)
                    .map(|options| options.iter().position(|id| *id == option).unwrap_or(0)),
                Some("datalist" | "option") => return Some(0),
                _ => parent = self.with_node(node, |node| node.parent).flatten(),
            }
        }
        Some(0)
    }

    /// Snapshot the direct children of `host`'s shadow root. Ordinary
    /// `children(host)` continues to return only light children.
    pub fn shadow_children(&self, host: NodeId) -> Option<Vec<NodeId>> {
        let root = self.shadow_root(host)?;
        Some(self.children(root))
    }

    /// Internal preorder traversal for synchronous reads such as selectors.
    /// Unlike `descendants`, this does not allocate a snapshot of the subtree
    /// before the first result. Only deferred siblings on the current ancestor
    /// path are retained, and no RefCell borrow survives an iterator step.
    pub(crate) fn descendants_iter(&self, node_id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.with_node(node_id, |node| node.first_child).flatten();
        let mut siblings = Vec::new();
        let mut remaining = self.node_slot_count();
        std::iter::from_fn(move || {
            let current = next.take()?;
            if remaining == 0 {
                eprintln!("obscura: descendants iterator cap hit at node {} - tree has a cycle", node_id.index());
                siblings.clear();
                return None;
            }
            remaining -= 1;
            let (child, sibling) = self
                .with_node(current, |node| (node.first_child, node.next_sibling))
                .unwrap_or_default();
            if let Some(child) = child {
                if let Some(sibling) = sibling {
                    siblings.push(sibling);
                }
                next = Some(child);
            } else {
                next = sibling.or_else(|| siblings.pop());
            }
            Some(current)
        })
    }

    pub fn descendants(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let node = |id: NodeId| inner.nodes.get(id.index()).and_then(|n| n.as_ref());
        let mut result = Vec::new();
        // Preorder over the first_child / next_sibling links. Only the deferred
        // sibling of each ancestor on the current path is kept, so a leaf costs
        // no allocation.
        let mut siblings = Vec::new();
        let mut next = node(node_id).and_then(|n| n.first_child);
        while let Some(current) = next {
            result.push(current);
            // Defense in depth: a well-formed subtree has at most nodes.len()
            // descendants. Exceeding that means the parent/child or sibling
            // graph is cyclic (which the append_child / insert_before guards
            // prevent); stop rather than grow the result forever and wedge the
            // engine. On a valid tree this bound is never reached.
            if result.len() > inner.nodes.len() {
                eprintln!(
                    "obscura: descendants() cap hit at node {} ({} nodes) - tree has a cycle",
                    node_id.index(),
                    inner.nodes.len()
                );
                break;
            }
            let (child, sibling) = node(current)
                .map(|n| (n.first_child, n.next_sibling))
                .unwrap_or_default();
            next = match child {
                Some(child) => {
                    siblings.extend(sibling);
                    Some(child)
                }
                None => sibling.or_else(|| siblings.pop()),
            };
        }

        result
    }

    /// Snapshot the descendants of `host`'s shadow tree without including the
    /// ShadowRoot node itself.
    pub fn shadow_descendants(&self, host: NodeId) -> Option<Vec<NodeId>> {
        let root = self.shadow_root(host)?;
        Some(self.descendants(root))
    }

    /// Whether `node` is an HTML `<slot>` element. Slot assignment is defined
    /// only for HTML slots; same-local-name elements in other namespaces do
    /// not participate in the flattened tree.
    pub fn is_html_slot_element(&self, node: NodeId) -> bool {
        self.with_node(node, |node| {
            node.as_element().is_some_and(|name| {
                name.ns.as_ref() == "http://www.w3.org/1999/xhtml"
                    && name.local.as_ref() == "slot"
            })
        }).unwrap_or(false)
    }

    /// Return the first slot to which `node` is assigned.
    ///
    /// The node must be a direct light child of a shadow host. Element slot
    /// names and slot `name` values compare as exact strings; text nodes use
    /// the empty/default name. The first same-name slot in shadow-tree order
    /// wins, matching the HTML slot assignment algorithm.
    pub fn assigned_slot(&self, node: NodeId) -> Option<NodeId> {
        let parent = self.with_node(node, |node| node.parent).flatten()?;
        let root = self.shadow_root(parent)?;
        self.with_node(node, |node| {
            let name = if node.is_element() {
                node.get_attribute("slot").unwrap_or("")
            } else if node.text_content_of_text_node().is_some() {
                ""
            } else {
                return None;
            };
            self.descendants_iter(root).find(|candidate| {
                self.is_html_slot_element(*candidate)
                    && self.with_node(*candidate, |slot| {
                        slot.get_attribute("name").unwrap_or("") == name
                    }).unwrap_or(false)
            })
        }).flatten()
    }

    /// Nodes directly assigned to an HTML slot. The first same-name slot wins;
    /// later duplicate slots and slots with no matching light children return
    /// an empty list. `None` means `slot` is not a slot in a shadow tree.
    pub fn assigned_nodes(&self, slot: NodeId) -> Option<Vec<NodeId>> {
        if !self.is_html_slot_element(slot) {
            return None;
        }
        let root = self.containing_shadow_root(slot)?;
        let host = self.shadow_root_info(root)?.host;
        let name = self
            .with_node(slot, |slot| slot.get_attribute("name").unwrap_or("").to_owned())
            .unwrap_or_default();
        let is_same_name_slot = |candidate: NodeId| {
            self.is_html_slot_element(candidate)
                && self
                    .with_node(candidate, |slot| slot.get_attribute("name").unwrap_or("") == name)
                    .unwrap_or(false)
        };
        if self
            .descendants_iter(root)
            .take_while(|candidate| *candidate != slot)
            .any(is_same_name_slot)
        {
            return Some(Vec::new());
        }
        Some(
            self.children(host)
                .into_iter()
                .filter(|candidate| {
                    self.with_node(*candidate, |node| {
                        let candidate_name = if node.is_element() {
                            node.get_attribute("slot").unwrap_or("")
                        } else if node.text_content_of_text_node().is_some() {
                            ""
                        } else {
                            return false;
                        };
                        candidate_name == name
                    }).unwrap_or(false)
                })
                .collect(),
        )
    }

    /// Flattened children for an HTML slot. Assigned nodes replace fallback
    /// children; an unassigned slot exposes its ordinary child list.
    pub fn slot_rendered_children(&self, slot: NodeId) -> Option<Vec<NodeId>> {
        let assigned = self.assigned_nodes(slot)?;
        Some(if assigned.is_empty() {
            self.children(slot)
        } else {
            assigned
        })
    }

    /// Returns the node after `current` in document order, without leaving the
    /// subtree rooted at `root`.
    ///
    /// Keeping the ancestor climb inside the DOM avoids one JS/native crossing
    /// per ancestor when a TreeWalker reaches a deep leaf.
    pub fn next_in_subtree(&self, root: NodeId, current: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let current_node = inner.nodes.get(current.index())?.as_ref()?;
        if let Some(child) = current_node.first_child {
            return Some(child);
        }
        Self::climb_to_next_sibling(&inner, root, current)
    }

    /// Returns the node after the whole subtree rooted at `current`, in document
    /// order, without leaving the subtree rooted at `root`.
    ///
    /// This is `next_in_subtree` minus the descend-into-children step, which is
    /// what `NodeFilter.FILTER_REJECT` needs: it rejects a node *and* its
    /// descendants, unlike `FILTER_SKIP`, which only skips the node itself and
    /// is served by `next_in_subtree`.
    pub fn next_after_subtree(&self, root: NodeId, current: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        Self::climb_to_next_sibling(&inner, root, current)
    }

    /// Returns the node before `current` in document order, without leaving the
    /// subtree rooted at `root`. `root` has no predecessor within its own
    /// subtree, but it is itself reachable as one — a NodeIterator can return
    /// its root, unlike a TreeWalker.
    ///
    /// A NodeIterator applies no subtree pruning (DOM 6.2: FILTER_REJECT
    /// behaves as FILTER_SKIP), so unlike the TreeWalker's backward walk the
    /// whole step fits here instead of being interleaved with filter calls.
    pub fn prev_in_subtree(&self, root: NodeId, current: NodeId) -> Option<NodeId> {
        let inner = self.inner.borrow();
        if current == root {
            return None;
        }
        let current_node = inner.nodes.get(current.index())?.as_ref()?;

        let Some(prev) = current_node.prev_sibling else {
            // No previous sibling: the parent immediately precedes `current`.
            return current_node.parent;
        };

        // Otherwise it is the previous sibling's deepest last descendant.
        let mut node_id = prev;
        for _ in 0..=inner.nodes.len() {
            let node = inner.nodes.get(node_id.index())?.as_ref()?;
            match node.last_child {
                Some(child) => node_id = child,
                None => return Some(node_id),
            }
        }

        // Same defense in depth as the forward walk: a malformed tree must not
        // spin here.
        None
    }

    /// Follow `current`'s next sibling, climbing ancestors until one has a next
    /// sibling — without stepping outside `root`.
    fn climb_to_next_sibling(
        inner: &DomTreeInner,
        root: NodeId,
        current: NodeId,
    ) -> Option<NodeId> {
        let mut node_id = current;
        for _ in 0..=inner.nodes.len() {
            if node_id == root {
                return None;
            }
            let node = inner.nodes.get(node_id.index())?.as_ref()?;
            if let Some(sibling) = node.next_sibling {
                return Some(sibling);
            }
            node_id = node.parent?;
        }

        // Parent cycles are prevented by the mutation APIs. Keep a hard bound
        // here as defense in depth for a malformed tree.
        None
    }

    /// The node holding a `<template>` element's contents.
    ///
    /// The parser puts template children in a separate contents document rather
    /// than under the element (HTML spec), so this is the only way to reach
    /// them. Templates built with `createElement` have no contents node yet, so
    /// one is allocated on demand — `.content` must be usable either way.
    ///
    /// Returns `None` for a non-element node.
    pub fn template_contents(&self, node_id: NodeId) -> Option<NodeId> {
        {
            let inner = self.inner.borrow();
            let node = inner.nodes.get(node_id.index())?.as_ref()?;
            match &node.data {
                NodeData::Element { template_contents, .. } => {
                    if let Some(existing) = *template_contents {
                        return Some(existing);
                    }
                }
                _ => return None,
            }
        }

        // Borrow released above: `new_node` takes its own mutable borrow.
        // Matches what the tree sink allocates for a parsed template.
        let contents = self.new_node(NodeData::Document);
        let mut inner = self.inner.borrow_mut();
        if let Some(Some(node)) = inner.nodes.get_mut(node_id.index()) {
            if let NodeData::Element { template_contents, .. } = &mut node.data {
                *template_contents = Some(contents);
                return Some(contents);
            }
        }
        None
    }

    pub fn ancestors(&self, node_id: NodeId) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let mut result = Vec::new();
        let mut current = inner.nodes.get(node_id.index())
            .and_then(|n| n.as_ref())
            .and_then(|n| n.parent);
        while let Some(parent_id) = current {
            result.push(parent_id);
            // Defense in depth: a valid parent chain is at most nodes.len()
            // long. Exceeding that means parent forms a cycle (which the
            // reparenting guards prevent); stop rather than loop forever.
            if result.len() > inner.nodes.len() {
                break;
            }
            current = inner.nodes.get(parent_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.parent);
        }
        result
    }

    /// The first element in tree order of the document's light tree whose id
    /// is `id`. Shadow-tree and detached elements are never returned. Without
    /// a document match, an element of a template's content document is
    /// returned for internal callers; `document.getElementById` filters it.
    pub fn get_element_by_id(&self, id: &str) -> Option<NodeId> {
        let mut connected: Option<NodeId> = None;
        let mut inert: Option<NodeId> = None;
        for node in self.elements_with_id(id) {
            let slot = if self.is_connected(node) {
                if self.containing_shadow_root(node).is_some() {
                    continue;
                }
                &mut connected
            } else {
                let in_document = self.tree_scope_root(node).is_some_and(|root| {
                    self.with_node(root, |root| matches!(root.data, NodeData::Document))
                        .unwrap_or(false)
                });
                if !in_document {
                    continue;
                }
                &mut inert
            };
            *slot = Some(match *slot {
                Some(current) if self.precedes_in_tree_order(current, node) => current,
                _ => node,
            });
        }
        connected.or(inert)
    }

    /// `document.getElementById`: the first element in tree order of the
    /// document's light tree whose id is `id`. Scripts call this in hot loops,
    /// so it reads the index in place and makes one parent walk per candidate:
    /// a parentless root other than the document is a shadow root, a detached
    /// subtree or another document.
    pub fn document_element_by_id(&self, id: &str) -> Option<NodeId> {
        let inner = self.inner.borrow();
        let candidates = inner.id_index.get(id)?;
        let in_light_document = |node: NodeId| {
            let mut current = node;
            for _ in 0..=inner.nodes.len() {
                let Some(entry) = inner.nodes.get(current.index()).and_then(Option::as_ref) else {
                    return false;
                };
                match entry.parent {
                    Some(parent) => current = parent,
                    None => return current == inner.document,
                }
            }
            false
        };
        let mut found: Option<NodeId> = None;
        for &node in candidates {
            let matches = inner
                .nodes
                .get(node.index())
                .and_then(Option::as_ref)
                .is_some_and(|entry| entry.connected && entry.element_id() == Some(id));
            if !matches || !in_light_document(node) {
                continue;
            }
            found = Some(match found {
                Some(current) if self.precedes_in_tree_order(current, node) => current,
                _ => node,
            });
        }
        found
    }

    /// Every live element whose id attribute is `id`, in no particular order.
    pub fn elements_with_id(&self, id: &str) -> Vec<NodeId> {
        let inner = self.inner.borrow();
        let Some(candidates) = inner.id_index.get(id) else {
            return Vec::new();
        };
        candidates
            .iter()
            .copied()
            .filter(|node| {
                inner
                    .nodes
                    .get(node.index())
                    .and_then(Option::as_ref)
                    .and_then(Node::element_id)
                    == Some(id)
            })
            .collect()
    }

    /// Whether `a` comes before `b` in tree order. Nodes in different trees
    /// compare by their roots' arena order, which is stable but arbitrary.
    pub fn precedes_in_tree_order(&self, a: NodeId, b: NodeId) -> bool {
        if a == b {
            return false;
        }
        let mut chain_a = self.ancestors(a);
        chain_a.reverse();
        chain_a.push(a);
        let mut chain_b = self.ancestors(b);
        chain_b.reverse();
        chain_b.push(b);
        let common = chain_a
            .iter()
            .zip(chain_b.iter())
            .take_while(|(x, y)| x == y)
            .count();
        if common == 0 {
            return chain_a[0].index() < chain_b[0].index();
        }
        // An ancestor precedes its descendants.
        let (Some(&branch_a), Some(&branch_b)) = (chain_a.get(common), chain_b.get(common)) else {
            return chain_a.len() < chain_b.len();
        };
        let inner = self.inner.borrow();
        let mut current = inner
            .nodes
            .get(branch_a.index())
            .and_then(Option::as_ref)
            .and_then(|node| node.next_sibling);
        for _ in 0..inner.nodes.len() {
            let Some(sibling) = current else { break };
            if sibling == branch_b {
                return true;
            }
            current = inner
                .nodes
                .get(sibling.index())
                .and_then(Option::as_ref)
                .and_then(|node| node.next_sibling);
        }
        false
    }

    pub fn text_content(&self, node_id: NodeId) -> String {
        let inner = self.inner.borrow();
        // Per DOM spec, calling textContent ON a CharacterData node
        // (Text, Comment, ProcessingInstruction) returns its .data.
        // Calling textContent on an Element walks descendants and
        // concatenates Text node content only (Comment + PI are
        // skipped). Handle the direct-CharacterData case here so the
        // descent helper can keep its element-centric behavior.
        if let Some(Some(node)) = inner.nodes.get(node_id.index()) {
            match &node.data {
                NodeData::Text { contents } => return contents.clone(),
                NodeData::Comment { contents } => return contents.clone(),
                NodeData::ProcessingInstruction { data, .. } => return data.clone(),
                _ => {}
            }
        }
        let mut result = String::new();
        collect_text_inner(&inner, node_id, &mut result);
        result
    }

    pub fn append_text(&self, parent_id: NodeId, text: &str) {
        let last_child_is_text = {
            let inner = self.inner.borrow();
            inner.nodes.get(parent_id.index())
                .and_then(|n| n.as_ref())
                .and_then(|n| n.last_child)
                .and_then(|lc| inner.nodes.get(lc.index()))
                .and_then(|n| n.as_ref())
                .map(|n| n.is_text())
                .unwrap_or(false)
        };

        if last_child_is_text {
            // Re-read last_child without unwrap: if it vanished between the two
            // borrows, fall through to appending a fresh text node rather than
            // panicking (a panic here aborts the whole engine via V8_Fatal).
            let last_child_id = {
                let inner = self.inner.borrow();
                inner.nodes.get(parent_id.index())
                    .and_then(|n| n.as_ref())
                    .and_then(|n| n.last_child)
            };
            if let Some(last_child_id) = last_child_id {
                let mut inner = self.inner.borrow_mut();
                if let Some(Some(node)) = inner.nodes.get_mut(last_child_id.index()) {
                    if let NodeData::Text { contents } = &mut node.data {
                        contents.push_str(text);
                        return;
                    }
                }
            }
        }

        let text_id = self.new_node(NodeData::Text {
            contents: text.to_string(),
        });
        self.append_child(parent_id, text_id);
    }

    /// The node whose children are a parsed fragment's top-level nodes: the
    /// synthetic root `<html>` element html5ever wraps a fragment in, or the
    /// document if there is none. Importing this node's children reproduces the
    /// fragment as written.
    ///
    /// This must NOT descend into a synthesized `<body>`. A `<body>` child of the
    /// root only appears when the fragment is parsed in the `<html>` context
    /// (documentElement.innerHTML), where html5ever's "before head" mode
    /// synthesizes both `<head>` and `<body>`; returning the body there dropped
    /// the head siblings. Every other element context leaves the parsed content
    /// directly under the root, so it is unaffected.
    pub fn fragment_root(&self) -> NodeId {
        let doc = self.document();
        for child in self.children(doc) {
            if let Some(n) = self.get_node(child) {
                if n.as_element().map(|name| name.local.as_ref() == "html").unwrap_or(false) {
                    return child;
                }
            }
        }
        doc
    }

    pub fn import_children_from(&self, parent_id: NodeId, source: &DomTree, source_node: NodeId) {
        let source_children = source.children(source_node);
        for source_child_id in source_children {
            let _ = self.import_node_from(parent_id, source, source_child_id);
        }
    }

    /// Clone one node within this tree without attaching the clone.
    ///
    /// This operates on node data directly instead of serializing and parsing
    /// HTML. Besides avoiding context-sensitive fragment parsing (`<html>`,
    /// table children, and foreign content), it preserves the cloned root's
    /// element type and namespace. Template contents are stored in a separate
    /// document node and therefore need their own remapped clone.
    pub fn clone_node(&self, source_node_id: NodeId, deep: bool) -> Option<NodeId> {
        // DOM cloneNode is not defined for ShadowRoot nodes. A host clone keeps
        // its light subtree only; the separate registry means the shadow root
        // is naturally omitted from that traversal.
        if self.is_shadow_root(source_node_id) {
            return None;
        }
        let source_data = self.get_node(source_node_id)?.data;
        let cloned_root = self.new_node(source_data);
        if let Some(mut state) = self.form_control_state(source_node_id) {
            state.indeterminate = false;
            self.update_form_control_state(cloned_root, |control| *control = state);
        }
        let mut stack = Vec::new();
        self.prepare_cloned_children(source_node_id, cloned_root, deep, &mut stack);

        while let Some((dest_parent, source_node)) = stack.pop() {
            let source_data = match self.get_node(source_node) {
                Some(node) => node.data,
                None => continue,
            };
            let cloned_node = self.new_node(source_data);
            if let Some(mut state) = self.form_control_state(source_node) {
                state.indeterminate = false;
                self.update_form_control_state(cloned_node, |control| *control = state);
            }
            self.append_child(dest_parent, cloned_node);
            self.prepare_cloned_children(source_node, cloned_node, true, &mut stack);
        }

        Some(cloned_root)
    }

    fn prepare_cloned_children(
        &self,
        source_node: NodeId,
        cloned_node: NodeId,
        deep: bool,
        stack: &mut Vec<(NodeId, NodeId)>,
    ) {
        let source_contents = self
            .with_node(source_node, |node| match &node.data {
                NodeData::Element { template_contents, .. } => *template_contents,
                _ => None,
            })
            .flatten();

        if let Some(source_contents) = source_contents {
            let cloned_contents = self.new_node(NodeData::Document);
            self.with_node_mut(cloned_node, |node| {
                if let NodeData::Element { template_contents, .. } = &mut node.data {
                    *template_contents = Some(cloned_contents);
                }
            });
            if deep {
                for child in self.children(source_contents).into_iter().rev() {
                    stack.push((cloned_contents, child));
                }
            }
        }

        if deep {
            for child in self.children(source_node).into_iter().rev() {
                stack.push((cloned_node, child));
            }
        }
    }

    /// Copies a node together with its subtree from `source` and attaches it to `parent_id`.
    /// Returns the copy of `source_node_id` itself, so that a caller that keeps parsing into
    /// `source` can map the source to its copy.
    pub fn import_node_from(
        &self,
        parent_id: NodeId,
        source: &DomTree,
        source_node_id: NodeId,
    ) -> Option<NodeId> {
        // Iterative DFS with an explicit (dest_parent, source_node) stack so a
        // deeply nested source tree cannot overflow the thread stack and abort
        // the process. Children are pushed in reverse so they are appended in
        // document order (append_child always appends to the end, so each level
        // keeps the source ordering).
        let mut imported_root = None;
        let mut stack = vec![(parent_id, source_node_id)];
        while let Some((dest_parent, src_id)) = stack.pop() {
            let (node_data, parser_started) = {
                let source_inner = source.inner.borrow();
                match source_inner.nodes.get(src_id.index()) {
                    Some(Some(node)) => (node.data.clone(), source_inner.node_generations.as_ref()
                        .is_some_and(|metadata| metadata.parser_started_scripts.contains(&src_id))),
                    _ => continue,
                }
            };

            let new_id = self.new_node(node_data);
            if parser_started {
                self.mark_parser_script_started(new_id);
            }
            self.append_child(dest_parent, new_id);
            // The first node off the stack is source_node_id itself.
            if imported_root.is_none() {
                imported_root = Some(new_id);
            }

            // A <template>'s children hang off a separate contents document, so
            // the child walk below never reaches them. Worse, the cloned data
            // carries the *source* tree's contents NodeId, which here indexes
            // whatever unrelated node occupies that slot. Allocate a real
            // contents node and queue the source contents' children into it, so
            // the reference is remapped rather than left dangling (issue #463).
            let src_contents = {
                let inner = self.inner.borrow();
                match inner.nodes.get(new_id.index()).and_then(|n| n.as_ref()) {
                    Some(node) => match &node.data {
                        NodeData::Element { template_contents, .. } => *template_contents,
                        _ => None,
                    },
                    None => None,
                }
            };
            if let Some(src_contents) = src_contents {
                let dest_contents = self.new_node(NodeData::Document);
                {
                    let mut inner = self.inner.borrow_mut();
                    if let Some(Some(node)) = inner.nodes.get_mut(new_id.index()) {
                        if let NodeData::Element { template_contents, .. } = &mut node.data {
                            *template_contents = Some(dest_contents);
                        }
                    }
                }
                // Onto the same stack, so nested templates stay iterative.
                for child_id in source.children(src_contents).into_iter().rev() {
                    stack.push((dest_contents, child_id));
                }
            }

            for child_id in source.children(src_id).into_iter().rev() {
                stack.push((new_id, child_id));
            }
        }
        imported_root
    }

    pub fn len(&self) -> usize {
        let inner = self.inner.borrow();
        inner.nodes.len() - inner.free_list.len()
    }

    // Number of node slots (live plus freed), i.e. the same upper bound
    // descendants() uses to cap a tree walk. A well-formed subtree has at most
    // this many nodes, so it is a safe ceiling for iterative walkers that need a
    // cycle backstop.
    pub(crate) fn node_slot_count(&self) -> usize {
        self.inner.borrow().nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// Bring the id index in line with an id change. `with_node_mut` already
    /// does this for every attribute edit, so this is idempotent.
    pub fn update_id_index(&self, node_id: NodeId, old_id: Option<&str>, new_id: Option<&str>) {
        let mut inner = self.inner.borrow_mut();
        let current = inner
            .nodes
            .get(node_id.index())
            .and_then(Option::as_ref)
            .and_then(Node::element_id)
            .map(str::to_owned);
        if let Some(old) = old_id.filter(|old| current.as_deref() != Some(*old)) {
            Self::unindex_element_id(&mut inner, node_id, old);
        }
        if let Some(new) = new_id.filter(|new| current.as_deref() == Some(*new)) {
            Self::index_element_id(&mut inner, node_id, new);
        }
    }
}

fn collect_text_inner(inner: &DomTreeInner, node_id: NodeId, buf: &mut String) {
    // Iterative pre-order walk on an explicit heap stack. The recursive form
    // overflowed the thread stack and aborted the process on deeply nested
    // trees; descendants() is iterative + capped for the same reason. A valid
    // subtree visits at most nodes.len() nodes, so exceeding that means the
    // graph is cyclic (prevented by the append_child / insert_before guards);
    // stop rather than spin forever.
    let max_steps = inner.nodes.len().saturating_add(16);
    let mut steps = 0usize;
    let mut stack = vec![node_id];

    while let Some(id) = stack.pop() {
        steps += 1;
        if steps > max_steps {
            eprintln!("obscura: collect_text_inner cap hit - tree has a cycle");
            break;
        }

        let node = match inner.nodes.get(id.index()) {
            Some(Some(n)) => n,
            _ => continue,
        };

        match &node.data {
            NodeData::Text { contents } => buf.push_str(contents),
            // Comment and ProcessingInstruction are intentionally NOT
            // appended when traversing descendants: per spec, textContent
            // on an Element only includes Text descendants. Direct
            // textContent on a Comment/PI is handled by the caller.
            _ => {
                // Collect children, then push them in reverse so they pop in
                // document order.
                let mut kids = Vec::new();
                let mut child = node.first_child;
                while let Some(child_id) = child {
                    kids.push(child_id);
                    if kids.len() > inner.nodes.len() {
                        eprintln!("obscura: collect_text_inner sibling cap hit - cycle");
                        break;
                    }
                    child = inner.nodes.get(child_id.index())
                        .and_then(|n| n.as_ref())
                        .and_then(|n| n.next_sibling);
                }
                for child_id in kids.into_iter().rev() {
                    stack.push(child_id);
                }
            }
        }
    }
}

impl Default for DomTree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_descendant_agrees_with_the_collected_subtree() {
        let tree = crate::parse_html(
            "<!doctype html><html><head><title>t</title></head><body><div id=a><p>one<b>two</b></p>\
             <template><i>inert</i></template></div><section><div id=host><span>light</span></div></section></body></html>",
        );
        let host = tree.get_element_by_id("host").unwrap();
        let root = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let inside = tree.new_node(NodeData::Text { contents: "shadow".into() });
        tree.append_child(root, inside);
        let detached = tree.new_node(NodeData::Text { contents: "detached".into() });
        let removed = tree.new_node(NodeData::Text { contents: "removed".into() });
        tree.remove(removed);
        let mut all: Vec<NodeId> = (0..tree.len() as u32 + 2).map(NodeId::new).collect();
        all.extend([root, inside, detached, removed]);
        for &ancestor in &all {
            let subtree = tree.descendants(ancestor);
            for &node in &all {
                assert_eq!(
                    tree.is_descendant(ancestor, node),
                    subtree.contains(&node),
                    "ancestor {} node {}", ancestor.index(), node.index(),
                );
            }
        }
    }

    #[test]
    fn reused_node_slots_have_distinct_allocation_identities() {
        let tree = DomTree::new();
        let retained = tree.new_node(NodeData::Text { contents: "retained".into() });
        let removed = tree.new_node(NodeData::Text { contents: "removed".into() });
        let old = tree.node_allocation_generation(removed).unwrap();
        tree.remove(removed);
        assert_eq!(tree.node_allocation_generation(removed), None);
        let reused = tree.new_node(NodeData::Text { contents: "new".into() });
        assert_eq!(reused, removed);
        assert_ne!(tree.node_allocation_generation(reused), Some(old));
        assert_eq!(tree.node_allocation_generation(retained), Some(0));
        tree.remove(reused);
        let next = tree.new_node(NodeData::Text { contents: "next".into() });
        assert_eq!(next, reused);
        assert_ne!(tree.node_allocation_generation(next), Some(old));
        assert_eq!(tree.node_allocation_generation(retained), Some(0));
    }

    #[test]
    fn cssom_stylesheet_storage_is_released_when_owner_is_detached() {
        let tree = DomTree::new();
        for _ in 0..128 {
            let parent = element(&tree, "div");
            let owner = element(&tree, "style");
            tree.append_child(tree.document(), parent);
            tree.append_child(parent, owner);
            assert!(tree.update_cssom_stylesheet(owner, 0, 0, vec![".x { width: 3px }".into()], true));
            tree.detach(parent);
        }
        assert!(tree.external_stylesheets().is_empty(), "detached inline sheets retained native storage");
    }

    #[test]
    fn cssom_inline_rules_survive_cross_origin_import_loading() {
        let tree = DomTree::new();
        let owner = element(&tree, "style");
        tree.append_child(tree.document(), owner);
        assert!(tree.append_external_stylesheet(owner, ".import { color: red }".into(), false));
        assert!(tree.update_cssom_stylesheet(owner, 0, 0, vec![".own { width: 3px }".into()], true),
            "a foreign import does not taint its inline owner's own rules");
        assert!(tree.append_external_stylesheet(owner, ".late { color: blue }".into(), false));
        let sheet = tree.external_stylesheet(owner).unwrap();
        assert_eq!(sheet.cssom_rules.unwrap()[0].as_ref(), ".own { width: 3px }");
        assert_eq!(sheet.sources.len(), 2);
        assert!(!sheet.origin_clean);
    }

    #[test]
    fn find_child_stops_at_the_first_matching_immediate_child() {
        let tree = DomTree::new();
        let parent = element(&tree, "div");
        let text = tree.new_node(NodeData::Text { contents: "before".into() });
        let first = element(&tree, "span");
        let last = element(&tree, "b");
        let nested = element(&tree, "i");
        for child in [text, first, last] { tree.append_child(parent, child); }
        tree.append_child(first, nested);
        let mut visited = 0;
        assert_eq!(tree.find_child(parent, |node| { visited += 1; node.is_element() }), Some(first));
        assert_eq!(visited, 2, "matching reads must not walk later siblings or descendants");
        assert_eq!(tree.find_child(parent, |node| node.as_element().is_some_and(|name| name.local.as_ref() == "i")), None);
        tree.detach(first);
        assert_eq!(tree.find_child(parent, Node::is_element), Some(last));
        assert_eq!(tree.find_child(NodeId::new(u32::MAX), |_| true), None);
    }

    #[test]
    fn find_child_bounds_a_corrupted_sibling_cycle() {
        let tree = DomTree::new();
        let child = element(&tree, "div");
        tree.append_child(tree.document(), child);
        tree.with_node_mut(child, |node| node.next_sibling = Some(child));
        let mut visited = 0;
        assert_eq!(tree.find_child(tree.document(), |_| { visited += 1; false }), None);
        assert_eq!(visited, tree.node_slot_count());
    }

    #[test]
    fn streaming_descendants_match_snapshots_and_keep_shadow_roots_separate() {
        let tree = crate::parse_html("<!doctype html><main id='root'>text<!--gap--><div><i></i><b></b></div><p></p></main><aside id='host'></aside>");
        let host = tree.get_element_by_id("host").unwrap();
        let shadow = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let child = element(&tree, "span");
        tree.append_child(shadow, child);
        let mut roots = tree.descendants(tree.document());
        roots.extend([tree.document(), shadow, child]);
        for root in roots {
            assert_eq!(tree.descendants_iter(root).collect::<Vec<_>>(), tree.descendants(root));
        }
        assert!(!tree.descendants_iter(tree.document()).any(|node| node == child));
        assert_eq!(tree.descendants_iter(shadow).collect::<Vec<_>>(), vec![child]);
        tree.detach(child);
        assert_eq!(tree.descendants_iter(shadow).count(), 0);
        assert_eq!(tree.descendants_iter(child).count(), 0);
    }

    #[test]
    fn streaming_descendants_bound_broken_child_and_sibling_cycles() {
        for sibling_cycle in [false, true] {
            let tree = DomTree::new();
            let child = element(&tree, "div");
            tree.append_child(tree.document(), child);
            tree.with_node_mut(child, |node| {
                if sibling_cycle { node.next_sibling = Some(child); }
                else { node.first_child = Some(child); }
            });
            let mut walk = tree.descendants_iter(tree.document());
            assert_eq!(walk.by_ref().count(), tree.node_slot_count());
            assert_eq!(walk.next(), None);
        }
    }

    fn element(tree: &DomTree, local: &str) -> NodeId {
        tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), LocalName::from(local)),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        })
    }

    #[test]
    fn form_caches_ignore_unrelated_attributes_and_track_owner_identity() {
        let tree = crate::parse_html("<form id=f><input id=inside></form><input id=outside form=f>");
        let form = tree.get_element_by_id("f").unwrap();
        let outside = tree.get_element_by_id("outside").unwrap();
        let generation = tree.form_cache_generation_handle();
        assert_eq!(tree.form_owner(outside), Some(form));
        assert_eq!(tree.form_controls(form).unwrap().len(), 2);
        let initial = generation.load(Ordering::Relaxed);
        for (name, value) in [("class", "changed"), ("style", "color:red"), ("value", "new"), ("name", "field")] {
            tree.with_node_mut(outside, |node| node.set_attribute(name, value.into()));
            assert_eq!(generation.load(Ordering::Relaxed), initial);
            assert_eq!(tree.form_owner(outside), Some(form));
            assert_eq!(tree.form_controls(form).unwrap().len(), 2);
        }
        tree.with_node_mut(form, |node| node.set_attribute("id", "changed".into()));
        assert_ne!(generation.load(Ordering::Relaxed), initial);
        assert_eq!(tree.form_owner(outside), None);
        tree.with_node_mut(form, |node| {
            if let NodeData::Element { name, .. } = &mut node.data {
                name.ns = Namespace::from("urn:foreign");
            }
        });
        assert_eq!(tree.form_controls(form), None);
    }

    #[test]
    fn form_cache_observers_do_not_keep_retired_subscribers_alive() {
        let tree = crate::parse_html("<form id=f><input></form>");
        fn require_send<T: Send>() {}
        require_send::<DomTree>();
        let generation = Arc::new(AtomicU64::new(0));
        let received = generation.clone();
        let observer: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |value| received.store(value, Ordering::Relaxed));
        tree.watch_form_cache_generation(Arc::downgrade(&observer));
        let form = tree.get_element_by_id("f").unwrap();
        tree.with_node_mut(form, |node| node.set_attribute("id", "changed".into()));
        assert_eq!(generation.load(Ordering::Relaxed), tree.form_cache_generation_handle().load(Ordering::Relaxed));
        drop(observer);
        let last = generation.load(Ordering::Relaxed);
        tree.with_node_mut(form, |node| node.set_attribute("id", "again".into()));
        assert_eq!(generation.load(Ordering::Relaxed), last);
        assert!(tree.form_cache_observers.borrow().is_empty());
    }

    #[test]
    fn form_owner_parser_form_moves_do_not_restore_association() {
        let tree = crate::parse_html("<table><form id=f><tr><td><input id=a></td></tr></form></table>");
        let form = tree.get_element_by_id("f").unwrap();
        let input = tree.get_element_by_id("a").unwrap();
        assert_eq!(tree.form_owner(input), Some(form));
        assert_eq!(tree.form_controls(form), Some(vec![input]));
        tree.append_child(tree.document(), form);
        assert_eq!(tree.form_owner(input), None);
        assert_eq!(tree.form_controls(form), Some(vec![]));
        tree.detach(form);
        tree.append_child(tree.document(), form);
        assert_eq!(tree.form_owner(input), None);
    }

    #[test]
    fn form_controls_reject_foreign_forms_and_bound_cycles() {
        let tree = DomTree::new();
        let form = element(&tree, "form");
        let input = element(&tree, "input");
        tree.append_child(form, input);
        assert_eq!(tree.form_controls(form), Some(vec![input]));
        assert_eq!(tree.form_owner(input), Some(form));
        tree.with_node_mut(input, |node| node.next_sibling = Some(input));
        assert_eq!(tree.form_controls(form), None);
        tree.with_node_mut(form, |node| {
            if let NodeData::Element { name, .. } = &mut node.data { name.ns = Namespace::from("urn:foreign"); }
        });
        assert_eq!(tree.form_controls(form), None);
        assert_eq!(tree.form_controls(NodeId::new(u32::MAX)), None);
        assert_eq!(tree.form_owner(NodeId::new(u32::MAX)), None);
    }

    fn element_with_id(tree: &DomTree, local: &str, id: &str) -> NodeId {
        tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), LocalName::from(local)),
            attrs: vec![Attribute {
                name: QualName::new(None, Namespace::default(), LocalName::from("id")),
                value: id.into(),
            }],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        })
    }

    #[test]
    fn table_rows_order_sections_and_exclude_nested_or_foreign_rows() {
        let tree = DomTree::new();
        let table = element(&tree, "table");
        let mut expected = Vec::new();
        for tag in ["tfoot", "tbody", "thead"] {
            let section = element(&tree, tag);
            tree.append_child(table, section);
            let row = element(&tree, "tr");
            tree.append_child(section, row);
            expected.push(row);
        }
        let direct = element(&tree, "tr");
        tree.append_child(table, direct);
        let nested = element(&tree, "table");
        tree.append_child(expected[1], nested);
        let nested_row = element(&tree, "tr");
        tree.append_child(nested, nested_row);
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, Namespace::from("urn:foreign"), LocalName::from("tr")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(table, foreign);
        assert_eq!(tree.table_rows(table), Some(vec![expected[2], expected[1], direct, expected[0]]));
        assert_eq!(tree.table_rows(nested), Some(vec![nested_row]));
        tree.append_child(table, expected[2]);
        assert_eq!(tree.table_rows(table), Some(vec![expected[1], direct, expected[2], expected[0]]));
        assert_eq!(tree.table_rows(foreign), None);
        assert_eq!(tree.table_rows(NodeId::new(u32::MAX)), None);
    }

    #[test]
    fn table_child_collections_and_indices_follow_native_ownership() {
        let tree = DomTree::new();
        let table = element(&tree, "table");
        let mut sections = Vec::new();
        let mut rows = Vec::new();
        for tag in ["tfoot", "tbody", "thead"] {
            let section = element(&tree, tag);
            let row = element(&tree, "tr");
            tree.append_child(table, section);
            tree.append_child(section, row);
            sections.push(section);
            rows.push(row);
        }
        let first = element(&tree, "th");
        let second = element(&tree, "td");
        tree.append_child(rows[1], first);
        tree.append_child(rows[1], second);
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, Namespace::from("urn:foreign"), LocalName::from("td")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(rows[1], foreign);
        assert_eq!(tree.table_sections(table, "tbody"), Some(vec![sections[1]]));
        assert_eq!(tree.table_section_rows(sections[1]), Some(vec![rows[1]]));
        assert_eq!(tree.table_row_cells(rows[1]), Some(vec![first, second]));
        assert_eq!(tree.table_interface(first), Some("HTMLTableCellElement"));
        assert_eq!(tree.table_interface(foreign), None);
        assert_eq!(tree.table_row_index(rows[0], false), Some(2));
        assert_eq!(tree.table_row_index(rows[1], false), Some(1));
        assert_eq!(tree.table_row_index(rows[1], true), Some(0));
        assert_eq!(tree.table_cell_index(second), Some(1));
        assert_eq!(tree.table_cell_index(foreign), None);
        assert_eq!(tree.table_row_cells(table), None);
        assert_eq!(tree.table_section_rows(NodeId::new(u32::MAX)), None);
        tree.append_child(sections[2], rows[1]);
        assert_eq!(tree.table_row_index(rows[1], false), Some(1));
        assert_eq!(tree.table_row_index(rows[1], true), Some(1));
        tree.remove_child(rows[1]);
        assert_eq!(tree.table_row_index(rows[1], false), Some(-1));
        assert_eq!(tree.table_row_index(rows[1], true), Some(-1));
        assert_eq!(tree.table_cell_index(second), Some(1));
    }

    #[test]
    fn select_options_follow_native_ownership_boundaries() {
        let tree = DomTree::new();
        let select = element(&tree, "select");
        let first = element(&tree, "option");
        tree.append_child(select, first);
        let mut included = vec![first];
        for tag in ["div", "optgroup", "select", "datalist", "option"] {
            let parent = element(&tree, tag);
            let option = element(&tree, "option");
            tree.append_child(select, parent);
            tree.append_child(parent, option);
            match tag {
                "div" | "optgroup" => included.push(option),
                "option" => included.push(parent),
                _ => {},
            }
            let expected = if tag == "div" { 1 } else if tag == "optgroup" { 2 } else { 0 };
            assert_eq!(tree.option_index(option), Some(expected));
            if tag == "select" { assert_eq!(tree.select_options(parent), Some(vec![option])); }
        }
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, Namespace::from("urn:foreign"), LocalName::from("select")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        let foreign_child = element(&tree, "option");
        tree.append_child(select, foreign);
        tree.append_child(foreign, foreign_child);
        included.push(foreign_child);
        assert_eq!(tree.select_options(select), Some(included.clone()));
        assert_eq!(tree.option_index(foreign_child), Some(4));
        tree.detach(first);
        included.remove(0);
        assert_eq!(tree.select_options(select), Some(included));
        assert_eq!(tree.option_index(first), Some(0));
        assert_eq!(tree.option_index(foreign_child), Some(3));
        assert_eq!(tree.select_options(foreign), None);
        assert_eq!(tree.option_index(select), None);
        assert_eq!(tree.select_options(NodeId::new(u32::MAX)), None);
        assert_eq!(tree.option_index(NodeId::new(u32::MAX)), None);
    }

    #[test]
    fn select_options_and_indexes_bound_broken_cycles() {
        let tree = DomTree::new();
        let select = element(&tree, "select");
        let container = element(&tree, "div");
        let option = element(&tree, "option");
        tree.append_child(select, container);
        tree.append_child(container, option);
        tree.with_node_mut(container, |node| node.first_child = Some(container));
        assert_eq!(tree.select_options(select), None);
        tree.with_node_mut(container, |node| node.parent = Some(container));
        assert_eq!(tree.option_index(option), None);
    }

    #[test]
    fn test_new_tree_has_document() {
        let tree = DomTree::new();
        assert_eq!(tree.len(), 1);
        let node = tree.get_node(tree.document()).unwrap();
        assert!(node.is_document());
    }

    #[test]
    fn live_node_count_does_not_scan_the_arena() {
        let tree = DomTree::new();
        let nodes: Vec<_> = (0..100_000)
            .map(|_| tree.new_node(NodeData::Text { contents: String::new() }))
            .collect();
        assert_eq!(tree.len(), 100_001, "detached nodes are still live");
        for &node in nodes.iter().step_by(2) {
            tree.remove(node);
            tree.remove(node);
        }
        assert_eq!(tree.len(), 50_001, "a repeated removal cannot free another slot");
        for _ in 0..100 {
            tree.new_node(NodeData::Text { contents: String::new() });
        }
        let started = std::time::Instant::now();
        for _ in 0..10_000 {
            assert_eq!(std::hint::black_box(&tree).len(), 50_101);
        }
        assert!(started.elapsed() < std::time::Duration::from_millis(500),
            "repeated live-node counts scanned the arena: {:?}", started.elapsed());
    }

    #[test]
    fn remove_out_of_range_id_is_a_noop() {
        let tree = DomTree::new();
        // Direct indexing into `nodes` panicked out-of-bounds for an id past the
        // end of the slot vector; it must be a no-op instead.
        tree.remove(NodeId::new(9999));
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn remove_twice_does_not_alias_slots() {
        let tree = DomTree::new();
        let doc = tree.document();
        let a = tree.new_node(NodeData::Text { contents: "a".into() });
        tree.append_child(doc, a);
        tree.remove(a);
        // Removing the already-freed node again must not push its slot onto the
        // free list a second time, or two later allocations alias one slot.
        tree.remove(a);
        let x = tree.new_node(NodeData::Text { contents: "x".into() });
        let y = tree.new_node(NodeData::Text { contents: "y".into() });
        assert_ne!(x, y, "double-free aliased two live nodes onto the same slot");
    }

    #[test]
    fn native_shadow_root_keeps_light_and_shadow_tree_scopes_separate() {
        let tree = DomTree::new();
        let document = tree.document();
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(document, host);
        tree.append_child(host, light);

        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Closed)
            .expect("element can host one shadow root");
        let shadow = element(&tree, "button");
        tree.append_child(root, shadow);

        assert_eq!(
            tree.shadow_root_info(root),
            Some(ShadowRoot {
                id: root,
                host,
                mode: ShadowRootMode::Closed,
            })
        );
        assert!(tree.is_shadow_root(root));
        assert_eq!(tree.shadow_root(host), Some(root));
        assert_eq!(tree.get_node(root).unwrap().parent, None);
        assert_eq!(tree.children(host), vec![light]);
        assert_eq!(tree.shadow_children(host), Some(vec![shadow]));
        assert_eq!(tree.shadow_descendants(host), Some(vec![shadow]));

        let document_nodes = tree.descendants(document);
        assert!(!document_nodes.contains(&root));
        assert!(!document_nodes.contains(&shadow));
        assert_eq!(tree.tree_scope_root(light), Some(document));
        assert_eq!(tree.tree_scope_root(root), Some(root));
        assert_eq!(tree.tree_scope_root(shadow), Some(root));
        assert_eq!(tree.containing_shadow_root(light), None);
        assert_eq!(tree.containing_shadow_root(shadow), Some(root));
        assert_eq!(tree.shadow_including_root(shadow), Some(document));
        assert_eq!(
            tree.attach_shadow_root(host, ShadowRootMode::Open),
            Err(AttachShadowError::HostAlreadyHasShadowRoot)
        );
    }

    #[test]
    fn slot_assignment_uses_exact_names_first_slot_and_fallback_children() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        tree.append_child(tree.document(), host);
        let named = element(&tree, "span");
        tree.with_node_mut(named, |node| node.set_attribute("slot", "title".into()));
        let default_text = tree.new_node(NodeData::Text {
            contents: "default".into(),
        });
        tree.append_child(host, named);
        tree.append_child(host, default_text);

        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let first_named = element(&tree, "slot");
        tree.with_node_mut(first_named, |node| node.set_attribute("name", "title".into()));
        let duplicate_named = element(&tree, "slot");
        tree.with_node_mut(duplicate_named, |node| node.set_attribute("name", "title".into()));
        let fallback = element(&tree, "b");
        tree.append_child(duplicate_named, fallback);
        let default_slot = element(&tree, "slot");
        tree.append_child(root, first_named);
        tree.append_child(root, duplicate_named);
        tree.append_child(root, default_slot);

        assert_eq!(tree.assigned_slot(named), Some(first_named));
        assert_eq!(tree.assigned_slot(default_text), Some(default_slot));
        assert_eq!(tree.slot_rendered_children(first_named), Some(vec![named]));
        assert_eq!(
            tree.slot_rendered_children(duplicate_named),
            Some(vec![fallback])
        );
        assert_eq!(
            tree.slot_rendered_children(default_slot),
            Some(vec![default_text])
        );
    }

    #[test]
    fn slot_assignment_tracks_renames_reordering_and_non_slottable_nodes() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        tree.append_child(tree.document(), host);
        let light = element(&tree, "span");
        let text = tree.new_node(NodeData::Text { contents: "text ".repeat(32_768) });
        let comment = tree.new_node(NodeData::Comment { contents: "comment".into() });
        for child in [light, text, comment] {
            tree.append_child(host, child);
            assert_eq!(tree.assigned_slot(child), None);
        }
        let root = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let first = element(&tree, "slot");
        let second = element(&tree, "slot");
        let foreign = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(svg), LocalName::from("slot")),
            attrs: vec![], template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        for child in [foreign, first, second] { tree.append_child(root, child); }
        assert!(!tree.is_html_slot_element(foreign));
        assert_eq!(tree.assigned_nodes(foreign), None);
        assert_eq!(tree.assigned_nodes(first), Some(vec![light, text]));
        assert_eq!(tree.assigned_slot(comment), None);
        assert_eq!(tree.assigned_slot(text), Some(first));

        tree.with_node_mut(first, |node| node.set_attribute("name", "Title".into()));
        tree.with_node_mut(light, |node| node.set_attribute("slot", "title".into()));
        assert_eq!(tree.assigned_slot(light), None);
        assert_eq!(tree.assigned_slot(text), Some(second));
        tree.with_node_mut(first, |node| node.set_attribute("name", "title".into()));
        assert_eq!(tree.assigned_nodes(first), Some(vec![light]));
        tree.with_node_mut(second, |node| node.set_attribute("name", "title".into()));
        tree.insert_before(first, second);
        assert_eq!(tree.assigned_slot(light), Some(second));
        assert_eq!(tree.assigned_nodes(first), Some(vec![]));
        assert_eq!(tree.assigned_slot(text), None);
        tree.remove(second);
        assert_eq!(tree.assigned_slot(light), Some(first));
        tree.append_child(tree.document(), light);
        assert_eq!(tree.assigned_slot(light), None);
        assert_eq!(tree.assigned_nodes(first), Some(vec![]));
    }

    #[test]
    fn document_id_lookup_never_exposes_a_shadow_descendant() {
        let tree = DomTree::new();
        let document = tree.document();
        let host = element(&tree, "x-card");
        tree.append_child(document, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();

        // The shadow element is created first, so it owns the best-effort
        // global id-index entry. Public document lookup still has to recover
        // the light-tree match rather than leak across the tree scope.
        let shadow_match = element_with_id(&tree, "span", "shared");
        tree.append_child(root, shadow_match);
        let light_match = element_with_id(&tree, "span", "shared");
        tree.append_child(host, light_match);

        assert_eq!(tree.get_element_by_id("shared"), Some(light_match));
        assert_eq!(
            tree.query_selector_from(document, "#shared").unwrap(),
            Some(light_match)
        );
        assert_eq!(
            tree.query_selector_from(root, "#shared").unwrap(),
            Some(shadow_match)
        );
    }

    #[test]
    fn shadow_host_edges_participate_in_cycle_rejection() {
        let tree = DomTree::new();
        let document = tree.document();
        let host = element(&tree, "x-card");
        tree.append_child(document, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_child = element(&tree, "span");
        tree.append_child(root, shadow_child);

        // Root nodes cannot become ordinary children.
        tree.append_child(host, root);
        assert_eq!(tree.get_node(root).unwrap().parent, None);
        assert!(tree.children(host).is_empty());

        // A host is a host-including ancestor of every node in its shadow
        // tree, even when it has no light children.
        tree.append_child(root, host);
        tree.insert_before(shadow_child, host);
        assert_eq!(tree.get_node(host).unwrap().parent, Some(document));
        assert_eq!(tree.children(root), vec![shadow_child]);
    }

    #[test]
    fn host_including_ancestor_query_follows_parents_and_hosts() {
        let tree = DomTree::new();
        let document = tree.document();
        let outer = element(&tree, "div");
        let host = element(&tree, "x-card");
        let leaf = element(&tree, "i");
        tree.append_child(document, outer);
        tree.append_child(outer, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_child = element(&tree, "span");
        tree.append_child(root, shadow_child);

        assert!(tree.is_host_including_inclusive_ancestor(shadow_child, shadow_child));
        assert!(tree.is_host_including_inclusive_ancestor(outer, host));
        assert!(tree.is_host_including_inclusive_ancestor(host, shadow_child));
        assert!(tree.is_host_including_inclusive_ancestor(outer, shadow_child));
        assert!(tree.is_host_including_inclusive_ancestor(document, shadow_child));
        assert!(!tree.is_host_including_inclusive_ancestor(shadow_child, outer));
        assert!(!tree.is_host_including_inclusive_ancestor(leaf, outer));
        assert!(!tree.is_host_including_inclusive_ancestor(host, outer));
    }

    #[test]
    fn inclusive_ancestor_query_stops_at_shadow_roots() {
        let tree = DomTree::new();
        let document = tree.document();
        let outer = element(&tree, "div");
        let host = element(&tree, "x-card");
        tree.append_child(document, outer);
        tree.append_child(outer, host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_child = element(&tree, "span");
        tree.append_child(root, shadow_child);

        assert!(tree.is_inclusive_ancestor(outer, outer));
        assert!(tree.is_inclusive_ancestor(document, host));
        assert!(tree.is_inclusive_ancestor(root, shadow_child));
        assert!(!tree.is_inclusive_ancestor(host, shadow_child));
        assert!(!tree.is_inclusive_ancestor(host, outer));
    }

    #[test]
    fn connectivity_propagates_across_light_and_shadow_subtrees() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(host, light);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow = element(&tree, "button");
        tree.append_child(root, shadow);
        for node in [host, light, root, shadow] {
            assert!(!tree.is_connected(node));
        }

        tree.append_child(tree.document(), host);
        for node in [host, light, root, shadow] {
            assert!(tree.is_connected(node));
        }

        tree.detach(host);
        for node in [host, light, root, shadow] {
            assert!(!tree.is_connected(node));
        }
    }

    #[test]
    fn connectivity_survives_connected_moves_and_root_detach_attempts() {
        let tree = DomTree::new();
        let document = tree.document();
        let left = element(&tree, "section");
        let right = element(&tree, "section");
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(document, left);
        tree.append_child(document, right);
        tree.append_child(host, light);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow = element(&tree, "button");
        tree.append_child(root, shadow);
        tree.append_child(left, host);

        tree.append_child(right, host);
        assert!(tree.children(left).is_empty());
        assert_eq!(tree.children(right), vec![host]);
        for node in [document, left, right, host, light, root, shadow] {
            assert!(tree.is_connected(node));
        }

        // Neither root participates in the ordinary child list, so a generic
        // detach must not corrupt the cached connectivity invariant.
        tree.detach(document);
        tree.detach(root);
        for node in [document, left, right, host, light, root, shadow] {
            assert!(tree.is_connected(node));
        }
    }

    #[test]
    fn freeing_a_host_reclaims_shadow_nodes_and_registry_entries() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        tree.append_child(tree.document(), host);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let shadow_host = element(&tree, "nested-card");
        tree.append_child(root, shadow_host);
        let nested_root = tree
            .attach_shadow_root(shadow_host, ShadowRootMode::Closed)
            .unwrap();
        let nested_child = element(&tree, "span");
        tree.append_child(nested_root, nested_child);

        assert_eq!(tree.len(), 6);
        tree.remove(host);
        assert_eq!(tree.len(), 1);
        for removed in [host, root, shadow_host, nested_root, nested_child] {
            assert!(tree.get_node(removed).is_none());
            assert!(!tree.is_shadow_root(removed));
        }

        // Reusing freed slots must not resurrect either registry direction.
        let replacement = element(&tree, "div");
        assert_eq!(tree.shadow_root(replacement), None);
        assert_eq!(tree.shadow_root_info(replacement), None);
    }

    #[test]
    fn cloning_a_host_omits_its_shadow_tree_and_a_root_is_not_clonable() {
        let tree = DomTree::new();
        let host = element(&tree, "x-card");
        let light = element(&tree, "span");
        tree.append_child(host, light);
        let root = tree
            .attach_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        tree.append_child(root, element(&tree, "button"));

        assert_eq!(tree.clone_node(root, true), None);
        let clone = tree.clone_node(host, true).expect("host itself is clonable");
        assert_eq!(tree.shadow_root(clone), None);
        assert_eq!(tree.children(clone).len(), 1);
    }

    #[test]
    fn test_append_child() {
        let tree = DomTree::new();
        let child = tree.new_node(NodeData::Text {
            contents: "hello".into(),
        });
        let doc = tree.document();
        assert!(!tree.is_connected(child));
        tree.append_child(doc, child);

        assert_eq!(tree.len(), 2);
        let doc_node = tree.get_node(doc).unwrap();
        assert_eq!(doc_node.first_child, Some(child));
        assert_eq!(doc_node.last_child, Some(child));

        let child_node = tree.get_node(child).unwrap();
        assert_eq!(child_node.parent, Some(doc));
        assert!(tree.is_connected(child));
    }

    #[test]
    fn test_multiple_children() {
        let tree = DomTree::new();
        let doc = tree.document();
        let c1 = tree.new_node(NodeData::Text { contents: "a".into() });
        let c2 = tree.new_node(NodeData::Text { contents: "b".into() });
        let c3 = tree.new_node(NodeData::Text { contents: "c".into() });
        tree.append_child(doc, c1);
        tree.append_child(doc, c2);
        tree.append_child(doc, c3);

        assert_eq!(tree.children(doc), vec![c1, c2, c3]);
    }

    #[test]
    fn test_detach() {
        let tree = DomTree::new();
        let doc = tree.document();
        let c1 = tree.new_node(NodeData::Text { contents: "a".into() });
        let c2 = tree.new_node(NodeData::Text { contents: "b".into() });
        tree.append_child(doc, c1);
        tree.append_child(doc, c2);

        tree.detach(c1);
        assert_eq!(tree.children(doc), vec![c2]);
        assert!(!tree.is_connected(c1));
        assert!(tree.is_connected(c2));
    }

    #[test]
    fn test_insert_before() {
        let tree = DomTree::new();
        let doc = tree.document();
        let c1 = tree.new_node(NodeData::Text { contents: "a".into() });
        let c2 = tree.new_node(NodeData::Text { contents: "b".into() });
        let c3 = tree.new_node(NodeData::Text { contents: "c".into() });
        tree.append_child(doc, c1);
        tree.append_child(doc, c3);
        tree.insert_before(c3, c2);

        assert_eq!(tree.children(doc), vec![c1, c2, c3]);
    }

    #[test]
    fn test_text_content() {
        let tree = DomTree::new();
        let doc = tree.document();
        let div = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), local_name!("div")),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(doc, div);

        let t1 = tree.new_node(NodeData::Text { contents: "Hello ".into() });
        let t2 = tree.new_node(NodeData::Text { contents: "World".into() });
        tree.append_child(div, t1);
        tree.append_child(div, t2);

        assert_eq!(tree.text_content(div), "Hello World");
    }

    #[test]
    fn test_get_element_by_id() {
        let tree = DomTree::new();
        let doc = tree.document();
        let div = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), local_name!("div")),
            attrs: vec![Attribute {
                name: QualName::new(None, Namespace::default(), LocalName::from("id")),
                value: "main".into(),
            }],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(doc, div);

        assert_eq!(tree.get_element_by_id("main"), Some(div));
        assert_eq!(tree.get_element_by_id("nonexistent"), None);
    }

    #[test]
    fn id_index_follows_reinsertion_attribute_edits_and_tree_order() {
        let tree = crate::parse_html("<div id=list><p id=a></p></div>");
        let body = tree.query_selector("body").unwrap().unwrap();
        let list = tree.get_element_by_id("list").unwrap();
        let a = tree.get_element_by_id("a").unwrap();

        // A removed and reinserted element is found again.
        tree.remove_child(list);
        assert_eq!(tree.get_element_by_id("a"), None);
        assert_eq!(tree.query_selector("#a").unwrap(), None);
        tree.append_child(body, list);
        assert_eq!(tree.get_element_by_id("a"), Some(a));
        assert_eq!(tree.query_selector("#a").unwrap(), Some(a));

        // Duplicates resolve to the first in tree order, not creation order.
        let later = element(&tree, "span");
        tree.with_node_mut(later, |node| node.set_attribute("id", "a".into()));
        tree.insert_before(a, later);
        assert_eq!(tree.get_element_by_id("a"), Some(later));
        assert_eq!(tree.query_selector("#a").unwrap(), Some(later));
        assert_eq!(tree.query_selector_from(list, "#a").unwrap(), Some(later));

        // Renaming moves the element between keys.
        tree.with_node_mut(later, |node| node.set_attribute("id", "b".into()));
        assert_eq!(tree.get_element_by_id("a"), Some(a));
        assert_eq!(tree.get_element_by_id("b"), Some(later));
        tree.with_node_mut(later, |node| {
            if let Some(attrs) = node.attrs_mut() {
                attrs.clear();
            }
        });
        assert_eq!(tree.get_element_by_id("b"), None);

        // A freed arena slot no longer answers for its old id, even reused.
        tree.remove(a);
        assert_eq!(tree.get_element_by_id("a"), None);
        let reused = element(&tree, "i");
        tree.append_child(list, reused);
        assert_eq!(tree.get_element_by_id("a"), None);
        assert!(tree.elements_with_id("a").is_empty());
    }

    #[test]
    fn document_element_by_id_returns_only_the_light_document_tree() {
        let tree = crate::parse_html(
            "<div id=host></div><p id=dup></p><p id=dup></p><template><i id=t></i></template>",
        );
        let host = tree.get_element_by_id("host").unwrap();
        let first = tree.query_selector("#dup").unwrap().unwrap();
        assert_eq!(tree.document_element_by_id("host"), Some(host));
        assert_eq!(tree.document_element_by_id("dup"), Some(first));

        // A shadow-tree, detached or template-content element is not found.
        let root = tree.attach_shadow_root(host, ShadowRootMode::Open).unwrap();
        let shadowed = element(&tree, "b");
        tree.with_node_mut(shadowed, |node| node.set_attribute("id", "s".into()));
        tree.append_child(root, shadowed);
        assert_eq!(tree.document_element_by_id("s"), None);
        assert_eq!(tree.document_element_by_id("t"), None);
        tree.remove_child(first);
        assert_ne!(tree.document_element_by_id("dup"), Some(first));
        assert!(tree.document_element_by_id("dup").is_some());

        // A later duplicate inserted first in tree order wins.
        tree.insert_before(host, first);
        assert_eq!(tree.document_element_by_id("dup"), Some(first));
    }

    #[test]
    fn test_reparent_cycle_is_rejected() {
        // document -> html -> body -> div. Moving an ancestor under one of its
        // own descendants would make the parent/child graph cyclic and hang
        // every later descendants() walk. Both append_child and insert_before
        // must reject it as a no-op (DOM HierarchyRequestError).
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let html = mk("html");
        let body = mk("body");
        let div = mk("div");
        tree.append_child(doc, html);
        tree.append_child(html, body);
        tree.append_child(body, div);

        let before = tree.descendants(doc).len();
        assert_eq!(before, 3);

        // append_child: html is an ancestor of div -> must be a no-op, no cycle.
        tree.append_child(div, html);
        assert_eq!(tree.descendants(doc).len(), before, "cyclic append must be a no-op");
        assert_eq!(tree.descendants(div).len(), 0, "div must stay a leaf");

        // insert_before: html is an ancestor of body (div's parent) -> no-op.
        tree.insert_before(div, html);
        assert_eq!(tree.descendants(doc).len(), before, "cyclic insert_before must be a no-op");

        // self-append / self-insert remain no-ops (existing guards).
        tree.append_child(div, div);
        tree.insert_before(div, div);
        assert_eq!(tree.descendants(doc).len(), before);
    }

    #[test]
    fn test_insert_before_previous_sibling_no_cycle() {
        // Inserting a node before its own immediate previous sibling is a no-op
        // reorder that frameworks do constantly. It used to splice
        // next_sibling = self via a prev_id captured before detach, hanging every
        // later sibling walk (this hung ebay.com). The result must stay a
        // well-formed [a, b] with no cycle.
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let parent = mk("div");
        let a = mk("a");
        let b = mk("b");
        tree.append_child(doc, parent);
        tree.append_child(parent, a);
        tree.append_child(parent, b); // parent -> [a, b]

        // a is already b's previous sibling; this reorder must not create a cycle.
        tree.insert_before(b, a);

        let kids = tree.descendants(parent);
        assert_eq!(kids, vec![a, b], "order preserved, no cycle");
    }

    #[test]
    fn test_append_text_merges() {
        let tree = DomTree::new();
        let doc = tree.document();
        tree.append_text(doc, "Hello ");
        tree.append_text(doc, "World");

        assert_eq!(tree.children(doc).len(), 1);
        assert_eq!(tree.text_content(doc), "Hello World");
    }

    #[test]
    fn test_remove_subtree() {
        let tree = DomTree::new();
        let doc = tree.document();
        let div = tree.new_node(NodeData::Element {
            name: QualName::new(None, ns!(html), local_name!("div")),
            attrs: vec![],
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        tree.append_child(doc, div);
        let text = tree.new_node(NodeData::Text { contents: "hi".into() });
        tree.append_child(div, text);

        assert_eq!(tree.len(), 3);
        tree.remove(div);
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn test_next_in_subtree_follows_document_order_and_stays_within_root() {
        let tree = DomTree::new();
        let root = tree.new_node(NodeData::Text { contents: "root".into() });
        let first = tree.new_node(NodeData::Text { contents: "first".into() });
        let nested = tree.new_node(NodeData::Text { contents: "nested".into() });
        let second = tree.new_node(NodeData::Text { contents: "second".into() });
        tree.append_child(tree.document(), root);
        tree.append_child(root, first);
        tree.append_child(first, nested);
        tree.append_child(root, second);

        assert_eq!(tree.next_in_subtree(root, root), Some(first));
        assert_eq!(tree.next_in_subtree(root, first), Some(nested));
        assert_eq!(tree.next_in_subtree(root, nested), Some(second));
        assert_eq!(tree.next_in_subtree(root, second), None);
    }

    #[test]
    fn test_next_after_subtree_skips_descendants() {
        // Same shape as above: root > [first > nested, second]. Stepping past
        // `first` must land on `second`, not descend into `nested` — that is
        // what NodeFilter.FILTER_REJECT needs.
        let tree = DomTree::new();
        let root = tree.new_node(NodeData::Text { contents: "root".into() });
        let first = tree.new_node(NodeData::Text { contents: "first".into() });
        let nested = tree.new_node(NodeData::Text { contents: "nested".into() });
        let second = tree.new_node(NodeData::Text { contents: "second".into() });
        tree.append_child(tree.document(), root);
        tree.append_child(root, first);
        tree.append_child(first, nested);
        tree.append_child(root, second);

        assert_eq!(tree.next_after_subtree(root, first), Some(second));
        // A leaf behaves identically to next_in_subtree: there is no subtree.
        assert_eq!(tree.next_after_subtree(root, nested), Some(second));
        assert_eq!(tree.next_after_subtree(root, second), None);
        // Rejecting the root itself exhausts the walk rather than escaping it.
        assert_eq!(tree.next_after_subtree(root, root), None);
    }

    #[test]
    fn test_prev_in_subtree_reverses_document_order() {
        // root > [first > nested, second]; document order is root, first,
        // nested, second, so the reverse walk must retrace it exactly.
        let tree = DomTree::new();
        let root = tree.new_node(NodeData::Text { contents: "root".into() });
        let first = tree.new_node(NodeData::Text { contents: "first".into() });
        let nested = tree.new_node(NodeData::Text { contents: "nested".into() });
        let second = tree.new_node(NodeData::Text { contents: "second".into() });
        tree.append_child(tree.document(), root);
        tree.append_child(root, first);
        tree.append_child(first, nested);
        tree.append_child(root, second);

        // Previous sibling's deepest last descendant, not the sibling itself.
        assert_eq!(tree.prev_in_subtree(root, second), Some(nested));
        assert_eq!(tree.prev_in_subtree(root, nested), Some(first));
        // No previous sibling: the parent precedes it, and root is returnable.
        assert_eq!(tree.prev_in_subtree(root, first), Some(root));
        // Root has no predecessor inside its own subtree.
        assert_eq!(tree.prev_in_subtree(root, root), None);
    }

    // Builds a chain of `depth` nested <div> elements under the document and
    // returns (outermost_div, innermost_div). Depth this large overflows a
    // recursive tree walk and aborts the process, so it guards the iterative
    // serialize / text_content / import paths against regressing to recursion.
    fn build_deep_chain(tree: &DomTree, depth: usize) -> (NodeId, NodeId) {
        let mk_div = || {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), local_name!("div")),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let root = mk_div();
        tree.append_child(tree.document(), root);
        let mut cur = root;
        for _ in 1..depth {
            let next = mk_div();
            tree.append_child(cur, next);
            cur = next;
        }
        (root, cur)
    }

    #[test]
    fn test_outer_html_deeply_nested_does_not_overflow() {
        let tree = DomTree::new();
        let (root, leaf) = build_deep_chain(&tree, 100_000);
        let marker = tree.new_node(NodeData::Text {
            contents: "leaf".into(),
        });
        tree.append_child(leaf, marker);

        let html = tree.outer_html(root);
        assert!(html.starts_with("<div>"));
        assert!(html.contains("leaf"));
        assert!(html.ends_with("</div>"));
    }

    #[test]
    fn test_text_content_deeply_nested_does_not_overflow() {
        let tree = DomTree::new();
        let (root, leaf) = build_deep_chain(&tree, 100_000);
        let marker = tree.new_node(NodeData::Text {
            contents: "deep".into(),
        });
        tree.append_child(leaf, marker);

        assert_eq!(tree.text_content(root), "deep");
    }

    #[test]
    fn test_import_deeply_nested_does_not_overflow() {
        let source = DomTree::new();
        build_deep_chain(&source, 100_000);

        let dest = DomTree::new();
        let dest_doc = dest.document();
        dest.import_children_from(dest_doc, &source, source.document());

        assert!(dest.len() >= 100_000);
    }

    /// SEC-008 / #582 — children() must terminate on a corrupted cyclic sibling
    /// chain, the same way descendants() already does. The public mutation API
    /// cannot create such a cycle, so we forge one by writing the node arena
    /// directly, then assert the walk stays bounded instead of hanging forever.
    #[test]
    fn children_walk_is_bounded_on_corrupted_sibling_cycle() {
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let root = mk("root");
        let a = mk("a");
        let b = mk("b");
        tree.append_child(doc, root);
        tree.append_child(root, a);
        tree.append_child(root, b);

        // Forge a sibling cycle a -> a that append_child never produces.
        {
            let mut inner = tree.inner.borrow_mut();
            inner.nodes[a.index()].as_mut().unwrap().next_sibling = Some(a);
        }

        let node_count = tree.inner.borrow().nodes.len();
        let kids = tree.children(root);
        assert!(
            kids.len() <= node_count + 1,
            "children() must stay bounded on a cyclic sibling chain, got {}",
            kids.len()
        );
    }

    /// SEC-008 / #582 — ancestors() companion to the children() cycle test.
    #[test]
    fn ancestors_walk_is_bounded_on_corrupted_parent_cycle() {
        let tree = DomTree::new();
        let doc = tree.document();
        let mk = |n: &str| {
            tree.new_node(NodeData::Element {
                name: QualName::new(None, ns!(html), LocalName::from(n)),
                attrs: vec![],
                template_contents: None,
                mathml_annotation_xml_integration_point: false,
            })
        };
        let root = mk("root");
        let child = mk("child");
        tree.append_child(doc, root);
        tree.append_child(root, child);

        // Forge a parent cycle child -> child.
        {
            let mut inner = tree.inner.borrow_mut();
            inner.nodes[child.index()].as_mut().unwrap().parent = Some(child);
        }

        let node_count = tree.inner.borrow().nodes.len();
        let ancestors = tree.ancestors(child);
        assert!(
            ancestors.len() <= node_count + 1,
            "ancestors() must stay bounded on a cyclic parent chain, got {}",
            ancestors.len()
        );
    }
}
