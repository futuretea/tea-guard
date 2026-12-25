use super::{emit_inline_fqn, make_jvm_edge, resolve_wildcard_target, JvmResolverConfig};
use crate::lang::syntax::{
    count_cyclomatic, extract_comments, find_child_by_kind, node_text, parent_dir, parse_tree,
    ParsedFile,
};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

pub(crate) fn parse_file(
    file: &FileSnapshot,
    lang: Language,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
) -> ParsedFile {
    let tree = parse_tree(lang, &file.content);
    let root = tree.root_node();
    let (imports, unresolved_imports) = extract_imports(root, file, jvm, scanned);
    let functions = extract_functions(root, &file.content);
    let comments = extract_comments(root, &file.content);
    ParsedFile {
        rel_path: file.rel_path.clone(),
        language: lang,
        tree,
        imports,
        unresolved_imports,
        functions,
        comments,
    }
}

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_definition" {
            let name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, src).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "<anonymous>".to_string());
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            out.push(FunctionMetric {
                name,
                start_line,
                end_line,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_scala_branch),
            });
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    out
}

fn is_scala_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_expression"
        | "for_expression"
        | "while_expression"
        | "do_while_expression" => true,
        "case_clause" => {
            find_child_by_kind(node, "guard").is_some()
                || node
                    .child_by_field_name("pattern")
                    .is_none_or(|p| node_text(p, src).trim() != "_")
        }
        "infix_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src).trim(), "&&" | "||"))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn extends_app(src: &str) -> bool {
    src.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        code.contains("extends App")
            && code
                .split("extends App")
                .nth(1)
                .is_none_or(|r| r.is_empty() || !r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    })
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let own_dir = parent_dir(&from).to_string();
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut seen_fqn = HashSet::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "import_declaration" {
            handle_scala_import(node, src, &from, &own_dir, jvm, scanned, &mut edges, &mut unresolved);
            continue;
        }
        if node.kind() == "stable_type_identifier"
            && node.parent().is_none_or(|p| p.kind() != "stable_type_identifier")
        {
            let fqn: String = node_text(node, src)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let line = node.start_position().row + 1;
            emit_inline_fqn(&fqn, line, &from, jvm, scanned, &mut edges, &mut seen_fqn);
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    (edges, unresolved)
}

#[allow(clippy::too_many_arguments)]
fn handle_scala_import(
    node: Node<'_>,
    src: &str,
    from: &str,
    own_dir: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let line = node.start_position().row + 1;
    let mut segs: Vec<String> = Vec::new();
    let mut trailing: Option<Node<'_>> = None;

    for i in 0..node.child_count() {
        let Some(child) = node.child(i) else { continue };
        if child.kind() == "," {
            emit_scala_clause(&segs, trailing, line, src, from, own_dir, jvm, scanned, edges, unresolved);
            segs.clear();
            trailing = None;
            continue;
        }
        if node.field_name_for_child(i as u32) == Some("path") {
            let text = node_text(child, src).trim();
            if !text.is_empty() && text != "." {
                segs.push(text.to_string());
            }
        } else if child.is_named()
            && !matches!(child.kind(), "comment" | "block_comment")
        {
            trailing = Some(child);
        }
    }
    emit_scala_clause(&segs, trailing, line, src, from, own_dir, jvm, scanned, edges, unresolved);
}

#[allow(clippy::too_many_arguments)]
fn emit_scala_clause(
    segs: &[String],
    trailing: Option<Node<'_>>,
    line: usize,
    src: &str,
    from: &str,
    own_dir: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let prefix = segs.join(".");
    match trailing {
        Some(t) if t.kind() == "namespace_wildcard" => {
            emit_scala_wildcard(&prefix, line, from, own_dir, jvm, scanned, edges, unresolved);
        }
        Some(t) if t.kind() == "namespace_selectors" => {
            for i in 0..t.named_child_count() {
                let Some(sel) = t.named_child(i) else { continue };
                match sel.kind() {
                    "namespace_wildcard" => {
                        emit_scala_wildcard(&prefix, line, from, own_dir, jvm, scanned, edges, unresolved);
                    }
                    "arrow_renamed_identifier" | "as_renamed_identifier" => {
                        if let Some(orig) = renamed_orig_name(sel, src) {
                            let fqn = join_dot(&prefix, &orig);
                            emit_scala_fqn(&fqn, line, from, jvm, scanned, edges);
                        }
                    }
                    _ => {
                        let name = node_text(sel, src).trim();
                        if !name.is_empty() && name != "_" && name != "*" {
                            let fqn = join_dot(&prefix, name);
                            emit_scala_fqn(&fqn, line, from, jvm, scanned, edges);
                        }
                    }
                }
            }
        }
        Some(t) if matches!(t.kind(), "arrow_renamed_identifier" | "as_renamed_identifier") => {
            if let Some(orig) = renamed_orig_name(t, src) {
                let fqn = join_dot(&prefix, &orig);
                emit_scala_fqn(&fqn, line, from, jvm, scanned, edges);
            }
        }
        _ => {
            if !prefix.is_empty() {
                emit_scala_fqn(&prefix, line, from, jvm, scanned, edges);
            }
        }
    }
}

fn renamed_orig_name(node: Node<'_>, src: &str) -> Option<String> {
    if node
        .child_by_field_name("alias")
        .is_some_and(|a| node_text(a, src).trim() == "_")
    {
        return None;
    }
    node.child_by_field_name("name")
        .map(|n| node_text(n, src).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn join_dot(prefix: &str, sym: &str) -> String {
    if prefix.is_empty() {
        sym.to_string()
    } else {
        format!("{prefix}.{sym}")
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_scala_wildcard(
    prefix: &str,
    line: usize,
    from: &str,
    own_dir: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    if prefix.is_empty() {
        return;
    }
    let raw_spec = format!("{prefix}.*");
    let target = resolve_wildcard_target(jvm, from, own_dir, prefix, false, scanned);
    if !matches!(target, Some(ImportTarget::External(_))) {
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: raw_spec.clone(),
            reason: "scala wildcard import".to_string(),
        });
    }
    if let Some(target) = target {
        edges.push(make_jvm_edge(from, target, raw_spec, line, Vec::new()));
    }
}

fn emit_scala_fqn(
    fqn: &str,
    line: usize,
    from: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
) {
    let symbols = fqn
        .rsplit('.')
        .next()
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let target = match jvm.probe_symbol(from, fqn, scanned) {
        Some(found) if found == from => return,
        Some(found) => ImportTarget::InternalFile(found),
        None => ImportTarget::External(fqn.to_string()),
    };
    edges.push(make_jvm_edge(from, target, fqn.to_string(), line, symbols));
}
