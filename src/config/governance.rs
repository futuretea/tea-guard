use super::types::default_true;
use crate::model::AppError;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineConfig {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default = "default_true")]
    pub fail_on_stale: bool,
    #[serde(default)]
    pub require_reason: bool,
    #[serde(default)]
    pub require_owner: bool,
}

impl Default for BaselineConfig {
    fn default() -> Self {
        Self {
            path: None,
            fail_on_stale: true,
            require_reason: false,
            require_owner: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawBaselineConfig {
    #[serde(default)]
    pub(super) path: Option<String>,
    pub(super) fail_on_stale: Option<bool>,
    pub(super) require_reason: Option<bool>,
    pub(super) require_owner: Option<bool>,
}

pub(super) fn resolve_baseline(raw: RawBaselineConfig) -> BaselineConfig {
    BaselineConfig {
        path: raw.path,
        fail_on_stale: raw.fail_on_stale.unwrap_or(true),
        require_reason: raw.require_reason.unwrap_or(false),
        require_owner: raw.require_owner.unwrap_or(false),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawGovernanceConfig {
    pub(super) on_empty_rule: Option<EmptyRuleAction>,
    #[serde(default)]
    pub(super) fixtures_dir: Option<String>,
}

pub(super) fn resolve_governance(raw: RawGovernanceConfig) -> GovernanceConfig {
    GovernanceConfig {
        on_empty_rule: raw.on_empty_rule.unwrap_or(EmptyRuleAction::Off),
        fixtures_dir: raw.fixtures_dir,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EmptyRuleAction {
    #[default]
    Off,
    Warn,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernanceConfig {
    #[serde(default)]
    pub on_empty_rule: EmptyRuleAction,
    #[serde(default)]
    pub fixtures_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ExtendsEntry {
    Path(String),
    Detailed(ExtendsDetailed),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtendsDetailed {
    pub path: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

impl ExtendsEntry {
    pub fn path(&self) -> &str {
        match self {
            Self::Path(p) => p,
            Self::Detailed(d) => &d.path,
        }
    }

    pub fn sha256(&self) -> Option<&str> {
        match self {
            Self::Path(_) => None,
            Self::Detailed(d) => d.sha256.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedConfig {
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub forbid_inline_ignore: bool,
    #[serde(default)]
    pub forbid_baseline: bool,
    #[serde(default)]
    pub forbid_global_exclude: bool,
}

impl LockedConfig {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
            && !self.forbid_inline_ignore
            && !self.forbid_baseline
            && !self.forbid_global_exclude
    }
}

/// Returns true if `rule_id` is covered by `locked.rules` (exact match, engine prefix,
/// or parent graph stack prefix).
pub fn is_rule_locked(locked: &LockedConfig, rule_id: &str) -> bool {
    let engine_prefix = rule_id.split('/').next().unwrap_or("");
    let graph_stack = rule_id
        .strip_prefix("graph/layer/")
        .and_then(|rest| rest.split_once('/'))
        .map(|(stack, _)| format!("graph/layer/{stack}"));
    locked.rules.iter().any(|r| {
        r == rule_id
            || (!engine_prefix.is_empty() && r == engine_prefix)
            || graph_stack.as_deref() == Some(r.as_str())
    })
}

pub fn normalize_sha256_hex(raw: &str, label: &str) -> Result<String, AppError> {
    let stripped = raw.strip_prefix("sha256:").unwrap_or(raw);
    if stripped.len() != 64 || !stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::Config(format!(
            "invalid sha256 digest in {label}: '{raw}' (expected 64 hex chars, optional `sha256:` prefix)"
        )));
    }
    Ok(stripped.to_ascii_lowercase())
}

pub fn validate_extends(entries: &[ExtendsEntry]) -> Result<(), AppError> {
    for (i, entry) in entries.iter().enumerate() {
        validate_rel_config_path(entry.path(), &format!("`extends[{i}].path`"))?;
        if let Some(digest) = entry.sha256() {
            normalize_sha256_hex(digest, &format!("`extends[{i}].sha256`"))?;
        }
    }
    Ok(())
}

pub fn validate_locked(cfg: &LockedConfig) -> Result<(), AppError> {
    for (i, rule) in cfg.rules.iter().enumerate() {
        if rule.is_empty() || rule.chars().any(char::is_whitespace) {
            return Err(AppError::Config(format!(
                "`locked.rules[{i}]` must be a non-empty rule or engine ID without whitespace"
            )));
        }
    }
    Ok(())
}

pub fn validate_baseline(cfg: &BaselineConfig) -> Result<(), AppError> {
    if let Some(ref raw) = cfg.path {
        validate_rel_config_path(raw, "`baseline.path`")?;
    }
    Ok(())
}

pub fn validate_governance(cfg: &GovernanceConfig) -> Result<(), AppError> {
    if let Some(ref raw) = cfg.fixtures_dir {
        validate_rel_config_path(raw, "`governance.fixtures_dir`")?;
    }
    Ok(())
}

pub fn validate_rel_config_path(raw: &str, label: &str) -> Result<(), AppError> {
    let trimmed = raw.trim();
    if raw != trimmed
        || trimmed.is_empty()
        || trimmed.contains('\\')
        || crate::model::normalize_rel_path(trimmed).is_empty()
    {
        return Err(AppError::Config(format!(
            "{label} must be a clean repository-relative file path without leading/trailing whitespace or backslashes: '{raw}'"
        )));
    }
    let path = Path::new(trimmed);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(AppError::Config(format!(
            "{label} must be a repository-relative path without '..': '{raw}'"
        )));
    }
    Ok(())
}
