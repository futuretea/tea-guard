use crate::config::{resolve_confined_file, resolve_confined_rel_path, GoLangConfig};
use crate::lang::metrics::{
    count_cyclomatic, extract_comments, find_child_by_kind, join_rel_path, node_text, parent_dir,
    parse_tree, unquote_string,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, AppError, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use tree_sitter::Node;

#[derive(Debug, Clone)]
struct GoModule {
    mod_path: String,
    root_dir: String,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct GoResolverConfig {
    modules: Vec<GoModule>,
}

impl GoResolverConfig {
    pub fn load(repo_root: &Path, cfg: &GoLangConfig) -> Result<Self, AppError> {
        let mut modules = Vec::new();
        let mut seen = HashSet::new();

        let (go_mod_opt, root_dir, explicit) = match &cfg.go_mod {
            Some(rel) => {
                let confined = resolve_confined_rel_path(repo_root, rel, "languages.go.go_mod")?;
                let norm = normalize_rel_path(rel);
                (confined, parent_dir(&norm).to_string(), true)
            }
            None => (
                resolve_confined_file(repo_root, &repo_root.join("go.mod"), "go.mod")?,
                String::new(),
                false,
            ),
        };

        if let Some(go_mod_path) = go_mod_opt {
            if let Some(mod_path) = read_go_mod_module(&go_mod_path, explicit)? {
                if seen.insert(mod_path.clone()) {
                    modules.push(GoModule { mod_path, root_dir });
                }
            }
        } else if explicit {
            return Err(AppError::Config(format!(
                "configured go.mod not found: {}",
                cfg.go_mod.as_deref().unwrap_or("")
            )));
        }

        if let Some(go_work_path) =
            resolve_confined_file(repo_root, &repo_root.join("go.work"), "go.work")?
        {
            if let Ok(content) = fs::read_to_string(&go_work_path) {
                for dir in parse_go_work_uses(&content) {
                    if let Some(rel_dir) = join_rel_path("", &dir) {
                        let sub_candidate = repo_root.join(&rel_dir).join("go.mod");
                        if let Some(sub_mod) =
                            resolve_confined_file(repo_root, &sub_candidate, "go.work module")?
                        {
                            if let Ok(Some(mod_path)) = read_go_mod_module(&sub_mod, false) {
                                if seen.insert(mod_path.clone()) {
                                    modules.push(GoModule {
                                        mod_path,
                                        root_dir: rel_dir,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        modules.sort_by(|a, b| {
            b.mod_path
                .len()
                .cmp(&a.mod_path.len())
                .then_with(|| a.mod_path.cmp(&b.mod_path))
        });
        Ok(Self { modules })
    }

    pub fn resolve(&self, import_path: &str) -> ImportTarget {
        for m in &self.modules {
            if import_path == m.mod_path {
                let pkg = if m.root_dir.is_empty() {
                    ".".to_string()
                } else {
                    m.root_dir.clone()
                };
                return ImportTarget::InternalPackage(pkg);
            }
            if let Some(sub) = import_path
                .strip_prefix(&m.mod_path)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                let rel = if m.root_dir.is_empty() {
                    normalize_rel_path(sub)
                } else {
                    normalize_rel_path(&format!("{}/{sub}", m.root_dir))
                };
                return ImportTarget::InternalPackage(rel);
            }
        }
        ImportTarget::External(import_path.to_string())
    }
}

fn read_go_mod_module(path: &Path, strict: bool) -> Result<Option<String>, AppError> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(err) if strict => {
            return Err(AppError::Config(format!(
                "failed to read go.mod {}: {err}",
                path.display()
            )));
        }
        Err(_) => return Ok(None),
    };
    for line in content.lines() {
        let code = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = code.strip_prefix("module") {
            if rest.starts_with(char::is_whitespace) {
                let mod_path = unquote_string(rest.trim());
                if !mod_path.is_empty() {
                    return Ok(Some(mod_path));
                }
            }
        }
    }
    Ok(None)
}

fn parse_go_work_uses(content: &str) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut in_use_block = false;
    for line in content.lines() {
        let code = line.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if in_use_block {
            if code.starts_with(')') {
                in_use_block = false;
            } else {
                let dir = unquote_string(code.trim_end_matches(')'));
                if !dir.is_empty() {
                    dirs.push(dir);
                }
                if code.contains(')') {
                    in_use_block = false;
                }
            }
            continue;
        }
        if let Some(rest) = code.strip_prefix("use") {
            let trimmed = rest.trim();
            if let Some(after_paren) = trimmed.strip_prefix('(') {
                if let Some(inner) = after_paren.strip_suffix(')') {
                    let dir = unquote_string(inner.trim());
                    if !dir.is_empty() {
                        dirs.push(dir);
                    }
                } else {
                    in_use_block = true;
                }
            } else if rest.starts_with(char::is_whitespace) && !trimmed.is_empty() {
                dirs.push(unquote_string(trimmed));
            }
        }
    }
    dirs
}

pub struct GoAdapter;

impl LanguageAdapter for GoAdapter {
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
        let pkg_name = extract_package_name(root, &file.content);
        let is_external_test_pkg = pkg_name
            .as_deref()
            .map(|p| p.ends_with("_test"))
            .unwrap_or(false);
        let dir = parent_dir(&file.rel_path);
        let from_pkg = Some(if dir.is_empty() {
            ".".to_string()
        } else {
            dir.to_string()
        });
        let (imports, unresolved_imports) =
            extract_imports(root, file, &from_pkg, is_external_test_pkg, ctx);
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

fn extract_package_name(root: Node<'_>, src: &str) -> Option<String> {
    let clause = find_child_by_kind(root, "package_clause")?;
    let ident = find_child_by_kind(clause, "package_identifier")?;
    Some(node_text(ident, src).to_string())
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    from_pkg: &Option<String>,
    is_external_test_pkg: bool,
    ctx: &ResolverContext,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "import_spec" {
            if let Some(path_node) = node.child_by_field_name("path") {
                let raw = unquote_string(node_text(path_node, src));
                let line = node.start_position().row + 1;
                let is_dot = node
                    .child_by_field_name("name")
                    .map(|n| n.kind() == "dot" || node_text(n, src).trim() == ".")
                    .unwrap_or(false);
                if is_dot {
                    unresolved.push(UnresolvedImport {
                        file: file.rel_path.clone(),
                        line,
                        specifier: raw,
                        reason: "go dot import".to_string(),
                    });
                } else {
                    edges.push(ImportEdge {
                        from_file: file.rel_path.clone(),
                        from_pkg: from_pkg.clone(),
                        is_external_test_pkg,
                        target: ctx.go.resolve(&raw),
                        raw_specifier: raw,
                        line,
                        symbols: Vec::new(),
                        is_type_only: false,
                        is_relative_parent: false,
                    });
                }
            }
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

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let metric = match node.kind() {
            "function_declaration" | "method_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text(n, src).to_string())
                    .unwrap_or_else(|| "<anonymous>".to_string());
                Some(build_go_metric(node, name, src))
            }
            "func_literal" => {
                assigned_go_func_name(node, src).map(|name| build_go_metric(node, name, src))
            }
            _ => None,
        };
        if let Some(m) = metric {
            out.push(m);
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    out
}

fn assigned_go_func_name(node: Node<'_>, src: &str) -> Option<String> {
    let expr_list = node.parent()?;
    if expr_list.kind() != "expression_list" {
        return None;
    }
    let decl = expr_list.parent()?;
    match decl.kind() {
        "short_var_declaration" | "assignment_statement" => {
            let lhs = decl.child_by_field_name("left")?;
            (lhs.named_child_count() == 1).then(|| node_text(lhs.named_child(0).unwrap(), src).to_string())
        }
        "var_spec" => decl
            .child_by_field_name("name")
            .map(|n| node_text(n, src).to_string()),
        _ => None,
    }
}

fn build_go_metric(node: Node<'_>, name: String, src: &str) -> FunctionMetric {
    let start_line = node.start_position().row + 1;
    let end_line = node.end_position().row + 1;
    FunctionMetric {
        name,
        start_line,
        end_line,
        line_count: end_line.saturating_sub(start_line) + 1,
        cyclomatic: count_cyclomatic(node, src, is_go_branch),
    }
}

fn is_go_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "for_statement"
        | "expression_case"
        | "type_case"
        | "communication_case" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||"))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn is_package_main(root: Node<'_>, src: &str) -> bool {
    let Some(pkg_clause) = find_child_by_kind(root, "package_clause") else {
        return false;
    };
    find_child_by_kind(pkg_clause, "package_identifier")
        .is_some_and(|id| node_text(id, src).trim() == "main")
}
