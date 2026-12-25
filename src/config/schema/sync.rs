use crate::model::Severity;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_error_severity() -> Severity {
    Severity::Error
}

/// Diff-mode read-only freeze gate for retired or migration-bound paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenPathRule {
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_delete: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

/// Deterministic content mirror rule (supports `{name}` and `{**name}` placeholders).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorRule {
    pub name: String,
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_true")]
    pub ignore_line_endings: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

/// Deterministic structured key-set parity rule for JSON, YAML, TOML, and Apple `.strings` files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyParityRule {
    pub name: String,
    pub base: String,
    pub targets: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_true")]
    pub forbid_extra: bool,
    #[serde(default)]
    pub forbid_empty: bool,
    #[serde(default)]
    pub ignore_plural_suffixes: Vec<String>,
    #[serde(default)]
    pub allowlist: Vec<String>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawSyncConfig {
    #[serde(default)]
    pub(crate) mirrors: Vec<MirrorRule>,
    #[serde(default)]
    pub(crate) key_parity: Vec<KeyParityRule>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncConfig {
    #[serde(default)]
    pub mirrors: Vec<MirrorRule>,
    #[serde(default)]
    pub key_parity: Vec<KeyParityRule>,
}

pub(crate) fn resolve_sync(raw: RawSyncConfig) -> SyncConfig {
    SyncConfig {
        mirrors: raw.mirrors,
        key_parity: raw.key_parity,
    }
}
