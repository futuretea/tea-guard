use super::types::{default_error_severity, default_true};
use super::validate::validate_globs;
use crate::model::{AppError, Severity};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenApiGroupConfig {
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub route_prefixes: Option<Vec<String>>,
    #[serde(default)]
    pub require_security: Option<bool>,
    #[serde(default)]
    pub require_response_envelope: Option<Vec<String>>,
    #[serde(default)]
    pub allowed_tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawOpenApiConfig {
    #[serde(default)]
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) exclude: Vec<String>,
    #[serde(default)]
    pub(super) groups: Vec<OpenApiGroupConfig>,
    #[serde(default)]
    pub(super) route_prefixes: Vec<String>,
    pub(super) require_operation_id: Option<bool>,
    #[serde(default)]
    pub(super) allowed_tags: Vec<String>,
    pub(super) require_security: Option<bool>,
    pub(super) forbid_route_overlap: Option<bool>,
    pub(super) require_explicit_response_fields: Option<bool>,
    #[serde(default)]
    pub(super) require_enum_parameters: Vec<String>,
    #[serde(default)]
    pub(super) require_response_envelope: Vec<String>,
    pub(super) forbid_remote_refs: Option<bool>,
    pub(super) severity: Option<Severity>,
}

pub(super) fn resolve_openapi(raw: RawOpenApiConfig) -> Result<OpenApiConfig, AppError> {
    let cfg = OpenApiConfig {
        paths: raw.paths,
        exclude: raw.exclude,
        groups: raw.groups,
        route_prefixes: raw.route_prefixes,
        require_operation_id: raw.require_operation_id.unwrap_or(false),
        allowed_tags: raw.allowed_tags,
        require_security: raw.require_security.unwrap_or(false),
        forbid_route_overlap: raw.forbid_route_overlap.unwrap_or(true),
        require_explicit_response_fields: raw.require_explicit_response_fields.unwrap_or(false),
        require_enum_parameters: raw.require_enum_parameters,
        require_response_envelope: raw.require_response_envelope,
        forbid_remote_refs: raw.forbid_remote_refs.unwrap_or(true),
        severity: raw.severity.unwrap_or(Severity::Error),
    };
    validate_openapi(&cfg)?;
    Ok(cfg)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenApiConfig {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub groups: Vec<OpenApiGroupConfig>,
    #[serde(default)]
    pub route_prefixes: Vec<String>,
    #[serde(default)]
    pub require_operation_id: bool,
    #[serde(default)]
    pub allowed_tags: Vec<String>,
    #[serde(default)]
    pub require_security: bool,
    #[serde(default = "default_true")]
    pub forbid_route_overlap: bool,
    #[serde(default)]
    pub require_explicit_response_fields: bool,
    #[serde(default)]
    pub require_enum_parameters: Vec<String>,
    #[serde(default)]
    pub require_response_envelope: Vec<String>,
    #[serde(default = "default_true")]
    pub forbid_remote_refs: bool,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
}

impl Default for OpenApiConfig {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            exclude: Vec::new(),
            groups: Vec::new(),
            route_prefixes: Vec::new(),
            require_operation_id: false,
            allowed_tags: Vec::new(),
            require_security: false,
            forbid_route_overlap: true,
            require_explicit_response_fields: false,
            require_enum_parameters: Vec::new(),
            require_response_envelope: Vec::new(),
            forbid_remote_refs: true,
            severity: Severity::Error,
        }
    }
}

impl OpenApiConfig {
    pub fn is_active(&self) -> bool {
        !self.paths.is_empty() || !self.groups.is_empty()
    }
}

pub(super) fn validate_openapi(cfg: &OpenApiConfig) -> Result<(), AppError> {
    validate_globs("openapi.paths", &cfg.paths)?;
    validate_globs("openapi.exclude", &cfg.exclude)?;
    validate_prefixes("openapi.route_prefixes", &cfg.route_prefixes)?;
    validate_non_empty_list("openapi.allowed_tags", &cfg.allowed_tags)?;
    validate_non_empty_list("openapi.require_enum_parameters", &cfg.require_enum_parameters)?;
    validate_non_empty_list("openapi.require_response_envelope", &cfg.require_response_envelope)?;

    let mut seen_groups = HashSet::new();
    for (i, group) in cfg.groups.iter().enumerate() {
        if group.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`openapi.groups[{i}].name` must not be empty"
            )));
        }
        if !cfg.paths.is_empty() && group.name == "default" {
            return Err(AppError::Config(
                "`openapi.groups` cannot use reserved name 'default' when top-level `openapi.paths` is also set"
                    .to_string(),
            ));
        }
        if !seen_groups.insert(group.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate OpenAPI group name '{}'",
                group.name
            )));
        }
        if group.paths.is_empty() {
            return Err(AppError::Config(format!(
                "`openapi.groups[{i}].paths` (group '{}') must not be empty",
                group.name
            )));
        }
        validate_globs(&format!("openapi.groups[{i}].paths"), &group.paths)?;
        validate_globs(&format!("openapi.groups[{i}].exclude"), &group.exclude)?;
        if let Some(ref prefixes) = group.route_prefixes {
            validate_prefixes(&format!("openapi.groups[{i}].route_prefixes"), prefixes)?;
        }
        if let Some(ref tags) = group.allowed_tags {
            validate_non_empty_list(&format!("openapi.groups[{i}].allowed_tags"), tags)?;
        }
        if let Some(ref env) = group.require_response_envelope {
            validate_non_empty_list(
                &format!("openapi.groups[{i}].require_response_envelope"),
                env,
            )?;
        }
    }
    Ok(())
}

fn validate_prefixes(field: &str, prefixes: &[String]) -> Result<(), AppError> {
    for (i, p) in prefixes.iter().enumerate() {
        if p.trim().is_empty() || !p.starts_with('/') {
            return Err(AppError::Config(format!(
                "`{field}[{i}]` ('{p}') must start with '/'"
            )));
        }
    }
    Ok(())
}

fn validate_non_empty_list(field: &str, items: &[String]) -> Result<(), AppError> {
    for (i, item) in items.iter().enumerate() {
        if item.trim().is_empty() {
            return Err(AppError::Config(format!("`{field}[{i}]` must not be empty")));
        }
    }
    Ok(())
}
