use super::openapi::{validate_openapi, OpenApiConfig};
use super::sql::{resolve_sql, RawSqlConfig, SqlConfig};
use super::types::{
    default_true, CoChangeRule, CycleGranularity, DocsConfig, EffectiveConfig, ForbidImportRule,
    GraphConfig, LanguagesConfig, NoCyclesRule, PatternConfig, PatternRule, PluginConfig,
    PrimitiveRule, RadarConfig, SizeConfig, SizeOverride, StructureConfig, DEFAULT_PRESETS,
};
use super::validate::{
    validate_co_change, validate_docs, validate_globs, validate_graph, validate_pattern_rules,
    validate_plugins, validate_primitives, validate_radar, validate_size, validate_structure,
};
use crate::model::AppError;
use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const CONFIG_CANDIDATES: &[&str] = &["tea-guard.yaml", ".tea-guard.yaml"];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSizeConfig {
    enabled: Option<bool>,
    max_file_lines: Option<usize>,
    max_func_lines: Option<usize>,
    max_cyclomatic: Option<usize>,
    legacy_growth_limit: Option<usize>,
    legacy_func_growth_limit: Option<usize>,
    exclude_tests: Option<bool>,
    exclude: Option<Vec<String>>,
    overrides: Option<Vec<SizeOverride>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: Option<u32>,
    #[serde(default = "default_true")]
    extends_defaults: bool,
    #[serde(default)]
    disable: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    languages: LanguagesConfig,
    #[serde(default)]
    plugins: Vec<PluginConfig>,
    #[serde(default)]
    primitives: Vec<PrimitiveRule>,
    #[serde(default)]
    graph: GraphConfig,
    #[serde(default)]
    size: Option<RawSizeConfig>,
    #[serde(default)]
    pattern: PatternConfig,
    #[serde(default)]
    structure: StructureConfig,
    #[serde(default)]
    docs: DocsConfig,
    #[serde(default)]
    co_change: Vec<CoChangeRule>,
    #[serde(default)]
    openapi: OpenApiConfig,
    #[serde(default)]
    sql: RawSqlConfig,
    #[serde(default)]
    radar: RadarConfig,
}

fn default_no_cycles_rule() -> NoCyclesRule {
    NoCyclesRule {
        name: "no-cycles".to_string(),
        paths: vec!["**/*".to_string()],
        exclude: Vec::new(),
        granularity: CycleGranularity::File,
        from_default: true,
    }
}

pub fn default_config() -> EffectiveConfig {
    EffectiveConfig {
        version: 1,
        config_path: None,
        used_defaults: true,
        extends_defaults: true,
        disabled: BTreeSet::new(),
        exclude: Vec::new(),
        languages: LanguagesConfig::default(),
        plugins: Vec::new(),
        primitives: Vec::new(),
        graph: GraphConfig {
            no_cycles: vec![default_no_cycles_rule()],
            ..GraphConfig::default()
        },
        size: SizeConfig::default(),
        pattern: PatternConfig {
            presets: DEFAULT_PRESETS.iter().map(|s| (*s).to_string()).collect(),
            rules: Vec::new(),
        },
        structure: StructureConfig::default(),
        docs: DocsConfig::default(),
        co_change: Vec::new(),
        openapi: OpenApiConfig::default(),
        sql: SqlConfig::default(),
        radar: RadarConfig::default(),
    }
}

pub fn parse_config_str(
    yaml: &str,
    config_path: Option<String>,
) -> Result<EffectiveConfig, AppError> {
    let raw: RawConfig = serde_saphyr::from_str(yaml).map_err(|err| {
        let loc = config_path
            .as_deref()
            .map(|p| format!(" in '{p}'"))
            .unwrap_or_default();
        AppError::Config(format!("failed to parse YAML{loc}: {err}"))
    })?;

    let version = match raw.version {
        Some(1) => 1,
        Some(other) => {
            return Err(AppError::Config(format!(
                "unsupported config version {other}; expected 1"
            )));
        }
        None => {
            return Err(AppError::Config(
                "missing required field `version`; expected 1".to_string(),
            ));
        }
    };

    let disabled: BTreeSet<String> = raw.disable.into_iter().collect();
    let size = merge_size(raw.size, raw.extends_defaults, &disabled);
    let presets = merge_presets(&raw.pattern.presets, raw.extends_defaults, &disabled)?;

    // Validate graph before applying disable so invalid user globs are still caught.
    validate_graph(&raw.graph)?;
    let mut graph = raw.graph;
    merge_no_cycles(&mut graph, raw.extends_defaults, &disabled);

    let mut pattern = PatternConfig {
        presets,
        rules: raw.pattern.rules,
    };

    let mut primitives = raw.primitives;
    validate_primitives(&mut primitives)?;
    expand_primitives(&primitives, &mut graph, &mut pattern)?;

    validate_globs("exclude", &raw.exclude)?;
    validate_size(&size)?;
    validate_pattern_rules(&mut pattern.rules)?;
    validate_structure(&raw.structure)?;
    validate_docs(&raw.docs)?;
    validate_co_change(&raw.co_change)?;
    validate_openapi(&raw.openapi)?;
    let sql = resolve_sql(raw.sql)?;
    validate_radar(&raw.radar)?;
    validate_plugins(&raw.plugins)?;

    Ok(EffectiveConfig {
        version,
        config_path,
        used_defaults: false,
        extends_defaults: raw.extends_defaults,
        disabled,
        exclude: raw.exclude,
        languages: raw.languages,
        plugins: raw.plugins,
        primitives,
        graph,
        size,
        pattern,
        structure: raw.structure,
        docs: raw.docs,
        co_change: raw.co_change,
        openapi: raw.openapi,
        sql,
        radar: raw.radar,
    })
}

/// Resolve a repository-internal file path and verify its canonical target stays inside `repo_root`.
/// Returns `Ok(None)` when `candidate` does not exist; rejects broken symlinks and escapes with `AppError::Config`.
pub fn resolve_confined_file(
    repo_root: &Path,
    candidate: &Path,
    label: &str,
) -> Result<Option<PathBuf>, AppError> {
    match std::fs::symlink_metadata(candidate) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(AppError::Config(format!(
                "failed to inspect {label} '{}': {err}",
                candidate.display()
            )));
        }
    }
    let canon_root = std::fs::canonicalize(repo_root).map_err(|err| {
        AppError::Config(format!(
            "failed to canonicalize repo root '{}': {err}",
            repo_root.display()
        ))
    })?;
    let canon_target = std::fs::canonicalize(candidate).map_err(|err| {
        AppError::Config(format!(
            "invalid or dangling {label} '{}': {err}",
            candidate.display()
        ))
    })?;
    if !canon_target.starts_with(&canon_root) {
        return Err(AppError::Config(format!(
            "{label} escapes repository root: '{}'",
            candidate.display()
        )));
    }
    if !canon_target.is_file() {
        return Ok(None);
    }
    Ok(Some(canon_target))
}

/// Validate a repository-relative config path (forbidding absolute paths and `..`) and verify
/// canonical containment inside `repo_root`.
pub fn resolve_confined_rel_path(
    repo_root: &Path,
    rel: &str,
    label: &str,
) -> Result<Option<PathBuf>, AppError> {
    let rel_path = Path::new(rel);
    if rel.trim().is_empty()
        || rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(AppError::Config(format!(
            "{label} must be a repository-relative path without '..': '{rel}'"
        )));
    }
    resolve_confined_file(repo_root, &repo_root.join(rel_path), label)
}

pub fn load_config(
    repo_root: &Path,
    explicit_path: Option<&Path>,
) -> Result<EffectiveConfig, AppError> {
    if let Some(path) = explicit_path {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            repo_root.join(path)
        };
        let content = std::fs::read_to_string(&resolved).map_err(|err| {
            AppError::Config(format!(
                "failed to read config '{}': {err}",
                resolved.display()
            ))
        })?;
        let display_path = config_display_path(repo_root, path, &resolved);
        return parse_config_str(&content, Some(display_path));
    }

    for candidate_name in CONFIG_CANDIDATES {
        let candidate = repo_root.join(candidate_name);
        let Some(confined) = resolve_confined_file(repo_root, &candidate, candidate_name)? else {
            continue;
        };
        let content = std::fs::read_to_string(&confined).map_err(|err| {
            AppError::Config(format!(
                "failed to read config '{}': {err}",
                candidate.display()
            ))
        })?;
        return parse_config_str(&content, Some((*candidate_name).to_string()));
    }

    Ok(default_config())
}

fn merge_size(
    raw_size: Option<RawSizeConfig>,
    extends_defaults: bool,
    disabled: &BTreeSet<String>,
) -> SizeConfig {
    let mut size = SizeConfig::default();
    if let Some(raw) = raw_size {
        if let Some(enabled) = raw.enabled {
            size.enabled = enabled;
        }
        if let Some(v) = raw.max_file_lines {
            size.max_file_lines = v;
        }
        if let Some(v) = raw.max_func_lines {
            size.max_func_lines = v;
        }
        if let Some(v) = raw.max_cyclomatic {
            size.max_cyclomatic = v;
        }
        if let Some(v) = raw.legacy_growth_limit {
            size.legacy_growth_limit = v;
        }
        if let Some(v) = raw.legacy_func_growth_limit {
            size.legacy_func_growth_limit = v;
        }
        if let Some(v) = raw.exclude_tests {
            size.exclude_tests = v;
        }
        if let Some(v) = raw.exclude {
            size.exclude = v;
        }
        if let Some(v) = raw.overrides {
            size.overrides = v;
        }
    } else if !extends_defaults {
        size.enabled = false;
    }

    if disabled.contains("size") {
        size.enabled = false;
    }
    size
}

fn config_display_path(repo_root: &Path, raw: &Path, resolved: &Path) -> String {
    if let Ok(rel) = resolved.strip_prefix(repo_root) {
        if !rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return crate::model::normalize_rel_path(&rel.to_string_lossy());
        }
    }
    if let (Ok(canon_root), Ok(canon_resolved)) =
        (std::fs::canonicalize(repo_root), std::fs::canonicalize(resolved))
    {
        if let Ok(rel) = canon_resolved.strip_prefix(&canon_root) {
            return crate::model::normalize_rel_path(&rel.to_string_lossy());
        }
    }
    raw.to_string_lossy().into_owned()
}

fn expand_primitives(
    primitives: &[PrimitiveRule],
    graph: &mut GraphConfig,
    pattern: &mut PatternConfig,
) -> Result<(), AppError> {
    let mut existing_forbid: HashSet<String> = graph
        .forbid_imports
        .iter()
        .map(|r| r.name.clone())
        .collect();
    let mut existing_pattern: HashSet<String> = pattern
        .rules
        .iter()
        .map(|r| r.id.strip_prefix("pattern/").unwrap_or(&r.id).to_string())
        .collect();
    for prim in primitives {
        let mut excluded = vec![prim.entry.clone()];
        for ex in &prim.exclude {
            if ex != &prim.entry {
                excluded.push(ex.clone());
            }
        }
        let default_hint = format!(
            "Use the '{}' primitive at '{}' instead of bypassing it directly.",
            prim.name, prim.entry
        );
        let hint = prim.hint.clone().unwrap_or(default_hint);

        if !prim.forbid_imports.is_empty() {
            if !existing_forbid.insert(prim.name.clone()) {
                return Err(AppError::Config(format!(
                    "primitive '{}' collides with an existing `graph.forbid_imports` rule name",
                    prim.name
                )));
            }
            graph.forbid_imports.push(ForbidImportRule {
                name: prim.name.clone(),
                from: prim.scope.clone(),
                except_from: excluded.clone(),
                to: prim.forbid_imports.clone(),
                symbols: prim.symbols.clone(),
                ignore_type_only: prim.ignore_type_only,
                transitive: prim.transitive,
                severity: prim.severity,
                why: prim.why.clone(),
                hint: Some(hint.clone()),
            });
        }

        if prim.forbid_pattern.is_some() || prim.forbid_query.is_some() {
            let norm_id = prim.name.strip_prefix("pattern/").unwrap_or(&prim.name).to_string();
            if !existing_pattern.insert(norm_id) {
                return Err(AppError::Config(format!(
                    "primitive '{}' collides with an existing `pattern.rules` rule id",
                    prim.name
                )));
            }
            let message = prim.message.clone().unwrap_or_else(|| {
                format!(
                    "Direct raw usage is forbidden by primitive '{}'; route calls through '{}'.",
                    prim.name, prim.entry
                )
            });
            pattern.rules.push(build_primitive_pattern_rule(prim, excluded, message, hint));
        }
    }
    Ok(())
}

fn build_primitive_pattern_rule(
    prim: &PrimitiveRule,
    exclude: Vec<String>,
    message: String,
    hint: String,
) -> PatternRule {
    PatternRule {
        id: prim.name.clone(),
        paths: prim.scope.clone(),
        exclude,
        regex: prim.forbid_pattern.clone(),
        mask_comments_and_strings: false,
        multiline: false,
        query: prim.forbid_query.clone(),
        language: prim.language.clone(),
        severity: prim.severity,
        message,
        why: prim.why.clone(),
        hint: Some(hint),
    }
}

fn merge_no_cycles(
    graph: &mut GraphConfig,
    extends_defaults: bool,
    disabled: &BTreeSet<String>,
) {
    let cycles_disabled = disabled.contains("graph/no-cycles") || disabled.contains("no-cycles");
    if cycles_disabled {
        graph.no_cycles.clear();
    } else if extends_defaults && graph.no_cycles.is_empty() {
        graph.no_cycles.push(default_no_cycles_rule());
    }
}

fn merge_presets(
    raw_presets: &[String],
    extends_defaults: bool,
    disabled: &BTreeSet<String>,
) -> Result<Vec<String>, AppError> {
    for preset in raw_presets {
        if !DEFAULT_PRESETS.contains(&preset.as_str()) {
            return Err(AppError::Config(format!(
                "unknown pattern preset '{preset}'; expected one of: {}",
                DEFAULT_PRESETS.join(", ")
            )));
        }
    }

    let mut merged = Vec::new();
    let mut seen = HashSet::new();
    if extends_defaults {
        for &preset in DEFAULT_PRESETS {
            if seen.insert(preset.to_string()) {
                merged.push(preset.to_string());
            }
        }
    }
    for preset in raw_presets {
        if seen.insert(preset.clone()) {
            merged.push(preset.clone());
        }
    }

    merged.retain(|p| !disabled.contains(p) && !disabled.contains(&format!("pattern/{p}")));
    Ok(merged)
}
