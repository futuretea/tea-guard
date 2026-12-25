use crate::lang::metrics::{
    count_cyclomatic, extract_comments, find_child_by_kind, has_direct_token, join_rel_path,
    node_text, parent_dir, parse_tree, unquote_string, TsResolverConfig,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language, UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

const TS_EXTENSIONS: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs",
];

pub struct TypeScriptAdapter;

impl LanguageAdapter for TypeScriptAdapter {
    fn tree_sitter_language(&self, lang: Language) -> tree_sitter::Language {
        crate::lang::tree_sitter_language(lang)
    }

    fn parse_file(
        &self,
        file: &FileSnapshot,
        lang: Language,
        ctx: &ResolverContext,
    ) -> ParsedFile {
        let tree = parse_tree(lang, &file.content);
        let root = tree.root_node();
        let (imports, unresolved_imports) = extract_imports(root, file, ctx);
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
}

pub(crate) fn resolve_ts_specifier(
    ts: &TsResolverConfig,
    from_file: &str,
    raw: &str,
    scanned: &HashSet<String>,
) -> Result<ImportTarget, String> {
    if raw.starts_with("./") || raw.starts_with("../") || raw == "." || raw == ".." {
        return join_rel_path(parent_dir(from_file), raw)
            .and_then(|j| probe_ts_file(&j, scanned))
            .map(ImportTarget::InternalFile)
            .ok_or_else(|| "unresolved relative import".to_string());
    }

    if let Some(scope) = ts.for_file(from_file) {
        if let Some(alias) = scope.match_alias(raw) {
            let capture = if alias.has_wildcard {
                &raw[alias.prefix.len()..raw.len() - alias.suffix.len()]
            } else {
                ""
            };
            for tmpl in &alias.targets {
                let expanded = if alias.has_wildcard {
                    tmpl.replacen('*', capture, 1)
                } else {
                    tmpl.clone()
                };
                if let Some(found) =
                    join_rel_path("", &expanded).and_then(|c| probe_ts_file(&c, scanned))
                {
                    return Ok(ImportTarget::InternalFile(found));
                }
            }
            return Err("unresolved tsconfig path alias".to_string());
        }

        if let Some(found) = ts.workspace.resolve(raw, scanned, probe_ts_file) {
            return Ok(ImportTarget::InternalFile(found));
        }

        if let Some(found) = scope
            .base_url
            .as_deref()
            .and_then(|base| join_rel_path(base, raw))
            .and_then(|c| probe_ts_file(&c, scanned))
        {
            return Ok(ImportTarget::InternalFile(found));
        }
    } else if let Some(found) = ts.workspace.resolve(raw, scanned, probe_ts_file) {
        return Ok(ImportTarget::InternalFile(found));
    }

    Ok(ImportTarget::External(raw.to_string()))
}

fn probe_ts_file(cand: &str, scanned: &HashSet<String>) -> Option<String> {
    if scanned.contains(cand) {
        return Some(cand.to_string());
    }
    for ext in TS_EXTENSIONS {
        let with_ext = format!("{cand}{ext}");
        if scanned.contains(&with_ext) {
            return Some(with_ext);
        }
    }
    let idx_base = if cand.is_empty() {
        "index".to_string()
    } else {
        format!("{cand}/index")
    };
    for ext in TS_EXTENSIONS {
        let idx = format!("{idx_base}{ext}");
        if scanned.contains(&idx) {
            return Some(idx);
        }
    }
    // ESM extension remapping (.js -> .ts/.tsx/.mts, .jsx -> .tsx/.ts, etc.)
    let remap: Option<(&str, &[&str])> = cand
        .strip_suffix(".js")
        .map(|s| (s, &[".ts", ".tsx", ".mts"][..]))
        .or_else(|| cand.strip_suffix(".jsx").map(|s| (s, &[".tsx", ".ts"][..])))
        .or_else(|| cand.strip_suffix(".mjs").map(|s| (s, &[".mts", ".ts"][..])))
        .or_else(|| cand.strip_suffix(".cjs").map(|s| (s, &[".cts", ".ts"][..])));
    if let Some((stem, exts)) = remap {
        for ext in exts {
            let remapped = format!("{stem}{ext}");
            if scanned.contains(&remapped) {
                return Some(remapped);
            }
        }
    }
    None
}

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let name = match node.kind() {
            "function_declaration" | "generator_function_declaration" | "method_definition" => {
                Some(
                    node.child_by_field_name("name")
                        .map(|n| node_text(n, src).to_string())
                        .unwrap_or_else(|| "<anonymous>".to_string()),
                )
            }
            "arrow_function" | "function_expression" | "generator_function" => {
                assigned_function_name(node, src)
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
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_ts_branch),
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

fn assigned_function_name(node: Node<'_>, src: &str) -> Option<String> {
    let parent = node.parent()?;
    let (val_field, name_field) = match parent.kind() {
        "variable_declarator" | "public_field_definition" | "field_definition" => ("value", "name"),
        "pair" => ("value", "key"),
        "assignment_expression" => ("right", "left"),
        _ => return None,
    };
    if parent.child_by_field_name(val_field)?.id() != node.id() {
        return None;
    }
    Some(node_text(parent.child_by_field_name(name_field)?, src).to_string())
}

fn is_ts_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "for_statement"
        | "for_in_statement"
        | "while_statement"
        | "do_statement"
        | "switch_case"
        | "catch_clause"
        | "ternary_expression" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||" | "??"))
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    ctx: &ResolverContext,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_statement" => handle_import_stmt(node, file, ctx, &mut edges, &mut unresolved),
            "export_statement" => {
                if let Some(source) = node.child_by_field_name("source") {
                    let raw = unquote_string(node_text(source, src));
                    let line = node.start_position().row + 1;
                    let (symbols, all_type) =
                        extract_named_clause(node, "export_clause", "export_specifier", src);
                    let is_type_only = has_direct_token(node, "type") || all_type;
                    record_ts_edge(
                        file, ctx, raw, line, symbols, is_type_only, &mut edges, &mut unresolved,
                    );
                }
            }
            "call_expression" => handle_call_import(node, file, ctx, &mut edges, &mut unresolved),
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

fn handle_import_stmt(
    node: Node<'_>,
    file: &FileSnapshot,
    ctx: &ResolverContext,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let src = &file.content;
    let source_node = node.child_by_field_name("source").or_else(|| {
        find_child_by_kind(node, "import_require_clause")
            .and_then(|req| req.child_by_field_name("source"))
    });
    let Some(source) = source_node else { return };
    let raw = unquote_string(node_text(source, src));
    let line = node.start_position().row + 1;
    let (symbols, all_type) = extract_import_symbols(node, src);
    let is_type_only = has_direct_token(node, "type") || all_type;
    record_ts_edge(file, ctx, raw, line, symbols, is_type_only, edges, unresolved);
}

fn handle_call_import(
    node: Node<'_>,
    file: &FileSnapshot,
    ctx: &ResolverContext,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let src = &file.content;
    let Some(func) = node.child_by_field_name("function") else { return };
    let is_import = func.kind() == "import"
        || (func.kind() == "identifier" && node_text(func, src) == "require");
    if !is_import {
        return;
    }
    let line = node.start_position().row + 1;
    let first_arg = node.child_by_field_name("arguments").and_then(|args| {
        (0..args.named_child_count())
            .filter_map(|i| args.named_child(i))
            .find(|n| n.kind() != "comment")
    });
    match first_arg.and_then(|a| static_js_string(a, src)) {
        Some(spec) => record_ts_edge(file, ctx, spec, line, Vec::new(), false, edges, unresolved),
        None => unresolved.push(UnresolvedImport {
            file: file.rel_path.clone(),
            line,
            specifier: node_text(first_arg.unwrap_or(node), src).to_string(),
            reason: "dynamic import/require expression".to_string(),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn record_ts_edge(
    file: &FileSnapshot,
    ctx: &ResolverContext,
    raw: String,
    line: usize,
    symbols: Vec<String>,
    is_type_only: bool,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let is_relative_parent = raw.starts_with("../") || raw == "..";
    match resolve_ts_specifier(&ctx.ts, &file.rel_path, &raw, &ctx.scanned_files) {
        Ok(target) => edges.push(ImportEdge {
            from_file: file.rel_path.clone(),
            from_pkg: None,
            is_external_test_pkg: false,
            target,
            raw_specifier: raw,
            line,
            symbols,
            is_type_only,
            is_relative_parent,
        }),
        Err(reason) => unresolved.push(UnresolvedImport {
            file: file.rel_path.clone(),
            line,
            specifier: raw,
            reason,
        }),
    }
}

fn static_js_string(node: Node<'_>, src: &str) -> Option<String> {
    match node.kind() {
        "string" => Some(unquote_string(node_text(node, src))),
        "template_string" => {
            let has_sub = (0..node.named_child_count())
                .filter_map(|i| node.named_child(i))
                .any(|c| c.kind() == "template_substitution");
            (!has_sub).then(|| unquote_string(node_text(node, src)))
        }
        _ => None,
    }
}

fn extract_import_symbols(import_node: Node<'_>, src: &str) -> (Vec<String>, bool) {
    let Some(clause) = find_child_by_kind(import_node, "import_clause") else {
        return (Vec::new(), false);
    };
    let has_non_named = (0..clause.named_child_count())
        .filter_map(|i| clause.named_child(i))
        .any(|c| matches!(c.kind(), "identifier" | "namespace_import"));
    let (symbols, all_type) =
        extract_named_clause(clause, "named_imports", "import_specifier", src);
    (symbols, !has_non_named && all_type)
}

fn extract_named_clause(
    parent: Node<'_>,
    container_kind: &str,
    spec_kind: &str,
    src: &str,
) -> (Vec<String>, bool) {
    let mut symbols = Vec::new();
    let (mut total, mut typed) = (0usize, 0usize);
    let Some(container) = find_child_by_kind(parent, container_kind) else {
        return (symbols, false);
    };
    for i in 0..container.named_child_count() {
        if let Some(spec) = container.named_child(i) {
            if spec.kind() == spec_kind {
                total += 1;
                if has_direct_token(spec, "type") {
                    typed += 1;
                }
                if let Some(name) = spec.child_by_field_name("name") {
                    symbols.push(node_text(name, src).to_string());
                }
            }
        }
    }
    (symbols, total > 0 && total == typed)
}
