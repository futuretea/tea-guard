pub mod class;
pub mod clones;
pub mod governance;
pub mod hardening;
pub mod openapi;
pub mod pattern;
mod rules;
pub mod sql;
pub mod sync;

pub use class::{
    ClassArchRule, ClassConfig, ClassModifierKind, ClassRuleForbid, ClassRuleMust, ClassSelector,
};
pub use clones::{ClonesConfig, DEFAULT_CLONE_MIN_LINES, DEFAULT_CLONE_MIN_NODES};
pub use hardening::PackageHardeningConfig;

pub use governance::{
    is_rule_locked, normalize_sha256_hex, validate_baseline, validate_extends, validate_governance,
    validate_locked, validate_rel_config_path, BaselineConfig, EmptyRuleAction, ExtendsDetailed,
    ExtendsEntry, GovernanceConfig, LockedConfig,
};
pub use openapi::{OpenApiConfig, OpenApiGroupConfig};
pub use pattern::{PatternConfig, PatternRule, PatternScope};
pub use rules::*;
pub use sql::{
    parse_sql_version_segments, SqlConfig, SqlDialectKind, SqlMultiTenantConfig, SqlPresetKind,
    SqlRequiredIndex,
};
pub use sync::{FrozenPathRule, KeyParityRule, MirrorRule, SyncConfig};

use crate::model::{AppError, Severity};
use globset::GlobBuilder;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const DEFAULT_PRESETS: &[&str] = &[
    "no-bare-to-throw",
    "no-empty-catch",
    "no-only-tests",
];

pub const OPT_IN_PRESETS: &[&str] = &["no-bare-todo"];

pub fn is_known_preset(name: &str) -> bool {
    DEFAULT_PRESETS.contains(&name) || OPT_IN_PRESETS.contains(&name)
}

pub const MAX_PLUGIN_TIMEOUT_MS: u64 = 300_000;
pub const DEFAULT_PLUGIN_TIMEOUT_MS: u64 = 30_000;

pub(crate) fn validate_glob(field: &str, pattern: &str) -> Result<(), AppError> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|_| ())
        .map_err(|err| AppError::Config(format!("invalid glob '{pattern}' in `{field}`: {err}")))
}

pub(crate) fn validate_globs(field: &str, patterns: &[String]) -> Result<(), AppError> {
    for (idx, pattern) in patterns.iter().enumerate() {
        validate_glob(&format!("{field}[{idx}]"), pattern)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginProtocol {
    ExitCode,
    Json,
}

impl PluginProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginProtocol::ExitCode => "exit-code",
            PluginProtocol::Json => "json",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginConfig {
    pub id: String,
    pub argv: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub protocol: PluginProtocol,
    #[serde(default = "default_plugin_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_plugin_timeout_ms() -> u64 {
    DEFAULT_PLUGIN_TIMEOUT_MS
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguagesConfig {
    #[serde(default)]
    pub typescript: TypeScriptLangConfig,
    #[serde(default)]
    pub go: GoLangConfig,
    #[serde(default)]
    pub python: PythonLangConfig,
    #[serde(default)]
    pub java: SourceRootsLangConfig,
    #[serde(default)]
    pub kotlin: SourceRootsLangConfig,
    #[serde(default)]
    pub scala: SourceRootsLangConfig,
    #[serde(default)]
    pub swift: SwiftLangConfig,
    #[serde(default)]
    pub php: SourceRootsLangConfig,
    #[serde(default)]
    pub ruby: SourceRootsLangConfig,
    #[serde(default)]
    pub c: CLangConfig,
    #[serde(default)]
    pub cpp: CLangConfig,
    #[serde(default)]
    pub lua: SourceRootsLangConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeScriptLangConfig {
    #[serde(default)]
    pub tsconfig: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoLangConfig {
    #[serde(default)]
    pub go_mod: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PythonLangConfig {
    #[serde(default)]
    pub source_roots: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRootsLangConfig {
    #[serde(default)]
    pub source_roots: Vec<String>,
}

pub type JavaLangConfig = SourceRootsLangConfig;
pub type LuaLangConfig = SourceRootsLangConfig;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwiftLangConfig {
    #[serde(default)]
    pub module_roots: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CLangConfig {
    #[serde(default)]
    pub include_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrimitiveRule {
    pub name: String,
    pub entry: String,
    #[serde(default = "default_all_paths")]
    pub scope: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub forbid_imports: Vec<String>,
    #[serde(default)]
    pub symbols: Vec<String>,
    #[serde(default)]
    pub ignore_type_only: bool,
    #[serde(default)]
    pub transitive: bool,
    #[serde(default)]
    pub forbid_pattern: Option<String>,
    #[serde(default)]
    pub forbid_query: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadarConfig {
    #[serde(default = "default_window_days")]
    pub window_days: usize,
    #[serde(default = "default_max_commits")]
    pub max_commits: usize,
    #[serde(default = "default_dir_depth")]
    pub dir_depth: usize,
    #[serde(default = "default_fix_streak_threshold")]
    pub fix_streak_threshold: usize,
    #[serde(default = "default_top_hotspots")]
    pub top_hotspots: usize,
    #[serde(default)]
    pub orphan_exclude: Vec<String>,
    #[serde(default = "default_top_orphans")]
    pub top_orphans: usize,
    #[serde(default = "default_cross_domain_fix_threshold")]
    pub cross_domain_fix_threshold: usize,
    #[serde(default = "default_top_cross_domain_fixes")]
    pub top_cross_domain_fixes: usize,
    #[serde(default = "default_bypass_min_wrapper_callers")]
    pub bypass_min_wrapper_callers: usize,
    #[serde(default)]
    pub bypass_ignore: Vec<String>,
    #[serde(default = "default_top_bypasses")]
    pub top_bypasses: usize,
    #[serde(default = "default_top_dirs")]
    pub top_dirs: usize,
    #[serde(default = "default_top_todos")]
    pub top_todos: usize,
    #[serde(default)]
    pub ignore_commit_patterns: Vec<String>,
    #[serde(default = "default_co_change_min_commits")]
    pub co_change_min_commits: usize,
    #[serde(default = "default_co_change_min_confidence_pct")]
    pub co_change_min_confidence_pct: usize,
    #[serde(default = "default_top_hidden_co_changes")]
    pub top_hidden_co_changes: usize,
    #[serde(default = "default_top_clones")]
    pub top_clones: usize,
    #[serde(default = "default_clone_min_nodes")]
    pub clone_min_nodes: usize,
    #[serde(default = "default_clone_min_lines")]
    pub clone_min_lines: usize,
}

impl Default for RadarConfig {
    fn default() -> Self {
        Self {
            window_days: 14,
            max_commits: 200,
            dir_depth: 2,
            fix_streak_threshold: 3,
            top_hotspots: 10,
            orphan_exclude: Vec::new(),
            top_orphans: 20,
            cross_domain_fix_threshold: 3,
            top_cross_domain_fixes: 10,
            bypass_min_wrapper_callers: 3,
            bypass_ignore: Vec::new(),
            top_bypasses: 10,
            top_dirs: 10,
            top_todos: 10,
            ignore_commit_patterns: Vec::new(),
            co_change_min_commits: 3,
            co_change_min_confidence_pct: 70,
            top_hidden_co_changes: 10,
            top_clones: 10,
            clone_min_nodes: DEFAULT_CLONE_MIN_NODES,
            clone_min_lines: DEFAULT_CLONE_MIN_LINES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveConfig {
    pub version: u32,
    pub config_path: Option<String>,
    pub config_chain_paths: Vec<String>,
    pub used_defaults: bool,
    pub extends_defaults: bool,
    pub disabled: BTreeSet<String>,
    pub exclude: Vec<String>,
    pub languages: LanguagesConfig,
    pub plugins: Vec<PluginConfig>,
    pub primitives: Vec<PrimitiveRule>,
    pub graph: GraphConfig,
    pub size: SizeConfig,
    pub clones: ClonesConfig,
    pub pattern: PatternConfig,
    pub structure: StructureConfig,
    pub docs: DocsConfig,
    pub co_change: Vec<CoChangeRule>,
    pub sync: SyncConfig,
    pub openapi: OpenApiConfig,
    pub sql: SqlConfig,
    pub class: ClassConfig,
    pub radar: RadarConfig,
    pub baseline: BaselineConfig,
    pub governance: GovernanceConfig,
    pub locked: LockedConfig,
    pub config_digest: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_all_paths() -> Vec<String> {
    vec!["**/*".to_string()]
}
fn default_error_severity() -> Severity {
    Severity::Error
}
fn default_window_days() -> usize {
    14
}
fn default_max_commits() -> usize {
    200
}
fn default_dir_depth() -> usize {
    2
}
fn default_fix_streak_threshold() -> usize {
    3
}
fn default_top_hotspots() -> usize {
    10
}
fn default_top_orphans() -> usize {
    20
}
fn default_cross_domain_fix_threshold() -> usize {
    3
}
fn default_top_cross_domain_fixes() -> usize {
    10
}
fn default_bypass_min_wrapper_callers() -> usize {
    3
}
fn default_top_bypasses() -> usize {
    10
}
fn default_top_dirs() -> usize {
    10
}
fn default_top_todos() -> usize {
    10
}
fn default_co_change_min_commits() -> usize {
    3
}
fn default_co_change_min_confidence_pct() -> usize {
    70
}
fn default_top_hidden_co_changes() -> usize {
    10
}
fn default_top_clones() -> usize {
    10
}
fn default_clone_min_nodes() -> usize {
    DEFAULT_CLONE_MIN_NODES
}
fn default_clone_min_lines() -> usize {
    DEFAULT_CLONE_MIN_LINES
}
