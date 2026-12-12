use crate::config::LuaLangConfig;
use crate::lang::metrics::{
    count_cyclomatic, extract_comments, find_child_by_kind, join_rel_path, node_text, parent_dir,
    parse_tree,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct LuaResolverConfig {
    source_roots: Vec<String>,
}

impl LuaResolverConfig {
    pub fn load(cfg: &LuaLangConfig) -> Self {
        let mut roots = Vec::new();
        if cfg.source_roots.is_empty() {
            roots.extend([
                String::new(),
                "lua".to_string(),
                "src".to_string(),
                "lib".to_string(),
            ]);
        } else {
            for r in &cfg.source_roots {
                let norm = normalize_rel_path(r);
                if !roots.contains(&norm) {
                    roots.push(norm);
                }
            }
        }
        Self {
            source_roots: roots,
        }
    }

    pub fn probe_module(
        &self,
        raw: &str,
        from_file: &str,
        scanned: &HashSet<String>,
    ) -> Option<String> {
        if raw.starts_with("./") || raw.starts_with("../") {
            let trimmed = raw.strip_suffix(".lua").unwrap_or(raw);
            return join_rel_path(parent_dir(from_file), trimmed)
                .and_then(|base| probe_lua_file(&base, scanned));
        }
        let stem = raw.strip_suffix(".lua").unwrap_or(raw);
        let rel = stem.replace('.', "/");
        self.source_roots.iter().find_map(|root| {
            let base = if root.is_empty() {
                rel.clone()
            } else {
                format!("{root}/{rel}")
            };
            probe_lua_file(&base, scanned)
        })
    }
}

fn probe_lua_file(base: &str, scanned: &HashSet<String>) -> Option<String> {
    if base.is_empty() {
        return scanned.contains("init.lua").then(|| "init.lua".to_string());
    }
    [format!("{base}.lua"), format!("{base}/init.lua")]
        .into_iter()
        .find(|c| scanned.contains(c))
}

pub struct LuaAdapter;

impl LanguageAdapter for LuaAdapter {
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

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let name = match node.kind() {
            "function_declaration" => Some(
                node.child_by_field_name("name")
                    .map(|n| node_text(n, src).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "<anonymous>".to_string()),
            ),
            "function_definition" => assigned_lua_func_name(node, src),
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
                cyclomatic: count_cyclomatic(node, src, is_lua_branch),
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

fn assigned_lua_func_name(node: Node<'_>, src: &str) -> Option<String> {
    let parent = node.parent()?;
    match parent.kind() {
        "field" => {
            if parent.child_by_field_name("value")?.id() != node.id() {
                return None;
            }
            parent
                .child_by_field_name("name")
                .map(|n| node_text(n, src).trim().to_string())
                .filter(|s| !s.is_empty())
        }
        "expression_list" => {
            let assign = parent.parent()?;
            if assign.kind() != "assignment_statement" {
                return None;
            }
            let pos = (0..parent.named_child_count())
                .filter(|&i| parent.named_child(i).is_some_and(|c| c.kind() != "comment"))
                .position(|i| parent.named_child(i).is_some_and(|c| c.id() == node.id()))?;
            let var_list = find_child_by_kind(assign, "variable_list")?;
            let lhs = (0..var_list.named_child_count())
                .filter_map(|i| var_list.named_child(i))
                .filter(|c| c.kind() != "comment")
                .nth(pos)?;
            let name = node_text(lhs, src).trim();
            (!name.is_empty()).then(|| name.to_string())
        }
        _ => None,
    }
}

fn is_lua_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "elseif_statement"
        | "for_statement"
        | "while_statement"
        | "repeat_statement" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "and" | "or"))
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
    let from = normalize_rel_path(&file.rel_path);
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "function_call" {
            handle_require_call(node, src, &from, ctx, &mut edges, &mut unresolved);
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    (edges, unresolved)
}

fn handle_require_call(
    node: Node<'_>,
    src: &str,
    from: &str,
    ctx: &ResolverContext,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let Some(func) = node.child_by_field_name("name") else {
        return;
    };
    let func_name = node_text(func, src).trim();
    let Some(args_node) = node.child_by_field_name("arguments") else {
        return;
    };
    let args = collect_call_args(args_node);

    let arg_node = match func_name {
        "require" => args.first().copied(),
        "pcall" => {
            let is_pcall_require = args
                .first()
                .is_some_and(|a| a.kind() == "identifier" && node_text(*a, src).trim() == "require");
            if !is_pcall_require {
                return;
            }
            args.get(1).copied()
        }
        _ => return,
    };

    let line = node.start_position().row + 1;
    let Some(spec) = arg_node.and_then(|a| extract_lua_string(a, src)) else {
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: node_text(arg_node.unwrap_or(node), src).trim().to_string(),
            reason: "lua dynamic require".to_string(),
        });
        return;
    };
    if spec.is_empty() {
        return;
    }

    let is_relative_parent = spec.starts_with("../") || spec == "..";
    let target = match ctx.lua.probe_module(&spec, from, &ctx.scanned_files) {
        Some(found) if found == from => return,
        Some(found) => ImportTarget::InternalFile(found),
        None => ImportTarget::External(spec.clone()),
    };
    edges.push(ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target,
        raw_specifier: spec,
        line,
        symbols: Vec::new(),
        is_type_only: false,
        is_relative_parent,
    });
}

fn collect_call_args<'a>(args_node: Node<'a>) -> Vec<Node<'a>> {
    if args_node.kind() == "string" {
        return vec![args_node];
    }
    (0..args_node.named_child_count())
        .filter_map(|i| args_node.named_child(i))
        .filter(|c| c.kind() != "comment")
        .collect()
}

fn extract_lua_string(node: Node<'_>, src: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    if let Some(content) = node.child_by_field_name("content") {
        return Some(node_text(content, src).to_string());
    }
    Some(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::fs::scan_repo;
    use crate::lang::parse_all;

    #[test]
    fn lua_resolves_pcall_require_custom_roots_and_assigned_functions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("custom_lua/core")).unwrap();
        std::fs::write(root.join("custom_lua/core/util.lua"), "return {}\n").unwrap();
        std::fs::write(
            root.join("custom_lua/main.lua"),
            concat!(
                "local ok, util = pcall(require, 'core.util')\n",
                "local helper = function(x) repeat x = x - 1 until x <= 0 end\n",
                "local M = {}\n",
                "M.step = function(a, b) while a and b do break end end\n",
                "return M\n",
            ),
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let mut cfg = LanguagesConfig::default();
        cfg.lua.source_roots = vec!["custom_lua".to_string()];
        let ctx = ResolverContext::build(root, &files, &cfg).unwrap();
        let parsed = parse_all(&files, &ctx);
        let main = parsed.iter().find(|p| p.rel_path == "custom_lua/main.lua").unwrap();

        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("custom_lua/core/util.lua".into())
        }));
        let helper = main.functions.iter().find(|f| f.name == "helper").unwrap();
        assert_eq!(helper.cyclomatic, 2);
        let step = main.functions.iter().find(|f| f.name == "M.step").unwrap();
        assert_eq!(step.cyclomatic, 3);
    }
}
