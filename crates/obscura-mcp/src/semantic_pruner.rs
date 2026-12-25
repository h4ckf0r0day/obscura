use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Raw DOM node representation passed into the pruner
#[derive(Debug, Clone, Deserialize)]
pub struct RawDomNode {
    pub ref_id: Option<String>,
    pub tag: String,
    pub role: Option<String>,
    pub text: Option<String>,
    #[serde(default)]
    pub attrs: HashMap<String, String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub children: Vec<RawDomNode>,
}

/// Compact token-efficient node returned to AI agents over MCP
#[derive(Debug, Clone, Serialize)]
pub struct SemanticNode {
    #[serde(rename = "r", skip_serializing_if = "Option::is_none")]
    pub ref_id: Option<String>,
    #[serde(rename = "t")]
    pub kind: String,
    #[serde(rename = "l", skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "v", skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(rename = "h", skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PrunerConfig {
    pub max_text_len: usize,
    pub max_nodes: usize,
    pub include_headings: bool,
}

impl Default for PrunerConfig {
    fn default() -> Self {
        Self {
            max_text_len: 120,
            max_nodes: 250,
            include_headings: true,
        }
    }
}

pub struct SemanticDomPruner {
    config: PrunerConfig,
}

impl SemanticDomPruner {
    pub fn new(config: PrunerConfig) -> Self {
        Self { config }
    }

    /// Prune a raw DOM tree into a flat, compact list of interactive/semantic nodes
    pub fn prune(&self, root: &RawDomNode) -> Vec<SemanticNode> {
        let mut out = Vec::new();
        self.walk(root, &mut out);
        out
    }

    fn walk(&self, node: &RawDomNode, out: &mut Vec<SemanticNode>) {
        if node.hidden || out.len() >= self.config.max_nodes {
            return;
        }

        let tag = node.tag.to_ascii_lowercase();
        if matches!(tag.as_str(), "script" | "style" | "noscript" | "svg" | "path" | "meta" | "link") {
            return;
        }

        if let Some(semantic) = self.to_semantic_node(node, &tag) {
            out.push(semantic);
        }

        for child in &node.children {
            if out.len() >= self.config.max_nodes {
                break;
            }
            self.walk(child, out);
        }
    }

    fn to_semantic_node(&self, node: &RawDomNode, tag: &str) -> Option<SemanticNode> {
        let role = node.role.as_deref().unwrap_or("");
        let is_interactive = matches!(
            tag,
            "a" | "button" | "input" | "select" | "textarea" | "option" | "summary"
        ) || matches!(
            role,
            "button" | "link" | "textbox" | "checkbox" | "radio" | "combobox" | "menuitem" | "tab"
        ) || node.attrs.contains_key("onclick");

        let is_heading = self.config.include_headings
            && matches!(tag, "h1" | "h2" | "h3" | "h4");

        if !is_interactive && !is_heading {
            return None;
        }

        let raw_label = node
            .attrs
            .get("aria-label")
            .or_else(|| node.attrs.get("placeholder"))
            .or_else(|| node.attrs.get("title"))
            .or_else(|| node.attrs.get("alt"))
            .or(node.text.as_ref())
            .map(|s| compact_text(s, self.config.max_text_len))
            .filter(|s| !s.is_empty());

        let value = node
            .attrs
            .get("value")
            .map(|s| compact_text(s, self.config.max_text_len))
            .filter(|s| !s.is_empty());

        let href = if tag == "a" {
            node.attrs
                .get("href")
                .map(|s| compact_text(s, 180))
                .filter(|s| !s.is_empty() && !s.starts_with("javascript:"))
        } else {
            None
        };

        if raw_label.is_none() && value.is_none() && href.is_none() && tag != "input" && tag != "textarea" {
            return None;
        }

        let kind = if !role.is_empty() {
            role.to_string()
        } else if tag == "input" {
            node.attrs
                .get("type")
                .map(|t| format!("input:{}", t.to_ascii_lowercase()))
                .unwrap_or_else(|| "input".to_string())
        } else {
            tag.to_string()
        };

        Some(SemanticNode {
            ref_id: node.ref_id.clone(),
            kind,
            label: raw_label,
            value,
            href,
        })
    }
}

fn compact_text(input: &str, max_len: usize) -> String {
    let normalized: String = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_len {
        normalized
    } else {
        let truncated: String = normalized.chars().take(max_len.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_noise_and_keeps_interactive_nodes() {
        let mut attrs = HashMap::new();
        attrs.insert("aria-label".into(), "  Submit   Order  ".into());

        let root = RawDomNode {
            ref_id: None,
            tag: "div".into(),
            role: None,
            text: None,
            attrs: HashMap::new(),
            hidden: false,
            children: vec![
                RawDomNode {
                    ref_id: None,
                    tag: "script".into(),
                    role: None,
                    text: Some("console.log('noise')".into()),
                    attrs: HashMap::new(),
                    hidden: false,
                    children: vec![],
                },
                RawDomNode {
                    ref_id: Some("e1".into()),
                    tag: "button".into(),
                    role: None,
                    text: None,
                    attrs,
                    hidden: false,
                    children: vec![],
                },
            ],
        };

        let pruner = SemanticDomPruner::new(PrunerConfig::default());
        let nodes = pruner.prune(&root);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].ref_id.as_deref(), Some("e1"));
        assert_eq!(nodes[0].kind, "button");
        assert_eq!(nodes[0].label.as_deref(), Some("Submit Order"));
    }
}
