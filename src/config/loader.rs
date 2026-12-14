use super::extends::load_config_chain;
use super::governance::{
    resolve_baseline, resolve_governance, validate_baseline, validate_extends, validate_governance,
    validate_locked, BaselineConfig, ExtendsEntry, GovernanceConfig, LockedConfig,
    RawBaselineConfig, RawGovernanceConfig,
};
use super::lock_check::{check_disable_against_locked, expand_locked_primitives};
use super::openapi::{resolve_openapi, OpenApiConfig, RawOpenApiConfig};
use super::sql::{resolve_sql, RawSqlConfig, SqlConfig};
use super::types::{
    CoChangeRule, CycleGranularity, DocsConfig, EffectiveConfig, ForbidImportRule, GraphConfig,
    LanguagesConfig, NoCyclesRule, PatternConfig, PatternRule, PluginConfig, PrimitiveRule,
    RadarConfig, SizeConfig, SizeOverride, StructureConfig, DEFAULT_PRESETS,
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
pub(super) struct RawSizeConfig {
    pub(super) enabled: Option<bool>,
    pub(super) max_file_lines: Option<usize>,
    pub(super) max_func_lines: Option<usize>,
    pub(super) max_cyclomatic: Option<usize>,
    pub(super) legacy_growth_limit: Option<usize>,
    pub(super) legacy_func_growth_limit: Option<usize>,
    pub(super) exclude_tests: Option<bool>,
    pub(super) exclude: Option<Vec<String>>,
    pub(super) overrides: Option<Vec<SizeOverride>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawConfig {
    pub(super) version: Option<u32>,
    #[serde(default)]
    pub(super) extends: Vec<ExtendsEntry>,
    #[serde(default)]
    pub(super) extends_defaults: Option<bool>,
    #[serde(default)]
    pub(super) disable: Vec<String>,
    #[serde(default)]
    pub(super) exclude: Vec<String>,
    #[serde(default)]
    pub(super) languages: Option<LanguagesConfig>,
    #[serde(default)]
    pub(super) plugins: Vec<PluginConfig>,
    #[serde(default)]
    pub(super) primitives: Vec<PrimitiveRule>,
    #[serde(default)]
    pub(super) graph: GraphConfig,
    #[serde(default)]
    pub(super) size: Option<RawSizeConfig>,
    #[serde(default)]
    pub(super) pattern: PatternConfig,
    #[serde(default)]
    pub(super) structure: Option<StructureConfig>,
    #[serde(default)]
    pub(super) docs: Option<DocsConfig>,
    #[serde(default)]
    pub(super) co_change: Vec<CoChangeRule>,
    #[serde(default)]
    pub(super) openapi: Option<RawOpenApiConfig>,
    #[serde(default)]
    pub(super) sql: Option<RawSqlConfig>,
    #[serde(default)]
    pub(super) radar: Option<RadarConfig>,
    #[serde(default)]
    pub(super) baseline: Option<RawBaselineConfig>,
    #[serde(default)]
    pub(super) governance: Option<RawGovernanceConfig>,
    #[serde(default)]
    pub(super) locked: LockedConfig,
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
        baseline: BaselineConfig::default(),
        governance: GovernanceConfig::default(),
        locked: LockedConfig::default(),
        config_digest: None,
    }
}

pub(super) fn parse_raw_yaml(
    yaml: &str,
    config_path: Option<&str>,
) -> Result<RawConfig, AppError> {
    serde_saphyr::from_str(yaml).map_err(|err| {
        let loc = config_path
            .map(|p| format!(" in '{p}'"))
            .unwrap_or_default();
        AppError::Config(format!("failed to parse YAML{loc}: {err}"))
    })
}

pub fn parse_config_str(
    yaml: &str,
    config_path: Option<String>,
) -> Result<EffectiveConfig, AppError> {
    let raw = parse_raw_yaml(yaml, config_path.as_deref())?;
    if !raw.extends.is_empty() {
        return Err(AppError::Config(
            "`extends` requires loading config from a repository on disk".to_string(),
        ));
    }
    resolve_raw_config(raw, config_path)
}

pub(super) fn resolve_raw_config(
    raw: RawConfig,
    config_path: Option<String>,
) -> Result<EffectiveConfig, AppError> {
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

    validate_extends(&raw.extends)?;
    let mut locked = raw.locked;
    validate_locked(&locked)?;
    let mut primitives = raw.primitives;
    validate_primitives(&mut primitives)?;
    expand_locked_primitives(&mut locked, &primitives);

    let extends_defaults = raw.extends_defaults.unwrap_or(true);
    let disabled: BTreeSet<String> = raw.disable.into_iter().collect();
    check_disable_against_locked(&disabled, &locked)?;

    let size = merge_size(raw.size, extends_defaults, &disabled);
    let presets = merge_presets(&raw.pattern.presets, extends_defaults, &disabled)?;
    validate_graph(&raw.graph)?;
    let mut graph = raw.graph;
    merge_no_cycles(&mut graph, extends_defaults, &disabled);

    let mut pattern = PatternConfig {
        presets,
        rules: raw.pattern.rules,
    };
    expand_primitives(&primitives, &mut graph, &mut pattern)?;

    let openapi = resolve_openapi(raw.openapi.unwrap_or_default())?;
    let sql = resolve_sql(raw.sql.unwrap_or_default())?;
    let baseline = resolve_baseline(raw.baseline.unwrap_or_default());
    let governance = resolve_governance(raw.governance.unwrap_or_default());
    let mut effective = EffectiveConfig {
        version,
        config_path,
        used_defaults: false,
        extends_defaults,
        disabled,
        exclude: raw.exclude,
        languages: raw.languages.unwrap_or_default(),
        plugins: raw.plugins,
        primitives,
        graph,
        size,
        pattern,
        structure: raw.structure.unwrap_or_default(),
        docs: raw.docs.unwrap_or_default(),
        co_change: raw.co_change,
        openapi,
        sql,
        radar: raw.radar.unwrap_or_default(),
        baseline,
        governance,
        locked,
        config_digest: None,
    };
    validate_effective_sections(&mut effective)?;
    Ok(effective)
}

fn validate_effective_sections(cfg: &mut EffectiveConfig) -> Result<(), AppError> {
    validate_globs("exclude", &cfg.exclude)?;
    validate_size(&cfg.size)?;
    validate_pattern_rules(&mut cfg.pattern.rules)?;
    validate_structure(&cfg.structure)?;
    validate_docs(&cfg.docs)?;
    validate_co_change(&cfg.co_change)?;
    validate_radar(&cfg.radar)?;
    validate_baseline(&cfg.baseline)?;
    validate_governance(&cfg.governance)?;
    validate_plugins(&cfg.plugins)?;
    Ok(())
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
        let display_path = config_display_path(repo_root, path, &resolved);
        return load_config_chain(repo_root, &resolved, display_path);
    }

    for candidate_name in CONFIG_CANDIDATES {
        let candidate = repo_root.join(candidate_name);
        let Some(confined) = resolve_confined_file(repo_root, &candidate, candidate_name)? else {
            continue;
        };
        return load_config_chain(repo_root, &confined, (*candidate_name).to_string());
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
