use crate::lang::metrics::{
    count_cyclomatic, extract_comments, find_child_by_kind, has_direct_token, node_text,
    parent_dir, parse_tree,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct CSharpResolverConfig {
    /// Declared C# namespace -> sorted unique repository-relative directories containing files in it.
    namespace_to_dirs: BTreeMap<String, Vec<String>>,
    /// Fully qualified C# type name (`Namespace.Type`) -> repository-relative `.cs` file.
    type_to_file: BTreeMap<String, String>,
}

impl CSharpResolverConfig {
    pub fn build(files: &[FileSnapshot]) -> Self {
        let mut ns_dirs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut type_to_file: BTreeMap<String, String> = BTreeMap::new();

        for f in files {
            let norm = normalize_rel_path(&f.rel_path);
            if Language::from_path(&norm) != Some(Language::CSharp) {
                continue;
            }
            let dir = parent_dir(&norm);
            let dir_key = if dir.is_empty() {
                ".".to_string()
            } else {
                dir.to_string()
            };
            let (namespaces, types) = scan_cs_declarations(&f.content);
            for ns in &namespaces {
                ns_dirs.entry(ns.clone()).or_default().insert(dir_key.clone());
            }
            for fqn in types {
                type_to_file.entry(fqn).or_insert_with(|| norm.clone());
            }
        }

        let namespace_to_dirs = ns_dirs
            .into_iter()
            .map(|(ns, dirs)| (ns, dirs.into_iter().collect()))
            .collect();
        Self {
            namespace_to_dirs,
            type_to_file,
        }
    }
}

fn scan_cs_declarations(content: &str) -> (Vec<String>, Vec<String>) {
    let mut namespaces = Vec::new();
    let mut types = Vec::new();
    let mut current_ns: Option<String> = None;
    let mut in_block_comment = false;

    for raw_line in content.lines() {
        let code = strip_cs_line_comments(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some(ns) = parse_cs_namespace_line(trimmed) {
            namespaces.push(ns.clone());
            current_ns = Some(ns);
            continue;
        }
        if let Some(type_name) = parse_cs_type_name(trimmed) {
            if let Some(ref ns) = current_ns {
                types.push(format!("{ns}.{type_name}"));
            } else {
                types.push(type_name);
            }
        }
    }
    (namespaces, types)
}

fn strip_cs_line_comments(line: &str, in_block: &mut bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if *in_block {
            if let Some((_, after)) = rest.split_once("*/") {
                *in_block = false;
                rest = after;
            } else {
                break;
            }
            continue;
        }
        let line_cmt = rest.find("//");
        let block_cmt = rest.find("/*");
        match (line_cmt, block_cmt) {
            (Some(l), Some(b)) if l < b => {
                out.push_str(&rest[..l]);
                break;
            }
            (Some(l), None) => {
                out.push_str(&rest[..l]);
                break;
            }
            (_, Some(b)) => {
                out.push_str(&rest[..b]);
                rest = &rest[b + 2..];
                *in_block = true;
            }
            (None, None) => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

fn parse_cs_namespace_line(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix("namespace")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let ident: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
        .collect();
    let clean = ident.trim_matches('.').to_string();
    (!clean.is_empty()).then_some(clean)
}

const CS_TYPE_MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "static",
    "abstract",
    "sealed",
    "partial",
    "readonly",
    "ref",
    "new",
    "unsafe",
    "file",
];

fn parse_cs_type_name(trimmed: &str) -> Option<String> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        if matches!(tok, "class" | "interface" | "struct" | "record" | "enum") {
            let mut next_idx = idx + 1;
            if tok == "record"
                && matches!(tokens.get(next_idx).copied(), Some("class" | "struct"))
            {
                next_idx += 1;
            }
            let raw_name = tokens.get(next_idx)?;
            let name: String = raw_name
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            return (!name.is_empty()).then_some(name);
        }
        if !CS_TYPE_MODIFIERS.contains(&tok) {
            return None;
        }
    }
    None
}

pub struct CSharpAdapter;

impl LanguageAdapter for CSharpAdapter {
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
        let imports = extract_imports(root, file, ctx);
        let functions = extract_functions(root, &file.content);
        let comments = extract_comments(root, &file.content);
        ParsedFile {
            rel_path: file.rel_path.clone(),
            language: lang,
            tree,
            imports,
            unresolved_imports: Vec::new(),
            functions,
            comments,
        }
    }
}

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if matches!(
            node.kind(),
            "method_declaration"
                | "constructor_declaration"
                | "destructor_declaration"
                | "local_function_statement"
                | "operator_declaration"
        ) && has_cs_body(node)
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
                cyclomatic: count_cyclomatic(node, src, is_cs_branch),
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

fn has_cs_body(node: Node<'_>) -> bool {
    node.child_by_field_name("body").is_some()
        || find_child_by_kind(node, "arrow_expression_clause").is_some()
}

fn is_cs_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "for_statement"
        | "foreach_statement"
        | "while_statement"
        | "do_statement"
        | "catch_clause"
        | "conditional_expression" => true,
        "switch_section" => !node_text(node, src).trim_start().starts_with("default"),
        "switch_expression_arm" => {
            let t = node_text(node, src).trim_start();
            !(t.starts_with('_') && t[1..].trim_start().starts_with("=>"))
        }
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||" | "??"))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn has_entrypoint(root: Node<'_>, src: &str) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "global_statement" {
            return true;
        }
        if node.kind() == "method_declaration"
            && node
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, src).trim() == "Main")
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
    ctx: &ResolverContext,
) -> Vec<ImportEdge> {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let dir = parent_dir(&from);
    let own_dir = if dir.is_empty() { ".".to_string() } else { dir.to_string() };
    let mut edges = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "using_directive" {
            handle_using_directive(node, src, &from, &own_dir, ctx, &mut edges);
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    edges
}

fn handle_using_directive(
    node: Node<'_>,
    src: &str,
    from: &str,
    own_dir: &str,
    ctx: &ResolverContext,
    edges: &mut Vec<ImportEdge>,
) {
    let is_alias = node.child_by_field_name("name").is_some();
    let is_static = has_direct_token(node, "static");
    let Some(target_node) = find_using_target(node) else {
        return;
    };
    let raw = clean_cs_type_name(node_text(target_node, src));
    if raw.is_empty() {
        return;
    }
    let line = node.start_position().row + 1;
    let symbols = if is_static || is_alias {
        raw.rsplit('.').next().map(|s| vec![s.to_string()]).unwrap_or_default()
    } else {
        Vec::new()
    };

    if let Some(target_file) = ctx.csharp.type_to_file.get(&raw) {
        if target_file != from {
            edges.push(make_cs_edge(
                from,
                ImportTarget::InternalFile(target_file.clone()),
                raw,
                line,
                symbols,
            ));
        }
        return;
    }

    if let Some(dirs) = ctx.csharp.namespace_to_dirs.get(&raw) {
        for dir in dirs {
            if dir != own_dir {
                edges.push(make_cs_edge(
                    from,
                    ImportTarget::InternalPackage(dir.clone()),
                    raw.clone(),
                    line,
                    symbols.clone(),
                ));
            }
        }
        return;
    }

    edges.push(make_cs_edge(
        from,
        ImportTarget::External(raw.clone()),
        raw,
        line,
        symbols,
    ));
}

fn find_using_target(node: Node<'_>) -> Option<Node<'_>> {
    for i in 0..node.child_count() {
        if node.field_name_for_child(i as u32) == Some("name") {
            continue;
        }
        let Some(child) = node.child(i) else { continue };
        if child.is_named() && !matches!(child.kind(), "comment" | "modifier") {
            return Some(child);
        }
    }
    None
}

fn clean_cs_type_name(raw: &str) -> String {
    let trimmed = raw.trim().strip_prefix("global::").unwrap_or(raw.trim());
    let without_generics = trimmed.split('<').next().unwrap_or(trimmed);
    without_generics
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn make_cs_edge(
    from: &str,
    target: ImportTarget,
    raw_specifier: String,
    line: usize,
    symbols: Vec<String>,
) -> ImportEdge {
    ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target,
        raw_specifier,
        line,
        symbols,
        is_type_only: false,
        is_relative_parent: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::fs::scan_repo;
    use crate::lang::parse_all;

    #[test]
    fn csharp_resolves_using_static_global_using_and_ignores_generic_constraints() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/Core")).unwrap();
        std::fs::create_dir_all(root.join("src/App")).unwrap();
        std::fs::write(
            root.join("src/Core/MathUtil.cs"),
            concat!(
                "// 中文注释\n",
                "namespace Demo.Core;\n",
                "public static class MathUtil<T>\n",
                "    where T : struct\n",
                "{\n",
                "    public static int Double(int x) => x * 2;\n",
                "}\n",
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("src/App/Runner.cs"),
            concat!(
                "global using Demo.Core;\n",
                "using static Demo.Core.MathUtil;\n",
                "namespace Demo.App;\n",
                "public class Runner {\n",
                "    public int Eval(int x) => x switch { 1 => 10, _ => 0 };\n",
                "}\n",
            ),
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let ctx = ResolverContext::build(root, &files, &LanguagesConfig::default()).unwrap();
        assert!(!ctx.csharp.type_to_file.contains_key("Demo.Core.where"));
        let parsed = parse_all(&files, &ctx);
        let runner = parsed.iter().find(|p| p.rel_path == "src/App/Runner.cs").unwrap();

        assert!(runner.imports.iter().any(|e| {
            e.target == ImportTarget::InternalPackage("src/Core".into())
        }));
        assert!(runner.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/Core/MathUtil.cs".into())
                && e.symbols.contains(&"MathUtil".to_string())
        }));
        let eval_fn = runner.functions.iter().find(|f| f.name == "Eval").unwrap();
        assert_eq!(eval_fn.cyclomatic, 2);
    }
}
