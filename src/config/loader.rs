use super::extends::load_config_chain;
use super::lock::{
    check_disable_against_locked, expand_locked_docs_coverage, expand_locked_package_hardening,
    expand_locked_primitives, expand_locked_sync,
};
use super::merge::{RawConfig, RawSizeConfig};
use super::schema::class::resolve_class;
use super::schema::clones::resolve_clones;
use super::schema::governance::{resolve_baseline, resolve_governance};
use super::schema::openapi::resolve_openapi;
use super::schema::sql::resolve_sql;
use super::schema::sync::resolve_sync;
use super::schema::{
    is_known_preset, resolve_docs, resolve_structure, validate_baseline, validate_extends,
    validate_globs, validate_governance, validate_locked, BaselineConfig, ClassConfig,
    ClonesConfig, CycleGranularity, DocsConfig, EffectiveConfig, ForbidImportRule,
    GovernanceConfig, GraphConfig,
    LanguagesConfig, LockedConfig, NoCyclesRule, OpenApiConfig, PatternConfig, PatternRule,
    PrimitiveRule, RadarConfig, SizeConfig, SqlConfig, StructureConfig, SyncConfig,
    DEFAULT_PRESETS, OPT_IN_PRESETS,
};
use super::validate::{
    validate_clones, validate_co_change, validate_docs, validate_graph, validate_pattern_rules,
    validate_plugins, validate_primitives, validate_radar, validate_size, validate_sql,
    validate_structure, validate_sync,
};
use crate::model::AppError;
use std::collections::{BTreeSet, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const CONFIG_CANDIDATES: &[&str] = &["tea-guard.yaml", ".tea-guard.yaml"];

fn default_no_cycles_rule() -> NoCyclesRule {
    NoCyclesRule {
        name: "no-cycles".to_string(),
        paths: vec!["**/*".to_string()],
        exclude: Vec::new(),
        granularity: CycleGranularity::File,
        ignore_type_only: false,
        from_default: true,
    }
}

pub fn default_config() -> EffectiveConfig {
    EffectiveConfig {
        version: 1,
        config_path: None,
        config_chain_paths: Vec::new(),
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
        clones: ClonesConfig::default(),
        pattern: PatternConfig {
            presets: DEFAULT_PRESETS.iter().map(|s| (*s).to_string()).collect(),
            rules: Vec::new(),
        },
        structure: StructureConfig::default(),
        docs: DocsConfig::default(),
        co_change: Vec::new(),
        sync: SyncConfig::default(),
        openapi: OpenApiConfig::default(),
        sql: SqlConfig::default(),
        class: ClassConfig::default(),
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

fn parse_config_version(raw: Option<u32>) -> Result<u32, AppError> {
    match raw {
        Some(1) => Ok(1),
        Some(other) => Err(AppError::Config(format!(
            "unsupported config version {other}; expected 1"
        ))),
        None => Err(AppError::Config(
            "missing required field `version`; expected 1".to_string(),
        )),
    }
}

pub(super) fn resolve_raw_config(
    raw: RawConfig,
    config_path: Option<String>,
) -> Result<EffectiveConfig, AppError> {
    let version = parse_config_version(raw.version)?;
    validate_extends(&raw.extends)?;
    let mut locked = raw.locked;
    validate_locked(&locked)?;
    let mut primitives = raw.primitives;
    validate_primitives(&mut primitives)?;
    expand_locked_primitives(&mut locked, &primitives);
    let docs = resolve_docs(raw.docs.unwrap_or_default());
    expand_locked_docs_coverage(&mut locked, &docs.coverage);
    let sync = resolve_sync(raw.sync.unwrap_or_default());
    expand_locked_sync(&mut locked, &sync);
    expand_locked_package_hardening(&mut locked);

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
    let sql = resolve_sql(raw.sql.unwrap_or_default());
    validate_sql(&sql)?;
    let class = resolve_class(raw.class.unwrap_or_default())?;
    let mut effective = EffectiveConfig {
        version,
        config_path: config_path.clone(),
        config_chain_paths: config_path.into_iter().collect(),
        used_defaults: false,
        extends_defaults,
        disabled,
        exclude: raw.exclude,
        languages: raw.languages.unwrap_or_default(),
        plugins: raw.plugins,
        primitives,
        graph,
        size,
        clones: resolve_clones(raw.clones.unwrap_or_default()),
        pattern,
        structure: resolve_structure(raw.structure.unwrap_or_default()),
        docs,
        co_change: raw.co_change,
        sync,
        openapi,
        sql,
        class,
        radar: raw.radar.unwrap_or_default(),
        baseline: resolve_baseline(raw.baseline.unwrap_or_default()),
        governance: resolve_governance(raw.governance.unwrap_or_default()),
        locked,
        config_digest: None,
    };
    validate_effective_sections(&mut effective)?;
    Ok(effective)
}

fn validate_effective_sections(cfg: &mut EffectiveConfig) -> Result<(), AppError> {
    validate_globs("exclude", &cfg.exclude)?;
    validate_size(&cfg.size)?;
    validate_clones(&cfg.clones)?;
    validate_pattern_rules(&mut cfg.pattern.rules)?;
    validate_structure(&cfg.structure)?;
    validate_docs(&cfg.docs)?;
    validate_co_change(&cfg.co_change)?;
    validate_sync(&cfg.sync)?;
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
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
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
    let d = SizeConfig::default();
    let mut size = match raw_size {
        Some(raw) => SizeConfig {
            enabled: raw.enabled.unwrap_or(d.enabled),
            warn_file_lines: raw.warn_file_lines.or(d.warn_file_lines),
            max_file_lines: raw.max_file_lines.unwrap_or(d.max_file_lines),
            warn_func_lines: raw.warn_func_lines.or(d.warn_func_lines),
            max_func_lines: raw.max_func_lines.unwrap_or(d.max_func_lines),
            warn_cyclomatic: raw.warn_cyclomatic.or(d.warn_cyclomatic),
            max_cyclomatic: raw.max_cyclomatic.unwrap_or(d.max_cyclomatic),
            legacy_growth_limit: raw.legacy_growth_limit.unwrap_or(d.legacy_growth_limit),
            legacy_func_growth_limit: raw.legacy_func_growth_limit.unwrap_or(d.legacy_func_growth_limit),
            exclude_tests: raw.exclude_tests.unwrap_or(d.exclude_tests),
            exclude: raw.exclude.unwrap_or(d.exclude),
            overrides: raw.overrides.unwrap_or(d.overrides),
            asset_budgets: raw.asset_budgets.unwrap_or(d.asset_budgets),
        },
        None => SizeConfig { enabled: extends_defaults && d.enabled, ..d },
    };
    if disabled.contains("size") {
        size.enabled = false;
    }
    size
}

fn config_display_path(repo_root: &Path, raw: &Path, resolved: &Path) -> String {
    if let Ok(rel) = resolved.strip_prefix(repo_root) {
        if !rel.components().any(|c| matches!(c, Component::ParentDir)) {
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
    let mut existing_forbid: HashSet<String> = graph.forbid_imports.iter().map(|r| r.name.clone()).collect();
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
        let hint = prim.hint.clone().unwrap_or_else(|| {
            format!("Use the '{}' primitive at '{}' instead of bypassing it directly.", prim.name, prim.entry)
        });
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
                format!("Direct raw usage is forbidden by primitive '{}'; route calls through '{}'.", prim.name, prim.entry)
            });
            pattern.rules.push(PatternRule {
                id: prim.name.clone(),
                paths: prim.scope.clone(),
                exclude: excluded,
                regex: prim.forbid_pattern.clone(),
                within: crate::config::PatternScope::File,
                all_of: Vec::new(),
                unless_matching: None,
                mask_comments_and_strings: false,
                multiline: false,
                query: prim.forbid_query.clone(),
                language: prim.language.clone(),
                severity: prim.severity,
                message,
                why: prim.why.clone(),
                hint: Some(hint),
            });
        }
    }
    Ok(())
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
        if !is_known_preset(preset.as_str()) {
            let mut valid: Vec<&str> = DEFAULT_PRESETS.to_vec();
            valid.extend_from_slice(OPT_IN_PRESETS);
            return Err(AppError::Config(format!(
                "unknown pattern preset '{preset}'; expected one of: {}",
                valid.join(", ")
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
