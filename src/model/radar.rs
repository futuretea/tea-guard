use super::{
    CommentLine, EngineKind, GitHistory, IgnoreDirective, ImportEdge, RuleMatchCount,
    SourceFileMeta, StaleIgnoreEntry, StaleOverrideEntry, UnresolvedImport,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrphanEntry {
    pub file: String,
    pub loc: usize,
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotEntry {
    pub file: String,
    pub touches: usize,
    pub loc: usize,
    pub score: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixStreakAlert {
    pub directory: String,
    pub consecutive_fixes: usize,
    pub recent_commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZombieRule {
    pub rule_id: String,
    pub engine: EngineKind,
    pub glob: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileGrowthEntry {
    pub file: String,
    pub net_lines_added: i64,
    pub current_loc: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossDomainFixEntry {
    pub isolate_rule: String,
    pub commit: String,
    pub domain_count: usize,
    pub file_count: usize,
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimitiveBypassEntry {
    pub stack: String,
    pub external: String,
    pub wrapper: String,
    pub wrapper_callers: usize,
    pub bypass_count: usize,
    pub sample_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirMetricEntry {
    pub directory: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirDepthEntry {
    pub directory: String,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixedNamingDir {
    pub directory: String,
    pub styles: Vec<String>,
    pub sample_names: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructureSummary {
    pub total_dirs: usize,
    pub max_depth: usize,
    pub deepest_dirs: Vec<DirDepthEntry>,
    pub largest_dirs_by_files: Vec<DirMetricEntry>,
    pub largest_dirs_by_subdirs: Vec<DirMetricEntry>,
    pub suspect_bucket_dirs: Vec<String>,
    pub mixed_naming_dirs: Vec<MixedNamingDir>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirDependencyEntry {
    pub directory: String,
    pub fan_in: usize,
    pub fan_out: usize,
    pub file_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirCycleEntry {
    pub directories: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencySummary {
    pub total_dirs: usize,
    pub total_cross_dir_edges: usize,
    pub top_fan_in: Vec<DirDependencyEntry>,
    pub top_fan_out: Vec<DirDependencyEntry>,
    pub dir_cycles: Vec<DirCycleEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoDirEntry {
    pub directory: String,
    pub total: usize,
    pub bare: usize,
    pub linked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoSampleEntry {
    pub file: String,
    pub line: usize,
    pub marker: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoSummary {
    pub total: usize,
    pub bare_count: usize,
    pub linked_count: usize,
    pub by_directory: Vec<TodoDirEntry>,
    pub top_bare_samples: Vec<TodoSampleEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenCoChangeEntry {
    pub file_a: String,
    pub file_b: String,
    pub co_commits: usize,
    pub commits_a: usize,
    pub commits_b: usize,
    pub confidence_pct: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertHotspotEntry {
    pub directory: String,
    pub revert_count: usize,
    pub recent_reverts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneFragment {
    pub file: String,
    pub language: String,
    pub root_id: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub node_count: usize,
    pub line_count: usize,
    pub hash: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneOccurrence {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneGroup {
    pub hash: String,
    pub language: String,
    pub node_count: usize,
    pub line_count: usize,
    pub occurrences: Vec<CloneOccurrence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineSummary {
    pub path: String,
    pub total: usize,
    pub by_rule: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Default)]
pub struct RadarInput {
    pub file_lines: BTreeMap<String, usize>,
    pub rule_matches: Vec<RuleMatchCount>,
    pub ignores: Vec<IgnoreDirective>,
    pub unresolved_imports: Vec<UnresolvedImport>,
    pub git_history: GitHistory,
    pub source_files: Vec<SourceFileMeta>,
    pub import_edges: Vec<ImportEdge>,
    pub rust_mod_targets: BTreeSet<String>,
    pub go_main_files: BTreeSet<String>,
    pub entrypoint_files: BTreeSet<String>,
    pub stale_ignores: Vec<StaleIgnoreEntry>,
    pub stale_overrides: Vec<StaleOverrideEntry>,
    pub file_comments: BTreeMap<String, Vec<CommentLine>>,
    pub scope_patterns: Vec<String>,
    pub scope_files: Option<BTreeSet<String>>,
    pub scope_dirs: Option<BTreeSet<String>>,
    pub extra_bucket_names: Vec<String>,
    pub clone_groups: Vec<CloneGroup>,
    pub baseline_summary: Option<BaselineSummary>,
    pub extra_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadarReport {
    pub schema_version: u32,
    pub git_available: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<String>,
    pub warnings: Vec<String>,
    pub hotspots: Vec<HotspotEntry>,
    pub fix_streak_alerts: Vec<FixStreakAlert>,
    pub large_file_growth: Vec<FileGrowthEntry>,
    pub zombie_rules: Vec<ZombieRule>,
    pub ignore_count: usize,
    pub ignores_by_rule: BTreeMap<String, usize>,
    pub unresolved_import_count: usize,
    pub unresolved_imports: Vec<UnresolvedImport>,
    pub orphan_count: usize,
    pub orphan_files: Vec<OrphanEntry>,
    pub stale_ignores: Vec<StaleIgnoreEntry>,
    pub stale_overrides: Vec<StaleOverrideEntry>,
    #[serde(default)]
    pub cross_domain_fix_count: usize,
    #[serde(default)]
    pub cross_domain_fixes: Vec<CrossDomainFixEntry>,
    #[serde(default)]
    pub primitive_bypasses: Vec<PrimitiveBypassEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_co_changes: Vec<HiddenCoChangeEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revert_hotspots: Vec<RevertHotspotEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clones: Vec<CloneGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure_summary: Option<StructureSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency_summary: Option<DependencySummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_summary: Option<TodoSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_summary: Option<BaselineSummary>,
}

impl RadarInput {
    pub fn file_in_scope(&self, rel: &str) -> bool {
        self.scope_files
            .as_ref()
            .is_none_or(|set| set.contains(rel))
    }

    pub fn dir_in_scope(&self, dir: &str) -> bool {
        self.scope_dirs
            .as_ref()
            .is_none_or(|set| set.contains(dir))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalSizeLimits {
    pub max_file_lines: usize,
    pub warn_file_lines: Option<usize>,
    pub max_func_lines: usize,
    pub warn_func_lines: Option<usize>,
    pub max_cyclomatic: usize,
    pub warn_cyclomatic: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalLayer {
    pub id: String,
    pub name: String,
    pub rank: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalFinding {
    pub rule: String,
    pub tag: String,
    pub msg: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalFile {
    pub path: String,
    pub dir: String,
    pub layer_index: Option<usize>,
    pub is_source: bool,
    pub is_test: bool,
    pub loc: usize,
    pub max_func_lines: usize,
    pub max_cc: usize,
    pub touches: usize,
    pub bare_todos: usize,
    pub ignores: usize,
    pub is_orphan: bool,
    pub errors: Vec<ThermalFinding>,
    pub warns: Vec<ThermalFinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalReport {
    pub repo_name: String,
    pub scope: Vec<String>,
    pub git_available: bool,
    pub warnings: Vec<String>,
    pub size_limits: ThermalSizeLimits,
    pub layers: Vec<ThermalLayer>,
    pub files: Vec<ThermalFile>,
    pub dir_edges: BTreeMap<String, Vec<String>>,
    pub dir_cycles: Vec<Vec<String>>,
}
