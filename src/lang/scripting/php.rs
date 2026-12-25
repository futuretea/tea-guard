use crate::config::{resolve_confined_file, SourceRootsLangConfig};
use crate::lang::syntax::{
    count_cyclomatic, extract_comments, find_child_by_kind, join_rel_path, node_text, parent_dir,
    parse_tree, unquote_string, ParsedFile,
};
use crate::model::{
    normalize_rel_path, AppError, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct PhpResolverConfig {
    /// PSR-4 namespace prefix (with trailing `\`) -> repository-relative directories, longest first.
    psr4: Vec<(String, Vec<String>)>,
    /// Declared `Namespace\Type` -> repository-relative `.php` file.
    fqn_to_file: BTreeMap<String, String>,
    /// Declared `Namespace` -> sorted unique parent directories.
    namespace_to_dirs: BTreeMap<String, Vec<String>>,
    source_roots: Vec<String>,
}

impl PhpResolverConfig {
    pub fn load(
        repo_root: &Path,
        files: &[FileSnapshot],
        cfg: &SourceRootsLangConfig,
    ) -> Result<Self, AppError> {
        let psr4 = load_composer_psr4(repo_root)?;
        let mut fqn_to_file = BTreeMap::new();
        let mut ns_dirs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for f in files {
            let norm = normalize_rel_path(&f.rel_path);
            if Language::from_path(&norm) != Some(Language::Php) {
                continue;
            }
            let dir = parent_dir(&norm);
            let dir_key = if dir.is_empty() { ".".to_string() } else { dir.to_string() };
            let (ns, types) = scan_php_declarations(&f.content);
            if let Some(ref ns_name) = ns {
                ns_dirs.entry(ns_name.clone()).or_default().insert(dir_key);
            }
            for fqn in types {
                fqn_to_file.entry(fqn).or_insert_with(|| norm.clone());
            }
        }

        let source_roots = if cfg.source_roots.is_empty() {
            vec![String::new(), "src".to_string(), "app".to_string()]
        } else {
            cfg.source_roots
                .iter()
                .map(|r| normalize_rel_path(r))
                .collect()
        };
        let namespace_to_dirs = ns_dirs
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        Ok(Self {
            psr4,
            fqn_to_file,
            namespace_to_dirs,
            source_roots,
        })
    }

    fn probe_fqn(&self, fqn: &str, scanned: &HashSet<String>) -> Option<String> {
        let clean = fqn.trim_start_matches('\\');
        if let Some(found) = self.fqn_to_file.get(clean) {
            return Some(found.clone());
        }
        for (prefix, dirs) in &self.psr4 {
            if let Some(rest) = clean.strip_prefix(prefix.as_str()) {
                let rel = format!("{}.php", rest.replace('\\', "/"));
                for dir in dirs {
                    let cand = if dir.is_empty() { rel.clone() } else { format!("{dir}/{rel}") };
                    if scanned.contains(&cand) {
                        return Some(cand);
                    }
                }
            }
        }
        let rel = format!("{}.php", clean.replace('\\', "/"));
        for root in &self.source_roots {
            let cand = if root.is_empty() { rel.clone() } else { format!("{root}/{rel}") };
            if scanned.contains(&cand) {
                return Some(cand);
            }
        }
        None
    }
}

fn load_composer_psr4(repo_root: &Path) -> Result<Vec<(String, Vec<String>)>, AppError> {
    let Some(composer_path) =
        resolve_confined_file(repo_root, &repo_root.join("composer.json"), "composer.json")?
    else {
        return Ok(Vec::new());
    };
    let Ok(raw) = fs::read_to_string(&composer_path) else {
        return Ok(Vec::new());
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return Ok(Vec::new());
    };
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    for section in ["autoload", "autoload-dev"] {
        let Some(psr4) = json
            .get(section)
            .and_then(|s| s.get("psr-4"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for (prefix, val) in psr4 {
            let dirs: Vec<String> = match val {
                Value::String(s) => vec![normalize_rel_path(s)],
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(normalize_rel_path)
                    .collect(),
                _ => Vec::new(),
            };
            if !dirs.is_empty() {
                let norm_prefix = prefix.trim_start_matches('\\').to_string();
                entries.push((norm_prefix, dirs));
            }
        }
    }
    entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    Ok(entries)
}

const PHP_TYPE_MODIFIERS: &[&str] = &["final", "abstract", "readonly"];

fn scan_php_declarations(content: &str) -> (Option<String>, Vec<String>) {
    let mut ns: Option<String> = None;
    let mut types = Vec::new();
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*') {
            continue;
        }
        if ns.is_none() {
            if let Some(rest) = trimmed.strip_prefix("namespace") {
                if rest.starts_with(char::is_whitespace) {
                    let name = rest
                        .split([';', '{'])
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_start_matches('\\');
                    if !name.is_empty() {
                        ns = Some(name.to_string());
                        continue;
                    }
                }
            }
        }
        if let Some(name) = parse_php_type_name(trimmed) {
            let fqn = match ns {
                Some(ref p) => format!("{p}\\{name}"),
                None => name,
            };
            types.push(fqn);
        }
    }
    (ns, types)
}

fn parse_php_type_name(trimmed: &str) -> Option<String> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        if matches!(tok, "class" | "interface" | "trait" | "enum") {
            let raw = tokens.get(idx + 1)?;
            let name: String = raw
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            return (!name.is_empty()).then_some(name);
        }
        if !PHP_TYPE_MODIFIERS.contains(&tok) {
            return None;
        }
    }
    None
}

pub(crate) fn parse_file(
    file: &FileSnapshot,
    lang: Language,
    php: &PhpResolverConfig,
    scanned: &HashSet<String>,
) -> ParsedFile {
    let tree = parse_tree(lang, &file.content);
    let root = tree.root_node();
    let (imports, unresolved_imports) = extract_imports(root, file, php, scanned);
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
        let is_func = node.kind() == "function_definition"
            || (node.kind() == "method_declaration" && node.child_by_field_name("body").is_some());
        if is_func {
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
                cyclomatic: count_cyclomatic(node, src, is_php_branch),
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

fn is_php_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "else_if_clause"
        | "for_statement"
        | "foreach_statement"
        | "while_statement"
        | "do_statement"
        | "catch_clause"
        | "case_statement"
        | "match_conditional_expression"
        | "conditional_expression" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| {
                matches!(
                    node_text(op, src).to_ascii_lowercase().as_str(),
                    "&&" | "||" | "and" | "or" | "??"
                )
            })
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    php: &PhpResolverConfig,
    scanned: &HashSet<String>,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let dir = parent_dir(&from);
    let own_dir = if dir.is_empty() { ".".to_string() } else { dir.to_string() };
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        match node.kind() {
            "namespace_use_declaration" => {
                handle_use_decl(node, src, &from, &own_dir, php, scanned, &mut edges);
                continue;
            }
            "require_expression"
            | "require_once_expression"
            | "include_expression"
            | "include_once_expression" => {
                handle_php_include(node, src, &from, scanned, &mut edges, &mut unresolved);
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
fn handle_use_decl(
    node: Node<'_>,
    src: &str,
    from: &str,
    own_dir: &str,
    php: &PhpResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
) {
    let line = node.start_position().row + 1;
    let prefix = find_child_by_kind(node, "namespace_name")
        .map(|n| node_text(n, src).trim().trim_matches('\\').to_string())
        .unwrap_or_default();
    let container = node.child_by_field_name("body").unwrap_or(node);
    for i in 0..container.named_child_count() {
        let Some(clause) = container.named_child(i) else { continue };
        if clause.kind() == "namespace_use_clause" {
            emit_php_use_clause(clause, &prefix, line, src, from, own_dir, php, scanned, edges);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_php_use_clause(
    clause: Node<'_>,
    prefix: &str,
    line: usize,
    src: &str,
    from: &str,
    own_dir: &str,
    php: &PhpResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
) {
    let Some(name_node) = find_use_clause_name(clause) else {
        return;
    };
    let part = node_text(name_node, src).trim().trim_start_matches('\\');
    let fqn = if prefix.is_empty() {
        part.to_string()
    } else {
        format!("{prefix}\\{part}")
    };
    if fqn.is_empty() {
        return;
    }
    let symbols = fqn
        .rsplit('\\')
        .next()
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    if let Some(found) = php.probe_fqn(&fqn, scanned) {
        if found != from {
            edges.push(make_php_edge(from, ImportTarget::InternalFile(found), fqn, line, symbols, false));
        }
        return;
    }
    if let Some(dirs) = php.namespace_to_dirs.get(&fqn) {
        for d in dirs.iter().filter(|d| d.as_str() != own_dir) {
            edges.push(make_php_edge(
                from,
                ImportTarget::InternalPackage(d.clone()),
                fqn.clone(),
                line,
                symbols.clone(),
                false,
            ));
        }
        return;
    }
    edges.push(make_php_edge(from, ImportTarget::External(fqn.clone()), fqn, line, symbols, false));
}

fn find_use_clause_name(clause: Node<'_>) -> Option<Node<'_>> {
    for i in 0..clause.child_count() {
        if clause.field_name_for_child(i as u32) == Some("alias") {
            continue;
        }
        let Some(child) = clause.child(i) else { continue };
        if matches!(child.kind(), "qualified_name" | "name") {
            return Some(child);
        }
    }
    None
}

fn handle_php_include(
    node: Node<'_>,
    src: &str,
    from: &str,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let line = node.start_position().row + 1;
    let arg = (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .find(|c| c.kind() != "comment");
    let Some(spec) = arg.and_then(|a| extract_php_static_string(a, src)) else {
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: node_text(arg.unwrap_or(node), src).trim().to_string(),
            reason: "php dynamic require/include".to_string(),
        });
        return;
    };
    if spec.is_empty() {
        return;
    }
    let is_parent = spec.starts_with("../") || spec == "..";
    let resolved = join_rel_path(parent_dir(from), &spec)
        .filter(|c| scanned.contains(c))
        .or_else(|| {
            let norm = normalize_rel_path(&spec);
            scanned.contains(&norm).then_some(norm)
        });
    match resolved {
        Some(found) if found == from => {}
        Some(found) => {
            edges.push(make_php_edge(from, ImportTarget::InternalFile(found), spec, line, Vec::new(), is_parent));
        }
        None if spec.starts_with("./") || is_parent => {
            unresolved.push(UnresolvedImport {
                file: from.to_string(),
                line,
                specifier: spec,
                reason: "unresolved php relative include".to_string(),
            });
        }
        None => {
            edges.push(make_php_edge(from, ImportTarget::External(spec.clone()), spec, line, Vec::new(), is_parent));
        }
    }
}

fn extract_php_static_string(node: Node<'_>, src: &str) -> Option<String> {
    match node.kind() {
        "string" => Some(unquote_string(node_text(node, src))),
        "encapsed_string" => {
            let has_interp = (0..node.named_child_count())
                .filter_map(|i| node.named_child(i))
                .any(|c| c.kind() != "string_content" && c.kind() != "escape_sequence");
            (!has_interp).then(|| unquote_string(node_text(node, src)))
        }
        "parenthesized_expression" => node
            .named_child(0)
            .and_then(|inner| extract_php_static_string(inner, src)),
        _ => None,
    }
}

fn make_php_edge(
    from: &str,
    target: ImportTarget,
    raw_specifier: String,
    line: usize,
    symbols: Vec<String>,
    is_relative_parent: bool,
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
        is_relative_parent,
    }
}
