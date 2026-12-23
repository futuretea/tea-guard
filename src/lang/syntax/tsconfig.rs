use super::workspace::TsWorkspaceIndex;
use super::{join_rel_path, parent_dir};
use crate::config::{resolve_confined_file, resolve_confined_rel_path, TypeScriptLangConfig};
use crate::model::{normalize_rel_path, AppError};
use jsonc_parser::{parse_to_serde_value, ParseOptions};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_EXTENDS_DEPTH: usize = 8;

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
    pub(crate) workspace: TsWorkspaceIndex,
}

impl TsResolverConfig {
    pub fn load(
        repo_root: &Path,
        scanned_files: &HashSet<String>,
        cfg: &TypeScriptLangConfig,
    ) -> Result<Self, AppError> {
        let workspace = TsWorkspaceIndex::load(repo_root, scanned_files)?;
        if let Some(rel) = &cfg.tsconfig {
            let path = resolve_confined_rel_path(
                repo_root,
                rel,
                "languages.typescript.tsconfig",
            )?
            .ok_or_else(|| AppError::Config(format!("configured tsconfig not found: {rel}")))?;
            let mut visited = HashSet::new();
            let scope = load_tsconfig_chain(repo_root, &path, 0, &mut visited, true)?.finalize();
            return Ok(Self {
                explicit: Some(scope),
                scoped: Vec::new(),
                workspace,
            });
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
            let scope =
                load_tsconfig_chain(repo_root, &confined, 0, &mut visited, false)?.finalize();
            if scope.base_url.is_some() || !scope.aliases.is_empty() {
                scoped.push((dir, scope));
            }
        }
        scoped.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        Ok(Self {
            explicit: None,
            scoped,
            workspace,
        })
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
