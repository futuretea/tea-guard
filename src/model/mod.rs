mod fingerprint;
mod lang;

pub use fingerprint::{
    assign_fingerprints, assign_fingerprints_with_diff_priority, compute_fingerprint,
    is_valid_fingerprint, normalize_snippet_anchor,
};
pub use lang::{is_test_path, Language};

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Normalize a repository-relative path into canonical POSIX form:
/// forward slashes, no leading `./`, no trailing `/`, no duplicate `/`.
pub fn normalize_rel_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut parts = Vec::new();
    for segment in replaced.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        parts.push(segment);
    }
    parts.join("/")
}

pub fn ignore_matches_diag(ig: &IgnoreDirective, diag: &Diagnostic) -> bool {
    if ig.file != diag.file {
        return false;
    }
    let rule_matches = ig.rule_id == diag.rule_id || ig.rule_id == "*";
    if !rule_matches {
        return false;
    }
    match ig.target_line {
        Some(line) => line == diag.line,
        None => diag.line <= 1 || diag.line == ig.comment_line + 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warn,
    Info,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Error => write!(f, "error"),
            Severity::Warn => write!(f, "warn"),
            Severity::Info => write!(f, "info"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EngineKind {
    Graph,
    Size,
    Pattern,
    Structure,
    Docs,
    CoChange,
    #[serde(rename = "openapi")]
    OpenApi,
    Sql,
    Plugin,
    Radar,
    Meta,
}

impl fmt::Display for EngineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineKind::Graph => write!(f, "graph"),
            EngineKind::Size => write!(f, "size"),
            EngineKind::Pattern => write!(f, "pattern"),
            EngineKind::Structure => write!(f, "structure"),
            EngineKind::Docs => write!(f, "docs"),
            EngineKind::CoChange => write!(f, "co-change"),
            EngineKind::OpenApi => write!(f, "openapi"),
            EngineKind::Sql => write!(f, "sql"),
            EngineKind::Plugin => write!(f, "plugin"),
            EngineKind::Radar => write!(f, "radar"),
            EngineKind::Meta => write!(f, "meta"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub rule_id: String,
    pub engine: EngineKind,
    pub severity: Severity,
    pub file: String,
    pub line: usize,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    #[serde(skip)]
    pub fingerprint_key: Option<String>,
    #[serde(skip)]
    pub suppressible: bool,
}

impl Diagnostic {
    pub fn new(
        rule_id: impl Into<String>,
        engine: EngineKind,
        severity: Severity,
        file: impl Into<String>,
        line: usize,
        message: impl Into<String>,
    ) -> Self {
        Self {
            rule_id: rule_id.into(),
            engine,
            severity,
            file: normalize_rel_path(&file.into()),
            line,
            message: message.into(),
            why: None,
            hint: None,
            fingerprint: String::new(),
            fingerprint_key: None,
            suppressible: true,
        }
    }

    pub fn with_why(mut self, why: impl Into<String>) -> Self {
        self.why = Some(why.into());
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_fingerprint_key(mut self, key: impl Into<String>) -> Self {
        self.fingerprint_key = Some(key.into());
        self
    }

    pub fn unsuppressible(mut self) -> Self {
        self.suppressible = false;
        self
    }
}

/// Deterministic sort: file -> line -> rule_id -> message.
pub fn sort_diagnostics(diags: &mut [Diagnostic]) {
    diags.sort_by(|a, b| {
        (&a.file, a.line, &a.rule_id, &a.message, a.severity).cmp(&(
            &b.file,
            b.line,
            &b.rule_id,
            &b.message,
            b.severity,
        ))
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    Config(String),
    Git(String),
    PluginRuntime(String),
    Io(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Config(msg) => write!(f, "config error: {msg}"),
            AppError::Git(msg) => write!(f, "git error: {msg}"),
            AppError::PluginRuntime(msg) => write!(f, "plugin runtime error: {msg}"),
            AppError::Io(msg) => write!(f, "io error: {msg}"),
        }
    }
}

impl std::error::Error for AppError {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ImportTarget {
    InternalFile(String),
    InternalPackage(String),
    External(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportEdge {
    pub from_file: String,
    pub from_pkg: Option<String>,
    pub is_external_test_pkg: bool,
    pub target: ImportTarget,
    pub raw_specifier: String,
    pub line: usize,
    pub symbols: Vec<String>,
    pub is_type_only: bool,
    pub is_relative_parent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedImport {
    pub file: String,
    pub line: usize,
    pub specifier: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionMetric {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub line_count: usize,
    pub cyclomatic: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentLine {
    pub line: usize,
    pub text: String,
    pub is_inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoreDirective {
    pub file: String,
    pub comment_line: usize,
    /// `None` means file-header directive (applies to file-level diagnostics, line 0 or 1).
    /// `Some(n)` applies to diagnostics on 1-based line `n`.
    pub target_line: Option<usize>,
    pub rule_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSnapshot {
    pub rel_path: String,
    pub content: String,
    pub line_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffMode {
    All,
    Diff { base_ref: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineRange {
    pub start: usize,
    pub end: usize,
}

impl LineRange {
    pub fn contains(&self, line: usize) -> bool {
        line >= self.start && line <= self.end
    }

    pub fn overlaps(&self, other_start: usize, other_end: usize) -> bool {
        self.start <= other_end && other_start <= self.end
    }
}

#[derive(Debug, Clone, Default)]
pub struct DiffBaseline {
    pub base_ref: String,
    pub is_git_repo: bool,
    pub has_commits: bool,
    pub changed_files: BTreeSet<String>,
    pub added_files: BTreeSet<String>,
    pub deleted_files: BTreeSet<String>,
    pub changed_hunks: BTreeMap<String, Vec<LineRange>>,
    pub deletion_anchors: BTreeMap<String, Vec<usize>>,
    pub deleted_lines: BTreeMap<String, Vec<String>>,
    pub base_contents: BTreeMap<String, String>,
    pub base_line_counts: BTreeMap<String, usize>,
}

impl DiffBaseline {
    pub fn is_line_changed(&self, rel_path: &str, line: usize) -> bool {
        if self.added_files.contains(rel_path) {
            return true;
        }
        self.changed_hunks
            .get(rel_path)
            .map(|ranges| ranges.iter().any(|r| r.contains(line)))
            .unwrap_or(false)
    }

    pub fn overlaps_range(&self, rel_path: &str, start: usize, end: usize) -> bool {
        if self.added_files.contains(rel_path) {
            return true;
        }
        let hunk_hit = self
            .changed_hunks
            .get(rel_path)
            .map(|ranges| ranges.iter().any(|r| r.overlaps(start, end)))
            .unwrap_or(false);
        if hunk_hit {
            return true;
        }
        self.deletion_anchors
            .get(rel_path)
            .map(|anchors| anchors.iter().any(|&a| a >= start && a <= end))
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitEntry {
    pub hash: String,
    pub subject: String,
    pub is_fix: bool,
    pub files: Vec<(String, usize, usize)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHistory {
    pub is_git_repo: bool,
    pub has_commits: bool,
    pub commits: Vec<CommitEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleMatchCount {
    pub rule_id: String,
    pub engine: EngineKind,
    pub glob: String,
    pub matched_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileMeta {
    pub file: String,
    pub loc: usize,
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrphanEntry {
    pub file: String,
    pub loc: usize,
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaleIgnoreEntry {
    pub file: String,
    pub line: usize,
    pub rule_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaleOverrideEntry {
    pub engine: EngineKind,
    pub rule_id: String,
    pub target: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct RepoInitProfile {
    pub languages: Vec<String>,
    pub code_roots: Vec<String>,
    pub has_tests: bool,
    pub has_oversized_tsx: bool,
    pub doc_paths: Vec<String>,
    pub broken_doc_files: Vec<String>,
    pub existing_cycles: usize,
    pub sql_paths: Vec<String>,
    pub sql_exclude: Vec<String>,
    pub sql_dialect: Option<String>,
    pub sql_preset: Option<String>,
    pub size_excludes: Vec<String>,
    pub openapi_paths: Vec<String>,
    pub openapi_active: bool,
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
pub struct RadarReport {
    pub schema_version: u32,
    pub git_available: bool,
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
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    pub schema_version: u32,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_base: Option<String>,
    pub scanned_files: usize,
    pub diagnostics: Vec<Diagnostic>,
    pub suppressed_count: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub baseline_suppressed_count: usize,
    pub unresolved_import_count: usize,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_digest: Option<String>,
    pub exit_code: i32,
}
