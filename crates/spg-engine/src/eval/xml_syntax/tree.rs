//! An XML fragment read into its nodes, enough to tell a document (one
//! root element) and to lay its elements out the way libxml indents them.

use alloc::string::String;
use alloc::vec::Vec;

/// A node of a parsed fragment: an element and its children, or any other
/// text (character data, a comment, a processing instruction) as written.
enum Node {
    Element {
        open: String,
        name: String,
        children: Vec<Node>,
    },
    Empty(String),
    Other(String),
}

/// `s` read into nodes; `None` where it is not well formed.
fn nodes(s: &str) -> Option<Vec<Node>> {
    let mut stack: Vec<(String, String, Vec<Node>)> = Vec::new();
    let mut top = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let (node, after) = if rest.starts_with("</") {
            let end = rest.find('>')?;
            let name = rest[2..end].trim();
            let (open, open_name, children) = stack.pop()?;
            if open_name != name {
                return None;
            }
            (
                Node::Element {
                    open,
                    name: open_name,
                    children,
                },
                &rest[end + 1..],
            )
        } else if rest.starts_with("<!--") || rest.starts_with("<?") {
            let close = if rest.starts_with("<!--") {
                "-->"
            } else {
                "?>"
            };
            let end = rest.find(close)? + close.len();
            (Node::Other(String::from(&rest[..end])), &rest[end..])
        } else if rest.starts_with('<') {
            let end = rest.find('>')?;
            let tag = &rest[..=end];
            if tag.ends_with("/>") {
                (Node::Empty(String::from(tag)), &rest[end + 1..])
            } else {
                let name = tag[1..tag.len() - 1].split_whitespace().next()?;
                stack.push((String::from(tag), String::from(name), Vec::new()));
                rest = &rest[end + 1..];
                continue;
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            (Node::Other(String::from(&rest[..end])), &rest[end..])
        };
        match stack.last_mut() {
            Some((.., children)) => children.push(node),
            None => top.push(node),
        }
        rest = after;
    }
    stack.is_empty().then_some(top)
}

fn is_element(n: &Node) -> bool {
    matches!(n, Node::Element { .. } | Node::Empty(_))
}

/// One root element, beside nothing but a declaration, comments,
/// processing instructions and whitespace.
pub(super) fn is_document(s: &str) -> bool {
    let Some(top) = nodes(s) else {
        return false;
    };
    let stray = top
        .iter()
        .any(|n| matches!(n, Node::Other(t) if !t.starts_with('<') && !t.trim().is_empty()));
    top.iter().filter(|n| is_element(n)).count() == 1 && !stray
}

/// `s` laid out as libxml lays it out: an element whose children are all
/// elements puts each on a line of its own, two spaces deeper; one holding
/// text stays on its line. Top-level nodes go a line each.
pub(super) fn indented(s: &str) -> String {
    let Some(top) = nodes(s) else {
        return String::from(s);
    };
    let mut out = String::new();
    for n in top
        .iter()
        .filter(|n| !matches!(n, Node::Other(t) if t.trim().is_empty()))
    {
        if !out.is_empty() {
            out.push('\n');
        }
        lay(n, 0, &mut out);
    }
    out
}

fn lay(n: &Node, depth: usize, out: &mut String) {
    match n {
        Node::Empty(t) | Node::Other(t) => out.push_str(t),
        Node::Element {
            open,
            name,
            children,
        } => {
            out.push_str(open);
            let blocks = !children.is_empty()
                && children
                    .iter()
                    .all(|c| is_element(c) || matches!(c, Node::Other(t) if t.trim().is_empty()));
            if blocks {
                for c in children.iter().filter(|c| is_element(c)) {
                    out.push('\n');
                    out.push_str(&"  ".repeat(depth + 1));
                    lay(c, depth + 1, out);
                }
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            } else {
                for c in children {
                    lay(c, depth + 1, out);
                }
            }
            out.push_str(&alloc::format!("</{name}>"));
        }
    }
}
