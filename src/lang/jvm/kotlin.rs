use super::{make_jvm_edge, JvmResolverConfig};
use crate::lang::syntax::{
    count_cyclomatic, extract_comments, find_child_by_kind, has_direct_token, node_text,
    parent_dir, parse_tree, ParsedFile,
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
        let name = match node.kind() {
            "function_declaration" if find_child_by_kind(node, "function_body").is_some() => Some(
                node.child_by_field_name("name")
                    .map(|n| node_text(n, src).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "<anonymous>".to_string()),
            ),
            "secondary_constructor" if find_child_by_kind(node, "block").is_some() => {
                Some("constructor".to_string())
            }
            _ => None,
        };
        if let Some(name) = name {
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            out.push(FunctionMetric {
                name,
                start_line,
                end_line,
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_kotlin_branch),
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

fn is_kotlin_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_expression"
        | "for_statement"
        | "while_statement"
        | "do_while_statement"
        | "catch_block" => true,
        "when_entry" => node.child_by_field_name("condition").is_some(),
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||" | "?:"))
            .unwrap_or(false),
        _ => false,
    }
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
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.is_named() && node.kind() == "import" {
            handle_kotlin_import(node, src, &from, &own_dir, jvm, scanned, &mut edges, &mut unresolved);
            continue;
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
fn handle_kotlin_import(
    node: Node<'_>,
    src: &str,
    from: &str,
    own_dir: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let Some(name_node) = find_child_by_kind(node, "qualified_identifier")
        .or_else(|| find_child_by_kind(node, "identifier"))
    else {
        return;
    };
    let name: String = node_text(name_node, src)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if name.is_empty() {
        return;
    }
    let line = node.start_position().row + 1;
    let is_wildcard = has_direct_token(node, "*")
        || node_text(node, src).trim_end_matches([';', ' ', '\t', '\r']).ends_with(".*");

    if is_wildcard {
        let raw_spec = format!("{name}.*");
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: raw_spec.clone(),
            reason: "kotlin wildcard import".to_string(),
        });
        let internal = jvm
            .probe_package_dir(from, &name)
            .filter(|dir| dir != own_dir)
            .map(ImportTarget::InternalPackage)
            .or_else(|| {
                jvm.probe_symbol(from, &name, scanned)
                    .filter(|p| p != from)
                    .map(ImportTarget::InternalFile)
            });
        if let Some(target) = internal {
            edges.push(make_jvm_edge(from, target, raw_spec, line, Vec::new()));
        }
        return;
    }

    let symbols = name
        .rsplit('.')
        .next()
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let target = match jvm.probe_symbol(from, &name, scanned) {
        Some(found) if found == from => return,
        Some(found) => ImportTarget::InternalFile(found),
        None => ImportTarget::External(name.clone()),
    };
    edges.push(make_jvm_edge(from, target, name, line, symbols));
}
