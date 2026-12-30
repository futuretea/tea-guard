mod fingerprint;
mod lang;
mod radar;

pub use fingerprint::{
    assign_fingerprints, assign_fingerprints_with_diff_priority, compute_fingerprint,
    is_valid_fingerprint, normalize_snippet_anchor,
};
pub use lang::{is_test_path, Language};
pub use radar::*;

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

/// Extract a case-sensitive word-bounded debt marker (`TODO`, `FIXME`, `HACK`, `XXX`) from comment text.
pub fn extract_todo_marker(text: &str) -> Option<&'static str> {
    const MARKERS: &[&str] = &["TODO", "FIXME", "HACK", "XXX"];
    let bytes = text.as_bytes();
    for &marker in MARKERS {
        let mbytes = marker.as_bytes();
        let mut idx = 0;
        while idx + mbytes.len() <= bytes.len() {
            if let Some(pos) = text[idx..].find(marker) {
                let start = idx + pos;
                let end = start + mbytes.len();
                let left_ok = start == 0 || !is_word_byte(bytes[start - 1]);
                let right_ok = end == bytes.len() || !is_word_byte(bytes[end]);
                if left_ok && right_ok {
                    return Some(marker);
                }
                idx = start + 1;
            } else {
                break;
            }
        }
    }
    None
}

/// Return true if `text` contains a tracking reference (`#<digits>`, `http(s)://`, or `KEY-<digits>`).
pub fn has_tracking_link(text: &str) -> bool {
    if text.contains("http://") || text.contains("https://") {
        return true;
    }
    let bytes = text.as_bytes();
    has_hash_issue_ref(bytes) || has_jira_key_ref(bytes)
}

fn has_hash_issue_ref(bytes: &[u8]) -> bool {
    bytes.iter().enumerate().any(|(i, &b)| {
        b == b'#'
            && i + 1 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
    })
}

fn has_jira_key_ref(bytes: &[u8]) -> bool {
    for (i, &b) in bytes.iter().enumerate() {
        if b != b'-' || i < 2 || i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_digit() {
            continue;
        }
        let mut start = i;
        while start > 0 && bytes[start - 1].is_ascii_uppercase() {
            start -= 1;
        }
        let prefix_len = i - start;
        if (2..=10).contains(&prefix_len) && (start == 0 || !is_word_byte(bytes[start - 1])) {
            return true;
        }
    }
    false
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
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
        None => {
            diag.line <= 1
                || diag.line == ig.comment_line + 1
                || ig.header_target_line == Some(diag.line)
        }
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
    Clones,
    Pattern,
    Structure,
    Docs,
    CoChange,
    Sync,
    #[serde(rename = "openapi")]
    OpenApi,
    Sql,
    Class,
    Plugin,
    Radar,
    Meta,
}

impl fmt::Display for EngineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineKind::Graph => write!(f, "graph"),
            EngineKind::Size => write!(f, "size"),
            EngineKind::Clones => write!(f, "clones"),
            EngineKind::Pattern => write!(f, "pattern"),
            EngineKind::Structure => write!(f, "structure"),
            EngineKind::Docs => write!(f, "docs"),
            EngineKind::CoChange => write!(f, "co-change"),
            EngineKind::Sync => write!(f, "sync"),
            EngineKind::OpenApi => write!(f, "openapi"),
            EngineKind::Sql => write!(f, "sql"),
            EngineKind::Class => write!(f, "class"),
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
    #[serde(skip)]
    pub related_files: Vec<String>,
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
            related_files: Vec::new(),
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

    pub fn with_related_files(mut self, files: Vec<String>) -> Self {
        self.related_files = files.into_iter().map(|f| normalize_rel_path(&f)).collect();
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
    #[serde(default)]
    pub start_byte: usize,
    #[serde(default)]
    pub end_byte: usize,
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
    /// When `target_line` is `None` (file-header ignore), records the first code line if a
    /// contiguous stack of standalone ignore comments reaches it directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_target_line: Option<usize>,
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
    pub base_tip_ref: Option<String>,
    pub base_tip_files: Option<BTreeSet<String>>,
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
    #[serde(default)]
    pub raw_file_count: usize,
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

#[derive(Debug, Clone)]
pub struct ClassArtifact {
    pub rel_path: String,
    pub bytes: Vec<u8>,
    pub modified_ms: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetFileMeta {
    pub rel_path: String,
    pub bytes: u64,
    pub base_bytes: Option<u64>,
    pub changed_in_diff: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileMeta {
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

fn is_zero(v: &usize) -> bool {
    *v == 0
}

fn default_complete_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    pub schema_version: u32,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_base: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<String>,
    pub scanned_files: usize,
    #[serde(default = "default_complete_true")]
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_engines: Vec<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleInventoryEntry {
    pub rule_id: String,
    pub engine: EngineKind,
    pub status: String,
    pub severity: Severity,
    pub locked: bool,
    pub suppressible: bool,
    pub source: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesReport {
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    pub used_defaults: bool,
    pub extends_defaults: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain_query: Option<String>,
    pub total: usize,
    pub active_count: usize,
    pub locked_count: usize,
    pub rules: Vec<RuleInventoryEntry>,
}
