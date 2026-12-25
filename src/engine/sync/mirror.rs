use crate::config::{
    co_change_pattern_to_glob, compile_path_template, expand_path_template, match_first_template,
    MirrorRule,
};
use crate::model::{
    normalize_rel_path, AppError, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::{BTreeSet, HashMap};

pub(super) fn run_mirrors(
    rules: &[MirrorRule],
    files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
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
        eval_mirror_rule(rule, &file_map, touched.as_ref(), &mut diags)?;
    }
    Ok(diags)
}

fn eval_mirror_rule(
    rule: &MirrorRule,
    file_map: &HashMap<String, &FileSnapshot>,
    touched: Option<&BTreeSet<String>>,
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let src_re = compile_path_template(&rule.source, &format!("sync.mirrors '{}'", rule.name))?;
    let exclude = compile_exclude_set(&rule.exclude, &rule.name)?;
    let rule_id = format!("sync/mirror/{}", rule.name);

    let mut sources: Vec<&String> = file_map
        .keys()
        .filter(|rel| src_re.is_match(rel.as_str()) && !exclude.is_match(rel.as_str()))
        .collect();
    sources.sort();

    for src_path in sources {
        let Some(caps) = match_first_template(std::slice::from_ref(&src_re), src_path) else {
            continue;
        };
        let (target_display, _) = expand_path_template(&rule.target, &caps);
        let target_path = normalize_rel_path(&target_display);
        if target_path.is_empty() || target_path == *src_path {
            continue;
        }
        if let Some(touched_set) = touched {
            if !touched_set.contains(src_path) && !touched_set.contains(&target_path) {
                continue;
            }
        }
        let src_snap = file_map[src_path];
        match file_map.get(&target_path) {
            None => {
                diags.push(build_mirror_diag(
                    &rule_id,
                    rule,
                    src_path,
                    &target_path,
                    format!(
                        "Mirror target '{target_path}' for source '{src_path}' (rule '{}') is missing",
                        rule.name
                    ),
                ));
            }
            Some(dst_snap) => {
                if !contents_equal(&src_snap.content, &dst_snap.content, rule.ignore_line_endings) {
                    diags.push(build_mirror_diag(
                        &rule_id,
                        rule,
                        &target_path,
                        src_path,
                        format!(
                            "Mirror target '{target_path}' differs from source '{src_path}' (rule '{}')",
                            rule.name
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn contents_equal(a: &str, b: &str, ignore_line_endings: bool) -> bool {
    if a == b {
        return true;
    }
    if !ignore_line_endings {
        return false;
    }
    a.replace("\r\n", "\n") == b.replace("\r\n", "\n")
}

fn build_mirror_diag(
    rule_id: &str,
    rule: &MirrorRule,
    file: &str,
    related: &str,
    message: String,
) -> Diagnostic {
    let mut d = Diagnostic::new(rule_id, EngineKind::Sync, rule.severity, file, 1, message)
        .with_fingerprint_key(format!("sync-mirror:{}:{file}:{related}", rule.name))
        .with_related_files(vec![related.to_string()])
        .with_hint(
            rule.hint
                .as_deref()
                .unwrap_or("Synchronize the mirrored file with its source."),
        );
    if let Some(why) = &rule.why {
        d = d.with_why(why);
    }
    d
}

fn compile_exclude_set(pats: &[String], name: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        let g = GlobBuilder::new(pat)
            .literal_separator(true)
            .build()
            .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `sync.mirrors[{name}].exclude`: {e}")))?;
        b.add(g);
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile `sync.mirrors[{name}].exclude`: {e}")))
}

pub(super) fn collect_mirror_rule_matches(
    rules: &[MirrorRule],
    file_paths: &[String],
) -> Vec<RuleMatchCount> {
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let mut out = Vec::new();
    for rule in rules {
        let rule_id = format!("sync/mirror/{}", rule.name);
        let exclude = compile_exclude_set(&rule.exclude, &rule.name).ok();
        let src_glob = co_change_pattern_to_glob(&rule.source);
        let matched = GlobBuilder::new(&src_glob)
            .literal_separator(true)
            .build()
            .ok()
            .map(|g| {
                let m = g.compile_matcher();
                norm.iter()
                    .filter(|p| m.is_match(p.as_str()) && !exclude.as_ref().is_some_and(|e| e.is_match(p.as_str())))
                    .count()
            })
            .unwrap_or(0);
        out.push(RuleMatchCount {
            rule_id,
            engine: EngineKind::Sync,
            glob: rule.source.clone(),
            matched_files: matched,
        });
    }
    out
}
