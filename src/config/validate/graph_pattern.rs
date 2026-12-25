use crate::config::schema::{
    validate_glob, validate_globs, GraphConfig, LayerStack, PatternRule, PatternScope,
    PrimitiveRule,
};
use crate::model::AppError;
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

pub(crate) fn validate_graph(graph: &GraphConfig) -> Result<(), AppError> {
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
        validate_globs(&format!("graph.isolate[{i}].exclude"), &rule.exclude)?;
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

    let mut seen_unreach = HashSet::new();
    for (i, rule) in graph.no_unreachable.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "`graph.no_unreachable[{i}].name` must not be empty"
            )));
        }
        if !seen_unreach.insert(rule.name.as_str()) {
            return Err(AppError::Config(format!(
                "duplicate `graph.no_unreachable` rule name '{}'",
                rule.name
            )));
        }
        if rule.scope.is_empty() {
            return Err(AppError::Config(format!(
                "`graph.no_unreachable[{i}].scope` (name '{}') must not be empty",
                rule.name
            )));
        }
        validate_globs(&format!("graph.no_unreachable[{i}].scope"), &rule.scope)?;
        validate_globs(&format!("graph.no_unreachable[{i}].exclude"), &rule.exclude)?;
        validate_globs(
            &format!("graph.no_unreachable[{i}].entrypoints"),
            &rule.entrypoints,
        )?;
    }

    Ok(())
}

fn validate_layer_stacks(stacks: &[LayerStack]) -> Result<(), AppError> {
    for (i, stack) in stacks.iter().enumerate() {
        if let Some(scope) = &stack.scope {
            validate_glob(&format!("graph.layer_stacks[{i}].scope"), scope)?;
        }
        validate_globs(&format!("graph.layer_stacks[{i}].exclude"), &stack.exclude)?;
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

pub(crate) fn validate_pattern_rules(rules: &mut [PatternRule]) -> Result<(), AppError> {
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
    let has_regex_group = rule.regex.is_some() || !rule.all_of.is_empty();
    match (has_regex_group, &rule.query) {
        (true, Some(_)) => Err(AppError::Config(format!(
            "`pattern.rules[{i}]` (id '{}') cannot combine `regex`/`all_of` with `query`",
            rule.id
        ))),
        (false, None) => Err(AppError::Config(format!(
            "`pattern.rules[{i}]` (id '{}') must specify `regex`, `all_of`, or `query`",
            rule.id
        ))),
        (true, None) => validate_regex_combinators(i, rule),
        (false, Some(q)) => {
            if rule.mask_comments_and_strings
                || rule.multiline
                || rule.within != PatternScope::File
                || rule.unless_matching.is_some()
            {
                return Err(AppError::Config(format!(
                    "`pattern.rules[{i}]` (id '{}'): `mask_comments_and_strings`, `multiline`, `within`, and `unless_matching` are only valid with regex rules",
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

fn validate_regex_combinators(i: usize, rule: &PatternRule) -> Result<(), AppError> {
    if let Some(ref re) = rule.regex {
        validate_non_empty_regex(&format!("pattern.rules[{i}].regex"), &rule.id, re)?;
    }
    for (j, pat) in rule.all_of.iter().enumerate() {
        validate_non_empty_regex(&format!("pattern.rules[{i}].all_of[{j}]"), &rule.id, pat)?;
    }
    if let Some(ref pat) = rule.unless_matching {
        validate_non_empty_regex(&format!("pattern.rules[{i}].unless_matching"), &rule.id, pat)?;
    }
    Ok(())
}

fn validate_non_empty_regex(field: &str, id: &str, pat: &str) -> Result<(), AppError> {
    if pat.is_empty() {
        return Err(AppError::Config(format!(
            "`{field}` (id '{id}') must not be empty"
        )));
    }
    Regex::new(pat).map(|_| ()).map_err(|err| {
        AppError::Config(format!("invalid regex in `{field}` (id '{id}'): {err}"))
    })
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

pub(crate) fn validate_primitives(rules: &mut [PrimitiveRule]) -> Result<(), AppError> {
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
