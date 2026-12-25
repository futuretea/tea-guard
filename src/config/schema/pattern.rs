use crate::model::Severity;
use serde::{Deserialize, Serialize};

fn default_all_paths() -> Vec<String> {
    vec!["**/*".to_string()]
}

fn default_error_severity() -> Severity {
    Severity::Error
}

/// Scope over which regex combinators (`all_of`, `unless_matching`) are evaluated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PatternScope {
    #[default]
    File,
    Function,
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
    pub within: PatternScope,
    #[serde(default)]
    pub all_of: Vec<String>,
    #[serde(default)]
    pub unless_matching: Option<String>,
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
