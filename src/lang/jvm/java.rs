use super::{emit_inline_fqn, make_jvm_edge, resolve_wildcard_target, JvmResolverConfig};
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
        if matches!(
            node.kind(),
            "method_declaration" | "constructor_declaration" | "compact_constructor_declaration"
        ) && node.child_by_field_name("body").is_some()
        {
            let name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, src).to_string())
                .unwrap_or_else(|| "<anonymous>".to_string());
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            out.push(FunctionMetric {
                name,
                start_line,
                end_line,
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_java_branch),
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

fn is_java_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "for_statement"
        | "enhanced_for_statement"
        | "while_statement"
        | "do_statement"
        | "catch_clause"
        | "ternary_expression" => true,
        "switch_label" => !node_text(node, src).trim_start().starts_with("default"),
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||"))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn has_main_method(root: Node<'_>, src: &str) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "method_declaration"
            && node
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, src).trim() == "main")
            && find_child_by_kind(node, "modifiers")
                .is_some_and(|m| node_text(m, src).contains("static"))
        {
            return true;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    false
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
        match node.kind() {
            "import_declaration" => {
                handle_import_decl(node, src, &from, &own_dir, jvm, scanned, &mut edges, &mut unresolved);
                continue;
            }
            "marker_annotation" | "annotation" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    if name_node.kind() == "scoped_identifier" {
                        let fqn: String = node_text(name_node, src)
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .collect();
                        let line = name_node.start_position().row + 1;
                        emit_inline_fqn(&fqn, line, &from, jvm, scanned, &mut edges, &mut seen_fqn);
                    }
                }
            }
            "scoped_type_identifier"
                if node.parent().is_none_or(|p| p.kind() != "scoped_type_identifier") =>
            {
                let fqn: String = node_text(node, src)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                let line = node.start_position().row + 1;
                emit_inline_fqn(&fqn, line, &from, jvm, scanned, &mut edges, &mut seen_fqn);
            }
            _ => {}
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
fn handle_import_decl(
    node: Node<'_>,
    src: &str,
    from: &str,
    own_dir: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let Some(name_node) = find_child_by_kind(node, "scoped_identifier")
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
    let is_static = has_direct_token(node, "static");
    let is_wildcard = find_child_by_kind(node, "asterisk").is_some();

    if is_wildcard {
        let raw_spec = format!("{name}.*");
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: raw_spec.clone(),
            reason: "java wildcard import".to_string(),
        });
        if let Some(target) = resolve_wildcard_target(jvm, from, own_dir, &name, is_static, scanned) {
            edges.push(make_jvm_edge(from, target, raw_spec, line, Vec::new()));
        }
        return;
    }

    if is_static {
        let Some((owner, member)) = name.rsplit_once('.') else {
            return;
        };
        let symbols = vec![member.to_string()];
        let target = match jvm.probe_symbol(from, owner, scanned) {
            Some(found) if found == from => return,
            Some(found) => ImportTarget::InternalFile(found),
            None => ImportTarget::External(owner.to_string()),
        };
        edges.push(make_jvm_edge(from, target, name, line, symbols));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::fs::scan_repo;
    use crate::lang::{parse_all, ResolverContext};

    #[test]
    fn java_resolves_static_inner_class_and_explicit_source_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("custom/com/acme/util")).unwrap();
        std::fs::create_dir_all(root.join("custom/com/acme/app")).unwrap();
        std::fs::write(
            root.join("custom/com/acme/util/MathUtil.java"),
            "package com.acme.util;\npublic class MathUtil { public static class Pair {} public static int add(int a, int b) { return a + b; } }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("custom/com/acme/app/Main.java"),
            concat!(
                "package com.acme.app;\n",
                "import static com.acme.util.MathUtil.add;\n",
                "import com.acme.util.MathUtil.Pair;\n",
                "import static com.acme.util.MathUtil.*;\n",
                "public class Main { public static void main(String[] args) { add(1, 2); } }\n",
            ),
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let mut cfg = LanguagesConfig::default();
        cfg.java.source_roots = vec!["custom".to_string()];
        let ctx = ResolverContext::build(root, &files, &cfg).unwrap();
        let parsed = parse_all(&files, &ctx);
        let main = parsed.iter().find(|p| p.rel_path.ends_with("Main.java")).unwrap();

        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("custom/com/acme/util/MathUtil.java".into())
                && e.symbols.contains(&"add".to_string())
        }));
        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("custom/com/acme/util/MathUtil.java".into())
                && e.symbols.contains(&"Pair".to_string())
        }));
        assert_eq!(main.unresolved_imports.len(), 1);
    }
}
