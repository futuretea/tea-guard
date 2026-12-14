use crate::model::Severity;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const DEFAULT_PRESETS: &[&str] = &[
    "no-bare-to-throw",
    "no-empty-catch",
    "no-only-tests",
];

pub const MAX_PLUGIN_TIMEOUT_MS: u64 = 300_000;
pub const DEFAULT_PLUGIN_TIMEOUT_MS: u64 = 30_000;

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
pub struct NoRelativeParentRule {
    #[serde(default = "default_all_paths")]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerDef {
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub can_import: Option<Vec<String>>,
    #[serde(default)]
    pub allow_same_layer: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerStack {
    pub name: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_same_layer: bool,
    pub layers: Vec<LayerDef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsolateRule {
    pub name: String,
    pub pattern: String,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub allow_shared: Vec<String>,
    #[serde(default)]
    pub why: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CycleGranularity {
    #[default]
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoCyclesRule {
    #[serde(default = "default_cycles_name")]
    pub name: String,
    #[serde(default = "default_all_paths")]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub granularity: CycleGranularity,
    #[serde(skip)]
    pub from_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForbidImportRule {
    pub name: String,
    #[serde(default = "default_all_paths")]
    pub from: Vec<String>,
    #[serde(default)]
    pub except_from: Vec<String>,
    pub to: Vec<String>,
    #[serde(default)]
    pub symbols: Vec<String>,
    #[serde(default)]
    pub ignore_type_only: bool,
    #[serde(default)]
    pub transitive: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphConfig {
    #[serde(default)]
    pub no_relative_parent: Vec<NoRelativeParentRule>,
    #[serde(default)]
    pub layer_stacks: Vec<LayerStack>,
    #[serde(default)]
    pub isolate: Vec<IsolateRule>,
    #[serde(default)]
    pub no_cycles: Vec<NoCyclesRule>,
    #[serde(default)]
    pub forbid_imports: Vec<ForbidImportRule>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeOverride {
    pub paths: Vec<String>,
    #[serde(default)]
    pub max_file_lines: Option<usize>,
    #[serde(default)]
    pub max_func_lines: Option<usize>,
    #[serde(default)]
    pub max_cyclomatic: Option<usize>,
    #[serde(default)]
    pub legacy_growth_limit: Option<usize>,
    #[serde(default)]
    pub legacy_func_growth_limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_max_file_lines")]
    pub max_file_lines: usize,
    #[serde(default = "default_max_func_lines")]
    pub max_func_lines: usize,
    #[serde(default = "default_max_cyclomatic")]
    pub max_cyclomatic: usize,
    #[serde(default = "default_legacy_growth_limit")]
    pub legacy_growth_limit: usize,
    #[serde(default = "default_legacy_func_growth_limit")]
    pub legacy_func_growth_limit: usize,
    #[serde(default)]
    pub exclude_tests: bool,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub overrides: Vec<SizeOverride>,
}

impl Default for SizeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_file_lines: 600,
            max_func_lines: 80,
            max_cyclomatic: 15,
            legacy_growth_limit: 30,
            legacy_func_growth_limit: 10,
            exclude_tests: false,
            exclude: Vec::new(),
            overrides: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructureDirOverride {
    pub path: String,
    #[serde(default)]
    pub max_files: Option<usize>,
    #[serde(default)]
    pub max_subdirs: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructureConfig {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub forbid_dir_names: Vec<String>,
    #[serde(default)]
    pub forbid_paths: Vec<String>,
    #[serde(default)]
    pub max_files_per_dir: Option<usize>,
    #[serde(default)]
    pub max_subdirs_per_dir: Option<usize>,
    #[serde(default)]
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub overrides: Vec<StructureDirOverride>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatternRule {
    pub id: String,
    #[serde(default = "default_all_paths")]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub regex: Option<String>,
    #[serde(default)]
    pub mask_comments_and_strings: bool,
    #[serde(default)]
    pub multiline: bool,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatternConfig {
    #[serde(default)]
    pub presets: Vec<String>,
    #[serde(default)]
    pub rules: Vec<PatternRule>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocsConfig {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub ignore_patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoChangeRule {
    pub id: String,
    pub when: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub when_matching: Option<String>,
    pub require: Vec<String>,
    #[serde(default)]
    pub require_all: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveConfig {
    pub version: u32,
    pub config_path: Option<String>,
    pub used_defaults: bool,
    pub extends_defaults: bool,
    pub disabled: BTreeSet<String>,
    pub exclude: Vec<String>,
    pub languages: LanguagesConfig,
    pub plugins: Vec<PluginConfig>,
    pub primitives: Vec<PrimitiveRule>,
    pub graph: GraphConfig,
    pub size: SizeConfig,
    pub pattern: PatternConfig,
    pub structure: StructureConfig,
    pub docs: DocsConfig,
    pub co_change: Vec<CoChangeRule>,
    pub openapi: super::openapi::OpenApiConfig,
    pub sql: super::sql::SqlConfig,
    pub radar: RadarConfig,
    pub baseline: super::governance::BaselineConfig,
    pub governance: super::governance::GovernanceConfig,
    pub locked: super::governance::LockedConfig,
    pub config_digest: Option<String>,
}

pub(crate) fn default_true() -> bool {
    true
}
fn default_all_paths() -> Vec<String> {
    vec!["**/*".to_string()]
}
fn default_cycles_name() -> String {
    "no-cycles".to_string()
}
pub(crate) fn default_error_severity() -> Severity {
    Severity::Error
}
fn default_max_file_lines() -> usize {
    600
}
fn default_max_func_lines() -> usize {
    80
}
fn default_max_cyclomatic() -> usize {
    15
}
fn default_legacy_growth_limit() -> usize {
    30
}
fn default_legacy_func_growth_limit() -> usize {
    10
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
