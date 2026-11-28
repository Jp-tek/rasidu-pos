//! Accessibility check for the Slint files (WCAG 4.1.2: name, role, value).
//!
//! The test reads each `ui/**/*.slint` file. It finds each interactive element:
//! a `FocusScope`, a `TextInput`, or a `TouchArea` that handles a pointer event.
//! The element, or one of its parents in the same file, must set `accessible-role`.
//! Unless the role is `none`, the element chain must also set `accessible-label`.
//! Some roles need more properties (for example `accessible-checked` for a switch).
//!
//! A control that screen readers must ignore (for example a click-away scrim)
//! sets `accessible-role: none`. That opt-out is visible in the code review.
//!
//! Run it alone with `scripts/check-a11y.sh`.

use std::fs;
use std::path::{Path, PathBuf};

/// One element or component block of a Slint file.
struct Node {
    kind: String,
    line: usize,
    parent: Option<usize>,
    /// Text of the property statements and handler heads that belong to this block.
    own: String,
}

fn strip(src: &str) -> String {
    // Remove comments and string contents. Keep the newlines for the line numbers.
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                if b[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
        } else if b[i] == '"' {
            out.push('"');
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            out.push('"');
            i += 1;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// The element type in a block head, or `None` when the head is not an element.
fn element_kind(head: &str) -> Option<String> {
    let mut h = head.trim();
    if h.contains("=>") || h.is_empty() {
        return None;
    }
    if let Some(rest) = h.strip_prefix("export ") {
        h = rest.trim();
    }
    if let Some(rest) = h.strip_prefix("component ") {
        // `component Name inherits Base`
        let base = rest.split_whitespace().last()?;
        return Some(format!("component:{base}"));
    }
    if h.starts_with("global ") || h.starts_with("struct ") || h.starts_with("enum ") {
        return None;
    }
    // Remove `if cond:` and `for x in y:` prefixes.
    if h.starts_with("if ") || h.starts_with("for ") {
        let idx = h.rfind(':')?;
        h = h[idx + 1..].trim();
    }
    // Remove the `name :=` prefix.
    if let Some(idx) = h.find(":=") {
        h = h[idx + 2..].trim();
    }
    let ok = !h.is_empty()
        && h.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && h.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    ok.then(|| h.to_string())
}

fn parse(src: &str) -> Vec<Node> {
    let text = strip(src);
    let mut nodes: Vec<Node> = Vec::new();
    // Stack of (node index or None for a code block).
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut head = String::new();
    let mut head_line = 1;
    let mut line = 1;
    for c in text.chars() {
        match c {
            '{' => {
                let parent_is_element = stack.last().is_none_or(|s| s.is_some());
                let kind = if parent_is_element {
                    element_kind(&head)
                } else {
                    None
                };
                match kind {
                    Some(kind) => {
                        let parent = stack.iter().rev().find_map(|s| *s);
                        nodes.push(Node {
                            kind,
                            line: head_line,
                            parent,
                            own: String::new(),
                        });
                        stack.push(Some(nodes.len() - 1));
                    }
                    None => {
                        if let Some(Some(idx)) = stack.last() {
                            nodes[*idx].own.push_str(&head);
                            nodes[*idx].own.push('\n');
                        }
                        stack.push(None);
                    }
                }
                head.clear();
            }
            '}' => {
                stack.pop();
                head.clear();
            }
            ';' => {
                if let Some(Some(idx)) = stack.last() {
                    nodes[*idx].own.push_str(&head);
                    nodes[*idx].own.push(';');
                    nodes[*idx].own.push('\n');
                }
                head.clear();
            }
            _ => {
                if head.trim().is_empty() {
                    head_line = line;
                }
                head.push(c);
            }
        }
        if c == '\n' {
            line += 1;
        }
    }
    nodes
}

fn has_prop(own: &str, name: &str) -> bool {
    own.lines().any(|l| {
        let l = l.trim();
        l.strip_prefix(name).is_some_and(|rest| {
            rest.trim_start().starts_with(':') || rest.trim_start().starts_with("=>")
        })
    })
}

fn prop_value(own: &str, name: &str) -> Option<String> {
    own.lines().find_map(|l| {
        let rest = l
            .trim()
            .strip_prefix(name)?
            .trim_start()
            .strip_prefix(':')?;
        Some(rest.trim().trim_end_matches(';').trim().to_string())
    })
}

/// The own text of the first node, from the element up to the root, that sets `name`.
fn inherited<'a>(nodes: &'a [Node], mut idx: usize, name: &str) -> Option<&'a Node> {
    loop {
        if has_prop(&nodes[idx].own, name) {
            return Some(&nodes[idx]);
        }
        idx = nodes[idx].parent?;
    }
}

/// The handlers that make a `TouchArea` an interactive control.
const POINTER_HANDLERS: [&str; 5] = [
    "clicked",
    "double-clicked",
    "pointer-event",
    "scroll-event",
    "moved",
];

fn check_source(file: &str, src: &str) -> Vec<String> {
    let nodes = parse(src);
    let mut findings = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let interactive = match n.kind.as_str() {
            "FocusScope" | "TextInput" => true,
            "TouchArea" => POINTER_HANDLERS.iter().any(|h| has_prop(&n.own, h)),
            _ => false,
        };
        if !interactive {
            continue;
        }
        let at = format!("{file}:{} {}", n.line, n.kind);
        let Some(role_node) = inherited(&nodes, i, "accessible-role") else {
            findings.push(format!("{at}: no accessible-role"));
            continue;
        };
        let role = prop_value(&role_node.own, "accessible-role").unwrap_or_default();
        let role = role.trim_start_matches("AccessibleRole.").to_string();
        if role == "none" {
            continue;
        }
        let owner = role_node;
        let owner_idx = nodes
            .iter()
            .position(|x| std::ptr::eq(x, owner))
            .unwrap_or(i);
        let need = |prop: &str| -> bool { inherited(&nodes, owner_idx, prop).is_some() };
        if !need("accessible-label") && !need("accessible-description") {
            findings.push(format!("{at}: role `{role}` has no accessible-label"));
        }
        let state: &[&str] = match role.as_str() {
            "checkbox" | "switch" | "radio-button" => &["accessible-checked"],
            "tab" | "list-item" | "tree-item" => &["accessible-item-selected"],
            "text-input" | "slider" | "spinbox" | "progress-indicator" | "combobox" => {
                &["accessible-value"]
            }
            _ => &[],
        };
        for prop in state {
            if !need(prop) {
                findings.push(format!("{at}: role `{role}` has no {prop}"));
            }
        }
        let acts = matches!(
            role.as_str(),
            "button" | "checkbox" | "switch" | "radio-button" | "tab" | "list-item" | "combobox"
        );
        if acts && n.kind == "TouchArea" && !need("accessible-action-default") {
            findings.push(format!(
                "{at}: role `{role}` has no accessible-action-default"
            ));
        }
    }
    findings
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "slint") {
            out.push(p);
        }
    }
}

#[test]
fn slint_controls_have_accessible_name_and_role() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    assert!(!files.is_empty(), "no .slint files found");
    let mut findings = Vec::new();
    let mut controls = 0;
    for f in &files {
        if f.file_name().is_some_and(|n| n == "icons.slint") {
            continue;
        }
        let Ok(src) = fs::read_to_string(f) else {
            continue;
        };
        let name = f.strip_prefix(&root).unwrap_or(f).display().to_string();
        controls += parse(&src)
            .iter()
            .filter(|n| matches!(n.kind.as_str(), "FocusScope" | "TextInput" | "TouchArea"))
            .count();
        findings.extend(check_source(&name, &src));
    }
    println!(
        "a11y: {} files, {} candidate elements, {} findings",
        files.len(),
        controls,
        findings.len()
    );
    assert!(
        findings.is_empty(),
        "accessibility findings:\n{}",
        findings.join("\n")
    );
}

#[test]
fn checker_finds_a_bare_control() {
    let bad = "export component X inherits Rectangle { fs := FocusScope { ta := TouchArea { clicked => { } } } }";
    assert_eq!(check_source("bad.slint", bad).len(), 2);
    let good = "export component X inherits Rectangle { accessible-role: button; accessible-label: \"Go\"; accessible-action-default => { } fs := FocusScope { ta := TouchArea { clicked => { } } } }";
    assert!(check_source("good.slint", good).is_empty());
    let blocker = "export component X inherits Rectangle { TouchArea { } }";
    assert!(check_source("blocker.slint", blocker).is_empty());
    let optout = "export component X inherits Rectangle { TouchArea { accessible-role: none; clicked => { } } }";
    assert!(check_source("optout.slint", optout).is_empty());
}
