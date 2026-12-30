use super::{default_all_paths, default_error_severity, default_true};
use crate::model::Severity;
use serde::{Deserialize, Serialize};

pub const DEFAULT_CLONE_MIN_NODES: usize = 30;
pub const DEFAULT_CLONE_MIN_LINES: usize = 6;
pub const DEFAULT_CLONE_MIN_OCCURRENCES: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClonesConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_all_paths")]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_tests: bool,
    #[serde(default = "default_min_nodes")]
    pub min_nodes: usize,
    #[serde(default = "default_min_lines")]
    pub min_lines: usize,
    #[serde(default = "default_min_occurrences")]
    pub min_occurrences: usize,
    #[serde(default = "default_true")]
    pub diff_new_only: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

impl Default for ClonesConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            paths: default_all_paths(),
            exclude: Vec::new(),
            exclude_tests: true,
            min_nodes: DEFAULT_CLONE_MIN_NODES,
            min_lines: DEFAULT_CLONE_MIN_LINES,
            min_occurrences: DEFAULT_CLONE_MIN_OCCURRENCES,
            diff_new_only: true,
            severity: Severity::Error,
            why: None,
            hint: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawClonesConfig {
    pub(crate) enabled: Option<bool>,
    pub(crate) paths: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) exclude: Vec<String>,
    pub(crate) exclude_tests: Option<bool>,
    pub(crate) min_nodes: Option<usize>,
    pub(crate) min_lines: Option<usize>,
    pub(crate) min_occurrences: Option<usize>,
    pub(crate) diff_new_only: Option<bool>,
    pub(crate) severity: Option<Severity>,
    #[serde(default)]
    pub(crate) why: Option<String>,
    #[serde(default)]
    pub(crate) hint: Option<String>,
}

pub(crate) fn resolve_clones(raw: RawClonesConfig) -> ClonesConfig {
    let d = ClonesConfig::default();
    ClonesConfig {
        enabled: raw.enabled.unwrap_or(d.enabled),
        paths: raw.paths.unwrap_or(d.paths),
        exclude: raw.exclude,
        exclude_tests: raw.exclude_tests.unwrap_or(d.exclude_tests),
        min_nodes: raw.min_nodes.unwrap_or(d.min_nodes),
        min_lines: raw.min_lines.unwrap_or(d.min_lines),
        min_occurrences: raw.min_occurrences.unwrap_or(d.min_occurrences),
        diff_new_only: raw.diff_new_only.unwrap_or(d.diff_new_only),
        severity: raw.severity.unwrap_or(d.severity),
        why: raw.why,
        hint: raw.hint,
    }
}

fn default_min_nodes() -> usize {
    DEFAULT_CLONE_MIN_NODES
}

fn default_min_lines() -> usize {
    DEFAULT_CLONE_MIN_LINES
}

fn default_min_occurrences() -> usize {
    DEFAULT_CLONE_MIN_OCCURRENCES
}
