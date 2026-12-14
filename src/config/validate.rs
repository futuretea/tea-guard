use super::types::{
    CoChangeRule, DocsConfig, GraphConfig, LayerStack, PatternRule, PluginConfig, PrimitiveRule,
    RadarConfig, SizeConfig, StructureConfig, MAX_PLUGIN_TIMEOUT_MS,
};
use crate::model::AppError;
use globset::GlobBuilder;
use regex::Regex;
use std::collections::HashSet;

const SUPPORTED_QUERY_LANGUAGES: &[&str] = &[
    "typescript",
    "tsx",
    "javascript",
    "jsx",
    "go",
    "python",
    "rust",
    "java",
    "kotlin",
    "scala",
    "swift",
    "php",
    "ruby",
    "csharp",
    "c",
    "cpp",
    "lua",
];

pub(super) fn validate_glob(field: &str, pattern: &str) -> Result<(), AppError> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|_| ())
        .map_err(|err| AppError::Config(format!("invalid glob '{pattern}' in `{field}`: {err}")))
}

pub(super) fn validate_globs(field: &str, patterns: &[String]) -> Result<(), AppError> {
    for (idx, pattern) in patterns.iter().enumerate() {
        validate_glob(&format!("{field}[{idx}]"), pattern)?;
    }
    Ok(())
}

pub(super) fn validate_graph(graph: &GraphConfig) -> Result<(), AppError> {
    for (i, rule) in graph.no_relative_parent.iter().enumerate() {
        validate_globs(&format!("graph.no_relative_parent[{i}].paths"), &rule.paths)?;
        validate_globs(
            &format!("graph.no_relative_parent[{i}].exclude"),
            &rule.exclude,
        )?;
    }

    validate_layer_stacks(&graph.layer_stacks)?;

    for (i, rule) in graph.isolate.iter().enumerate() {
        validate_glob(&format!("graph.isolate[{i}].pattern"), &rule.pattern)?;
        if !rule.pattern.split('/').any(|seg| seg == "*") {
            return Err(AppError::Config(format!(
                "`graph.isolate[{i}].pattern` ('{}') must contain a `*` path segment for sibling extraction",
                rule.pattern
            )));
        }
        validate_globs(
            &format!("graph.isolate[{i}].exclude"),
            &rule.exclude,
        )?;
        validate_globs(
            &format!("graph.isolate[{i}].allow_shared"),
            &rule.allow_shared,
        )?;
    }

    for (i, rule) in graph.no_cycles.iter().enumerate() {
        validate_globs(&format!("graph.no_cycles[{i}].paths"), &rule.paths)?;
        validate_globs(&format!("graph.no_cycles[{i}].exclude"), &rule.exclude)?;
    }

    for (i, rule) in graph.forbid_imports.iter().enumerate() {
        validate_globs(&format!("graph.forbid_imports[{i}].from"), &rule.from)?;
        validate_globs(
            &format!("graph.forbid_imports[{i}].except_from"),
            &rule.except_from,
        )?;
    }

    Ok(())
}

fn validate_layer_stacks(stacks: &[LayerStack]) -> Result<(), AppError> {
    for (i, stack) in stacks.iter().enumerate() {
        if let Some(scope) = &stack.scope {
            validate_glob(&format!("graph.layer_stacks[{i}].scope"), scope)?;
        }
        validate_globs(
            &format!("graph.layer_stacks[{i}].exclude"),
            &stack.exclude,
        )?;
        if stack.layers.is_empty() {
            return Err(AppError::Config(format!(
                "`graph.layer_stacks[{i}].layers` must not be empty"
            )));
        }
        let mut seen_names = HashSet::new();
        for (j, layer) in stack.layers.iter().enumerate() {
            if layer.name.trim().is_empty() {
                return Err(AppError::Config(format!(
                    "`graph.layer_stacks[{i}].layers[{j}].name` must not be empty"
                )));
            }
            if !seen_names.insert(layer.name.as_str()) {
                return Err(AppError::Config(format!(
                    "duplicate layer name '{}' in `graph.layer_stacks[{i}].layers`",
                    layer.name
                )));
            }
            validate_globs(
                &format!("graph.layer_stacks[{i}].layers[{j}].paths"),
                &layer.paths,
            )?;
        }
    }
    Ok(())
}

pub(super) fn validate_pattern_rules(rules: &mut [PatternRule]) -> Result<(), AppError> {
    let mut seen_ids = HashSet::new();
    for (i, rule) in rules.iter_mut().enumerate() {
        if rule.id.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`pattern.rules[{i}].id` must not be empty"
            )));
        }
        if !seen_ids.insert(rule.id.clone()) {
            return Err(AppError::Config(format!(
                "duplicate pattern rule id '{}'",
                rule.id
            )));
        }
        if rule.message.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`pattern.rules[{i}].message` (id '{}') must not be empty",
                rule.id
            )));
        }
        validate_globs(&format!("pattern.rules[{i}].paths"), &rule.paths)?;
        validate_globs(&format!("pattern.rules[{i}].exclude"), &rule.exclude)?;
        validate_pattern_matcher(i, rule)?;
    }
    Ok(())
}

fn validate_pattern_matcher(i: usize, rule: &mut PatternRule) -> Result<(), AppError> {
    match (&rule.regex, &rule.query) {
        (Some(_), Some(_)) => Err(AppError::Config(format!(
            "`pattern.rules[{i}]` (id '{}') cannot specify both `regex` and `query`",
            rule.id
        ))),
        (None, None) => Err(AppError::Config(format!(
            "`pattern.rules[{i}]` (id '{}') must specify either `regex` or `query`",
            rule.id
        ))),
        (Some(re), None) => {
            if re.is_empty() {
                return Err(AppError::Config(format!(
                    "`pattern.rules[{i}].regex` (id '{}') must not be empty",
                    rule.id
                )));
            }
            Regex::new(re).map(|_| ()).map_err(|err| {
                AppError::Config(format!(
                    "invalid regex in `pattern.rules[{i}]` (id '{}'): {err}",
                    rule.id
                ))
            })
        }
        (None, Some(q)) => {
            if rule.mask_comments_and_strings || rule.multiline {
                return Err(AppError::Config(format!(
                    "`pattern.rules[{i}]` (id '{}'): `mask_comments_and_strings` and `multiline` are only valid with `regex` rules",
                    rule.id
                )));
            }
            validate_query_rule(
                &format!("pattern.rules[{i}]"),
                "query",
                &rule.id,
                q,
                &mut rule.language,
            )
        }
    }
}

fn validate_query_rule(
    field_prefix: &str,
    query_field: &str,
    id: &str,
    query: &str,
    language: &mut Option<String>,
) -> Result<(), AppError> {
    if query.trim().is_empty() {
        return Err(AppError::Config(format!(
            "`{field_prefix}.{query_field}` (id '{id}') must not be empty"
        )));
    }
    let lang = language.as_deref().ok_or_else(|| {
        AppError::Config(format!(
            "`{field_prefix}` (id '{id}') with `{query_field}` requires `language`"
        ))
    })?;
    let normalized = match lang.trim().to_ascii_lowercase().as_str() {
        "c#" => "csharp".to_string(),
        "c++" => "cpp".to_string(),
        other => other.to_string(),
    };
    if !SUPPORTED_QUERY_LANGUAGES.contains(&normalized.as_str()) {
        return Err(AppError::Config(format!(
            "unsupported language '{lang}' in `{field_prefix}` (id '{id}'); expected one of: {}",
            SUPPORTED_QUERY_LANGUAGES.join(", ")
        )));
    }
    *language = Some(normalized);
    Ok(())
}

pub(super) fn validate_plugins(plugins: &[PluginConfig]) -> Result<(), AppError> {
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

pub(super) fn validate_size(size: &SizeConfig) -> Result<(), AppError> {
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

pub(super) fn validate_structure(structure: &StructureConfig) -> Result<(), AppError> {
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

pub(super) fn validate_docs(docs: &DocsConfig) -> Result<(), AppError> {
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

pub(super) fn validate_radar(radar: &RadarConfig) -> Result<(), AppError> {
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

pub(super) fn validate_primitives(rules: &mut [PrimitiveRule]) -> Result<(), AppError> {
    let mut seen_names = HashSet::new();
    for (i, rule) in rules.iter_mut().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`primitives[{i}].name` must not be empty"
            )));
        }
        if !seen_names.insert(rule.name.clone()) {
            return Err(AppError::Config(format!(
                "duplicate primitive name '{}'",
                rule.name
            )));
        }
        rule.entry = validate_primitive_entry(i, &rule.name, &rule.entry)?;
        if rule.scope.is_empty() {
            return Err(AppError::Config(format!(
                "`primitives[{i}].scope` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(&format!("primitives[{i}].scope"), &rule.scope)?;
        validate_globs(&format!("primitives[{i}].exclude"), &rule.exclude)?;
        validate_primitive_targets(i, rule)?;
    }
    Ok(())
}

fn validate_primitive_entry(i: usize, name: &str, entry: &str) -> Result<String, AppError> {
    let trimmed = entry.trim();
    let posix = trimmed.replace('\\', "/");
    let p = std::path::Path::new(&posix);
    let norm = crate::model::normalize_rel_path(&posix);
    if norm.is_empty()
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
            "`primitives[{i}].entry` (name '{name}') must be a non-empty repository-relative path without '..': '{entry}'"
        )));
    }
    validate_glob(&format!("primitives[{i}].entry"), &norm)?;
    Ok(norm)
}

fn validate_primitive_targets(i: usize, rule: &mut PrimitiveRule) -> Result<(), AppError> {
    let has_imports = !rule.forbid_imports.is_empty();
    let has_pattern = rule.forbid_pattern.is_some();
    let has_query = rule.forbid_query.is_some();
    if !has_imports && !has_pattern && !has_query {
        return Err(AppError::Config(format!(
            "`primitives[{i}]` (name '{}') must specify at least one of `forbid_imports`, `forbid_pattern`, or `forbid_query`",
            rule.name
        )));
    }
    if has_pattern && has_query {
        return Err(AppError::Config(format!(
            "`primitives[{i}]` (name '{}') cannot specify both `forbid_pattern` and `forbid_query`",
            rule.name
        )));
    }
    validate_primitive_cross_fields(i, rule, has_imports, has_pattern, has_query)?;
    if let Some(ref re) = rule.forbid_pattern {
        if re.is_empty() {
            return Err(AppError::Config(format!(
                "`primitives[{i}].forbid_pattern` (name '{}') must not be empty",
                rule.name
            )));
        }
        Regex::new(re).map_err(|err| {
            AppError::Config(format!(
                "invalid regex in `primitives[{i}].forbid_pattern` (name '{}'): {err}",
                rule.name
            ))
        })?;
    }
    if let Some(ref q) = rule.forbid_query {
        validate_query_rule(
            &format!("primitives[{i}]"),
            "forbid_query",
            &rule.name,
            q,
            &mut rule.language,
        )?;
    }
    Ok(())
}

fn validate_primitive_cross_fields(
    i: usize,
    rule: &PrimitiveRule,
    has_imports: bool,
    has_pattern: bool,
    has_query: bool,
) -> Result<(), AppError> {
    for (j, target) in rule.forbid_imports.iter().enumerate() {
        if target.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`primitives[{i}].forbid_imports[{j}]` (name '{}') must not be empty",
                rule.name
            )));
        }
    }
    if !has_imports && (!rule.symbols.is_empty() || rule.transitive || rule.ignore_type_only) {
        return Err(AppError::Config(format!(
            "`primitives[{i}]` (name '{}') sets `symbols`/`transitive`/`ignore_type_only` without `forbid_imports`",
            rule.name
        )));
    }
    if !has_query && rule.language.is_some() {
        return Err(AppError::Config(format!(
            "`primitives[{i}]` (name '{}') sets `language` without `forbid_query`",
            rule.name
        )));
    }
    if let Some(ref msg) = rule.message {
        if !has_pattern && !has_query {
            return Err(AppError::Config(format!(
                "`primitives[{i}]` (name '{}') sets `message` without `forbid_pattern`/`forbid_query` (use `why`/`hint` for `forbid_imports`)",
                rule.name
            )));
        }
        if msg.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`primitives[{i}].message` (name '{}') must not be empty",
                rule.name
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_co_change(rules: &[CoChangeRule]) -> Result<(), AppError> {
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
