use super::{node_text, ParsedFile};
use crate::model::{normalize_rel_path, CloneFragment, FunctionMetric};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use tree_sitter::Node;

const MAX_FRAGMENTS_PER_FILE: usize = 1024;

const SKIPPED_ROOT_KINDS: &[&str] = &[
    "program",
    "source_file",
    "module",
    "translation_unit",
    "compilation_unit",
    "chunk",
    "package_clause",
    "import_statement",
    "import_declaration",
    "use_declaration",
    "using_directive",
    "preproc_include",
    "export_statement",
    "declaration_list",
];

fn is_comment_kind(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "multiline_comment" | "doc_comment"
    )
}

fn is_identifier_kind(kind: &str) -> bool {
    kind.ends_with("_identifier")
        || kind.ends_with("_identifier_pattern")
        || matches!(
            kind,
            "identifier" | "variable_name" | "constant" | "word" | "label" | "name"
        )
}

fn is_literal_string_kind(kind: &str) -> bool {
    kind.contains("string")
        || kind.contains("char_literal")
        || kind.contains("rune_literal")
        || kind.contains("template")
}

fn is_literal_number_kind(kind: &str) -> bool {
    kind.contains("number")
        || kind.contains("integer")
        || kind.contains("int_literal")
        || kind.contains("float")
        || kind.contains("decimal")
        || kind.contains("imaginary")
}

fn is_operator_token(kind: &str) -> bool {
    !kind.is_empty()
        && kind.len() <= 16
        && !kind.chars().all(char::is_whitespace)
        && !matches!(
            kind,
            "," | ";" | "(" | ")" | "{" | "}" | "[" | "]" | "." | ":" | "\"" | "'" | "`"
        )
}

fn hash_leaf(lang: &str, node: Node<'_>, src: &str) -> [u8; 8] {
    let mut hasher = Sha256::new();
    hasher.update(b"tg-clone-leaf-v1\0");
    hasher.update(lang.as_bytes());
    hasher.update(b"\0");
    let kind = node.kind();
    if is_identifier_kind(kind) {
        hasher.update(b"ID");
    } else if is_literal_string_kind(kind) {
        hasher.update(b"STR");
    } else if is_literal_number_kind(kind) {
        hasher.update(b"NUM");
    } else {
        hasher.update(b"KW:");
        hasher.update(kind.as_bytes());
        let text = node_text(node, src);
        if text.len() <= 16 {
            hasher.update(b":");
            hasher.update(text.as_bytes());
        }
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

fn hash_internal(
    lang: &str,
    node: Node<'_>,
    child_hashes: &[[u8; 8]],
) -> [u8; 8] {
    let mut hasher = Sha256::new();
    hasher.update(b"tg-clone-node-v1\0");
    hasher.update(lang.as_bytes());
    hasher.update(b"\0");
    hasher.update(node.kind().as_bytes());
    hasher.update(b"\0ops:");
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            if !child.is_named() && is_operator_token(child.kind()) {
                hasher.update(child.kind().as_bytes());
                hasher.update(b",");
            }
        }
    }
    hasher.update(b"\0n:");
    hasher.update(child_hashes.len().to_le_bytes());
    for h in child_hashes {
        hasher.update(h);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

fn hex8(bytes: [u8; 8]) -> String {
    let mut s = String::with_capacity(16);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn find_enclosing_root(
    functions: &[FunctionMetric],
    top_spans: &[(usize, usize)],
    start_byte: usize,
    end_byte: usize,
    fallback_kind: &str,
) -> (usize, String) {
    let mut best: Option<(usize, usize, &str)> = None;
    for (idx, f) in functions.iter().enumerate() {
        if f.start_byte <= start_byte && end_byte <= f.end_byte && f.end_byte > f.start_byte {
            let span = f.end_byte - f.start_byte;
            if best.is_none_or(|(_, best_span, _)| span < best_span) {
                best = Some((idx + 1, span, f.name.as_str()));
            }
        }
    }
    if let Some((root_id, _, name)) = best {
        return (root_id, name.to_string());
    }
    for (idx, &(ts, te)) in top_spans.iter().enumerate() {
        if ts <= start_byte && end_byte <= te {
            return (1_000_000 + idx, fallback_kind.to_string());
        }
    }
    (0, fallback_kind.to_string())
}

fn push_unvisited_children<'a>(node: Node<'a>, stack: &mut Vec<(Node<'a>, bool)>) {
    stack.push((node, true));
    for i in (0..node.named_child_count()).rev() {
        if let Some(child) = node.named_child(i) {
            if !is_comment_kind(child.kind()) {
                stack.push((child, false));
            }
        }
    }
}

fn summarize_node(
    lang: &str,
    node: Node<'_>,
    src: &str,
    summary: &HashMap<usize, ([u8; 8], usize)>,
) -> ([u8; 8], usize) {
    let mut child_hashes = Vec::new();
    let mut node_count = 1usize;
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i) {
            if let Some(&(ch, cnt)) = summary.get(&child.id()) {
                child_hashes.push(ch);
                node_count += cnt;
            }
        }
    }
    let digest = if child_hashes.is_empty() {
        hash_leaf(lang, node, src)
    } else {
        hash_internal(lang, node, &child_hashes)
    };
    (digest, node_count)
}

#[allow(clippy::too_many_arguments)]
fn build_fragment_if_eligible(
    node: Node<'_>,
    digest: [u8; 8],
    node_count: usize,
    min_nodes: usize,
    min_lines: usize,
    pf: &ParsedFile,
    top_spans: &[(usize, usize)],
    rel: &str,
    lang: &str,
) -> Option<CloneFragment> {
    if node_count < min_nodes || SKIPPED_ROOT_KINDS.contains(&node.kind()) {
        return None;
    }
    let start_line = node.start_position().row + 1;
    let end_line = (node.end_position().row + 1).max(start_line);
    let line_count = end_line - start_line + 1;
    if line_count < min_lines {
        return None;
    }
    let (root_id, label) = find_enclosing_root(
        &pf.functions,
        top_spans,
        node.start_byte(),
        node.end_byte(),
        node.kind(),
    );
    Some(CloneFragment {
        file: rel.to_string(),
        language: lang.to_string(),
        root_id,
        start_line,
        end_line,
        start_byte: node.start_byte(),
        end_byte: node.end_byte(),
        node_count,
        line_count,
        hash: hex8(digest),
        label,
    })
}

/// Extract normalized bottom-up AST structural clone fragments from a parsed file
/// using an iterative post-order walk (safe against deep nesting).
pub fn extract_clone_fragments(
    pf: &ParsedFile,
    src: &str,
    min_nodes: usize,
    min_lines: usize,
) -> Vec<CloneFragment> {
    let root = pf.tree.root_node();
    if root.has_error() && root.named_child_count() == 0 {
        return Vec::new();
    }
    let lang = pf.language.canonical_family();
    let rel = normalize_rel_path(&pf.rel_path);
    let top_spans: Vec<(usize, usize)> = (0..root.named_child_count())
        .filter_map(|i| root.named_child(i))
        .map(|n| (n.start_byte(), n.end_byte()))
        .collect();

    let mut summary: HashMap<usize, ([u8; 8], usize)> = HashMap::new();
    let mut stack: Vec<(Node<'_>, bool)> = vec![(root, false)];
    let mut fragments: Vec<CloneFragment> = Vec::new();

    while let Some((node, visited)) = stack.pop() {
        if !visited {
            if node.is_named() && !is_comment_kind(node.kind()) {
                push_unvisited_children(node, &mut stack);
            }
            continue;
        }
        let (digest, node_count) = summarize_node(lang, node, src, &summary);
        summary.insert(node.id(), (digest, node_count));
        if let Some(frag) = build_fragment_if_eligible(
            node, digest, node_count, min_nodes, min_lines, pf, &top_spans, &rel, lang,
        ) {
            fragments.push(frag);
        }
    }

    cap_fragments_fairly(fragments)
}

/// Round-robin cap across enclosing `root_id`s so a single giant function or container
/// cannot evict duplicated helper functions later in the same file.
fn cap_fragments_fairly(fragments: Vec<CloneFragment>) -> Vec<CloneFragment> {
    if fragments.len() <= MAX_FRAGMENTS_PER_FILE {
        return fragments;
    }
    let mut by_root: BTreeMap<usize, Vec<CloneFragment>> = BTreeMap::new();
    for frag in fragments {
        by_root.entry(frag.root_id).or_default().push(frag);
    }
    for list in by_root.values_mut() {
        list.sort_by(|a, b| {
            b.node_count
                .cmp(&a.node_count)
                .then_with(|| a.start_byte.cmp(&b.start_byte))
        });
        list.reverse();
    }
    let mut out = Vec::with_capacity(MAX_FRAGMENTS_PER_FILE);
    while out.len() < MAX_FRAGMENTS_PER_FILE {
        let mut progressed = false;
        for list in by_root.values_mut() {
            if let Some(frag) = list.pop() {
                out.push(frag);
                progressed = true;
                if out.len() >= MAX_FRAGMENTS_PER_FILE {
                    break;
                }
            }
        }
        if !progressed {
            break;
        }
    }
    out
}
