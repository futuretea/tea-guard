use super::{default_all_paths, default_error_severity, default_true};
use crate::model::Severity;
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoUnreachableRule {
    pub name: String,
    pub scope: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub entrypoints: Vec<String>,
    #[serde(default = "default_true")]
    pub ignore_test_importers: bool,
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
    #[serde(default)]
    pub no_unreachable: Vec<NoUnreachableRule>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeOverride {
    pub paths: Vec<String>,
    #[serde(default)]
    pub warn_file_lines: Option<usize>,
    #[serde(default)]
    pub max_file_lines: Option<usize>,
    #[serde(default)]
    pub warn_func_lines: Option<usize>,
    #[serde(default)]
    pub max_func_lines: Option<usize>,
    #[serde(default)]
    pub warn_cyclomatic: Option<usize>,
    #[serde(default)]
    pub max_cyclomatic: Option<usize>,
    #[serde(default)]
    pub legacy_growth_limit: Option<usize>,
    #[serde(default)]
    pub legacy_func_growth_limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetBudgetRule {
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    pub max_bytes: u64,
    #[serde(default)]
    pub warn_bytes: Option<u64>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub warn_file_lines: Option<usize>,
    #[serde(default = "default_max_file_lines")]
    pub max_file_lines: usize,
    #[serde(default)]
    pub warn_func_lines: Option<usize>,
    #[serde(default = "default_max_func_lines")]
    pub max_func_lines: usize,
    #[serde(default)]
    pub warn_cyclomatic: Option<usize>,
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
    #[serde(default)]
    pub asset_budgets: Vec<AssetBudgetRule>,
}

impl Default for SizeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            warn_file_lines: None,
            max_file_lines: 600,
            warn_func_lines: None,
            max_func_lines: 80,
            warn_cyclomatic: None,
            max_cyclomatic: 15,
            legacy_growth_limit: 30,
            legacy_func_growth_limit: 10,
            exclude_tests: false,
            exclude: Vec::new(),
            overrides: Vec::new(),
            asset_budgets: Vec::new(),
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

fn default_cycles_name() -> String {
    "no-cycles".to_string()
}

/// Extract template placeholders (`{name}` single-segment or `{**name}` multi-segment)
/// from a `co_change` pattern while leaving glob alternations like `{ts,tsx}` untouched.
pub fn extract_co_change_placeholders(pat: &str) -> Result<Vec<(String, bool)>, String> {
    let bytes = pat.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if let Some(ch) = pat[i + 1..].chars().next() {
                i += 1 + ch.len_utf8();
                continue;
            }
        }
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        let Some(rel_end) = pat[i + 1..].find('}') else {
            break;
        };
        let inner = &pat[i + 1..i + 1 + rel_end];
        if inner.is_empty() {
            return Err("empty `{}` placeholder".into());
        }
        if !inner.contains(',') {
            if let Some(rest) = inner.strip_prefix("**") {
                if is_placeholder_ident(rest) {
                    out.push((rest.to_string(), true));
                } else {
                    return Err(format!("invalid placeholder '{{{inner}}}'"));
                }
            } else if is_placeholder_ident(inner) {
                out.push((inner.to_string(), false));
            }
        }
        i += rel_end + 2;
    }
    Ok(out)
}

/// Replace `{**name}` with `**` and `{name}` with `*` so glob validation and file counting work.
pub fn co_change_pattern_to_glob(pat: &str) -> String {
    let bytes = pat.as_bytes();
    let mut out = String::with_capacity(pat.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if let Some(ch) = pat[i + 1..].chars().next() {
                out.push('\\');
                out.push(ch);
                i += 1 + ch.len_utf8();
                continue;
            }
        }
        if bytes[i] == b'{' {
            if let Some(rel_end) = pat[i + 1..].find('}') {
                let inner = &pat[i + 1..i + 1 + rel_end];
                if !inner.contains(',') {
                    if let Some(rest) = inner.strip_prefix("**") {
                        if is_placeholder_ident(rest) {
                            out.push_str("**");
                            i += rel_end + 2;
                            continue;
                        }
                    } else if is_placeholder_ident(inner) {
                        out.push('*');
                        i += rel_end + 2;
                        continue;
                    }
                }
            }
        }
        let ch = pat[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_placeholder_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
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
