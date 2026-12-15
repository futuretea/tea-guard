use super::{default_error_severity, default_true};
use crate::model::{AppError, Severity};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Component, Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClassModifierKind {
    Public,
    Abstract,
    Final,
    Interface,
    Enum,
    Record,
    Annotation,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSelector {
    #[serde(default)]
    pub reside_in: Vec<String>,
    #[serde(default)]
    pub name_matching: Option<String>,
    #[serde(default)]
    pub annotated_with: Vec<String>,
    #[serde(default)]
    pub extend: Vec<String>,
    #[serde(default)]
    pub implement: Vec<String>,
    #[serde(default)]
    pub modifiers: Vec<ClassModifierKind>,
}

impl ClassSelector {
    pub fn is_empty(&self) -> bool {
        self.reside_in.is_empty()
            && self.name_matching.is_none()
            && self.annotated_with.is_empty()
            && self.extend.is_empty()
            && self.implement.is_empty()
            && self.modifiers.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassRuleMust {
    #[serde(default)]
    pub reside_in: Vec<String>,
    #[serde(default)]
    pub name_matching: Option<String>,
    #[serde(default)]
    pub annotated_with: Vec<String>,
    #[serde(default)]
    pub not_annotated_with: Vec<String>,
    #[serde(default)]
    pub extend: Vec<String>,
    #[serde(default)]
    pub implement: Vec<String>,
    #[serde(default)]
    pub modifiers: Vec<ClassModifierKind>,
    #[serde(default)]
    pub not_depend_on: Vec<String>,
}

impl ClassRuleMust {
    pub fn is_empty(&self) -> bool {
        self.reside_in.is_empty()
            && self.name_matching.is_none()
            && self.annotated_with.is_empty()
            && self.not_annotated_with.is_empty()
            && self.extend.is_empty()
            && self.implement.is_empty()
            && self.modifiers.is_empty()
            && self.not_depend_on.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassRuleForbid {
    #[serde(default)]
    pub depend_on: Vec<String>,
    #[serde(default)]
    pub depend_on_annotated: Vec<String>,
    #[serde(default)]
    pub call_methods: Vec<String>,
    #[serde(default)]
    pub annotated_with: Vec<String>,
    #[serde(default)]
    pub extend: Vec<String>,
    #[serde(default)]
    pub implement: Vec<String>,
}

impl ClassRuleForbid {
    pub fn is_empty(&self) -> bool {
        self.depend_on.is_empty()
            && self.depend_on_annotated.is_empty()
            && self.call_methods.is_empty()
            && self.annotated_with.is_empty()
            && self.extend.is_empty()
            && self.implement.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassArchRule {
    pub id: String,
    #[serde(default)]
    pub description: Option<String>,
    pub select: ClassSelector,
    #[serde(default)]
    pub must: Option<ClassRuleMust>,
    #[serde(default)]
    pub forbid: Option<ClassRuleForbid>,
    #[serde(default)]
    pub severity: Option<Severity>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawClassConfig {
    #[serde(default)]
    pub(crate) classes_dirs: Vec<String>,
    pub(crate) require_bytecode: Option<bool>,
    #[serde(default)]
    pub(crate) packages: Vec<String>,
    #[serde(default)]
    pub(crate) exclude_packages: Vec<String>,
    pub(crate) exclude_tests: Option<bool>,
    pub(crate) severity: Option<Severity>,
    pub(crate) forbid_reflection: Option<bool>,
    pub(crate) forbid_field_injection: Option<bool>,
    pub(crate) forbid_package_cycles: Option<bool>,
    #[serde(default)]
    pub(crate) rules: Vec<ClassArchRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassConfig {
    #[serde(default)]
    pub classes_dirs: Vec<String>,
    #[serde(default)]
    pub require_bytecode: bool,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub exclude_packages: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_tests: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
    #[serde(default)]
    pub forbid_reflection: bool,
    #[serde(default)]
    pub forbid_field_injection: bool,
    #[serde(default)]
    pub forbid_package_cycles: bool,
    #[serde(default)]
    pub rules: Vec<ClassArchRule>,
}

impl Default for ClassConfig {
    fn default() -> Self {
        Self {
            classes_dirs: Vec::new(),
            require_bytecode: false,
            packages: Vec::new(),
            exclude_packages: Vec::new(),
            exclude_tests: true,
            severity: Severity::Error,
            forbid_reflection: false,
            forbid_field_injection: false,
            forbid_package_cycles: false,
            rules: Vec::new(),
        }
    }
}

impl ClassConfig {
    pub fn is_active(&self) -> bool {
        !self.classes_dirs.is_empty()
            || self.require_bytecode
            || !self.packages.is_empty()
            || self.forbid_reflection
            || self.forbid_field_injection
            || self.forbid_package_cycles
            || !self.rules.is_empty()
    }
}

pub(crate) fn resolve_class(raw: RawClassConfig) -> Result<ClassConfig, AppError> {
    let cfg = ClassConfig {
        classes_dirs: raw.classes_dirs,
        require_bytecode: raw.require_bytecode.unwrap_or(false),
        packages: raw.packages,
        exclude_packages: raw.exclude_packages,
        exclude_tests: raw.exclude_tests.unwrap_or(true),
        severity: raw.severity.unwrap_or(Severity::Error),
        forbid_reflection: raw.forbid_reflection.unwrap_or(false),
        forbid_field_injection: raw.forbid_field_injection.unwrap_or(false),
        forbid_package_cycles: raw.forbid_package_cycles.unwrap_or(false),
        rules: raw.rules,
    };
    validate_class(&cfg)?;
    Ok(cfg)
}

fn validate_class(cfg: &ClassConfig) -> Result<(), AppError> {
    for (i, dir) in cfg.classes_dirs.iter().enumerate() {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err(AppError::Config(format!(
                "`class.classes_dirs[{i}]` must not be empty"
            )));
        }
        let p = Path::new(trimmed);
        if trimmed != dir
            || p.is_absolute()
            || p.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(AppError::Config(format!(
                "`class.classes_dirs[{i}]` ('{dir}') must be a trimmed repository-relative path without '..'"
            )));
        }
    }
    validate_pkg_patterns("class.packages", &cfg.packages)?;
    validate_pkg_patterns("class.exclude_packages", &cfg.exclude_packages)?;

    let mut seen_ids = HashSet::new();
    for (i, rule) in cfg.rules.iter().enumerate() {
        validate_arch_rule(i, rule, &mut seen_ids)?;
    }
    Ok(())
}

fn validate_arch_rule<'a>(
    idx: usize,
    rule: &'a ClassArchRule,
    seen_ids: &mut HashSet<&'a str>,
) -> Result<(), AppError> {
    let id = rule.id.trim();
    if id.is_empty() {
        return Err(AppError::Config(format!(
            "`class.rules[{idx}].id` must not be empty"
        )));
    }
    if !seen_ids.insert(id) {
        return Err(AppError::Config(format!(
            "duplicate `class.rules` id '{id}'"
        )));
    }
    if rule.select.is_empty() {
        return Err(AppError::Config(format!(
            "`class.rules[{idx}]` ('{id}') must specify at least one condition in `select`"
        )));
    }
    let has_must = rule.must.as_ref().is_some_and(|m| !m.is_empty());
    let has_forbid = rule.forbid.as_ref().is_some_and(|f| !f.is_empty());
    if !has_must && !has_forbid {
        return Err(AppError::Config(format!(
            "`class.rules[{idx}]` ('{id}') must specify at least one assertion in `must` or `forbid`"
        )));
    }
    validate_selector(idx, &rule.select)?;
    if let Some(ref must) = rule.must {
        validate_must(idx, must)?;
    }
    if let Some(ref forbid) = rule.forbid {
        validate_forbid(idx, forbid)?;
    }
    Ok(())
}

fn validate_selector(idx: usize, sel: &ClassSelector) -> Result<(), AppError> {
    validate_pkg_patterns(&format!("class.rules[{idx}].select.reside_in"), &sel.reside_in)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].select.annotated_with"), &sel.annotated_with)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].select.extend"), &sel.extend)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].select.implement"), &sel.implement)?;
    if let Some(ref pat) = sel.name_matching {
        validate_regex(&format!("class.rules[{idx}].select.name_matching"), pat)?;
    }
    Ok(())
}

fn validate_must(idx: usize, must: &ClassRuleMust) -> Result<(), AppError> {
    validate_pkg_patterns(&format!("class.rules[{idx}].must.reside_in"), &must.reside_in)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].must.annotated_with"), &must.annotated_with)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].must.not_annotated_with"), &must.not_annotated_with)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].must.extend"), &must.extend)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].must.implement"), &must.implement)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].must.not_depend_on"), &must.not_depend_on)?;
    if let Some(ref pat) = must.name_matching {
        validate_regex(&format!("class.rules[{idx}].must.name_matching"), pat)?;
    }
    Ok(())
}

fn validate_forbid(idx: usize, forbid: &ClassRuleForbid) -> Result<(), AppError> {
    validate_pkg_patterns(&format!("class.rules[{idx}].forbid.depend_on"), &forbid.depend_on)?;
    validate_pkg_patterns(
        &format!("class.rules[{idx}].forbid.depend_on_annotated"),
        &forbid.depend_on_annotated,
    )?;
    validate_pkg_patterns(&format!("class.rules[{idx}].forbid.annotated_with"), &forbid.annotated_with)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].forbid.extend"), &forbid.extend)?;
    validate_pkg_patterns(&format!("class.rules[{idx}].forbid.implement"), &forbid.implement)?;
    for (j, call) in forbid.call_methods.iter().enumerate() {
        if call.is_empty()
            || call.trim() != call
            || !call.contains('.')
            || call.starts_with('.')
            || call.ends_with('.')
            || call.contains("..")
        {
            return Err(AppError::Config(format!(
                "`class.rules[{idx}].forbid.call_methods[{j}]` ('{call}') must be '<class>.<method>' (e.g. 'java.lang.System.exit')"
            )));
        }
    }
    Ok(())
}

fn validate_pkg_patterns(field: &str, patterns: &[String]) -> Result<(), AppError> {
    for (i, pat) in patterns.iter().enumerate() {
        if pat.is_empty() || pat.trim() != pat {
            return Err(AppError::Config(format!(
                "`{field}[{i}]` must not be empty or have leading/trailing whitespace"
            )));
        }
        let valid = pat
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$' | '*'));
        if !valid || pat.starts_with('.') || pat.ends_with('.') || pat.contains("..") {
            return Err(AppError::Config(format!(
                "`{field}[{i}]` ('{pat}') is not a valid dot-separated pattern (use '*' for one segment and '**' for recursive sub-packages)"
            )));
        }
    }
    Ok(())
}

fn validate_regex(field: &str, pattern: &str) -> Result<(), AppError> {
    if pattern.trim().is_empty() {
        return Err(AppError::Config(format!("`{field}` must not be empty")));
    }
    Regex::new(pattern)
        .map(|_| ())
        .map_err(|e| AppError::Config(format!("invalid regex '{pattern}' in `{field}`: {e}")))
}
