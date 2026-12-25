use super::comment_mask::mask_source_comments;
use super::compile_glob_set;
use crate::config::{DocsConfig, DocsCoverageRule};
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, DiffBaseline, EngineKind,
    FileSnapshot, RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet};
use regex::{Captures, Regex};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub fn run_coverage(
    cfg: &DocsConfig,
    files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
    config_file: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    if cfg.coverage.is_empty() {
        return Ok(Vec::new());
    }
    let norm_files: Vec<(String, &FileSnapshot)> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .collect();
    let mut diags = Vec::new();
    for (idx, rule) in cfg.coverage.iter().enumerate() {
        eval_coverage_rule(idx, rule, &norm_files, baseline, config_file, &mut diags)?;
    }
    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub(super) fn collect_coverage_rule_matches(
    cfg: &DocsConfig,
    norm_files: &[String],
) -> Vec<RuleMatchCount> {
    let mut out = Vec::new();
    for rule in &cfg.coverage {
        let rule_id = format!("docs/coverage/{}", rule.name);
        let exclude = compile_glob_set(&rule.exclude, "docs.coverage[].exclude").ok();
        for pat in &rule.from {
            let matched = count_glob_matches(pat, norm_files, exclude.as_ref());
            out.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::Docs,
                glob: pat.clone(),
                matched_files: matched,
            });
        }
        for (j, target) in rule.require_in.iter().enumerate() {
            let target_id = format!("docs/coverage/{}/target[{j}]", rule.name);
            for pat in &target.paths {
                let matched = count_glob_matches(pat, norm_files, None);
                out.push(RuleMatchCount {
                    rule_id: target_id.clone(),
                    engine: EngineKind::Docs,
                    glob: pat.clone(),
                    matched_files: matched,
                });
            }
        }
    }
    out
}

fn count_glob_matches(pat: &str, norm_files: &[String], exclude: Option<&GlobSet>) -> usize {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g| {
            let m = g.compile_matcher();
            norm_files
                .iter()
                .filter(|p| {
                    m.is_match(p.as_str()) && !exclude.is_some_and(|e| e.is_match(p.as_str()))
                })
                .count()
        })
        .unwrap_or(0)
}

fn eval_coverage_rule(
    idx: usize,
    rule: &DocsCoverageRule,
    norm_files: &[(String, &FileSnapshot)],
    baseline: Option<&DiffBaseline>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let from_set = compile_glob_set(&rule.from, &format!("docs.coverage[{idx}].from"))?;
    let excl_set = compile_glob_set(&rule.exclude, &format!("docs.coverage[{idx}].exclude"))?;
    let extract_re = Regex::new(&rule.extract).map_err(|e| {
        AppError::Config(format!(
            "invalid regex in `docs.coverage[{idx}].extract` ('{}'): {e}",
            rule.name
        ))
    })?;

    let all_extracted = extract_symbols(
        &from_set,
        &excl_set,
        &extract_re,
        rule.extract_template.as_deref(),
        rule.mask_comments,
        norm_files,
    );
    let diff_scoped = rule.diff_new_only && baseline.is_some();
    let active_extracted = if let Some(base) = baseline.filter(|_| rule.diff_new_only) {
        filter_newly_added_symbols(
            &all_extracted,
            &from_set,
            &excl_set,
            &extract_re,
            rule.extract_template.as_deref(),
            rule.mask_comments,
            norm_files,
            base,
        )
    } else {
        all_extracted.clone()
    };
    let (target_groups, has_empty_target) =
        resolve_target_groups(idx, rule, norm_files, config_file, diags)?;

    let allow_set: HashSet<&str> = rule.allowlist.iter().map(String::as_str).collect();
    let mut used_allow: HashSet<String> = HashSet::new();
    emit_missing_coverage_diags(
        rule,
        &active_extracted,
        &target_groups,
        &allow_set,
        &mut used_allow,
        diags,
    )?;

    if rule.forbid_dangling_targets {
        check_dangling_targets(
            idx,
            rule,
            &all_extracted,
            &target_groups,
            &allow_set,
            &mut used_allow,
            diags,
        )?;
    }

    if !has_empty_target && !diff_scoped {
        emit_stale_allowlist(rule, &used_allow, config_file, diags);
    }
    Ok(())
}

fn emit_missing_coverage_diags(
    rule: &DocsCoverageRule,
    active_extracted: &BTreeMap<String, (String, usize)>,
    target_groups: &[TargetGroup<'_>],
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let rule_id = format!("docs/coverage/{}", rule.name);
    for (symbol, (first_file, first_line)) in active_extracted {
        let missing = find_missing_targets(symbol, target_groups)?;
        if missing.is_empty() {
            continue;
        }
        if allow_set.contains(symbol.as_str()) {
            used_allow.insert(symbol.clone());
            continue;
        }
        let mut d = Diagnostic::new(
            &rule_id,
            EngineKind::Docs,
            rule.severity,
            first_file,
            *first_line,
            format!(
                "Symbol '{symbol}' (rule '{}') is missing from required target(s): {}",
                rule.name,
                missing.join(", ")
            ),
        )
        .with_fingerprint_key(format!("docs-coverage:{}:{symbol}", rule.name))
        .with_related_files(missing)
        .with_hint(
            rule.hint
                .as_deref()
                .unwrap_or("Add the symbol to every required target file or list it in `allowlist`."),
        );
        if let Some(why) = &rule.why {
            d = d.with_why(why);
        }
        diags.push(d);
    }
    Ok(())
}

type TargetGroup<'a> = (Option<&'a str>, Option<&'a str>, Vec<(&'a str, &'a str)>);

fn resolve_target_groups<'a>(
    idx: usize,
    rule: &'a DocsCoverageRule,
    norm_files: &'a [(String, &'a FileSnapshot)],
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) -> Result<(Vec<TargetGroup<'a>>, bool), AppError> {
    let mut groups = Vec::with_capacity(rule.require_in.len());
    let mut has_empty_target = false;
    let rule_id = format!("docs/coverage/{}", rule.name);
    for (j, target) in rule.require_in.iter().enumerate() {
        let set = compile_glob_set(
            &target.paths,
            &format!("docs.coverage[{idx}].require_in[{j}].paths"),
        )?;
        let matched: Vec<(&str, &str)> = norm_files
            .iter()
            .filter(|(rel, _)| set.is_match(rel.as_str()))
            .map(|(rel, snap)| (rel.as_str(), snap.content.as_str()))
            .collect();
        if matched.is_empty() {
            has_empty_target = true;
            diags.push(
                Diagnostic::new(
                    &rule_id,
                    EngineKind::Docs,
                    rule.severity,
                    config_file,
                    0,
                    format!(
                        "Coverage target '{}' in rule '{}' matched 0 repository files",
                        target.paths.join(", "),
                        rule.name
                    ),
                )
                .with_fingerprint_key(format!("docs-coverage-empty-target:{}:{j}", rule.name))
                .with_hint("Create the required target file or update `docs.coverage[].require_in[].paths`."),
            );
        }
        groups.push((target.pattern.as_deref(), target.extract.as_deref(), matched));
    }
    Ok((groups, has_empty_target))
}

fn find_missing_targets(
    symbol: &str,
    target_groups: &[TargetGroup<'_>],
) -> Result<Vec<String>, AppError> {
    let escaped = regex::escape(symbol);
    let mut missing = BTreeSet::new();
    for (pattern_opt, _extract_opt, files) in target_groups {
        let raw_re = match pattern_opt {
            Some(tpl) => tpl.replace("{symbol}", &escaped),
            None => format!(r"(?:^|[^A-Za-z0-9_]){escaped}(?:$|[^A-Za-z0-9_])"),
        };
        let re = Regex::new(&raw_re).map_err(|e| {
            AppError::Config(format!("failed to compile target regex for '{symbol}': {e}"))
        })?;
        for &(rel, content) in files {
            if !re.is_match(content) {
                missing.insert(rel.to_string());
            }
        }
    }
    Ok(missing.into_iter().collect())
}

fn emit_stale_allowlist(
    rule: &DocsCoverageRule,
    used_allow: &HashSet<String>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    let stale_id = format!("docs/coverage-stale-allowlist/{}", rule.name);
    let mut seen = HashSet::new();
    for entry in &rule.allowlist {
        if !seen.insert(entry.as_str()) || used_allow.contains(entry) {
            continue;
        }
        diags.push(
            Diagnostic::new(
                &stale_id,
                EngineKind::Docs,
                rule.severity,
                config_file,
                0,
                format!(
                    "Allowlisted symbol '{entry}' in rule '{}' is no longer needed (neither missing coverage nor dangling)",
                    rule.name
                ),
            )
            .with_fingerprint_key(format!("docs-coverage-stale-allowlist:{}:{entry}", rule.name))
            .with_why("Stale allowlist entries mask future regressions if the symbol later drifts.")
            .with_hint("Remove the obsolete entry from `docs.coverage[].allowlist`."),
        );
    }
}

fn extract_symbols(
    from_set: &GlobSet,
    excl_set: &GlobSet,
    extract_re: &Regex,
    extract_template: Option<&str>,
    mask_comments: bool,
    norm_files: &[(String, &FileSnapshot)],
) -> BTreeMap<String, (String, usize)> {
    let mut found: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for (rel, snap) in norm_files {
        if !from_set.is_match(rel.as_str()) || excl_set.is_match(rel.as_str()) {
            continue;
        }
        extract_symbols_from_text(
            rel,
            &snap.content,
            extract_re,
            extract_template,
            mask_comments,
            &mut found,
        );
    }
    found
}

fn extract_symbols_from_text(
    rel: &str,
    content: &str,
    extract_re: &Regex,
    extract_template: Option<&str>,
    mask_comments: bool,
    out: &mut BTreeMap<String, (String, usize)>,
) {
    let use_group1 = extract_re.captures_len() > 1;
    let text = if mask_comments {
        mask_source_comments(rel, content)
    } else {
        content.to_string()
    };
    let line_starts = compute_line_starts(&text);
    for caps in extract_re.captures_iter(&text) {
        let Some((sym, start_off)) = render_extracted_symbol(&caps, extract_template, use_group1)
        else {
            continue;
        };
        let line = line_starts.partition_point(|&s| s <= start_off);
        out.entry(sym).or_insert_with(|| (rel.to_string(), line.max(1)));
    }
}

fn render_extracted_symbol(
    caps: &Captures<'_>,
    template: Option<&str>,
    use_group1: bool,
) -> Option<(String, usize)> {
    let Some(tpl) = template else {
        let m = if use_group1 { caps.get(1) } else { caps.get(0) }?;
        let sym = m.as_str().trim();
        return (!sym.is_empty()).then(|| (sym.to_string(), m.start()));
    };
    let full = caps.get(0)?;
    let mut out = String::with_capacity(tpl.len() + 16);
    let bytes = tpl.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        if bytes[pos] == b'{' {
            if let Some(rel_end) = tpl[pos + 1..].find('}') {
                let inner = &tpl[pos + 1..pos + 1 + rel_end];
                let (idx_str, modifier) = match inner.split_once(':') {
                    Some((a, b)) => (a, Some(b)),
                    None => (inner, None),
                };
                if let Ok(idx) = idx_str.parse::<usize>() {
                    let raw = caps.get(idx)?.as_str().trim();
                    match modifier {
                        Some("upper") => out.push_str(&raw.to_ascii_uppercase()),
                        Some("lower") => out.push_str(&raw.to_ascii_lowercase()),
                        _ => out.push_str(raw),
                    }
                    pos += rel_end + 2;
                    continue;
                }
            }
        }
        let ch = tpl[pos..].chars().next()?;
        out.push(ch);
        pos += ch.len_utf8();
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| (trimmed.to_string(), full.start()))
}

#[allow(clippy::too_many_arguments)]
fn filter_newly_added_symbols(
    all_extracted: &BTreeMap<String, (String, usize)>,
    from_set: &GlobSet,
    excl_set: &GlobSet,
    extract_re: &Regex,
    extract_template: Option<&str>,
    mask_comments: bool,
    norm_files: &[(String, &FileSnapshot)],
    baseline: &DiffBaseline,
) -> BTreeMap<String, (String, usize)> {
    let changed: HashSet<String> = baseline
        .changed_files
        .iter()
        .chain(baseline.added_files.iter())
        .map(|p| normalize_rel_path(p))
        .collect();
    if changed.is_empty() {
        return BTreeMap::new();
    }

    let mut old_symbols: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for (rel, snap) in norm_files {
        if !from_set.is_match(rel.as_str()) || excl_set.is_match(rel.as_str()) {
            continue;
        }
        if !changed.contains(rel) {
            extract_symbols_from_text(
                rel,
                &snap.content,
                extract_re,
                extract_template,
                mask_comments,
                &mut old_symbols,
            );
        } else if let Some(base_src) = baseline.base_contents.get(rel.as_str()) {
            extract_symbols_from_text(
                rel,
                base_src,
                extract_re,
                extract_template,
                mask_comments,
                &mut old_symbols,
            );
        }
    }

    all_extracted
        .iter()
        .filter(|(sym, _)| !old_symbols.contains_key(*sym))
        .map(|(sym, loc)| (sym.clone(), loc.clone()))
        .collect()
}

fn check_dangling_targets(
    idx: usize,
    rule: &DocsCoverageRule,
    all_extracted: &BTreeMap<String, (String, usize)>,
    target_groups: &[TargetGroup<'_>],
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let dangling_id = format!("docs/coverage-dangling/{}", rule.name);
    for (j, (_pat_opt, extract_opt, files)) in target_groups.iter().enumerate() {
        let Some(raw_extract) = extract_opt else {
            continue;
        };
        let target_re = Regex::new(raw_extract).map_err(|e| {
            AppError::Config(format!(
                "invalid regex in `docs.coverage[{idx}].require_in[{j}].extract` ('{}'): {e}",
                rule.name
            ))
        })?;
        for &(rel, content) in files {
            let mut declared = BTreeMap::new();
            extract_symbols_from_text(rel, content, &target_re, None, false, &mut declared);
            for (sym, (_, line)) in declared {
                if all_extracted.contains_key(&sym) {
                    continue;
                }
                if allow_set.contains(sym.as_str()) {
                    used_allow.insert(sym);
                    continue;
                }
                let mut d = Diagnostic::new(
                    &dangling_id,
                    EngineKind::Docs,
                    rule.severity,
                    rel,
                    line,
                    format!(
                        "Target '{rel}' declares dangling symbol '{sym}' not found in source files (rule '{}')",
                        rule.name
                    ),
                )
                .with_fingerprint_key(format!("docs-coverage-dangling:{}:{rel}:{sym}", rule.name))
                .with_hint(
                    rule.hint
                        .as_deref()
                        .unwrap_or("Remove the obsolete target declaration or update the source definition."),
                );
                if let Some(why) = &rule.why {
                    d = d.with_why(why);
                }
                diags.push(d);
            }
        }
    }
    Ok(())
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(i + 1);
        }
    }
    starts
}
