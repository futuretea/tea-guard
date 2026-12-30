mod graph_pattern;
mod sql;
mod sync;

pub(crate) use graph_pattern::{validate_graph, validate_pattern_rules, validate_primitives};
pub(crate) use sql::validate_sql;
pub(crate) use sync::{validate_frozen_paths, validate_sync};

use crate::config::schema::{
    validate_glob, validate_globs, ClonesConfig, CoChangeRule, DocsConfig, PluginConfig,
    RadarConfig, SizeConfig, StructureConfig, MAX_PLUGIN_TIMEOUT_MS,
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

fn validate_warn_pair(
    scope: &str,
    warn_field: &str,
    max_field: &str,
    warn: Option<usize>,
    max: usize,
) -> Result<(), AppError> {
    if let Some(w) = warn {
        if w == 0 || w >= max {
            return Err(AppError::Config(format!(
                "`{scope}.{warn_field}` ({w}) must be > 0 and < `{scope}.{max_field}` ({max})"
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_size(size: &SizeConfig) -> Result<(), AppError> {
    validate_globs("size.exclude", &size.exclude)?;
    validate_warn_pair("size", "warn_file_lines", "max_file_lines", size.warn_file_lines, size.max_file_lines)?;
    validate_warn_pair("size", "warn_func_lines", "max_func_lines", size.warn_func_lines, size.max_func_lines)?;
    validate_warn_pair("size", "warn_cyclomatic", "max_cyclomatic", size.warn_cyclomatic, size.max_cyclomatic)?;
    for (i, ov) in size.overrides.iter().enumerate() {
        if ov.paths.is_empty() {
            return Err(AppError::Config(format!(
                "`size.overrides[{i}].paths` must not be empty"
            )));
        }
        validate_globs(&format!("size.overrides[{i}].paths"), &ov.paths)?;
        let scope = format!("size.overrides[{i}]");
        validate_warn_pair(
            &scope,
            "warn_file_lines",
            "max_file_lines",
            ov.warn_file_lines.or(size.warn_file_lines),
            ov.max_file_lines.unwrap_or(size.max_file_lines),
        )?;
        validate_warn_pair(
            &scope,
            "warn_func_lines",
            "max_func_lines",
            ov.warn_func_lines.or(size.warn_func_lines),
            ov.max_func_lines.unwrap_or(size.max_func_lines),
        )?;
        validate_warn_pair(
            &scope,
            "warn_cyclomatic",
            "max_cyclomatic",
            ov.warn_cyclomatic.or(size.warn_cyclomatic),
            ov.max_cyclomatic.unwrap_or(size.max_cyclomatic),
        )?;
    }
    validate_asset_budgets(&size.asset_budgets)?;
    Ok(())
}

fn validate_asset_budgets(rules: &[crate::config::schema::AssetBudgetRule]) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`size.asset_budgets[{i}].name` must not be empty"
            )));
        }
        if !seen.insert(rule.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate `size.asset_budgets` rule name '{}'",
                rule.name
            )));
        }
        if rule.paths.is_empty() {
            return Err(AppError::Config(format!(
                "`size.asset_budgets[{i}].paths` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(&format!("size.asset_budgets[{i}].paths"), &rule.paths)?;
        validate_globs(&format!("size.asset_budgets[{i}].exclude"), &rule.exclude)?;
        if rule.max_bytes == 0 {
            return Err(AppError::Config(format!(
                "`size.asset_budgets[{i}].max_bytes` (name '{}') must be > 0",
                rule.name
            )));
        }
        if let Some(w) = rule.warn_bytes {
            if w == 0 || w >= rule.max_bytes {
                return Err(AppError::Config(format!(
                    "`size.asset_budgets[{i}].warn_bytes` ({w}) must be > 0 and < `max_bytes` ({})",
                    rule.max_bytes
                )));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_clones(clones: &ClonesConfig) -> Result<(), AppError> {
    if clones.paths.is_empty() {
        return Err(AppError::Config("`clones.paths` must not be empty".into()));
    }
    validate_globs("clones.paths", &clones.paths)?;
    validate_globs("clones.exclude", &clones.exclude)?;
    if clones.min_nodes == 0 {
        return Err(AppError::Config("`clones.min_nodes` must be >= 1".into()));
    }
    if clones.min_lines == 0 {
        return Err(AppError::Config("`clones.min_lines` must be >= 1".into()));
    }
    if clones.min_occurrences < 2 {
        return Err(AppError::Config(format!(
            "`clones.min_occurrences` must be >= 2, got {}",
            clones.min_occurrences
        )));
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
    validate_globs(
        "structure.workspace_deps.exclude_workspaces",
        &structure.workspace_deps.exclude_workspaces,
    )?;
    validate_frozen_paths(&structure.frozen_paths)?;
    for (i, item) in structure.workspace_deps.allowlist.iter().enumerate() {
        if item.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`structure.workspace_deps.allowlist[{i}]` must not be empty"
            )));
        }
    }
    for (i, item) in structure.package_hardening.allowlist.iter().enumerate() {
        if item.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`structure.package_hardening.allowlist[{i}]` must not be empty"
            )));
        }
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
    validate_docs_coverage(&docs.coverage)?;
    Ok(())
}

fn validate_docs_coverage(rules: &[crate::config::schema::DocsCoverageRule]) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`docs.coverage[{i}].name` must not be empty"
            )));
        }
        if !seen.insert(rule.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate `docs.coverage` rule name '{}'",
                rule.name
            )));
        }
        if rule.from.is_empty() {
            return Err(AppError::Config(format!(
                "`docs.coverage[{i}].from` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(&format!("docs.coverage[{i}].from"), &rule.from)?;
        validate_globs(&format!("docs.coverage[{i}].exclude"), &rule.exclude)?;
        if rule.extract.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`docs.coverage[{i}].extract` (name '{}') must not be empty",
                rule.name
            )));
        }
        let extract_re = Regex::new(&rule.extract).map_err(|err| {
            AppError::Config(format!(
                "invalid regex in `docs.coverage[{i}].extract` (name '{}'): {err}",
                rule.name
            ))
        })?;
        if let Some(ref tpl) = rule.extract_template {
            validate_extract_template(i, &rule.name, tpl, extract_re.captures_len())?;
        }
        validate_docs_coverage_targets(i, rule)?;
        for (k, entry) in rule.allowlist.iter().enumerate() {
            if entry.trim().is_empty() {
                return Err(AppError::Config(format!(
                    "`docs.coverage[{i}].allowlist[{k}]` (name '{}') must not be empty",
                    rule.name
                )));
            }
        }
    }
    Ok(())
}

fn validate_docs_coverage_targets(
    i: usize,
    rule: &crate::config::schema::DocsCoverageRule,
) -> Result<(), AppError> {
    if rule.require_in.is_empty() {
        return Err(AppError::Config(format!(
            "`docs.coverage[{i}].require_in` (name '{}') must not be empty",
            rule.name
        )));
    }
    for (j, target) in rule.require_in.iter().enumerate() {
        if target.paths.is_empty() {
            return Err(AppError::Config(format!(
                "`docs.coverage[{i}].require_in[{j}].paths` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(
            &format!("docs.coverage[{i}].require_in[{j}].paths"),
            &target.paths,
        )?;
        if let Some(ref tpl) = target.pattern {
            if !tpl.contains("{symbol}") {
                return Err(AppError::Config(format!(
                    "`docs.coverage[{i}].require_in[{j}].pattern` (name '{}') must contain `{{symbol}}`",
                    rule.name
                )));
            }
            let sample = tpl.replace("{symbol}", "SYM_PLACEHOLDER");
            Regex::new(&sample).map_err(|err| {
                AppError::Config(format!(
                    "invalid regex template in `docs.coverage[{i}].require_in[{j}].pattern` (name '{}'): {err}",
                    rule.name
                ))
            })?;
        }
        if let Some(ref ext) = target.extract {
            if ext.trim().is_empty() {
                return Err(AppError::Config(format!(
                    "`docs.coverage[{i}].require_in[{j}].extract` (name '{}') must not be empty",
                    rule.name
                )));
            }
            Regex::new(ext).map_err(|err| {
                AppError::Config(format!(
                    "invalid regex in `docs.coverage[{i}].require_in[{j}].extract` (name '{}'): {err}",
                    rule.name
                ))
            })?;
        }
    }
    if rule.forbid_dangling_targets && !rule.require_in.iter().any(|t| t.extract.is_some()) {
        return Err(AppError::Config(format!(
            "`docs.coverage[{i}].forbid_dangling_targets: true` (name '{}') requires at least one `require_in[].extract` regex",
            rule.name
        )));
    }
    Ok(())
}

fn validate_extract_template(
    i: usize,
    name: &str,
    tpl: &str,
    captures_len: usize,
) -> Result<(), AppError> {
    if tpl.trim().is_empty() {
        return Err(AppError::Config(format!(
            "`docs.coverage[{i}].extract_template` (name '{name}') must not be empty"
        )));
    }
    let bytes = tpl.as_bytes();
    let mut pos = 0;
    let mut found_placeholder = false;
    while pos < bytes.len() {
        if bytes[pos] != b'{' {
            pos += 1;
            continue;
        }
        let Some(rel_end) = tpl[pos + 1..].find('}') else {
            return Err(AppError::Config(format!(
                "unclosed '{{' in `docs.coverage[{i}].extract_template` (name '{name}')"
            )));
        };
        let inner = &tpl[pos + 1..pos + 1 + rel_end];
        let (idx_str, modifier) = match inner.split_once(':') {
            Some((a, b)) => (a, Some(b)),
            None => (inner, None),
        };
        let cap_idx: usize = idx_str.parse().map_err(|_| {
            AppError::Config(format!(
                "invalid capture placeholder '{{{inner}}}' in `docs.coverage[{i}].extract_template` (name '{name}')"
            ))
        })?;
        if cap_idx == 0 || cap_idx >= captures_len {
            return Err(AppError::Config(format!(
                "capture index {{{cap_idx}}} out of range in `docs.coverage[{i}].extract_template` (name '{name}'); regex has {} capture group(s)",
                captures_len.saturating_sub(1)
            )));
        }
        if let Some(m) = modifier {
            if !matches!(m, "upper" | "lower") {
                return Err(AppError::Config(format!(
                    "unsupported modifier ':{m}' in `docs.coverage[{i}].extract_template` (name '{name}'); expected ':upper' or ':lower'"
                )));
            }
        }
        found_placeholder = true;
        pos += rel_end + 2;
    }
    if !found_placeholder {
        return Err(AppError::Config(format!(
            "`docs.coverage[{i}].extract_template` (name '{name}') must reference at least one capture group like '{{1}}'"
        )));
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
    if radar.co_change_min_commits < 2 {
        return Err(AppError::Config(format!(
            "`radar.co_change_min_commits` must be >= 2, got {}",
            radar.co_change_min_commits
        )));
    }
    if radar.co_change_min_confidence_pct == 0 || radar.co_change_min_confidence_pct > 100 {
        return Err(AppError::Config(format!(
            "`radar.co_change_min_confidence_pct` must be in 1..=100, got {}",
            radar.co_change_min_confidence_pct
        )));
    }
    if radar.clone_min_nodes == 0 {
        return Err(AppError::Config("`radar.clone_min_nodes` must be >= 1".into()));
    }
    if radar.clone_min_lines == 0 {
        return Err(AppError::Config("`radar.clone_min_lines` must be >= 1".into()));
    }
    for (i, pat) in radar.ignore_commit_patterns.iter().enumerate() {
        if pat.is_empty() {
            return Err(AppError::Config(format!(
                "`radar.ignore_commit_patterns[{i}]` must not be empty"
            )));
        }
        Regex::new(pat).map_err(|err| {
            AppError::Config(format!(
                "invalid regex in `radar.ignore_commit_patterns[{i}]`: {err}"
            ))
        })?;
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
        validate_globs(&format!("co_change[{i}].exclude"), &rule.exclude)?;
        validate_co_change_templates(i, rule)?;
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

fn validate_co_change_templates(i: usize, rule: &CoChangeRule) -> Result<(), AppError> {
    use crate::config::schema::{co_change_pattern_to_glob, extract_co_change_placeholders};
    let mut when_vars_per_pat: Vec<HashSet<String>> = Vec::with_capacity(rule.when.len());
    for (j, pat) in rule.when.iter().enumerate() {
        let vars = extract_co_change_placeholders(pat).map_err(|e| {
            AppError::Config(format!("invalid placeholder in `co_change[{i}].when[{j}]` ('{pat}'): {e}"))
        })?;
        let mut seen = HashSet::new();
        for (name, _) in vars {
            if !seen.insert(name.clone()) {
                return Err(AppError::Config(format!(
                    "duplicate placeholder '{{{name}}}' in `co_change[{i}].when[{j}]` ('{pat}')"
                )));
            }
        }
        validate_glob(&format!("co_change[{i}].when[{j}]"), &co_change_pattern_to_glob(pat))?;
        when_vars_per_pat.push(seen);
    }
    for (j, pat) in rule.require.iter().enumerate() {
        let vars = extract_co_change_placeholders(pat).map_err(|e| {
            AppError::Config(format!("invalid placeholder in `co_change[{i}].require[{j}]` ('{pat}'): {e}"))
        })?;
        for (name, _) in &vars {
            if !when_vars_per_pat.iter().all(|set| set.contains(name)) {
                return Err(AppError::Config(format!(
                    "placeholder '{{{name}}}' in `co_change[{i}].require[{j}]` (id '{}') must be captured by every `when` pattern",
                    rule.id
                )));
            }
        }
        validate_glob(&format!("co_change[{i}].require[{j}]"), &co_change_pattern_to_glob(pat))?;
    }
    Ok(())
}
