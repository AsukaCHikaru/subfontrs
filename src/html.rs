//! HTML serialization with a few edits applied, following
//! https://html.spec.whatwg.org/#serialising-html-fragments

use ego_tree::{NodeId, NodeRef};
use scraper::Node;
use std::collections::HashSet;

#[derive(Default)]
pub struct Edits {
    pub removed: HashSet<NodeId>,
    pub insert_before: Option<(NodeId, String)>,
    pub append_to_body: String,
}

const VOID_ELEMENTS: [&str; 18] = [
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];
const RAW_TEXT_ELEMENTS: [&str; 7] = [
    "style",
    "script",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "plaintext",
];

pub fn serialize(node: NodeRef<Node>, edits: &Edits, out: &mut String) {
    if let Some((before, html)) = &edits.insert_before {
        if *before == node.id() {
            out.push_str(html);
        }
    }
    if edits.removed.contains(&node.id()) {
        return;
    }

    match node.value() {
        Node::Document | Node::Fragment => serialize_children(node, edits, out),
        Node::Doctype(doctype) => {
            out.push_str("<!DOCTYPE ");
            out.push_str(doctype.name());
            out.push('>');
        }
        Node::Comment(comment) => {
            out.push_str("<!--");
            out.push_str(comment);
            out.push_str("-->");
        }
        Node::Text(text) => {
            let parent = node.parent().and_then(|parent| parent.value().as_element());
            if parent.is_some_and(|parent| RAW_TEXT_ELEMENTS.contains(&parent.name())) {
                out.push_str(text);
            } else {
                escape(text, false, out);
            }
        }
        Node::ProcessingInstruction(instruction) => {
            out.push_str("<?");
            out.push_str(&instruction.target);
            out.push(' ');
            out.push_str(&instruction.data);
            out.push('>');
        }
        Node::Element(element) => {
            let name = element.name();
            out.push('<');
            out.push_str(name);
            for (attribute, value) in &element.attrs {
                out.push(' ');
                if let Some(prefix) = attribute
                    .prefix
                    .as_ref()
                    .filter(|prefix| !prefix.is_empty())
                {
                    out.push_str(prefix);
                    out.push(':');
                }
                out.push_str(&attribute.local);
                out.push_str("=\"");
                escape(value, true, out);
                out.push('"');
            }
            out.push('>');
            if VOID_ELEMENTS.contains(&name) {
                return;
            }
            serialize_children(node, edits, out);
            if name == "body" {
                out.push_str(&edits.append_to_body);
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
    }
}

fn serialize_children(node: NodeRef<Node>, edits: &Edits, out: &mut String) {
    for child in node.children() {
        serialize(child, edits, out);
    }
}

fn escape(text: &str, in_attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if in_attribute => out.push_str("&quot;"),
            '<' if !in_attribute => out.push_str("&lt;"),
            '>' if !in_attribute => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn roundtrip(html: &str) -> String {
        let mut out = String::new();
        serialize(
            Html::parse_document(html).tree.root(),
            &Edits::default(),
            &mut out,
        );
        out
    }

    #[test]
    fn normalizes_markup() {
        assert_eq!(
            roundtrip("<!doctype html><title>a</title><p title='\"'>it&#x27;s &lt;b&gt; &amp;<img alt=''/>"),
            "<!DOCTYPE html><html><head><title>a</title></head><body><p title=\"&quot;\">it's &lt;b&gt; &amp;<img alt=\"\"></p></body></html>"
        );
    }

    #[test]
    fn keeps_namespace_attributes_and_raw_text() {
        let body =
            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"></math><script>a && b</script>";
        assert!(roundtrip(body).contains(body));
    }
}
