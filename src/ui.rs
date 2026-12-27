use crate::{AppError, Result};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct UiNode {
    pub text: String,
    pub resource_id: String,
    pub content_desc: String,
    pub class: String,
    pub package: String,
    pub clickable: bool,
    pub enabled: bool,
    pub bounds: Option<Rect>,
    /// Index of the parent `node` in the same flat list, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct UiQuery {
    pub text: Option<String>,
    pub resource_id: Option<String>,
    pub content_desc: Option<String>,
    pub clickable_only: bool,
}

pub fn extract_xml(raw: &str) -> &str {
    let start = raw
        .find("<?xml")
        .or_else(|| raw.find("<hierarchy"))
        .unwrap_or(0);
    let rest = &raw[start..];
    match rest.rfind('>') {
        Some(end) => &rest[..=end],
        None => rest.trim(),
    }
}

pub fn parse_bounds(s: &str) -> Option<Rect> {
    let nums: Vec<i32> = s
        .split(|c: char| !(c.is_ascii_digit() || c == '-'))
        .filter(|x| !x.is_empty())
        .filter_map(|x| x.parse().ok())
        .collect();
    if nums.len() != 4 {
        return None;
    }
    Some(Rect {
        left: nums[0],
        top: nums[1],
        right: nums[2],
        bottom: nums[3],
    })
}

fn collect_nodes(node: roxmltree::Node, parent: Option<usize>, out: &mut Vec<UiNode>) {
    let mut child_parent = parent;
    if node.has_tag_name("node") {
        let attr = |name: &str| node.attribute(name).unwrap_or("").to_string();
        let idx = out.len();
        out.push(UiNode {
            text: attr("text"),
            resource_id: attr("resource-id"),
            content_desc: attr("content-desc"),
            class: attr("class"),
            package: attr("package"),
            clickable: attr("clickable") == "true",
            enabled: attr("enabled") == "true",
            bounds: node.attribute("bounds").and_then(parse_bounds),
            parent,
        });
        child_parent = Some(idx);
    }
    for child in node.children().filter(|n| n.is_element()) {
        collect_nodes(child, child_parent, out);
    }
}

pub fn parse_nodes(xml: &str) -> Result<Vec<UiNode>> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| AppError::new("parse", format!("invalid UI xml: {e}")))?;
    let mut out = Vec::new();
    collect_nodes(doc.root(), None, &mut out);
    Ok(out)
}

fn matches(node: &UiNode, q: &UiQuery) -> bool {
    if let Some(t) = &q.text {
        if &node.text != t {
            return false;
        }
    }
    if let Some(id) = &q.resource_id {
        if &node.resource_id != id {
            return false;
        }
    }
    if let Some(d) = &q.content_desc {
        if &node.content_desc != d {
            return false;
        }
    }
    !q.clickable_only || node.clickable
}

fn has_criteria(q: &UiQuery) -> bool {
    q.text.is_some() || q.resource_id.is_some() || q.content_desc.is_some()
}

fn interesting(node: &UiNode) -> bool {
    !node.text.is_empty() || !node.resource_id.is_empty() || !node.content_desc.is_empty()
}

pub fn find_node_index(nodes: &[UiNode], query: &UiQuery) -> Option<usize> {
    let mut fallback = None;
    for (i, n) in nodes.iter().enumerate() {
        if !matches(n, query) {
            continue;
        }
        if n.clickable {
            return Some(i);
        }
        if fallback.is_none() {
            fallback = Some(i);
        }
    }
    fallback
}

/// Walk from a matched node toward the root and return the nearest clickable ancestor.
pub fn clickable_ancestor(nodes: &[UiNode], idx: usize) -> Option<&UiNode> {
    let mut cur = nodes.get(idx)?.parent;
    for _ in 0..nodes.len() {
        let node = nodes.get(cur?)?;
        if node.clickable {
            return Some(node);
        }
        cur = node.parent;
    }
    None
}

/// Return the clickable node for a query: the match itself, or its nearest clickable
/// ancestor. A non-clickable leaf with no clickable ancestor is not a tap target.
pub fn find_node<'a>(nodes: &'a [UiNode], query: &UiQuery) -> Option<&'a UiNode> {
    let idx = find_node_index(nodes, query)?;
    if nodes[idx].clickable {
        Some(&nodes[idx])
    } else {
        clickable_ancestor(nodes, idx)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SnapshotEntry {
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub text: String,
    pub resource_id: String,
    pub content_desc: String,
    pub class: String,
    pub package: String,
    pub clickable: bool,
    pub bounds: Option<Rect>,
    #[serde(skip)]
    pub node_index: usize,
}

/// Build the compact, stable-order element list used for snapshot refs.
pub fn snapshot_entries(nodes: &[UiNode]) -> Vec<SnapshotEntry> {
    let mut out = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        if n.text.is_empty() && n.content_desc.is_empty() && !n.clickable {
            continue;
        }
        out.push(SnapshotEntry {
            ref_name: format!("e{}", out.len() + 1),
            text: n.text.clone(),
            resource_id: n.resource_id.clone(),
            content_desc: n.content_desc.clone(),
            class: n.class.clone(),
            package: n.package.clone(),
            clickable: n.clickable,
            bounds: n.bounds.clone(),
            node_index: i,
        });
    }
    out
}

/// Fingerprint of the snapshot; refs carry it so a changed screen is detected.
pub fn snapshot_fingerprint(entries: &[SnapshotEntry]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut h = Sha256::new();
    for e in entries {
        let b = e
            .bounds
            .as_ref()
            .map(|r| format!("{},{},{},{}", r.left, r.top, r.right, r.bottom))
            .unwrap_or_default();
        h.update(e.text.as_bytes());
        h.update(b"|");
        h.update(e.resource_id.as_bytes());
        h.update(b"|");
        h.update(e.content_desc.as_bytes());
        h.update(b"|");
        h.update(e.class.as_bytes());
        h.update(b"|");
        h.update(if e.clickable { b"1" } else { b"0" });
        h.update(b"|");
        h.update(b.as_bytes());
        h.update(b"\n");
    }
    let digest = h.finalize();
    let mut s = String::new();
    for byte in &digest[..4] {
        let _ = write!(&mut s, "{byte:02x}");
    }
    s
}

/// Parse "e3" or "e3@<fingerprint>".
pub fn parse_ref(ref_name: &str) -> Option<(usize, Option<&str>)> {
    let (name, hash) = match ref_name.split_once('@') {
        Some((a, b)) => (a, Some(b)),
        None => (ref_name, None),
    };
    let num = name.strip_prefix('e')?.parse::<usize>().ok()?;
    if num == 0 {
        return None;
    }
    Some((num, hash))
}

/// Resolve a ref against the current snapshot; returns the node index.
pub fn resolve_ref(entries: &[SnapshotEntry], fingerprint: &str, ref_name: &str) -> Result<usize> {
    let (num, hash) = parse_ref(ref_name).ok_or_else(|| {
        AppError::new(
            "bad-ref",
            format!("invalid ref {ref_name:?}; expected eN or eN@fingerprint"),
        )
    })?;
    if let Some(h) = hash {
        if h != fingerprint {
            return Err(AppError::new(
                "stale-ref",
                format!("screen changed: ref {ref_name} is from fingerprint {h}, current is {fingerprint}; take a new snapshot"),
            ));
        }
    }
    entries.get(num - 1).map(|e| e.node_index).ok_or_else(|| {
        AppError::new(
            "bad-ref",
            format!("ref {ref_name} is out of range ({} nodes)", entries.len()),
        )
    })
}

pub fn filter_nodes(nodes: &[UiNode], query: &UiQuery) -> Vec<UiNode> {
    let criteria = has_criteria(query);
    nodes
        .iter()
        .filter(|n| matches(n, query))
        .filter(|n| criteria || interesting(n))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0"><node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[0,0][1080,2400]"><node index="0" text="设置" resource-id="com.example:id/settings" class="android.widget.TextView" package="com.example" content-desc="" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[100,200][300,280]" /><node index="1" text="Continue" resource-id="" class="android.widget.Button" package="com.example" content-desc="continue button" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[500,1000][900,1100]" /></node></hierarchy>"#;

    #[test]
    fn extracts_xml_after_noise() {
        let mixed = "UI hierchary dumped to: /dev/tty\n<?xml version='1.0'?><hierarchy/>\n";
        assert_eq!(extract_xml(mixed), "<?xml version='1.0'?><hierarchy/>");
    }

    #[test]
    fn parses_nodes_and_bounds() {
        let nodes = parse_nodes(SAMPLE).unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[1].text, "设置");
        assert_eq!(nodes[1].resource_id, "com.example:id/settings");
        assert!(nodes[1].clickable);
        assert_eq!(nodes[1].bounds.as_ref().unwrap().center(), (200, 240));
        assert_eq!(nodes[2].content_desc, "continue button");
    }

    #[test]
    fn finds_by_text_id_desc() {
        let nodes = parse_nodes(SAMPLE).unwrap();
        assert_eq!(
            find_node(
                &nodes,
                &UiQuery {
                    text: Some("设置".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .text,
            "设置"
        );
        assert_eq!(
            find_node(
                &nodes,
                &UiQuery {
                    resource_id: Some("com.example:id/settings".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .text,
            "设置"
        );
        assert_eq!(
            find_node(
                &nodes,
                &UiQuery {
                    content_desc: Some("continue button".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .text,
            "Continue"
        );
        assert!(find_node(
            &nodes,
            &UiQuery {
                text: Some("不存在".into()),
                ..Default::default()
            }
        )
        .is_none());
    }

    #[test]
    fn filters_clickable_and_non_empty() {
        let nodes = parse_nodes(SAMPLE).unwrap();
        let out = filter_nodes(
            &nodes,
            &UiQuery {
                clickable_only: true,
                ..Default::default()
            },
        );
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|n| n.clickable));
    }

    const PARENT_SAMPLE: &str = r#"<?xml version='1.0'?><hierarchy><node text="" resource-id="" class="android.widget.FrameLayout" package="com.example" content-desc="" clickable="false" enabled="true" bounds="[0,0][1000,2000]"><node text="" resource-id="com.example:id/button_parent" class="android.widget.LinearLayout" package="com.example" content-desc="" clickable="true" enabled="true" bounds="[100,100][900,300]"><node text="Tap me" resource-id="com.example:id/button" class="android.widget.Button" package="com.example" content-desc="" clickable="false" enabled="true" bounds="[200,150][400,250]" /></node><node text="Hello from Rust: 42" resource-id="" class="android.widget.TextView" package="com.example" content-desc="" clickable="false" enabled="true" bounds="[0,400][1000,500]" /></node></hierarchy>"#;

    #[test]
    fn resolves_clickable_parent_for_tap() {
        let nodes = parse_nodes(PARENT_SAMPLE).unwrap();
        assert_eq!(nodes[2].parent, Some(1));
        let q = UiQuery {
            text: Some("Tap me".into()),
            ..Default::default()
        };
        let idx = find_node_index(&nodes, &q).unwrap();
        assert_eq!(idx, 2);
        assert_eq!(
            clickable_ancestor(&nodes, idx).unwrap().resource_id,
            "com.example:id/button_parent"
        );
        assert_eq!(
            find_node(&nodes, &q)
                .unwrap()
                .bounds
                .as_ref()
                .unwrap()
                .center(),
            (500, 200)
        );
    }

    #[test]
    fn non_clickable_leaf_without_clickable_parent_is_not_tappable() {
        let nodes = parse_nodes(PARENT_SAMPLE).unwrap();
        let q = UiQuery {
            text: Some("Hello from Rust: 42".into()),
            ..Default::default()
        };
        assert!(find_node(&nodes, &q).is_none());
    }

    #[test]
    fn parses_malformed_bounds_as_none() {
        assert_eq!(parse_bounds("[1,2][3]"), None);
        assert_eq!(parse_bounds("bad"), None);
        assert_eq!(parse_bounds("[0,0][10,20]").unwrap().center(), (5, 10));
    }

    #[test]
    fn snapshot_refs_are_stable_and_fingerprinted() {
        let nodes = parse_nodes(SAMPLE).unwrap();
        let mut entries = snapshot_entries(&nodes);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].ref_name, "e1");
        assert_eq!(entries[1].node_index, 2);
        let fp = snapshot_fingerprint(&entries);
        assert_eq!(fp.len(), 8);
        for e in &mut entries {
            e.ref_name = format!("{}@{}", e.ref_name, fp);
        }
        assert_eq!(resolve_ref(&entries, &fp, &entries[1].ref_name).unwrap(), 2);
        assert!(resolve_ref(&entries, &fp, "e9").is_err());
        assert!(resolve_ref(&entries, "deadbeef", &entries[0].ref_name).is_err());
    }
}
