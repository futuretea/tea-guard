use super::types::{
    default_true, CycleGranularity, EffectiveConfig, GraphConfig, LanguagesConfig, NoCyclesRule,
    PatternConfig, PluginConfig, RadarConfig, SizeConfig, SizeOverride, StructureConfig,
    DEFAULT_PRESETS,
};
use super::validate::{
    validate_globs, validate_graph, validate_pattern_rules, validate_plugins, validate_size,
    validate_structure,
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
    graph: GraphConfig,
    #[serde(default)]
    size: Option<RawSizeConfig>,
    #[serde(default)]
    pattern: PatternConfig,
    #[serde(default)]
    structure: StructureConfig,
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

    validate_globs("exclude", &raw.exclude)?;
    validate_size(&size)?;
    validate_pattern_rules(&mut pattern.rules)?;
    validate_structure(&raw.structure)?;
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
        graph,
        size,
        pattern,
        structure: raw.structure,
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
        return parse_config_str(&content, Some(path.to_string_lossy().into_owned()));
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

pub fn render_init_template() -> &'static str {
    r#"# tea-guard v1 configuration
# Built-in defaults (size ratchet, no-cycles, pattern presets) are enabled automatically
# when `extends_defaults` is true (the default).
version: 1
extends_defaults: true

# Disable specific built-in rules or presets:
# disable:
#   - no-bare-to-throw
#   - graph/no-cycles
#   - size

# Extra paths to exclude (in addition to .gitignore and built-in excludes):
# exclude:
#   - "generated/**"

# Incremental size ratchet thresholds:
# size:
#   max_file_lines: 600
#   max_func_lines: 80
#   max_cyclomatic: 15
#   legacy_growth_limit: 30
#   legacy_func_growth_limit: 10

# Dependency graph boundaries:
# graph:
#   layer_stacks:
#     - name: core
#       layers:
#         - name: domain
#           paths: ["src/domain/**"]
#         - name: app
#           paths: ["src/app/**"]
#   isolate:
#     - name: features
#       pattern: "src/features/*/**"
#   forbid_imports:
#     - name: no-direct-db
#       from: ["src/ui/**"]
#       to: ["src/db/**"]

# Custom regex / Tree-sitter query rules:
# pattern:
#   rules:
#     - id: no-todo-fixme
#       paths: ["src/**"]
#       regex: "TODO\\(blocker\\)"
#       message: "Resolve blocker TODO before merging"

# External command plugins (require explicit `tea-guard trust` before execution):
# plugins:
#   - id: custom-check
#     argv: ["scripts/check.sh"]
#     protocol: exit-code
#     timeout_ms: 30000
"#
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
