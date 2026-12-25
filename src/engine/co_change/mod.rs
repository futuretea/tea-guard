use crate::config::{
    co_change_pattern_to_glob, compile_path_template, expand_path_template,
    extract_co_change_placeholders, match_first_template, CoChangeRule,
};
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, DiffBaseline, EngineKind,
    FileSnapshot, RuleMatchCount,
};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};

pub fn run_co_change(
    rules: &[CoChangeRule],
    files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
) -> Result<Vec<Diagnostic>, AppError> {
    let Some(base) = baseline else {
        return Ok(Vec::new());
    };
    if rules.is_empty() {
        return Ok(Vec::new());
    }

    let touched: Vec<String> = base
        .changed_files
        .iter()
        .chain(base.deleted_files.iter())
        .map(|p| normalize_rel_path(p))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if touched.is_empty() {
        return Ok(Vec::new());
    }

    let file_map: HashMap<String, &FileSnapshot> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .collect();

    let mut diags = Vec::new();
    for rule in rules {
        eval_rule(rule, &touched, &file_map, base, &mut diags)?;
    }
    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(rules: &[CoChangeRule], file_paths: &[String]) -> Vec<RuleMatchCount> {
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let mut out = Vec::new();
    for rule in rules {
        let rule_id = format_rule_id(&rule.id);
        let exclude = compile_glob_set(&rule.exclude, &rule.id, "exclude")
            .unwrap_or_else(|_| GlobSet::empty());
        for pat in &rule.when {
            let glob_pat = co_change_pattern_to_glob(pat);
            let matched_files = count_matches(&glob_pat, &norm, Some(&exclude));
            out.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::CoChange,
                glob: pat.clone(),
                matched_files,
            });
        }
        for pat in &rule.require {
            let glob_pat = co_change_pattern_to_glob(pat);
            let matched_files = count_matches(&glob_pat, &norm, None);
            out.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::CoChange,
                glob: pat.clone(),
                matched_files,
            });
        }
    }
    out
}

fn eval_rule(
    rule: &CoChangeRule,
    touched: &[String],
    file_map: &HashMap<String, &FileSnapshot>,
    base: &DiffBaseline,
    out: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let exclude_set = compile_glob_set(&rule.exclude, &rule.id, "exclude")?;
    let matcher = rule
        .when_matching
        .as_deref()
        .map(|pat| {
            Regex::new(pat).map_err(|e| {
                AppError::Config(format!("invalid regex in `co_change` rule '{}': {e}", rule.id))
            })
        })
        .transpose()?;

    let is_parameterized = rule
        .require
        .iter()
        .any(|p| !extract_co_change_placeholders(p).unwrap_or_default().is_empty());
    if is_parameterized {
        return eval_parameterized_rule(
            rule, touched, &exclude_set, matcher.as_ref(), file_map, base, out,
        );
    }

    let when_globs: Vec<String> = rule.when.iter().map(|p| co_change_pattern_to_glob(p)).collect();
    let when_set = compile_glob_set(&when_globs, &rule.id, "when")?;
    let triggers =
        find_trigger_files(touched, &when_set, &exclude_set, matcher.as_ref(), file_map, base);
    let Some(first_trigger) = triggers.first() else {
        return Ok(());
    };

    let req_matchers: Vec<(&str, GlobMatcher)> = rule
        .require
        .iter()
        .map(|pat| compile_glob(pat, &rule.id, "require").map(|m| (pat.as_str(), m)))
        .collect::<Result<_, _>>()?;

    let missing = find_missing_requirements(&req_matchers, touched, rule.require_all);
    if missing.is_empty() {
        return Ok(());
    }
    emit_co_change_diag(
        rule,
        first_trigger,
        &missing,
        triggers.iter().map(|s| (*s).clone()).collect(),
        out,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn eval_parameterized_rule(
    rule: &CoChangeRule,
    touched: &[String],
    exclude_set: &GlobSet,
    when_matching: Option<&Regex>,
    file_map: &HashMap<String, &FileSnapshot>,
    base: &DiffBaseline,
    out: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let when_regexes: Vec<Regex> = rule
        .when
        .iter()
        .map(|p| compile_path_template(p, &format!("co_change '{}'", rule.id)))
        .collect::<Result<_, _>>()?;

    for path in touched {
        if exclude_set.is_match(path.as_str())
            || !matches_diff_content(path, when_matching, file_map, base)
        {
            continue;
        }
        let Some(captures) = match_first_template(&when_regexes, path) else {
            continue;
        };
        let expanded: Vec<(String, String)> = rule
            .require
            .iter()
            .map(|req| expand_path_template(req, &captures))
            .collect();
        let req_matchers: Vec<(&str, GlobMatcher)> = expanded
            .iter()
            .map(|(display, glob_pat)| {
                compile_glob(glob_pat, &rule.id, "require").map(|m| (display.as_str(), m))
            })
            .collect::<Result<_, _>>()?;
        let missing = find_missing_requirements(&req_matchers, touched, rule.require_all);
        if !missing.is_empty() {
            emit_co_change_diag(rule, path, &missing, vec![path.clone()], out);
        }
    }
    Ok(())
}

fn emit_co_change_diag(
    rule: &CoChangeRule,
    anchor: &str,
    missing: &[&str],
    related: Vec<String>,
    out: &mut Vec<Diagnostic>,
) {
    let detail = if rule.require_all {
        format!("{} (missing co-change for: {})", rule.message, missing.join(", "))
    } else {
        format!(
            "{} (expected change matching one of: {})",
            rule.message,
            missing.join(", ")
        )
    };
    let mut diag = Diagnostic::new(
        format_rule_id(&rule.id),
        EngineKind::CoChange,
        rule.severity,
        anchor,
        1,
        detail,
    )
    .with_related_files(related);
    if let Some(why) = &rule.why {
        diag = diag.with_why(why);
    }
    if let Some(hint) = &rule.hint {
        diag = diag.with_hint(hint);
    }
    out.push(diag);
}

fn matches_diff_content(
    path: &str,
    when_matching: Option<&Regex>,
    file_map: &HashMap<String, &FileSnapshot>,
    base: &DiffBaseline,
) -> bool {
    let Some(re) = when_matching else {
        return true;
    };
    if base
        .deleted_lines
        .get(path)
        .is_some_and(|lines| lines.iter().any(|l| re.is_match(l)))
    {
        return true;
    }
    let Some(snap) = file_map.get(path) else {
        return false;
    };
    snap.content
        .lines()
        .enumerate()
        .any(|(idx, text)| base.is_line_changed(path, idx + 1) && re.is_match(text))
}

fn find_trigger_files<'a>(
    touched: &'a [String],
    when_set: &GlobSet,
    exclude_set: &GlobSet,
    when_matching: Option<&Regex>,
    file_map: &HashMap<String, &FileSnapshot>,
    base: &DiffBaseline,
) -> Vec<&'a String> {
    touched
        .iter()
        .filter(|path| {
            when_set.is_match(path.as_str())
                && !exclude_set.is_match(path.as_str())
                && matches_diff_content(path.as_str(), when_matching, file_map, base)
        })
        .collect()
}

fn find_missing_requirements<'a>(
    req_matchers: &[(&'a str, GlobMatcher)],
    touched: &[String],
    require_all: bool,
) -> Vec<&'a str> {
    if require_all {
        req_matchers
            .iter()
            .filter(|(_, m)| !touched.iter().any(|p| m.is_match(p.as_str())))
            .map(|(pat, _)| *pat)
            .collect()
    } else if req_matchers
        .iter()
        .any(|(_, m)| touched.iter().any(|p| m.is_match(p.as_str())))
    {
        Vec::new()
    } else {
        req_matchers.iter().map(|(pat, _)| *pat).collect()
    }
}

fn format_rule_id(id: &str) -> String {
    if id.starts_with("co-change/") {
        id.to_string()
    } else {
        format!("co-change/{id}")
    }
}

fn compile_glob(pat: &str, rule_id: &str, field: &str) -> Result<GlobMatcher, AppError> {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| {
            AppError::Config(format!("invalid glob '{pat}' in co_change '{rule_id}'.{field}: {e}"))
        })
}

fn compile_glob_set(patterns: &[String], rule_id: &str, field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .backslash_escape(true)
                .build()
                .map_err(|e| {
                    AppError::Config(format!(
                        "invalid glob '{pat}' in co_change '{rule_id}'.{field}: {e}"
                    ))
                })?,
        );
    }
    b.build().map_err(|e| {
        AppError::Config(format!("failed to build globs for co_change '{rule_id}'.{field}: {e}"))
    })
}

fn count_matches(pat: &str, norm: &[String], exclude: Option<&GlobSet>) -> usize {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g| {
            let m = g.compile_matcher();
            norm.iter()
                .filter(|p| {
                    m.is_match(p.as_str())
                        && !exclude.is_some_and(|e| e.is_match(p.as_str()))
                })
                .count()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LineRange, Severity};

    fn make_rule(
        id: &str,
        when: &[&str],
        when_matching: Option<&str>,
        require: &[&str],
        require_all: bool,
    ) -> CoChangeRule {
        CoChangeRule {
            id: id.into(),
            when: when.iter().map(|s| (*s).into()).collect(),
            exclude: vec![],
            when_matching: when_matching.map(Into::into),
            require: require.iter().map(|s| (*s).into()).collect(),
            require_all,
            severity: Severity::Error,
            message: format!("sync required for {id}"),
            why: None,
            hint: None,
        }
    }

    #[test]
    fn co_change_is_noop_in_all_mode_and_enforces_line_matching_deletions_and_require_all() {
        let version_rule = make_rule(
            "version-sync",
            &["Cargo.toml"],
            Some(r"^version\s*="),
            &["npm/pkg/package.json"],
            false,
        );
        let docs_rule = make_rule(
            "docs-index",
            &["site/docs/**/*.html"],
            None,
            &["site/docs-index.sums", "site/llms.txt"],
            true,
        );
        let rules = vec![version_rule, docs_rule];
        let files = vec![FileSnapshot {
            rel_path: "Cargo.toml".into(),
            content: "[package]\nname = \"x\"\nversion = \"0.4.0\"\n[dependencies]\nfoo = \"1\"\n"
                .into(),
            line_count: 5,
        }];

        assert!(run_co_change(&rules, &files, None).unwrap().is_empty());

        let mut base_dep = DiffBaseline::default();
        base_dep.changed_files.insert("Cargo.toml".into());
        base_dep
            .changed_hunks
            .insert("Cargo.toml".into(), vec![LineRange { start: 5, end: 5 }]);
        assert!(run_co_change(&rules, &files, Some(&base_dep)).unwrap().is_empty());

        let mut base_ver = DiffBaseline::default();
        base_ver.changed_files.insert("Cargo.toml".into());
        base_ver
            .changed_hunks
            .insert("Cargo.toml".into(), vec![LineRange { start: 3, end: 3 }]);
        base_ver.deleted_files.insert("site/docs/old.html".into());
        base_ver.changed_files.insert("site/docs-index.sums".into());

        let diags = run_co_change(&rules, &files, Some(&base_ver)).unwrap();
        assert_eq!(diags.len(), 2, "got: {diags:?}");
        assert_eq!(diags[0].rule_id, "co-change/version-sync");
        assert_eq!(diags[1].rule_id, "co-change/docs-index");
        assert!(diags[1].message.contains("site/llms.txt"));

        base_ver.changed_files.insert("npm/pkg/package.json".into());
        base_ver.changed_files.insert("site/llms.txt".into());
        assert!(run_co_change(&rules, &files, Some(&base_ver)).unwrap().is_empty());

        let repo_paths = vec!["Cargo.toml".into(), "site/docs-index.sums".into()];
        let counts = collect_rule_matches(&rules, &repo_paths);
        assert_eq!(counts.iter().find(|c| c.glob == "Cargo.toml").unwrap().matched_files, 1);
        assert_eq!(counts.iter().find(|c| c.glob == "npm/pkg/package.json").unwrap().matched_files, 0);
    }
}
