use crate::config::WorkspaceDepsConfig;
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, EngineKind, FileSnapshot,
};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use toml::Value as TomlValue;

const JS_DEP_FIELDS: &[&str] = &["dependencies", "devDependencies", "optionalDependencies"];
const CARGO_DEP_FIELDS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

pub fn run_workspace_deps(
    cfg: &WorkspaceDepsConfig,
    files: &[FileSnapshot],
    config_file: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let exclude = compile_exclude_set(&cfg.exclude_workspaces)?;
    let allow_set: HashSet<&str> = cfg.allowlist.iter().map(String::as_str).collect();
    let mut used_allow: HashSet<String> = HashSet::new();
    let file_map: HashMap<String, &FileSnapshot> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .collect();

    let mut diags = Vec::new();
    check_js_workspaces(cfg, &file_map, &exclude, &allow_set, &mut used_allow, &mut diags);
    check_cargo_workspaces(cfg, &file_map, &exclude, &allow_set, &mut used_allow, &mut diags);
    emit_stale_allowlist(cfg, &used_allow, config_file, &mut diags);
    sort_diagnostics(&mut diags);
    Ok(diags)
}

#[derive(Debug, Clone)]
struct DepDecl {
    ws_dir: String,
    manifest: String,
    field: String,
    raw_spec: String,
    resolved_spec: Option<String>,
    uses_shared: bool,
}

#[derive(Deserialize, Default)]
struct PnpmWorkspaceManifest {
    #[serde(default)]
    packages: Vec<String>,
    #[serde(default)]
    catalog: BTreeMap<String, String>,
    #[serde(default)]
    catalogs: BTreeMap<String, BTreeMap<String, String>>,
}

fn check_js_workspaces(
    cfg: &WorkspaceDepsConfig,
    file_map: &HashMap<String, &FileSnapshot>,
    exclude: &GlobSet,
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let pnpm = file_map
        .get("pnpm-workspace.yaml")
        .and_then(|f| serde_saphyr::from_str::<PnpmWorkspaceManifest>(&f.content).ok());
    let root_pkg = file_map
        .get("package.json")
        .and_then(|f| serde_json::from_str::<JsonValue>(&f.content).ok());

    let pnpm_patterns: Vec<String> = pnpm.as_ref().map(|p| p.packages.clone()).unwrap_or_default();
    let patterns = if !pnpm_patterns.is_empty() {
        pnpm_patterns
    } else if let Some(ref root_val) = root_pkg {
        extract_pkg_workspaces(root_val)
    } else {
        Vec::new()
    };
    if patterns.is_empty() {
        return;
    }

    let manifests = collect_js_workspace_manifests(&patterns, root_pkg, file_map, exclude);
    let empty_cat = BTreeMap::new();
    let empty_cats = BTreeMap::new();
    let catalog = pnpm.as_ref().map_or(&empty_cat, |p| &p.catalog);
    let catalogs = pnpm.as_ref().map_or(&empty_cats, |p| &p.catalogs);
    let has_catalog = !catalog.is_empty() || !catalogs.is_empty();
    if manifests.len() < 2 && !has_catalog {
        return;
    }

    let mut by_dep: BTreeMap<String, Vec<DepDecl>> = BTreeMap::new();
    for (ws_dir, manifest, val) in &manifests {
        collect_js_manifest_deps(ws_dir, manifest, val, catalog, catalogs, &mut by_dep);
    }

    let in_catalog = |name: &str| {
        catalog.contains_key(name) || catalogs.values().any(|c| c.contains_key(name))
    };
    evaluate_dep_groups(
        cfg, "js", "\"catalog:\"", has_catalog, &in_catalog, &by_dep, allow_set, used_allow, diags,
    );
}

fn collect_js_workspace_manifests(
    patterns: &[String],
    root_pkg: Option<JsonValue>,
    file_map: &HashMap<String, &FileSnapshot>,
    exclude: &GlobSet,
) -> Vec<(String, String, JsonValue)> {
    let rules = compile_member_rules(patterns);
    let mut manifests = Vec::new();
    if let Some(root_val) = root_pkg {
        if !exclude.is_match(".") {
            manifests.push((".".to_string(), "package.json".to_string(), root_val));
        }
    }
    for (rel, snap) in file_map {
        if !rel.ends_with("/package.json") || rel.split('/').any(|s| s == "node_modules") {
            continue;
        }
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        if !dir.is_empty() && !exclude.is_match(dir) && matches_member_rules(&rules, dir) {
            if let Ok(val) = serde_json::from_str::<JsonValue>(&snap.content) {
                manifests.push((dir.to_string(), rel.clone(), val));
            }
        }
    }
    manifests.sort_by(|a, b| a.1.cmp(&b.1));
    manifests
}

fn collect_js_manifest_deps(
    ws_dir: &str,
    manifest: &str,
    val: &JsonValue,
    catalog: &BTreeMap<String, String>,
    catalogs: &BTreeMap<String, BTreeMap<String, String>>,
    by_dep: &mut BTreeMap<String, Vec<DepDecl>>,
) {
    for &field in JS_DEP_FIELDS {
        let Some(obj) = val.get(field).and_then(JsonValue::as_object) else { continue };
        for (name, spec_val) in obj {
            let Some(raw) = spec_val.as_str() else { continue };
            if raw.starts_with("workspace:") || raw.starts_with("link:") || raw.starts_with("file:") {
                continue;
            }
            let (uses_shared, resolved) = if let Some(cat_name) = raw.strip_prefix("catalog:") {
                let ver = if cat_name.is_empty() || cat_name == "default" {
                    catalog
                        .get(name)
                        .or_else(|| catalogs.get("default").and_then(|m| m.get(name)))
                        .cloned()
                } else {
                    catalogs.get(cat_name).and_then(|m| m.get(name)).cloned()
                };
                (true, Some(ver.unwrap_or_else(|| raw.to_string())))
            } else {
                (false, Some(raw.to_string()))
            };
            by_dep.entry(name.clone()).or_default().push(DepDecl {
                ws_dir: ws_dir.to_string(),
                manifest: manifest.to_string(),
                field: field.to_string(),
                raw_spec: raw.to_string(),
                resolved_spec: resolved,
                uses_shared,
            });
        }
    }
}

fn check_cargo_workspaces(
    cfg: &WorkspaceDepsConfig,
    file_map: &HashMap<String, &FileSnapshot>,
    exclude: &GlobSet,
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(root_snap) = file_map.get("Cargo.toml") else { return };
    let Ok(root_val) = toml::from_str::<TomlValue>(&root_snap.content) else { return };
    let Some(ws_tbl) = root_val.get("workspace").and_then(TomlValue::as_table) else { return };

    let members = extract_toml_str_array(ws_tbl.get("members"));
    let ws_excludes = extract_toml_str_array(ws_tbl.get("exclude"));
    if members.is_empty() {
        return;
    }
    let (ws_by_key, ws_by_pkg) = extract_cargo_workspace_deps(ws_tbl.get("dependencies"));
    let member_globs = compile_exact_globs(&members);
    let ws_excl_norms: Vec<String> = ws_excludes
        .iter()
        .map(|s| normalize_rel_path(s.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    let ws_excl_globs = compile_exact_globs(&ws_excl_norms);

    let mut manifests: Vec<(String, String, TomlValue)> = Vec::new();
    if root_val.get("package").is_some() && !exclude.is_match(".") {
        manifests.push((".".to_string(), "Cargo.toml".to_string(), root_val));
    }
    for (rel, snap) in file_map {
        if !rel.ends_with("/Cargo.toml") {
            continue;
        }
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let excluded_ws = ws_excl_globs.iter().any(|m| m.is_match(dir))
            || ws_excl_norms.iter().any(|p| dir == p || dir.starts_with(&format!("{p}/")));
        if dir.is_empty() || exclude.is_match(dir) || excluded_ws {
            continue;
        }
        if member_globs.iter().any(|m| m.is_match(dir)) {
            if let Ok(val) = toml::from_str::<TomlValue>(&snap.content) {
                manifests.push((dir.to_string(), rel.clone(), val));
            }
        }
    }
    manifests.sort_by(|a, b| a.1.cmp(&b.1));

    let mut by_dep: BTreeMap<String, Vec<DepDecl>> = BTreeMap::new();
    for (ws_dir, manifest, val) in &manifests {
        collect_cargo_manifest_deps(ws_dir, manifest, val, &ws_by_key, &mut by_dep);
    }

    let has_ws_deps = !ws_by_pkg.is_empty();
    let in_ws_deps = |name: &str| ws_by_pkg.contains_key(name);
    evaluate_dep_groups(
        cfg,
        "cargo",
        "`workspace = true`",
        has_ws_deps,
        &in_ws_deps,
        &by_dep,
        allow_set,
        used_allow,
        diags,
    );
}

type CargoWsDepsMap = (BTreeMap<String, (String, Option<String>)>, BTreeMap<String, Option<String>>);

fn extract_cargo_workspace_deps(val: Option<&TomlValue>) -> CargoWsDepsMap {
    let mut by_key = BTreeMap::new();
    let mut by_pkg = BTreeMap::new();
    let Some(tbl) = val.and_then(TomlValue::as_table) else {
        return (by_key, by_pkg);
    };
    for (key, entry) in tbl {
        let (pkg, ver) = match entry {
            TomlValue::String(s) => (key.clone(), Some(s.clone())),
            TomlValue::Table(t) => {
                let pkg = t
                    .get("package")
                    .and_then(TomlValue::as_str)
                    .unwrap_or(key)
                    .to_string();
                let ver = t.get("version").and_then(TomlValue::as_str).map(String::from);
                (pkg, ver)
            }
            _ => continue,
        };
        by_key.insert(key.clone(), (pkg.clone(), ver.clone()));
        by_pkg.insert(pkg, ver);
    }
    (by_key, by_pkg)
}

fn collect_cargo_manifest_deps(
    ws_dir: &str,
    manifest: &str,
    val: &TomlValue,
    ws_by_key: &BTreeMap<String, (String, Option<String>)>,
    by_dep: &mut BTreeMap<String, Vec<DepDecl>>,
) {
    for &field in CARGO_DEP_FIELDS {
        if let Some(tbl) = val.get(field).and_then(TomlValue::as_table) {
            collect_cargo_dep_table(ws_dir, manifest, field, tbl, ws_by_key, by_dep);
        }
    }
    if let Some(targets) = val.get("target").and_then(TomlValue::as_table) {
        for (_cfg_key, tval) in targets {
            for &field in CARGO_DEP_FIELDS {
                if let Some(tbl) = tval.get(field).and_then(TomlValue::as_table) {
                    collect_cargo_dep_table(ws_dir, manifest, field, tbl, ws_by_key, by_dep);
                }
            }
        }
    }
}

fn collect_cargo_dep_table(
    ws_dir: &str,
    manifest: &str,
    field: &str,
    tbl: &toml::map::Map<String, TomlValue>,
    ws_by_key: &BTreeMap<String, (String, Option<String>)>,
    by_dep: &mut BTreeMap<String, Vec<DepDecl>>,
) {
    for (key, entry) in tbl {
        let (pkg, raw_spec, resolved, uses_shared) = match entry {
            TomlValue::String(s) => (key.clone(), s.clone(), Some(s.clone()), false),
            TomlValue::Table(t) => {
                if t.get("workspace").and_then(TomlValue::as_bool) == Some(true) {
                    let (pkg, ver) = ws_by_key
                        .get(key)
                        .cloned()
                        .unwrap_or_else(|| (key.clone(), None));
                    (pkg, "workspace = true".to_string(), ver, true)
                } else {
                    let ver = t.get("version").and_then(TomlValue::as_str).map(String::from);
                    if ver.is_none() && t.get("path").is_some() {
                        continue;
                    }
                    let Some(v) = ver else { continue };
                    let pkg = t
                        .get("package")
                        .and_then(TomlValue::as_str)
                        .unwrap_or(key)
                        .to_string();
                    (pkg, v.clone(), Some(v), false)
                }
            }
            _ => continue,
        };
        by_dep.entry(pkg).or_default().push(DepDecl {
            ws_dir: ws_dir.to_string(),
            manifest: manifest.to_string(),
            field: field.to_string(),
            raw_spec,
            resolved_spec: resolved,
            uses_shared,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_dep_groups<F>(
    cfg: &WorkspaceDepsConfig,
    ecosystem: &str,
    shared_label: &str,
    has_catalog: bool,
    in_catalog: &F,
    by_dep: &BTreeMap<String, Vec<DepDecl>>,
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) where
    F: Fn(&str) -> bool,
{
    for (dep, decls) in by_dep {
        let distinct_ws: BTreeSet<&str> = decls.iter().map(|d| d.ws_dir.as_str()).collect();
        let plain: Vec<&DepDecl> = decls.iter().filter(|d| !d.uses_shared).collect();
        let catalog_hit = cfg.require_catalog
            && has_catalog
            && !plain.is_empty()
            && (in_catalog(dep) || distinct_ws.len() >= 2);
        let distinct_vers: BTreeSet<&str> = decls
            .iter()
            .filter_map(|d| d.resolved_spec.as_deref())
            .collect();
        let drift_hit = cfg.check_version_drift && distinct_vers.len() > 1;

        if !catalog_hit && !drift_hit {
            continue;
        }
        if allow_set.contains(dep.as_str()) {
            used_allow.insert(dep.clone());
            continue;
        }
        if catalog_hit {
            emit_catalog_diag(cfg, ecosystem, shared_label, dep, in_catalog(dep), distinct_ws.len(), &plain, diags);
        }
        if drift_hit {
            emit_drift_diag(cfg, ecosystem, shared_label, dep, decls, diags);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_catalog_diag(
    cfg: &WorkspaceDepsConfig,
    ecosystem: &str,
    shared_label: &str,
    dep: &str,
    in_cat: bool,
    ws_count: usize,
    plain: &[&DepDecl],
    diags: &mut Vec<Diagnostic>,
) {
    let related: Vec<String> = plain
        .iter()
        .map(|d| d.manifest.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let locations: Vec<String> = plain
        .iter()
        .map(|d| format!("{} ({} {})", d.ws_dir, d.field, d.raw_spec))
        .collect();
    let reason = if in_cat {
        format!("Dependency '{dep}' is defined in the workspace catalog; use {shared_label} in: {}", locations.join(", "))
    } else {
        format!("Dependency '{dep}' is declared by {ws_count} workspaces; move it to the workspace catalog and use {shared_label} in: {}", locations.join(", "))
    };
    diags.push(
        Diagnostic::new("structure/workspace-dep-catalog", EngineKind::Structure, cfg.severity, &plain[0].manifest, 1, reason)
            .with_fingerprint_key(format!("workspace-dep-catalog:{ecosystem}:{dep}"))
            .with_related_files(related)
            .with_hint(format!("Centralize '{dep}' in the workspace catalog and reference it with {shared_label}.")),
    );
}

fn emit_drift_diag(
    cfg: &WorkspaceDepsConfig,
    ecosystem: &str,
    shared_label: &str,
    dep: &str,
    decls: &[DepDecl],
    diags: &mut Vec<Diagnostic>,
) {
    let related: Vec<String> = decls
        .iter()
        .map(|d| d.manifest.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let summary: Vec<String> = decls
        .iter()
        .map(|d| format!("{}={}", d.ws_dir, d.resolved_spec.as_deref().unwrap_or(&d.raw_spec)))
        .collect();
    diags.push(
        Diagnostic::new(
            "structure/workspace-dep-drift",
            EngineKind::Structure,
            cfg.severity,
            &decls[0].manifest,
            1,
            format!("Dependency '{dep}' has drifted versions across workspaces: {}", summary.join(", ")),
        )
        .with_fingerprint_key(format!("workspace-dep-drift:{ecosystem}:{dep}"))
        .with_related_files(related)
        .with_hint(format!("Align '{dep}' to a single version across workspaces (or use {shared_label}).")),
    );
}

fn emit_stale_allowlist(
    cfg: &WorkspaceDepsConfig,
    used_allow: &HashSet<String>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    let mut seen = HashSet::new();
    for entry in &cfg.allowlist {
        if !seen.insert(entry.as_str()) || used_allow.contains(entry) {
            continue;
        }
        diags.push(
            Diagnostic::new(
                "structure/workspace-dep-stale-allowlist",
                EngineKind::Structure,
                cfg.severity,
                config_file,
                0,
                format!("Allowlisted workspace dependency '{entry}' is no longer drifting or off-catalog"),
            )
            .with_fingerprint_key(format!("workspace-dep-stale-allowlist:{entry}"))
            .with_why("Stale allowlist entries mask future dependency version drift.")
            .with_hint("Remove the obsolete entry from `structure.workspace_deps.allowlist`."),
        );
    }
}

fn extract_pkg_workspaces(val: &JsonValue) -> Vec<String> {
    let Some(ws) = val.get("workspaces") else { return Vec::new() };
    let arr = ws.as_array().or_else(|| ws.get("packages").and_then(JsonValue::as_array));
    arr.into_iter()
        .flatten()
        .filter_map(JsonValue::as_str)
        .map(String::from)
        .collect()
}

fn extract_toml_str_array(val: Option<&TomlValue>) -> Vec<String> {
    val.and_then(TomlValue::as_array)
        .into_iter()
        .flatten()
        .filter_map(TomlValue::as_str)
        .map(String::from)
        .collect()
}

fn compile_exclude_set(patterns: &[String]) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for (i, pat) in patterns.iter().enumerate() {
        let norm = normalize_rel_path(pat);
        let eff = if norm.is_empty() && pat.trim() == "." { "." } else { norm.as_str() };
        let g = GlobBuilder::new(eff)
            .literal_separator(true)
            .build()
            .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `structure.workspace_deps.exclude_workspaces[{i}]`: {e}")))?;
        b.add(g);
    }
    b.build().map_err(|e| AppError::Config(format!("failed to build workspace_deps exclude globs: {e}")))
}

struct MemberRule {
    negate: bool,
    matcher: GlobMatcher,
    base_matcher: Option<GlobMatcher>,
}

fn compile_member_rules(patterns: &[String]) -> Vec<MemberRule> {
    let mut rules = Vec::new();
    for raw in patterns {
        let trimmed = raw.trim();
        let (negate, body) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        let norm = normalize_rel_path(body);
        if norm.is_empty() {
            continue;
        }
        let base_matcher = norm
            .strip_suffix("/**")
            .and_then(|base| GlobBuilder::new(base).literal_separator(true).build().ok())
            .map(|g| g.compile_matcher());
        if let Ok(g) = GlobBuilder::new(&norm).literal_separator(true).build() {
            rules.push(MemberRule {
                negate,
                matcher: g.compile_matcher(),
                base_matcher,
            });
        }
    }
    rules
}

fn matches_member_rules(rules: &[MemberRule], dir: &str) -> bool {
    let mut included = false;
    for r in rules {
        let hit = r.matcher.is_match(dir)
            || r.base_matcher.as_ref().is_some_and(|m| m.is_match(dir));
        if hit {
            included = !r.negate;
        }
    }
    included
}

fn compile_exact_globs(patterns: &[String]) -> Vec<GlobMatcher> {
    patterns
        .iter()
        .filter_map(|raw| {
            let norm = normalize_rel_path(raw.trim());
            (!norm.is_empty())
                .then(|| GlobBuilder::new(&norm).literal_separator(true).build().ok())
                .flatten()
                .map(|g| g.compile_matcher())
        })
        .collect()
}
