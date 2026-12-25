use crate::config::FrozenPathRule;
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, DiffBaseline, EngineKind,
    RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::BTreeSet;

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

/// Enforce read-only frozen path rules in `--diff` mode.
/// Untouched legacy files pass; adding or modifying frozen files fails; deletions are allowed
/// by default (`allow_delete: true`) so retired paths can still be cleaned up.
pub fn run_frozen_paths(
    rules: &[FrozenPathRule],
    baseline: Option<&DiffBaseline>,
) -> Result<Vec<Diagnostic>, AppError> {
    let Some(base) = baseline else {
        return Ok(Vec::new());
    };
    if rules.is_empty() {
        return Ok(Vec::new());
    }

    let added: BTreeSet<String> = base
        .added_files
        .iter()
        .map(|p| normalize_rel_path(p))
        .collect();
    let changed: BTreeSet<String> = base
        .changed_files
        .iter()
        .map(|p| normalize_rel_path(p))
        .collect();
    let deleted: BTreeSet<String> = base
        .deleted_files
        .iter()
        .map(|p| normalize_rel_path(p))
        .collect();

    let mut diags = Vec::new();
    for rule in rules {
        let paths = compile_globs(&rule.paths, &format!("structure.frozen_paths[{}].paths", rule.name))?;
        let exclude = compile_globs(&rule.exclude, &format!("structure.frozen_paths[{}].exclude", rule.name))?;
        let rule_id = format!("structure/frozen-path/{}", rule.name);

        for file in &changed {
            if !paths.is_match(file.as_str()) || exclude.is_match(file.as_str()) {
                continue;
            }
            let action = if added.contains(file) { "Added" } else { "Modified" };
            diags.push(build_frozen_diag(&rule_id, rule, file, action));
        }

        if !rule.allow_delete {
            for file in &deleted {
                if !paths.is_match(file.as_str()) || exclude.is_match(file.as_str()) {
                    continue;
                }
                diags.push(build_frozen_diag(&rule_id, rule, file, "Deleted"));
            }
        }
    }

    sort_diagnostics(&mut diags);
    Ok(diags)
}

fn build_frozen_diag(
    rule_id: &str,
    rule: &FrozenPathRule,
    file: &str,
    action: &str,
) -> Diagnostic {
    let mut d = Diagnostic::new(
        rule_id,
        EngineKind::Structure,
        rule.severity,
        file,
        1,
        format!("{action} frozen path '{file}' protected by rule '{}'", rule.name),
    )
    .with_fingerprint_key(format!("frozen-path:{}:{file}", rule.name))
    .with_hint(
        rule.hint
            .as_deref()
            .unwrap_or("Revert edits to this frozen path or apply the change in the active replacement module."),
    );
    if let Some(why) = &rule.why {
        d = d.with_why(why);
    }
    d
}

pub(super) fn collect_frozen_rule_matches(
    rules: &[FrozenPathRule],
    file_paths: &[String],
) -> Vec<RuleMatchCount> {
    let mut out = Vec::new();
    for rule in rules {
        let rule_id = format!("structure/frozen-path/{}", rule.name);
        let exclude = compile_globs(&rule.exclude, "structure.frozen_paths[].exclude").ok();
        for pat in &rule.paths {
            let matched = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .ok()
                .map(|g| {
                    let m = g.compile_matcher();
                    file_paths
                        .iter()
                        .filter(|p| {
                            let norm = normalize_rel_path(p);
                            m.is_match(&norm) && !exclude.as_ref().is_some_and(|e| e.is_match(&norm))
                        })
                        .count()
                })
                .unwrap_or(0);
            out.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::Structure,
                glob: pat.to_string(),
                matched_files: matched,
            });
        }
    }
    out
}
