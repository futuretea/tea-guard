mod graph_pattern;
mod sql;

pub(crate) use graph_pattern::{validate_graph, validate_pattern_rules, validate_primitives};
pub(crate) use sql::validate_sql;

use crate::config::schema::{
    validate_glob, validate_globs, CoChangeRule, DocsConfig, PluginConfig, RadarConfig, SizeConfig,
    StructureConfig, MAX_PLUGIN_TIMEOUT_MS,
};
use crate::model::AppError;
use regex::Regex;
use std::collections::HashSet;

pub(crate) fn validate_plugins(plugins: &[PluginConfig]) -> Result<(), AppError> {
    let mut seen_ids = HashSet::new();
    for (i, plugin) in plugins.iter().enumerate() {
        if plugin.id.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`plugins[{i}].id` must not be empty"
            )));
        }
        if !seen_ids.insert(plugin.id.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate plugin id '{}'",
                plugin.id
            )));
        }
        if plugin.argv.is_empty() || plugin.argv[0].trim().is_empty() {
            return Err(AppError::Config(format!(
                "`plugins[{i}].argv` (id '{}') must have a non-empty executable in argv[0]",
                plugin.id
            )));
        }
        if plugin.timeout_ms == 0 || plugin.timeout_ms > MAX_PLUGIN_TIMEOUT_MS {
            return Err(AppError::Config(format!(
                "`plugins[{i}].timeout_ms` (id '{}') must be in 1..={MAX_PLUGIN_TIMEOUT_MS}, got {}",
                plugin.id, plugin.timeout_ms
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_size(size: &SizeConfig) -> Result<(), AppError> {
    validate_globs("size.exclude", &size.exclude)?;
    for (i, ov) in size.overrides.iter().enumerate() {
        if ov.paths.is_empty() {
            return Err(AppError::Config(format!(
                "`size.overrides[{i}].paths` must not be empty"
            )));
        }
        validate_globs(&format!("size.overrides[{i}].paths"), &ov.paths)?;
    }
    Ok(())
}

pub(crate) fn validate_structure(structure: &StructureConfig) -> Result<(), AppError> {
    validate_globs("structure.paths", &structure.paths)?;
    validate_globs("structure.exclude", &structure.exclude)?;
    validate_globs("structure.forbid_paths", &structure.forbid_paths)?;
    for (i, pat) in structure.forbid_paths.iter().enumerate() {
        let p = std::path::Path::new(pat);
        if pat.trim().is_empty()
            || p.is_absolute()
            || p.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(AppError::Config(format!(
                "`structure.forbid_paths[{i}]` ('{pat}') must be a repository-relative path without '..'"
            )));
        }
    }
    for (i, name) in structure.forbid_dir_names.iter().enumerate() {
        if name.trim().is_empty() || name.contains('/') || name.contains('\\') {
            return Err(AppError::Config(format!(
                "`structure.forbid_dir_names[{i}]` ('{name}') must be a single non-empty directory name"
            )));
        }
    }
    for (i, ov) in structure.overrides.iter().enumerate() {
        validate_glob(&format!("structure.overrides[{i}].path"), &ov.path)?;
    }
    Ok(())
}

pub(crate) fn validate_docs(docs: &DocsConfig) -> Result<(), AppError> {
    validate_globs("docs.paths", &docs.paths)?;
    validate_globs("docs.exclude", &docs.exclude)?;
    validate_globs("docs.ignore_patterns", &docs.ignore_patterns)?;
    for (i, root) in docs.roots.iter().enumerate() {
        let p = std::path::Path::new(root);
        let norm = crate::model::normalize_rel_path(root);
        if norm.is_empty()
            || root.contains('*')
            || root.contains('?')
            || p.is_absolute()
            || p.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(AppError::Config(format!(
                "`docs.roots[{i}]` ('{root}') must be a non-root literal repository-relative directory name without '..'"
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_radar(radar: &RadarConfig) -> Result<(), AppError> {
    validate_globs("radar.orphan_exclude", &radar.orphan_exclude)?;
    validate_globs("radar.bypass_ignore", &radar.bypass_ignore)?;
    if radar.cross_domain_fix_threshold < 2 {
        return Err(AppError::Config(format!(
            "`radar.cross_domain_fix_threshold` must be >= 2, got {}",
            radar.cross_domain_fix_threshold
        )));
    }
    if radar.bypass_min_wrapper_callers < 3 {
        return Err(AppError::Config(format!(
            "`radar.bypass_min_wrapper_callers` must be >= 3 (matching the 3:1 minority bypass ratio), got {}",
            radar.bypass_min_wrapper_callers
        )));
    }
    Ok(())
}

pub(crate) fn validate_co_change(rules: &[CoChangeRule]) -> Result<(), AppError> {
    let mut seen_ids = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        if rule.id.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`co_change[{i}].id` must not be empty"
            )));
        }
        if !seen_ids.insert(rule.id.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate co_change rule id '{}'",
                rule.id
            )));
        }
        if rule.when.is_empty() {
            return Err(AppError::Config(format!(
                "`co_change[{i}].when` (id '{}') must not be empty",
                rule.id
            )));
        }
        if rule.require.is_empty() {
            return Err(AppError::Config(format!(
                "`co_change[{i}].require` (id '{}') must not be empty",
                rule.id
            )));
        }
        if rule.message.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`co_change[{i}].message` (id '{}') must not be empty",
                rule.id
            )));
        }
        validate_globs(&format!("co_change[{i}].when"), &rule.when)?;
        validate_globs(&format!("co_change[{i}].exclude"), &rule.exclude)?;
        validate_globs(&format!("co_change[{i}].require"), &rule.require)?;
        if let Some(ref re) = rule.when_matching {
            if re.is_empty() {
                return Err(AppError::Config(format!(
                    "`co_change[{i}].when_matching` (id '{}') must not be empty",
                    rule.id
                )));
            }
            Regex::new(re).map_err(|err| {
                AppError::Config(format!(
                    "invalid regex in `co_change[{i}].when_matching` (id '{}'): {err}",
                    rule.id
                ))
            })?;
        }
    }
    Ok(())
}
