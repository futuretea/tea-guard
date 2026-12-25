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
    pub fn load(
        repo_root: &Path,
        scanned_files: &HashSet<String>,
        cfg: &GoLangConfig,
    ) -> Result<Self, AppError> {
        let mut modules = Vec::new();
        let mut seen = HashSet::new();
        let canon_root = fs::canonicalize(repo_root).ok();

        let go_work_content = load_go_work_content(repo_root)?;
        if let Some(ref content) = go_work_content {
            let work_replaces = parse_replace_directives(content);
            register_local_replaces(
                repo_root, canon_root.as_deref(), "", &work_replaces, &mut seen, &mut modules,
            );
        }

        let explicit = load_primary_go_mod(
            repo_root, canon_root.as_deref(), cfg, &mut seen, &mut modules,
        )?;
        if let Some(ref content) = go_work_content {
            load_go_work_uses(repo_root, canon_root.as_deref(), content, &mut seen, &mut modules)?;
        }
        if !explicit {
            discover_nested_go_mods(
                repo_root, canon_root.as_deref(), scanned_files, &mut seen, &mut modules,
            )?;
        }

        modules.sort_by(|a, b| {
            b.mod_path.len().cmp(&a.mod_path.len()).then_with(|| a.mod_path.cmp(&b.mod_path))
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

struct ParsedGoMod {
    module: Option<String>,
    local_replaces: Vec<(String, String)>,
}

fn register_go_mod(
    repo_root: &Path,
    canon_root: Option<&Path>,
    go_mod_path: &Path,
    root_dir: &str,
    strict: bool,
    seen: &mut HashSet<String>,
    modules: &mut Vec<GoModule>,
) -> Result<(), AppError> {
    if let Some(parsed) = parse_go_mod_file(go_mod_path, strict)? {
        if let Some(mod_path) = parsed.module {
            if seen.insert(mod_path.clone()) {
                modules.push(GoModule {
                    mod_path,
                    root_dir: root_dir.to_string(),
                });
            }
        }
        register_local_replaces(
            repo_root,
            canon_root,
            root_dir,
            &parsed.local_replaces,
            seen,
            modules,
        );
    }
    Ok(())
}

fn load_go_work_content(repo_root: &Path) -> Result<Option<String>, AppError> {
    let Some(go_work_path) =
        resolve_confined_file(repo_root, &repo_root.join("go.work"), "go.work")?
    else {
        return Ok(None);
    };
    Ok(fs::read_to_string(&go_work_path).ok())
}

fn load_primary_go_mod(
    repo_root: &Path,
    canon_root: Option<&Path>,
    cfg: &GoLangConfig,
    seen: &mut HashSet<String>,
    modules: &mut Vec<GoModule>,
) -> Result<bool, AppError> {
    let (go_mod_opt, root_dir, explicit) = match &cfg.go_mod {
        Some(rel) => {
            let confined = resolve_confined_rel_path(repo_root, rel, "languages.go.go_mod")?;
            (confined, parent_dir(&normalize_rel_path(rel)).to_string(), true)
        }
        None => (
            resolve_confined_file(repo_root, &repo_root.join("go.mod"), "go.mod")?,
            String::new(),
            false,
        ),
    };
    if let Some(go_mod_path) = go_mod_opt {
        register_go_mod(repo_root, canon_root, &go_mod_path, &root_dir, explicit, seen, modules)?;
    } else if explicit {
        return Err(AppError::Config(format!(
            "configured go.mod not found: {}",
            cfg.go_mod.as_deref().unwrap_or("")
        )));
    }
    Ok(explicit)
}

fn discover_nested_go_mods(
    repo_root: &Path,
    canon_root: Option<&Path>,
    scanned_files: &HashSet<String>,
    seen: &mut HashSet<String>,
    modules: &mut Vec<GoModule>,
) -> Result<(), AppError> {
    let mut mod_rels: Vec<&str> = scanned_files
        .iter()
        .map(String::as_str)
        .filter(|rel| rel.ends_with("/go.mod"))
        .collect();
    mod_rels.sort_unstable();
    for rel in mod_rels {
        let rel_dir = parent_dir(rel);
        let sub_candidate = repo_root.join(rel);
        if let Some(sub_mod) =
            resolve_confined_file(repo_root, &sub_candidate, "nested go.mod")?
        {
            let _ = register_go_mod(
                repo_root,
                canon_root,
                &sub_mod,
                rel_dir,
                false,
                seen,
                modules,
            );
        }
    }
    Ok(())
}

fn load_go_work_uses(
    repo_root: &Path,
    canon_root: Option<&Path>,
    content: &str,
    seen: &mut HashSet<String>,
    modules: &mut Vec<GoModule>,
) -> Result<(), AppError> {
    for dir in parse_go_work_uses(content) {
        if let Some(rel_dir) = join_rel_path("", &dir) {
            let sub_candidate = repo_root.join(&rel_dir).join("go.mod");
            if let Some(sub_mod) =
                resolve_confined_file(repo_root, &sub_candidate, "go.work module")?
            {
                let _ = register_go_mod(
                    repo_root,
                    canon_root,
                    &sub_mod,
                    &rel_dir,
                    false,
                    seen,
                    modules,
                );
            }
        }
    }
    Ok(())
}

fn parse_go_mod_file(path: &Path, strict: bool) -> Result<Option<ParsedGoMod>, AppError> {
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
    let mut module = None;
    for line in content.lines() {
        let code = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = code.strip_prefix("module") {
            if rest.starts_with(char::is_whitespace) {
                let mod_path = unquote_string(rest.trim());
                if !mod_path.is_empty() {
                    module = Some(mod_path);
                    break;
                }
            }
        }
    }
    let local_replaces = parse_replace_directives(&content);
    Ok(Some(ParsedGoMod {
        module,
        local_replaces,
    }))
}

fn parse_replace_directives(content: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in content.lines() {
        let code = line.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if in_block {
            if code.starts_with(')') {
                in_block = false;
                continue;
            }
            if let Some(pair) = parse_replace_entry(code.trim_end_matches(')')) {
                out.push(pair);
            }
            if code.contains(')') {
                in_block = false;
            }
            continue;
        }
        if let Some(rest) = code.strip_prefix("replace") {
            let trimmed = rest.trim();
            if let Some(after_paren) = trimmed.strip_prefix('(') {
                if let Some(inner) = after_paren.strip_suffix(')') {
                    if let Some(pair) = parse_replace_entry(inner) {
                        out.push(pair);
                    }
                } else {
                    in_block = true;
                }
            } else if rest.starts_with(char::is_whitespace) {
                if let Some(pair) = parse_replace_entry(trimmed) {
                    out.push(pair);
                }
            }
        }
    }
    out
}

fn parse_replace_entry(entry: &str) -> Option<(String, String)> {
    let (lhs, rhs) = entry.split_once("=>")?;
    let old_mod = unquote_string(lhs.split_whitespace().next()?);
    let mut rhs_tokens = rhs.split_whitespace();
    let target = unquote_string(rhs_tokens.next()?);
    // Remote module replacements carry a version token or lack a relative path prefix.
    if old_mod.is_empty() || rhs_tokens.next().is_some() {
        return None;
    }
    let is_local_rel = matches!(target.as_str(), "." | "..")
        || target.starts_with("./")
        || target.starts_with("../")
        || target.starts_with(".\\")
        || target.starts_with("..\\");
    is_local_rel.then_some((old_mod, target))
}

fn register_local_replaces(
    repo_root: &Path,
    canon_root: Option<&Path>,
    base_dir: &str,
    replaces: &[(String, String)],
    seen: &mut HashSet<String>,
    modules: &mut Vec<GoModule>,
) {
    let Some(canon_root) = canon_root else {
        return;
    };
    for (old_mod, rel_target) in replaces {
        let normalized_target = rel_target.replace('\\', "/");
        let Some(joined) = join_rel_path(base_dir, &normalized_target) else {
            continue;
        };
        let cand_dir = if joined.is_empty() {
            repo_root.to_path_buf()
        } else {
            repo_root.join(&joined)
        };
        let Ok(canon_dir) = fs::canonicalize(&cand_dir) else {
            continue;
        };
        if !canon_dir.is_dir() || !canon_dir.starts_with(canon_root) {
            continue;
        }
        if seen.insert(old_mod.clone()) {
            modules.push(GoModule {
                mod_path: old_mod.clone(),
                root_dir: joined,
            });
        }
    }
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
        start_byte: node.start_byte(),
        end_byte: node.end_byte(),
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
