use super::{join_rel_path, parent_dir};
use crate::config::resolve_confined_file;
use crate::model::{normalize_rel_path, AppError};
use globset::{GlobBuilder, GlobMatcher};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

const CONDITION_PRIORITY: &[&str] = &[
    "import",
    "module",
    "default",
    "require",
    "node",
    "browser",
    "development",
    "production",
    "types",
];

#[derive(Debug, Default, Clone)]
pub(crate) struct TsWorkspaceIndex {
    packages: Vec<WorkspacePackage>,
}

#[derive(Debug, Clone)]
struct WorkspacePackage {
    name: String,
    dir: String,
    exports: Option<ExportMap>,
    fallback_entries: Vec<String>,
}

#[derive(Debug, Clone)]
struct ExportMap {
    exact: BTreeMap<String, ExportTarget>,
    wildcards: Vec<WildcardExport>,
}

#[derive(Debug, Clone)]
struct WildcardExport {
    prefix: String,
    suffix: String,
    target: ExportTarget,
}

#[derive(Debug, Clone)]
enum ExportTarget {
    Denied,
    Paths(Vec<String>),
}

#[derive(Deserialize)]
struct PnpmWorkspaceFile {
    #[serde(default)]
    packages: Vec<String>,
}

impl TsWorkspaceIndex {
    pub(crate) fn load(
        repo_root: &Path,
        scanned_files: &HashSet<String>,
    ) -> Result<Self, AppError> {
        let patterns = load_workspace_patterns(repo_root)?;
        if patterns.is_empty() {
            return Ok(Self::default());
        }
        let (includes, excludes) = compile_workspace_globs(&patterns);
        if includes.is_empty() {
            return Ok(Self::default());
        }

        let mut pkg_dirs: Vec<String> = scanned_files
            .iter()
            .filter_map(|rel| {
                let norm = normalize_rel_path(rel);
                if norm == "package.json" || !norm.ends_with("/package.json") {
                    return None;
                }
                if norm.split('/').any(|s| s == "node_modules") {
                    return None;
                }
                let dir = parent_dir(&norm).to_string();
                let included = includes.iter().any(|m| m.is_match(&dir));
                let excluded = excludes.iter().any(|m| m.is_match(&dir));
                (included && !excluded).then_some(dir)
            })
            .collect();
        pkg_dirs.sort();
        pkg_dirs.dedup();

        let mut packages = Vec::new();
        for dir in pkg_dirs {
            let candidate = repo_root.join(&dir).join("package.json");
            let Some(confined) = resolve_confined_file(repo_root, &candidate, "package.json")?
            else {
                continue;
            };
            if let Some(pkg) = parse_member_package(&dir, &confined) {
                packages.push(pkg);
            }
        }
        packages.sort_by(|a, b| b.name.len().cmp(&a.name.len()).then_with(|| a.name.cmp(&b.name)));
        Ok(Self { packages })
    }

    pub(crate) fn resolve(
        &self,
        raw: &str,
        scanned: &HashSet<String>,
        probe: fn(&str, &HashSet<String>) -> Option<String>,
    ) -> Option<String> {
        if self.packages.is_empty() {
            return None;
        }
        for pkg in &self.packages {
            let subpath = if raw == pkg.name {
                ".".to_string()
            } else if let Some(rest) = raw
                .strip_prefix(&pkg.name)
                .and_then(|s| s.strip_prefix('/'))
            {
                format!("./{rest}")
            } else {
                continue;
            };
            if let Some(found) = resolve_in_package(pkg, &subpath, scanned, probe) {
                return Some(found);
            }
        }
        None
    }
}

fn load_workspace_patterns(repo_root: &Path) -> Result<Vec<String>, AppError> {
    let mut patterns = Vec::new();
    if let Some(pnpm) =
        resolve_confined_file(repo_root, &repo_root.join("pnpm-workspace.yaml"), "pnpm-workspace.yaml")?
    {
        if let Ok(text) = fs::read_to_string(&pnpm) {
            if let Ok(parsed) = serde_saphyr::from_str::<PnpmWorkspaceFile>(&text) {
                patterns.extend(parsed.packages);
            }
        }
    }
    if let Some(pkg) =
        resolve_confined_file(repo_root, &repo_root.join("package.json"), "package.json")?
    {
        if let Ok(text) = fs::read_to_string(&pkg) {
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                patterns.extend(extract_pkg_workspaces(&val));
            }
        }
    }
    Ok(patterns)
}

fn extract_pkg_workspaces(val: &Value) -> Vec<String> {
    let arr = val
        .get("workspaces")
        .and_then(|w| w.as_array().or_else(|| w.get("packages").and_then(Value::as_array)));
    arr.map(|list| {
        list.iter()
            .filter_map(Value::as_str)
            .map(ToString::to_string)
            .collect()
    })
    .unwrap_or_default()
}

fn compile_workspace_globs(patterns: &[String]) -> (Vec<GlobMatcher>, Vec<GlobMatcher>) {
    let mut includes = Vec::new();
    let mut excludes = Vec::new();
    for raw in patterns {
        let trimmed = raw.trim();
        let (negated, body) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        let norm = normalize_rel_path(body);
        if norm.is_empty() {
            continue;
        }
        if let Ok(glob) = GlobBuilder::new(&norm).literal_separator(true).build() {
            if negated {
                excludes.push(glob.compile_matcher());
            } else {
                includes.push(glob.compile_matcher());
            }
        }
    }
    (includes, excludes)
}

fn parse_member_package(dir: &str, manifest_path: &Path) -> Option<WorkspacePackage> {
    let text = fs::read_to_string(manifest_path).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    let name = val.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let exports = val.get("exports").map(parse_export_map);
    let mut fallback_entries = Vec::new();
    for key in ["module", "main", "types", "typings"] {
        if let Some(s) = val.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                fallback_entries.push(trimmed.to_string());
            }
        }
    }
    Some(WorkspacePackage {
        name: name.to_string(),
        dir: dir.to_string(),
        exports,
        fallback_entries,
    })
}

fn parse_export_map(val: &Value) -> ExportMap {
    let mut exact = BTreeMap::new();
    let mut wildcards = Vec::new();

    match val {
        Value::Object(map) => {
            let is_subpath_map = map.keys().any(|k| k == "." || k.starts_with("./"));
            if is_subpath_map {
                for (k, v) in map {
                    if k != "." && !k.starts_with("./") {
                        continue;
                    }
                    let target = parse_export_target(v);
                    if let Some(star) = k.find('*') {
                        wildcards.push(WildcardExport {
                            prefix: k[..star].to_string(),
                            suffix: k[star + 1..].to_string(),
                            target,
                        });
                    } else {
                        exact.insert(k.clone(), target);
                    }
                }
            } else {
                exact.insert(".".to_string(), parse_export_target(val));
            }
        }
        _ => {
            exact.insert(".".to_string(), parse_export_target(val));
        }
    }

    wildcards.sort_by(|a, b| {
        b.prefix
            .len()
            .cmp(&a.prefix.len())
            .then_with(|| b.suffix.len().cmp(&a.suffix.len()))
            .then_with(|| a.prefix.cmp(&b.prefix))
    });
    ExportMap { exact, wildcards }
}

fn parse_export_target(val: &Value) -> ExportTarget {
    if val.is_null() {
        return ExportTarget::Denied;
    }
    let mut paths = Vec::new();
    collect_export_paths(val, &mut paths);
    ExportTarget::Paths(paths)
}

fn collect_export_paths(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) => {
            if !s.is_empty() && !out.iter().any(|p| p == s) {
                out.push(s.clone());
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_export_paths(item, out);
            }
        }
        Value::Object(map) => {
            for &cond in CONDITION_PRIORITY {
                if let Some(v) = map.get(cond) {
                    collect_export_paths(v, out);
                }
            }
            let mut rest: Vec<&String> = map
                .keys()
                .filter(|k| !CONDITION_PRIORITY.contains(&k.as_str()))
                .collect();
            rest.sort();
            for k in rest {
                if let Some(v) = map.get(k) {
                    collect_export_paths(v, out);
                }
            }
        }
        _ => {}
    }
}

fn resolve_in_package(
    pkg: &WorkspacePackage,
    subpath: &str,
    scanned: &HashSet<String>,
    probe: fn(&str, &HashSet<String>) -> Option<String>,
) -> Option<String> {
    if let Some(exports) = &pkg.exports {
        if let Some(target) = exports.exact.get(subpath) {
            return match_export_target(&pkg.dir, target, None, scanned, probe);
        }
        for wc in &exports.wildcards {
            if subpath.len() >= wc.prefix.len() + wc.suffix.len()
                && subpath.starts_with(&wc.prefix)
                && subpath.ends_with(&wc.suffix)
            {
                let capture = &subpath[wc.prefix.len()..subpath.len() - wc.suffix.len()];
                return match_export_target(&pkg.dir, &wc.target, Some(capture), scanned, probe);
            }
        }
        return None;
    }

    if subpath == "." {
        for entry in &pkg.fallback_entries {
            if let Some(found) = join_rel_path(&pkg.dir, entry).and_then(|c| probe(&c, scanned)) {
                return Some(found);
            }
        }
        return probe(&pkg.dir, scanned);
    }

    let rel = subpath.strip_prefix("./").unwrap_or(subpath);
    join_rel_path(&pkg.dir, rel).and_then(|c| probe(&c, scanned))
}

fn match_export_target(
    pkg_dir: &str,
    target: &ExportTarget,
    capture: Option<&str>,
    scanned: &HashSet<String>,
    probe: fn(&str, &HashSet<String>) -> Option<String>,
) -> Option<String> {
    let ExportTarget::Paths(candidates) = target else {
        return None;
    };
    let mut dts_fallback = None;
    for cand in candidates {
        let expanded = match capture {
            Some(cap) => cand.replace('*', cap),
            None => cand.clone(),
        };
        if let Some(found) = join_rel_path(pkg_dir, &expanded).and_then(|j| probe(&j, scanned)) {
            if !found.ends_with(".d.ts") {
                return Some(found);
            }
            if dts_fallback.is_none() {
                dts_fallback = Some(found);
            }
        }
    }
    dts_fallback
}
