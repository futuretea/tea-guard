use crate::config::CLangConfig;
use crate::lang::metrics::{
    count_cyclomatic, extract_comments, join_rel_path, node_text, parent_dir, parse_tree,
    unquote_string,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct CCppResolverConfig {
    c_include_dirs: Vec<String>,
    cpp_include_dirs: Vec<String>,
}

impl CCppResolverConfig {
    pub fn build(
        scanned_files: &HashSet<String>,
        c_cfg: &CLangConfig,
        cpp_cfg: &CLangConfig,
    ) -> Self {
        let auto_dirs = discover_include_dirs(scanned_files);
        let c_include_dirs = resolve_include_list(&c_cfg.include_dirs, &auto_dirs);
        let cpp_include_dirs = resolve_include_list(&cpp_cfg.include_dirs, &auto_dirs);
        Self {
            c_include_dirs,
            cpp_include_dirs,
        }
    }

    fn include_dirs(&self, lang: Language) -> &[String] {
        match lang {
            Language::Cpp => &self.cpp_include_dirs,
            _ => &self.c_include_dirs,
        }
    }

    fn probe_include(
        &self,
        lang: Language,
        from_file: &str,
        raw: &str,
        is_quoted: bool,
        scanned: &HashSet<String>,
    ) -> Option<String> {
        if is_quoted {
            if let Some(rel) = join_rel_path(parent_dir(from_file), raw) {
                if scanned.contains(&rel) {
                    return Some(rel);
                }
            }
        }
        for dir in self.include_dirs(lang) {
            if let Some(cand) = join_rel_path(dir, raw) {
                if scanned.contains(&cand) {
                    return Some(cand);
                }
            }
        }
        None
    }
}

fn resolve_include_list(configured: &[String], auto_dirs: &[String]) -> Vec<String> {
    if configured.is_empty() {
        return auto_dirs.to_vec();
    }
    let mut dirs = Vec::new();
    for d in configured {
        let norm = normalize_rel_path(d);
        if !dirs.contains(&norm) {
            dirs.push(norm);
        }
    }
    dirs
}

fn discover_include_dirs(scanned_files: &HashSet<String>) -> Vec<String> {
    let mut dirs: HashSet<String> = HashSet::from([
        String::new(),
        "include".to_string(),
        "src".to_string(),
    ]);
    for rel in scanned_files {
        if !matches!(Language::from_path(rel), Some(Language::C | Language::Cpp)) {
            continue;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        for (idx, &seg) in parts.iter().enumerate() {
            if idx + 1 < parts.len() && idx <= 3 && matches!(seg, "include" | "src") {
                dirs.insert(parts[..=idx].join("/"));
            }
        }
    }
    let mut list: Vec<String> = dirs.into_iter().collect();
    list.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    list
}

pub struct CCppAdapter;

impl LanguageAdapter for CCppAdapter {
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
        let (imports, unresolved_imports) = extract_imports(root, file, lang, ctx);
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

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_definition" {
            let name = node
                .child_by_field_name("declarator")
                .and_then(|d| extract_declarator_name(d, src))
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
                cyclomatic: count_cyclomatic(node, src, is_c_cpp_branch),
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

fn extract_declarator_name(node: Node<'_>, src: &str) -> Option<String> {
    match node.kind() {
        "function_declarator" => node
            .child_by_field_name("declarator")
            .and_then(|d| extract_declarator_name(d, src)),
        "pointer_declarator"
        | "reference_declarator"
        | "parenthesized_declarator"
        | "attributed_declarator"
        | "init_declarator" => node
            .child_by_field_name("declarator")
            .or_else(|| node.named_child(0))
            .and_then(|d| extract_declarator_name(d, src)),
        "identifier"
        | "field_identifier"
        | "qualified_identifier"
        | "destructor_name"
        | "operator_name"
        | "template_function"
        | "template_method" => {
            let text = node_text(node, src).trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        _ => {
            for i in 0..node.named_child_count() {
                if let Some(child) = node.named_child(i) {
                    if let Some(name) = extract_declarator_name(child, src) {
                        return Some(name);
                    }
                }
            }
            None
        }
    }
}

fn is_c_cpp_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "for_statement"
        | "for_range_loop"
        | "while_statement"
        | "do_statement"
        | "conditional_expression"
        | "catch_clause" => true,
        "case_statement" => node.child_by_field_name("value").is_some(),
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||"))
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    lang: Language,
    ctx: &ResolverContext,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "preproc_include" {
            handle_preproc_include(node, src, &from, lang, ctx, &mut edges, &mut unresolved);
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
fn handle_preproc_include(
    node: Node<'_>,
    src: &str,
    from: &str,
    lang: Language,
    ctx: &ResolverContext,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let Some(path_node) = node.child_by_field_name("path") else {
        return;
    };
    let line = node.start_position().row + 1;
    let raw_text = node_text(path_node, src).trim();

    let (raw_spec, is_quoted) = match path_node.kind() {
        "string_literal" => (unquote_string(raw_text), true),
        "system_lib_string" => (strip_angle_brackets(raw_text), false),
        _ => {
            unresolved.push(UnresolvedImport {
                file: from.to_string(),
                line,
                specifier: raw_text.to_string(),
                reason: "dynamic/macro #include".to_string(),
            });
            return;
        }
    };
    if raw_spec.is_empty() {
        return;
    }

    let is_relative_parent = raw_spec.starts_with("../") || raw_spec == "..";
    if let Some(found) = ctx
        .c_cpp
        .probe_include(lang, from, &raw_spec, is_quoted, &ctx.scanned_files)
    {
        if found != from {
            edges.push(ImportEdge {
                from_file: from.to_string(),
                from_pkg: None,
                is_external_test_pkg: false,
                target: ImportTarget::InternalFile(found),
                raw_specifier: raw_spec,
                line,
                symbols: Vec::new(),
                is_type_only: false,
                is_relative_parent,
            });
        }
        return;
    }

    if is_quoted
        && (raw_spec.starts_with("./")
            || raw_spec.starts_with("../")
            || raw_spec == "."
            || raw_spec == "..")
    {
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: raw_spec,
            reason: "unresolved relative #include".to_string(),
        });
        return;
    }

    edges.push(ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target: ImportTarget::External(raw_spec.clone()),
        raw_specifier: raw_spec,
        line,
        symbols: Vec::new(),
        is_type_only: false,
        is_relative_parent,
    });
}

fn strip_angle_brackets(raw: &str) -> String {
    raw.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(raw)
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::fs::scan_repo;
    use crate::lang::parse_all;

    #[test]
    fn c_cpp_resolves_explicit_include_dirs_and_cpp_templates_and_destructors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("third/hdr")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("third/hdr/api.hpp"), "#pragma once\n").unwrap();
        std::fs::write(
            root.join("src/widget.cpp"),
            concat!(
                "#include <api.hpp>\n",
                "template<typename T> T pick(T a, T b) { return a > b ? a : b; }\n",
                "class Widget { public: ~Widget() {} };\n",
                "int (*get_cb(void))(int) { return nullptr; }\n",
            ),
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let mut cfg = LanguagesConfig::default();
        cfg.cpp.include_dirs = vec!["third/hdr".to_string()];
        let ctx = ResolverContext::build(root, &files, &cfg).unwrap();
        let parsed = parse_all(&files, &ctx);
        let widget = parsed.iter().find(|p| p.rel_path == "src/widget.cpp").unwrap();

        assert!(widget.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("third/hdr/api.hpp".into())
        }));
        let names: Vec<&str> = widget.functions.iter().map(|f| f.name.as_str()).collect();
        assert!(names.contains(&"pick"), "names: {names:?}");
        assert!(names.contains(&"~Widget"), "names: {names:?}");
        assert!(names.contains(&"get_cb"), "names: {names:?}");
    }
}
