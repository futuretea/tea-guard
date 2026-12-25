use crate::config::schema::{
    co_change_pattern_to_glob, extract_co_change_placeholders, validate_glob, validate_globs,
    validate_rel_config_path, FrozenPathRule, KeyParityRule, MirrorRule, SyncConfig,
};
use crate::model::AppError;
use std::collections::HashSet;

pub(crate) fn validate_frozen_paths(rules: &[FrozenPathRule]) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`structure.frozen_paths[{i}].name` must not be empty"
            )));
        }
        if !seen.insert(rule.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate `structure.frozen_paths` rule name '{}'",
                rule.name
            )));
        }
        if rule.paths.is_empty() {
            return Err(AppError::Config(format!(
                "`structure.frozen_paths[{i}].paths` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(&format!("structure.frozen_paths[{i}].paths"), &rule.paths)?;
        validate_globs(&format!("structure.frozen_paths[{i}].exclude"), &rule.exclude)?;
    }
    Ok(())
}

pub(crate) fn validate_sync(sync: &SyncConfig) -> Result<(), AppError> {
    validate_mirrors(&sync.mirrors)?;
    validate_key_parity(&sync.key_parity)?;
    Ok(())
}

fn validate_mirrors(rules: &[MirrorRule]) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`sync.mirrors[{i}].name` must not be empty"
            )));
        }
        if !seen.insert(rule.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate `sync.mirrors` rule name '{}'",
                rule.name
            )));
        }
        validate_mirror_pair(i, rule)?;
        validate_globs(&format!("sync.mirrors[{i}].exclude"), &rule.exclude)?;
    }
    Ok(())
}

fn validate_mirror_pair(i: usize, rule: &MirrorRule) -> Result<(), AppError> {
    for (field, raw) in [("source", &rule.source), ("target", &rule.target)] {
        if raw.trim().is_empty() || raw.trim() != raw {
            return Err(AppError::Config(format!(
                "`sync.mirrors[{i}].{field}` (name '{}') must not be empty or have leading/trailing whitespace",
                rule.name
            )));
        }
        if raw.contains('\\') {
            return Err(AppError::Config(format!(
                "`sync.mirrors[{i}].{field}` ('{raw}') must use forward slashes ('/')"
            )));
        }
        let p = std::path::Path::new(raw);
        if p.is_absolute()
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
                "`sync.mirrors[{i}].{field}` ('{raw}') must be repository-relative without '..'"
            )));
        }
    }
    let src_phs = extract_co_change_placeholders(&rule.source).map_err(|e| {
        AppError::Config(format!(
            "invalid placeholder in `sync.mirrors[{i}].source` (name '{}'): {e}",
            rule.name
        ))
    })?;
    let mut src_names = HashSet::new();
    for (name, _) in &src_phs {
        if !src_names.insert(name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate placeholder '{{{name}}}' in `sync.mirrors[{i}].source` (name '{}')",
                rule.name
            )));
        }
    }
    let dst_phs = extract_co_change_placeholders(&rule.target).map_err(|e| {
        AppError::Config(format!(
            "invalid placeholder in `sync.mirrors[{i}].target` (name '{}'): {e}",
            rule.name
        ))
    })?;
    for (name, _) in &dst_phs {
        if !src_names.contains(name.as_str()) {
            return Err(AppError::Config(format!(
                "placeholder '{{{name}}}' in `sync.mirrors[{i}].target` (name '{}') is not captured by `source`",
                rule.name
            )));
        }
    }
    let src_glob = co_change_pattern_to_glob(&rule.source);
    let dst_glob = co_change_pattern_to_glob(&rule.target);
    validate_glob(&format!("sync.mirrors[{i}].source"), &src_glob)?;
    validate_glob(&format!("sync.mirrors[{i}].target"), &dst_glob)?;
    let stripped_target = strip_valid_placeholders(&rule.target, &dst_phs);
    if stripped_target
        .chars()
        .any(|c| matches!(c, '*' | '?' | '[' | ']' | '{' | '}'))
    {
        return Err(AppError::Config(format!(
            "`sync.mirrors[{i}].target` (name '{}') must not contain raw glob metacharacters outside `{{name}}`/`{{**name}}` placeholders",
            rule.name
        )));
    }
    Ok(())
}

fn strip_valid_placeholders(pat: &str, phs: &[(String, bool)]) -> String {
    let mut s = pat.to_string();
    for (name, is_multi) in phs {
        let token = if *is_multi {
            format!("{{**{name}}}")
        } else {
            format!("{{{name}}}")
        };
        s = s.replace(&token, "x");
    }
    s
}

fn validate_key_parity(rules: &[KeyParityRule]) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`sync.key_parity[{i}].name` must not be empty"
            )));
        }
        if !seen.insert(rule.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate `sync.key_parity` rule name '{}'",
                rule.name
            )));
        }
        validate_rel_config_path(&rule.base, &format!("`sync.key_parity[{i}].base`"))?;
        if rule.targets.is_empty() {
            return Err(AppError::Config(format!(
                "`sync.key_parity[{i}].targets` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(&format!("sync.key_parity[{i}].targets"), &rule.targets)?;
        validate_globs(&format!("sync.key_parity[{i}].exclude"), &rule.exclude)?;
        for (k, sfx) in rule.ignore_plural_suffixes.iter().enumerate() {
            if sfx.trim().is_empty() {
                return Err(AppError::Config(format!(
                    "`sync.key_parity[{i}].ignore_plural_suffixes[{k}]` must not be empty"
                )));
            }
        }
        for (k, entry) in rule.allowlist.iter().enumerate() {
            if entry.trim().is_empty() {
                return Err(AppError::Config(format!(
                    "`sync.key_parity[{i}].allowlist[{k}]` must not be empty"
                )));
            }
        }
    }
    Ok(())
}
