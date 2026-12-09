use crate::config::{resolve_confined_file, resolve_confined_rel_path, TypeScriptLangConfig};
use crate::model::{normalize_rel_path, AppError, CommentLine, Language};
use jsonc_parser::{parse_to_serde_value, ParseOptions};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Parser, Tree};

const MAX_EXTENDS_DEPTH: usize = 8;

/// Parse source text once using the bundled Tree-sitter grammar for `lang`.
pub fn parse_tree(lang: Language, content: &str) -> Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&super::tree_sitter_language(lang))
        .expect("bundled tree-sitter grammar should load");
    parser
        .parse(content, None)
        .expect("tree-sitter parse should produce a syntax tree")
}

/// Safely extract UTF-8 slice for a syntax node.
pub fn node_text<'a>(node: Node<'_>, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or("")
}

pub fn has_direct_token(node: Node<'_>, token: &str) -> bool {
    (0..node.child_count())
        .filter_map(|i| node.child(i))
        .any(|c| c.kind() == token)
}

pub fn find_child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    (0..node.child_count())
        .filter_map(|i| node.child(i))
        .find(|c| c.kind() == kind)
}

/// Return repository-relative parent directory (empty string if at repo root).
pub fn parent_dir(rel_path: &str) -> &str {
    match rel_path.rfind('/') {
        Some(idx) => &rel_path[..idx],
        None => "",
    }
}

/// Join a repo-relative directory with a relative path, normalizing `.` and `..`.
/// Returns `None` if `..` escapes above repository root.
pub fn join_rel_path(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base_dir
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let normalized = rel.replace('\\', "/");
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop()?;
        } else {
            parts.push(seg);
        }
    }
    Some(parts.join("/"))
}

/// Strip matching surrounding quotes (`"`, `'`, `` ` ``) from a string literal.
pub fn unquote_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'"' && last == b'"')
            || (first == b'\'' && last == b'\'')
            || (first == b'`' && last == b'`')
        {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    trimmed.to_string()
}

/// Extract all comment lines from a Tree-sitter CST with inline detection.
pub fn extract_comments(root: Node<'_>, src: &str) -> Vec<CommentLine> {
    let mut comments = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if matches!(node.kind(), "comment" | "line_comment" | "block_comment") {
            let start_row = node.start_position().row;
            let first_inline = has_code_before_on_line(src, node.start_byte());
            for (offset, line_text) in node_text(node, src).lines().enumerate() {
                comments.push(CommentLine {
                    line: start_row + 1 + offset,
                    text: line_text.to_string(),
                    is_inline: offset == 0 && first_inline,
                });
            }
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    comments
}

fn has_code_before_on_line(src: &str, byte_idx: usize) -> bool {
    let prefix = &src[..byte_idx.min(src.len())];
    let line_start = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
    prefix[line_start..].chars().any(|c| !c.is_whitespace())
}

/// Count cyclomatic complexity (`1 + branch_nodes`) inside a function node.
pub fn count_cyclomatic<F>(fn_node: Node<'_>, src: &str, is_branch: F) -> usize
where
    F: Fn(Node<'_>, &str) -> bool,
{
    let mut complexity = 1usize;
    let mut stack = vec![fn_node];
    while let Some(node) = stack.pop() {
        if node.id() != fn_node.id() && is_branch(node, src) {
            complexity += 1;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    complexity
}

#[derive(Debug, Clone)]
pub(crate) struct TsPathAlias {
    pub prefix: String,
    pub suffix: String,
    pub has_wildcard: bool,
    pub targets: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct TsScopeConfig {
    pub base_url: Option<String>,
    pub aliases: Vec<TsPathAlias>,
}

impl TsScopeConfig {
    pub fn match_alias(&self, raw: &str) -> Option<&TsPathAlias> {
        self.aliases.iter().find(|a| {
            if a.has_wildcard {
                raw.len() >= a.prefix.len() + a.suffix.len()
                    && raw.starts_with(&a.prefix)
                    && raw.ends_with(&a.suffix)
            } else {
                raw == a.prefix
            }
        })
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct TsResolverConfig {
    explicit: Option<TsScopeConfig>,
    /// Auto-discovered tsconfig scopes as `(dir_prefix, config)`, sorted longest prefix first.
    scoped: Vec<(String, TsScopeConfig)>,
}

impl TsResolverConfig {
    pub fn load(
        repo_root: &Path,
        scanned_files: &HashSet<String>,
        cfg: &TypeScriptLangConfig,
    ) -> Result<Self, AppError> {
        if let Some(rel) = &cfg.tsconfig {
            let path = resolve_confined_rel_path(
                repo_root,
                rel,
                "languages.typescript.tsconfig",
            )?
            .ok_or_else(|| AppError::Config(format!("configured tsconfig not found: {rel}")))?;
            let mut visited = HashSet::new();
            let scope = load_tsconfig_chain(repo_root, &path, 0, &mut visited, true)?.finalize();
            return Ok(Self { explicit: Some(scope), scoped: Vec::new() });
        }

        let mut by_dir: std::collections::BTreeMap<String, (bool, PathBuf)> =
            std::collections::BTreeMap::new();
        for rel in scanned_files {
            let fname = rel.rsplit('/').next().unwrap_or(rel);
            let is_ts = fname == "tsconfig.json";
            if !is_ts && fname != "jsconfig.json" {
                continue;
            }
            let dir = parent_dir(rel).to_string();
            if is_ts || !by_dir.contains_key(&dir) {
                by_dir.insert(dir, (is_ts, repo_root.join(rel)));
            }
        }
        if !by_dir.contains_key("") {
            for (name, is_ts) in [("tsconfig.json", true), ("jsconfig.json", false)] {
                if let Some(p) = resolve_confined_file(repo_root, &repo_root.join(name), name)? {
                    by_dir.insert(String::new(), (is_ts, p));
                    break;
                }
            }
        }

        let mut scoped = Vec::new();
        for (dir, (_, candidate)) in by_dir {
            let Some(confined) = resolve_confined_file(repo_root, &candidate, "tsconfig.json")?
            else {
                continue;
            };
            let mut visited = HashSet::new();
            let scope = load_tsconfig_chain(repo_root, &confined, 0, &mut visited, false)?.finalize();
            if scope.base_url.is_some() || !scope.aliases.is_empty() {
                scoped.push((dir, scope));
            }
        }
        scoped.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        Ok(Self { explicit: None, scoped })
    }

    pub fn for_file(&self, from_file: &str) -> Option<&TsScopeConfig> {
        if let Some(exp) = &self.explicit {
            return Some(exp);
        }
        let norm = normalize_rel_path(from_file);
        self.scoped.iter().find_map(|(dir, scope)| {
            if dir.is_empty() || norm == *dir || norm.starts_with(&format!("{dir}/")) {
                Some(scope)
            } else {
                None
            }
        })
    }
}

#[derive(Default)]
struct RawTsConfig {
    base_url: Option<String>,
    paths_dir: Option<String>,
    raw_paths: Vec<(String, Vec<String>)>,
}

impl RawTsConfig {
    fn finalize(self) -> TsScopeConfig {
        let base_for_paths = self.base_url.clone().or(self.paths_dir).unwrap_or_default();
        let mut aliases: Vec<TsPathAlias> = self
            .raw_paths
            .into_iter()
            .map(|(pattern, targets)| {
                let norm = targets
                    .into_iter()
                    .filter_map(|t| join_rel_path(&base_for_paths, &t))
                    .collect();
                match pattern.find('*') {
                    Some(star) => TsPathAlias {
                        prefix: pattern[..star].to_string(),
                        suffix: pattern[star + 1..].to_string(),
                        has_wildcard: true,
                        targets: norm,
                    },
                    None => TsPathAlias {
                        prefix: pattern,
                        suffix: String::new(),
                        has_wildcard: false,
                        targets: norm,
                    },
                }
            })
            .collect();
        aliases.sort_by(|a, b| {
            b.prefix
                .len()
                .cmp(&a.prefix.len())
                .then_with(|| a.prefix.cmp(&b.prefix))
        });
        TsScopeConfig {
            base_url: self.base_url,
            aliases,
        }
    }
}

fn load_tsconfig_chain(
    repo_root: &Path,
    path: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    strict: bool,
) -> Result<RawTsConfig, AppError> {
    if depth > MAX_EXTENDS_DEPTH {
        return Ok(RawTsConfig::default());
    }
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canon) {
        return Ok(RawTsConfig::default());
    }
    let Some(parsed) = parse_jsonc_file(path, strict)? else {
        return Ok(RawTsConfig::default());
    };
    let canon_root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let cfg_dir_abs = path.parent().unwrap_or(&canon_root);
    let cfg_dir_rel = cfg_dir_abs
        .strip_prefix(&canon_root)
        .ok()
        .and_then(|p| p.to_str())
        .map(normalize_rel_path)
        .unwrap_or_default();

    let mut acc = merge_extends(repo_root, cfg_dir_abs, &parsed, depth, visited)?;
    apply_compiler_options(&parsed, &cfg_dir_rel, &mut acc);
    Ok(acc)
}

fn parse_jsonc_file(path: &Path, strict: bool) -> Result<Option<Value>, AppError> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(err) if strict => {
            return Err(AppError::Config(format!(
                "failed to read tsconfig {}: {err}",
                path.display()
            )));
        }
        Err(_) => return Ok(None),
    };
    match parse_to_serde_value::<Value>(&content, &ParseOptions::default()) {
        Ok(v) => Ok(Some(v)),
        Err(err) if strict => Err(AppError::Config(format!(
            "invalid tsconfig JSONC {}: {err}",
            path.display()
        ))),
        Err(_) => Ok(None),
    }
}

fn merge_extends(
    repo_root: &Path,
    cfg_dir_abs: &Path,
    parsed: &Value,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
) -> Result<RawTsConfig, AppError> {
    let mut acc = RawTsConfig::default();
    let specs: Vec<&str> = match parsed.get("extends") {
        Some(Value::String(s)) => vec![s.as_str()],
        Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for spec in specs {
        if let Some(parent_path) = resolve_extends_path(repo_root, cfg_dir_abs, spec)? {
            let parent = load_tsconfig_chain(repo_root, &parent_path, depth + 1, visited, false)?;
            if parent.base_url.is_some() {
                acc.base_url = parent.base_url;
            }
            if !parent.raw_paths.is_empty() {
                acc.paths_dir = parent.paths_dir;
                acc.raw_paths = parent.raw_paths;
            }
        }
    }
    Ok(acc)
}

fn apply_compiler_options(parsed: &Value, cfg_dir_rel: &str, acc: &mut RawTsConfig) {
    let Some(co) = parsed.get("compilerOptions").and_then(Value::as_object) else {
        return;
    };
    if let Some(bu) = co.get("baseUrl").and_then(Value::as_str) {
        if let Some(resolved) = join_rel_path(cfg_dir_rel, bu) {
            acc.base_url = Some(resolved);
        }
    }
    if let Some(paths_obj) = co.get("paths").and_then(Value::as_object) {
        let entries: Vec<(String, Vec<String>)> = paths_obj
            .iter()
            .filter_map(|(k, v)| {
                let targets: Vec<String> = v
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect();
                (!targets.is_empty()).then(|| (k.clone(), targets))
            })
            .collect();
        acc.paths_dir = Some(cfg_dir_rel.to_string());
        acc.raw_paths = entries;
    }
}

fn resolve_extends_path(
    repo_root: &Path,
    base_dir: &Path,
    spec: &str,
) -> Result<Option<PathBuf>, AppError> {
    if !spec.starts_with('.') {
        return Ok(None);
    }
    let direct = base_dir.join(spec);
    if let Some(confined) = resolve_confined_file(repo_root, &direct, "tsconfig extends")? {
        return Ok(Some(confined));
    }
    let with_json = base_dir.join(format!("{spec}.json"));
    resolve_confined_file(repo_root, &with_json, "tsconfig extends")
}
