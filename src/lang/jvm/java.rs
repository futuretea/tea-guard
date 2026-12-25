use super::{
    emit_inline_fqn, extract_fqn_type_prefix, make_jvm_edge, resolve_wildcard_target,
    scan_jvm_package, JvmResolverConfig,
};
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
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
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

struct JavaFileContext {
    package_name: Option<String>,
    imported_simple_names: HashSet<String>,
    declared_types: HashSet<String>,
    shadowed_idents: HashSet<String>,
}

fn collect_java_file_context(root: Node<'_>, src: &str) -> JavaFileContext {
    let mut ctx = JavaFileContext {
        package_name: scan_jvm_package(src),
        imported_simple_names: HashSet::new(),
        declared_types: HashSet::new(),
        shadowed_idents: HashSet::new(),
    };
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        collect_context_node(node, src, &mut ctx);
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    ctx
}

fn collect_context_node(node: Node<'_>, src: &str, ctx: &mut JavaFileContext) {
    match node.kind() {
        "import_declaration" => record_import_simple_name(node, src, ctx),
        "class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "record_declaration"
        | "annotation_type_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                ctx.declared_types.insert(node_text(n, src).trim().to_string());
            }
        }
        "type_parameter" => {
            if let Some(n) = find_child_by_kind(node, "type_identifier") {
                ctx.declared_types.insert(node_text(n, src).trim().to_string());
            }
        }
        "variable_declarator"
        | "formal_parameter"
        | "spread_parameter"
        | "catch_formal_parameter"
        | "enhanced_for_statement"
        | "inferred_parameters" => record_shadowed_ident(node, src, ctx),
        _ => {}
    }
}

fn record_import_simple_name(node: Node<'_>, src: &str, ctx: &mut JavaFileContext) {
    if has_direct_token(node, "static") || find_child_by_kind(node, "asterisk").is_some() {
        return;
    }
    let Some(name_node) =
        find_child_by_kind(node, "scoped_identifier").or_else(|| find_child_by_kind(node, "identifier"))
    else {
        return;
    };
    let name: String = node_text(name_node, src)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if let Some(simple) = name.rsplit('.').next() {
        ctx.imported_simple_names.insert(simple.to_string());
    }
}

fn record_shadowed_ident(node: Node<'_>, src: &str, ctx: &mut JavaFileContext) {
    if node.kind() == "inferred_parameters" {
        for idx in 0..node.named_child_count() {
            if let Some(ch) = node.named_child(idx) {
                if ch.kind() == "identifier" {
                    ctx.shadowed_idents.insert(node_text(ch, src).trim().to_string());
                }
            }
        }
        return;
    }
    if let Some(n) = node.child_by_field_name("name") {
        ctx.shadowed_idents.insert(node_text(n, src).trim().to_string());
        return;
    }
    if node.kind() == "spread_parameter" {
        if let Some(n) = find_child_by_kind(node, "variable_declarator")
            .and_then(|d| d.child_by_field_name("name"))
        {
            ctx.shadowed_idents.insert(node_text(n, src).trim().to_string());
        }
    }
}

fn flatten_field_access_chain(node: Node<'_>, src: &str) -> Option<String> {
    match node.kind() {
        "identifier" | "scoped_identifier" => {
            let text: String = node_text(node, src)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            (!text.is_empty()).then_some(text)
        }
        "field_access" => {
            let obj = node.child_by_field_name("object")?;
            let field = node.child_by_field_name("field")?;
            let prefix = flatten_field_access_chain(obj, src)?;
            let suffix = node_text(field, src).trim();
            (!suffix.is_empty()).then(|| format!("{prefix}.{suffix}"))
        }
        _ => None,
    }
}

fn try_emit_expr_receiver(receiver: Node<'_>, s: &mut ImportScanState<'_>) {
    let line = receiver.start_position().row + 1;
    if receiver.kind() == "identifier" {
        let name = node_text(receiver, s.src).trim();
        if name.starts_with(|c: char| c.is_ascii_uppercase())
            && !s.file_ctx.shadowed_idents.contains(name)
        {
            try_emit_same_package_ref(
                name,
                line,
                s.from,
                s.file_ctx,
                s.jvm,
                &mut s.edges,
                &mut s.seen_same_pkg,
            );
        }
        return;
    }
    let Some(chain) = flatten_field_access_chain(receiver, s.src) else {
        return;
    };
    let root_ident = chain.split('.').next().unwrap_or("");
    if s.file_ctx.shadowed_idents.contains(root_ident) {
        return;
    }
    if root_ident.starts_with(|c: char| c.is_ascii_uppercase()) {
        try_emit_same_package_ref(
            root_ident,
            line,
            s.from,
            s.file_ctx,
            s.jvm,
            &mut s.edges,
            &mut s.seen_same_pkg,
        );
        return;
    }
    if let Some(fqn) = extract_fqn_type_prefix(&chain) {
        emit_inline_fqn(&fqn, line, s.from, s.jvm, s.scanned, &mut s.edges, &mut s.seen_fqn);
    }
}

fn try_emit_same_package_ref(
    simple_name: &str,
    line: usize,
    from: &str,
    file_ctx: &JavaFileContext,
    jvm: &JvmResolverConfig,
    edges: &mut Vec<ImportEdge>,
    seen_same_pkg: &mut HashSet<(usize, String)>,
) {
    let Some(ref pkg) = file_ctx.package_name else {
        return;
    };
    if file_ctx.imported_simple_names.contains(simple_name)
        || file_ctx.declared_types.contains(simple_name)
    {
        return;
    }
    let Some(target) = jvm.resolve_same_package_type(pkg, simple_name, from) else {
        return;
    };
    if !seen_same_pkg.insert((line, target.clone())) {
        return;
    }
    edges.push(make_jvm_edge(
        from,
        ImportTarget::InternalFile(target),
        format!("{pkg}.{simple_name}"),
        line,
        vec![simple_name.to_string()],
    ));
}

struct ImportScanState<'a> {
    src: &'a str,
    from: &'a str,
    own_dir: &'a str,
    file_ctx: &'a JavaFileContext,
    jvm: &'a JvmResolverConfig,
    scanned: &'a HashSet<String>,
    edges: Vec<ImportEdge>,
    unresolved: Vec<UnresolvedImport>,
    seen_fqn: HashSet<(usize, String)>,
    seen_same_pkg: HashSet<(usize, String)>,
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let from = normalize_rel_path(&file.rel_path);
    let own_dir = parent_dir(&from).to_string();
    let file_ctx = collect_java_file_context(root, &file.content);
    let mut state = ImportScanState {
        src: &file.content,
        from: &from,
        own_dir: &own_dir,
        file_ctx: &file_ctx,
        jvm,
        scanned,
        edges: Vec::new(),
        unresolved: Vec::new(),
        seen_fqn: HashSet::new(),
        seen_same_pkg: HashSet::new(),
    };
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if visit_java_import_node(node, &mut state) {
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    (state.edges, state.unresolved)
}

/// Returns `true` when subtree traversal should skip children (already handled).
fn visit_java_import_node(node: Node<'_>, s: &mut ImportScanState<'_>) -> bool {
    match node.kind() {
        "import_declaration" => {
            handle_import_decl(
                node,
                s.src,
                s.from,
                s.own_dir,
                s.jvm,
                s.scanned,
                &mut s.edges,
                &mut s.unresolved,
            );
            return true;
        }
        "marker_annotation" | "annotation" => visit_annotation_node(node, s),
        "scoped_type_identifier"
            if node.parent().is_none_or(|p| p.kind() != "scoped_type_identifier") =>
        {
            let fqn: String = node_text(node, s.src)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let line = node.start_position().row + 1;
            emit_inline_fqn(&fqn, line, s.from, s.jvm, s.scanned, &mut s.edges, &mut s.seen_fqn);
        }
        "type_identifier"
            if node
                .parent()
                .is_none_or(|p| !matches!(p.kind(), "scoped_type_identifier" | "type_parameter")) =>
        {
            let simple = node_text(node, s.src).trim();
            let line = node.start_position().row + 1;
            try_emit_same_package_ref(
                simple,
                line,
                s.from,
                s.file_ctx,
                s.jvm,
                &mut s.edges,
                &mut s.seen_same_pkg,
            );
        }
        "method_invocation" => {
            if let Some(obj) = node.child_by_field_name("object") {
                try_emit_expr_receiver(obj, s);
            }
        }
        "field_access"
            if node
                .parent()
                .is_none_or(|p| !matches!(p.kind(), "field_access" | "method_invocation")) =>
        {
            try_emit_expr_receiver(node, s);
        }
        _ => {}
    }
    false
}

fn visit_annotation_node(node: Node<'_>, s: &mut ImportScanState<'_>) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let line = name_node.start_position().row + 1;
    if name_node.kind() == "scoped_identifier" {
        let fqn: String = node_text(name_node, s.src)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        emit_inline_fqn(&fqn, line, s.from, s.jvm, s.scanned, &mut s.edges, &mut s.seen_fqn);
    } else if name_node.kind() == "identifier" {
        let simple = node_text(name_node, s.src).trim();
        try_emit_same_package_ref(
            simple,
            line,
            s.from,
            s.file_ctx,
            s.jvm,
            &mut s.edges,
            &mut s.seen_same_pkg,
        );
    }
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
        let target = resolve_wildcard_target(jvm, from, own_dir, &name, is_static, scanned);
        if !matches!(target, Some(ImportTarget::External(_))) {
            unresolved.push(UnresolvedImport {
                file: from.to_string(),
                line,
                specifier: raw_spec.clone(),
                reason: "java wildcard import".to_string(),
            });
        }
        if let Some(target) = target {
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
