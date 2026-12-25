use crate::config::KeyParityRule;
use crate::model::{
    normalize_rel_path, AppError, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(super) fn run_key_parity(
    rules: &[KeyParityRule],
    files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
    config_file: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let file_map: HashMap<String, &FileSnapshot> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .collect();
    let touched: Option<BTreeSet<String>> = baseline.map(|b| {
        b.changed_files
            .iter()
            .chain(b.added_files.iter())
            .chain(b.deleted_files.iter())
            .map(|p| normalize_rel_path(p))
            .collect()
    });

    let mut diags = Vec::new();
    for rule in rules {
        eval_key_parity_rule(rule, &file_map, touched.as_ref(), config_file, &mut diags)?;
    }
    Ok(diags)
}

fn eval_key_parity_rule(
    rule: &KeyParityRule,
    file_map: &HashMap<String, &FileSnapshot>,
    touched: Option<&BTreeSet<String>>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let base_path = normalize_rel_path(&rule.base);
    let rule_id = format!("sync/key-parity/{}", rule.name);
    let Some(base_keys) = load_base_keys(rule, &rule_id, &base_path, file_map, config_file, diags)
    else {
        return Ok(());
    };

    let targets = collect_target_paths(rule, &base_path, file_map)?;
    let base_plural_stems = collect_plural_stems(&base_keys, &rule.ignore_plural_suffixes);
    let allow_set: HashSet<&str> = rule.allowlist.iter().map(String::as_str).collect();
    let mut used_allow: HashSet<String> = HashSet::new();
    let mut had_parse_error = false;
    let base_touched = touched.is_some_and(|t| t.contains(&base_path));

    for target_path in &targets {
        if touched.is_some_and(|tset| !base_touched && !tset.contains(*target_path)) {
            continue;
        }
        let target_keys = match extract_structured_keys(target_path, &file_map[*target_path].content)
        {
            Ok(k) => k,
            Err(msg) => {
                had_parse_error = true;
                diags.push(parse_error_diag(&rule_id, rule, target_path, &msg));
                continue;
            }
        };
        let target_plural_stems = collect_plural_stems(&target_keys, &rule.ignore_plural_suffixes);
        let ctx = CompareCtx {
            rule,
            rule_id: &rule_id,
            base_path: &base_path,
            target_path,
            allow_set: &allow_set,
        };
        check_missing_keys(&ctx, &base_keys, &target_keys, &target_plural_stems, &mut used_allow, diags);
        if rule.forbid_extra {
            check_extra_keys(&ctx, &base_keys, &target_keys, &base_plural_stems, &mut used_allow, diags);
        }
        if rule.forbid_empty {
            check_empty_keys(&ctx, &target_keys, &mut used_allow, diags);
        }
    }

    if touched.is_none() && !targets.is_empty() && !had_parse_error {
        emit_stale_allowlist(rule, &used_allow, config_file, diags);
    }
    Ok(())
}

fn load_base_keys(
    rule: &KeyParityRule,
    rule_id: &str,
    base_path: &str,
    file_map: &HashMap<String, &FileSnapshot>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) -> Option<BTreeMap<String, Option<String>>> {
    let Some(base_snap) = file_map.get(base_path) else {
        diags.push(
            Diagnostic::new(
                rule_id,
                EngineKind::Sync,
                rule.severity,
                config_file,
                0,
                format!("Base file '{base_path}' for key_parity rule '{}' was not found", rule.name),
            )
            .with_fingerprint_key(format!("sync-key-parity-missing-base:{}", rule.name))
            .with_related_files(vec![base_path.to_string()])
            .with_hint("Create the base file or update `sync.key_parity[].base`."),
        );
        return None;
    };
    match extract_structured_keys(base_path, &base_snap.content) {
        Ok(k) => Some(k),
        Err(msg) => {
            diags.push(parse_error_diag(rule_id, rule, base_path, &msg));
            None
        }
    }
}

fn collect_target_paths<'a>(
    rule: &KeyParityRule,
    base_path: &str,
    file_map: &'a HashMap<String, &FileSnapshot>,
) -> Result<Vec<&'a String>, AppError> {
    let targets_set = compile_globs(&rule.targets, &format!("sync.key_parity[{}].targets", rule.name))?;
    let exclude_set = compile_globs(&rule.exclude, &format!("sync.key_parity[{}].exclude", rule.name))?;
    let mut targets: Vec<&String> = file_map
        .keys()
        .filter(|rel| {
            rel.as_str() != base_path
                && targets_set.is_match(rel.as_str())
                && !exclude_set.is_match(rel.as_str())
        })
        .collect();
    targets.sort();
    Ok(targets)
}

struct CompareCtx<'a> {
    rule: &'a KeyParityRule,
    rule_id: &'a str,
    base_path: &'a str,
    target_path: &'a str,
    allow_set: &'a HashSet<&'a str>,
}

fn check_missing_keys(
    ctx: &CompareCtx<'_>,
    base_keys: &BTreeMap<String, Option<String>>,
    target_keys: &BTreeMap<String, Option<String>>,
    target_plural_stems: &HashSet<String>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    for key in base_keys.keys() {
        if target_keys.contains_key(key)
            || strip_plural_suffix(key, &ctx.rule.ignore_plural_suffixes)
                .is_some_and(|stem| target_plural_stems.contains(stem))
        {
            continue;
        }
        if ctx.allow_set.contains(key.as_str()) {
            used_allow.insert(key.clone());
            continue;
        }
        diags.push(build_key_diag(
            ctx.rule_id,
            ctx.rule,
            ctx.target_path,
            ctx.base_path,
            "missing",
            key,
            format!("Missing key '{key}' in '{}' (present in base '{}')", ctx.target_path, ctx.base_path),
        ));
    }
}

fn check_extra_keys(
    ctx: &CompareCtx<'_>,
    base_keys: &BTreeMap<String, Option<String>>,
    target_keys: &BTreeMap<String, Option<String>>,
    base_plural_stems: &HashSet<String>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    for key in target_keys.keys() {
        if base_keys.contains_key(key)
            || strip_plural_suffix(key, &ctx.rule.ignore_plural_suffixes)
                .is_some_and(|stem| base_plural_stems.contains(stem))
        {
            continue;
        }
        if ctx.allow_set.contains(key.as_str()) {
            used_allow.insert(key.clone());
            continue;
        }
        diags.push(build_key_diag(
            ctx.rule_id,
            ctx.rule,
            ctx.target_path,
            ctx.base_path,
            "extra",
            key,
            format!("Extra key '{key}' in '{}' (absent from base '{}')", ctx.target_path, ctx.base_path),
        ));
    }
}

fn check_empty_keys(
    ctx: &CompareCtx<'_>,
    target_keys: &BTreeMap<String, Option<String>>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    for (key, val) in target_keys {
        if !val.as_deref().is_some_and(|s| s.trim().is_empty()) {
            continue;
        }
        if ctx.allow_set.contains(key.as_str()) {
            used_allow.insert(key.clone());
            continue;
        }
        diags.push(build_key_diag(
            ctx.rule_id,
            ctx.rule,
            ctx.target_path,
            ctx.base_path,
            "empty",
            key,
            format!("Empty string value for key '{key}' in '{}'", ctx.target_path),
        ));
    }
}

fn strip_plural_suffix<'a>(key: &'a str, suffixes: &[String]) -> Option<&'a str> {
    for sfx in suffixes {
        if let Some(stem) = key.strip_suffix(sfx.as_str()) {
            if !stem.is_empty() {
                return Some(stem);
            }
        }
    }
    None
}

fn collect_plural_stems(
    keys: &BTreeMap<String, Option<String>>,
    suffixes: &[String],
) -> HashSet<String> {
    if suffixes.is_empty() {
        return HashSet::new();
    }
    keys.keys()
        .filter_map(|k| strip_plural_suffix(k, suffixes).map(str::to_string))
        .collect()
}

fn extract_structured_keys(
    rel_path: &str,
    content: &str,
) -> Result<BTreeMap<String, Option<String>>, String> {
    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".json") {
        let val: serde_json::Value =
            serde_json::from_str(content).map_err(|e| format!("invalid JSON: {e}"))?;
        let mut out = BTreeMap::new();
        flatten_json_value(&val, "", &mut out);
        Ok(out)
    } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        let val: serde_json::Value =
            serde_saphyr::from_str(content).map_err(|e| format!("invalid YAML: {e}"))?;
        let mut out = BTreeMap::new();
        flatten_json_value(&val, "", &mut out);
        Ok(out)
    } else if lower.ends_with(".toml") {
        let val: serde_json::Value =
            toml::from_str(content).map_err(|e| format!("invalid TOML: {e}"))?;
        let mut out = BTreeMap::new();
        flatten_json_value(&val, "", &mut out);
        Ok(out)
    } else if lower.ends_with(".strings") {
        parse_apple_strings(content)
    } else {
        Err("unsupported key_parity format (expected .json, .yaml, .yml, .toml, or .strings)".into())
    }
}

fn flatten_json_value(
    val: &serde_json::Value,
    prefix: &str,
    out: &mut BTreeMap<String, Option<String>>,
) {
    match val {
        serde_json::Value::Object(map) => {
            if map.is_empty() && !prefix.is_empty() {
                out.insert(prefix.to_string(), None);
                return;
            }
            for (k, v) in map {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_json_value(v, &next, out);
            }
        }
        serde_json::Value::String(s) if !prefix.is_empty() => {
            out.insert(prefix.to_string(), Some(s.clone()));
        }
        _ if !prefix.is_empty() => {
            out.insert(prefix.to_string(), None);
        }
        _ => {}
    }
}

fn parse_apple_strings(content: &str) -> Result<BTreeMap<String, Option<String>>, String> {
    let s = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < s.len() {
        i = skip_strings_ws_and_comments(s, i)?;
        if i >= s.len() {
            break;
        }
        let (key, next_i) = parse_quoted_string(s, i)?;
        i = skip_strings_ws_and_comments(s, next_i)?;
        if !s[i..].starts_with('=') {
            return Err(format!("invalid .strings syntax: expected '=' after key '{key}'"));
        }
        i = skip_strings_ws_and_comments(s, i + 1)?;
        let (val, after_val) = parse_quoted_string(s, i)?;
        i = skip_strings_ws_and_comments(s, after_val)?;
        if !s[i..].starts_with(';') {
            return Err(format!("invalid .strings syntax: expected ';' after value for key '{key}'"));
        }
        out.insert(key, Some(val));
        i += 1;
    }
    Ok(out)
}

fn skip_strings_ws_and_comments(s: &str, mut i: usize) -> Result<usize, String> {
    while i < s.len() {
        let rest = &s[i..];
        if let Some(ch) = rest.chars().next() {
            if ch.is_whitespace() {
                i += ch.len_utf8();
                continue;
            }
        }
        if rest.starts_with("//") {
            i = rest.find('\n').map_or(s.len(), |nl| i + nl + 1);
        } else if let Some(after) = rest.strip_prefix("/*") {
            let Some(end) = after.find("*/") else {
                return Err("invalid .strings syntax: unterminated block comment".into());
            };
            i += 2 + end + 2;
        } else {
            break;
        }
    }
    Ok(i)
}

fn parse_quoted_string(s: &str, start: usize) -> Result<(String, usize), String> {
    if !s[start..].starts_with('"') {
        let ch = s[start..].chars().next().unwrap_or('\0');
        return Err(format!("invalid .strings syntax: expected '\"', found '{ch}'"));
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < s.len() {
        let ch = s[i..].chars().next().ok_or_else(|| "unterminated string literal".to_string())?;
        if ch == '\\' {
            i += 1;
            let esc = s[i..]
                .chars()
                .next()
                .ok_or_else(|| "invalid .strings syntax: trailing backslash in string".to_string())?;
            match esc {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            i += esc.len_utf8();
        } else if ch == '"' {
            return Ok((out, i + 1));
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err("invalid .strings syntax: unterminated string literal".into())
}

fn build_key_diag(
    rule_id: &str,
    rule: &KeyParityRule,
    target: &str,
    base: &str,
    kind: &str,
    key: &str,
    message: String,
) -> Diagnostic {
    let mut d = Diagnostic::new(rule_id, EngineKind::Sync, rule.severity, target, 1, message)
        .with_fingerprint_key(format!("sync-key-parity:{}:{target}:{kind}:{key}", rule.name))
        .with_related_files(vec![base.to_string()])
        .with_hint(
            rule.hint
                .as_deref()
                .unwrap_or("Align keys with the base file or add an explicit allowlist entry."),
        );
    if let Some(why) = &rule.why {
        d = d.with_why(why);
    }
    d
}

fn parse_error_diag(rule_id: &str, rule: &KeyParityRule, file: &str, err: &str) -> Diagnostic {
    Diagnostic::new(
        rule_id,
        EngineKind::Sync,
        rule.severity,
        file,
        1,
        format!("Failed to parse '{file}' for key_parity rule '{}': {err}", rule.name),
    )
    .with_fingerprint_key(format!("sync-key-parity-parse:{}:{file}", rule.name))
}

fn emit_stale_allowlist(
    rule: &KeyParityRule,
    used_allow: &HashSet<String>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    let stale_id = format!("sync/key-parity-stale-allowlist/{}", rule.name);
    let mut seen = HashSet::new();
    for entry in &rule.allowlist {
        if !seen.insert(entry.as_str()) || used_allow.contains(entry) {
            continue;
        }
        diags.push(
            Diagnostic::new(
                &stale_id,
                EngineKind::Sync,
                rule.severity,
                config_file,
                0,
                format!(
                    "Allowlisted key '{entry}' in key_parity rule '{}' is no longer drifting",
                    rule.name
                ),
            )
            .with_fingerprint_key(format!("sync-key-parity-stale-allowlist:{}:{entry}", rule.name))
            .with_why("Stale allowlist entries mask future key regressions.")
            .with_hint("Remove the obsolete entry from `sync.key_parity[].allowlist`."),
        );
    }
}

fn compile_globs(pats: &[String], label: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        let g = GlobBuilder::new(pat)
            .literal_separator(true)
            .build()
            .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `{label}`: {e}")))?;
        b.add(g);
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile `{label}` globset: {e}")))
}

pub(super) fn collect_key_parity_rule_matches(
    rules: &[KeyParityRule],
    file_paths: &[String],
) -> Vec<RuleMatchCount> {
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let mut out = Vec::new();
    for rule in rules {
        let rule_id = format!("sync/key-parity/{}", rule.name);
        let base_norm = normalize_rel_path(&rule.base);
        let exclude = compile_globs(&rule.exclude, "sync.key_parity[].exclude").ok();
        for pat in &rule.targets {
            let matched = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .ok()
                .map(|g| {
                    let m = g.compile_matcher();
                    norm.iter()
                        .filter(|p| {
                            p.as_str() != base_norm.as_str()
                                && m.is_match(p.as_str())
                                && !exclude.as_ref().is_some_and(|e| e.is_match(p.as_str()))
                        })
                        .count()
                })
                .unwrap_or(0);
            out.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::Sync,
                glob: pat.to_string(),
                matched_files: matched,
            });
        }
    }
    out
}
