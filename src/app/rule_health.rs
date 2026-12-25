use super::scope::ScopeFilter;
use crate::config::{EffectiveConfig, EmptyRuleAction};
use crate::engine::{size, structure};
use crate::lang::ParsedFile;
use crate::model::{Diagnostic, EngineKind, FileSnapshot, IgnoreDirective, Severity};
use std::collections::{BTreeMap, HashMap};

fn action_to_severity(action: EmptyRuleAction) -> Option<Severity> {
    match action {
        EmptyRuleAction::Off => None,
        EmptyRuleAction::Warn => Some(Severity::Warn),
        EmptyRuleAction::Error => Some(Severity::Error),
    }
}

/// Emit `meta/stale-ignore` and `meta/stale-override` diagnostics in full-repository checks
/// (`mode == "all"` or `tea-guard test`) when opted in via `governance.on_stale_*`.
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_stale_governance_diagnostics(
    cfg: &EffectiveConfig,
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    raw_diags: &[Diagnostic],
    ignores: &[IgnoreDirective],
    scope: Option<&ScopeFilter>,
    skip_plugins: bool,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if let Some(sev) = action_to_severity(cfg.governance.on_stale_ignore) {
        let stale = super::report::collect_stale_ignores(cfg, raw_diags, ignores, skip_plugins);
        for entry in stale {
            if scope.is_some_and(|sf| !sf.matches_file(&entry.file)) {
                continue;
            }
            let mut d = Diagnostic::new(
                "meta/stale-ignore",
                EngineKind::Meta,
                sev,
                &entry.file,
                entry.line,
                format!(
                    "Stale inline ignore for '{}' ({})",
                    entry.rule_id, entry.reason
                ),
            )
            .with_fingerprint_key(format!(
                "stale-ignore:{}:{}:{}",
                entry.file, entry.line, entry.rule_id
            ))
            .with_why(
                "Unused inline ignore directives accumulate as silent bypasses after underlying issues are fixed.",
            )
            .with_hint("Remove the obsolete `tea-guard:ignore` comment.");
            if sev == Severity::Error {
                d = d.unsuppressible();
            }
            out.push(d);
        }
    }
    if let Some(sev) = action_to_severity(cfg.governance.on_stale_override) {
        let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
        let mut stale = size::collect_stale_overrides(&cfg.size, files, parsed_map);
        stale.extend(structure::collect_stale_overrides(&cfg.structure, files));
        for entry in stale {
            if scope.is_some_and(|sf| !override_target_in_scope(&entry.target, sf, files)) {
                continue;
            }
            let mut d = Diagnostic::new(
                "meta/stale-override",
                EngineKind::Meta,
                sev,
                config_file,
                0,
                format!(
                    "Stale {} override '{}' ({})",
                    entry.engine, entry.target, entry.reason
                ),
            )
            .with_fingerprint_key(format!(
                "stale-override:{}:{}",
                entry.engine, entry.target
            ))
            .with_related_files(vec![entry.target.clone()])
            .with_why(
                "Relaxed size/structure overrides that no longer guard any over-limit code quietly allow future regressions.",
            )
            .with_hint("Remove the obsolete override entry from your `tea-guard.yaml`.");
            if sev == Severity::Error {
                d = d.unsuppressible();
            }
            out.push(d);
        }
    }
    out
}

fn override_target_in_scope(target: &str, sf: &ScopeFilter, files: &[FileSnapshot]) -> bool {
    for part in target.split(", ") {
        let p = part.trim();
        if sf.matches_file(p) || sf.matches_dir(p) {
            return true;
        }
        let Ok(g) = globset::GlobBuilder::new(p).literal_separator(true).build() else {
            continue;
        };
        let m = g.compile_matcher();
        for f in files {
            if !sf.matches_file(&f.rel_path) {
                continue;
            }
            if m.is_match(&f.rel_path) {
                return true;
            }
            let mut cur = f.rel_path.as_str();
            while let Some((dir, _)) = cur.rsplit_once('/') {
                if m.is_match(dir) {
                    return true;
                }
                cur = dir;
            }
        }
    }
    false
}

fn is_non_rule_entry(engine: EngineKind, rule_id: &str) -> bool {
    engine == EngineKind::Meta
        || rule_id == "size/exclude"
        || rule_id.starts_with("size/override[")
        || rule_id.starts_with("structure/override[")
}

fn is_rule_disabled(cfg: &EffectiveConfig, engine: EngineKind, rule_id: &str) -> bool {
    if cfg.disabled.contains(rule_id) || cfg.disabled.contains(&engine.to_string()) {
        return true;
    }
    const GROUP_PREFIXES: &[(EngineKind, &str, &str)] = &[
        (EngineKind::Docs, "docs/coverage/", "docs/coverage"),
        (EngineKind::Structure, "structure/frozen-path/", "structure/frozen-path"),
        (EngineKind::Sync, "sync/mirror/", "sync/mirror"),
        (EngineKind::Sync, "sync/key-parity/", "sync/key-parity"),
    ];
    if GROUP_PREFIXES
        .iter()
        .any(|&(eng, pfx, key)| eng == engine && rule_id.starts_with(pfx) && cfg.disabled.contains(key))
    {
        return true;
    }
    if engine == EngineKind::Graph {
        if let Some((stack, _)) = rule_id.strip_prefix("graph/layer/").and_then(|r| r.split_once('/')) {
            return cfg.disabled.contains(&format!("graph/layer/{stack}"));
        }
    }
    engine == EngineKind::Docs
        && rule_id.starts_with("docs/coverage/")
        && rule_id.split_once("/target[").is_some_and(|(parent, _)| cfg.disabled.contains(parent))
}

/// Emit `meta/empty-rule-match` diagnostics for configured rules whose `paths` globs
/// collectively match 0 repository files (anti-fake-green guard).
pub(super) fn collect_empty_rule_diagnostics(
    cfg: &EffectiveConfig,
    file_paths: &[String],
    asset_paths: &[String],
) -> Vec<Diagnostic> {
    let severity = match cfg.governance.on_empty_rule {
        EmptyRuleAction::Off => return Vec::new(),
        EmptyRuleAction::Warn => Severity::Warn,
        EmptyRuleAction::Error => Severity::Error,
    };

    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    let mut raw_matches = super::report::collect_all_rule_matches(cfg, file_paths);
    raw_matches.extend(crate::engine::size::collect_asset_rule_matches(
        &cfg.size,
        asset_paths,
    ));

    // Aggregate across all globs of each rule so multi-glob rules (e.g. `["**/*.ts", "**/*.tsx"]`)
    // only fire when the entire rule matches 0 files.
    let mut aggregated: BTreeMap<(EngineKind, String), (usize, Vec<String>)> = BTreeMap::new();
    for m in raw_matches {
        if is_non_rule_entry(m.engine, &m.rule_id) || is_rule_disabled(cfg, m.engine, &m.rule_id) {
            continue;
        }
        let entry = aggregated
            .entry((m.engine, m.rule_id))
            .or_insert_with(|| (0, Vec::new()));
        entry.0 += m.matched_files;
        entry.1.push(m.glob);
    }

    let mut diags = Vec::new();
    for ((_engine, rule_id), (total_matched, globs)) in aggregated {
        if total_matched > 0 {
            continue;
        }
        let glob_list = globs.join(", ");
        let mut d = Diagnostic::new(
            "meta/empty-rule-match",
            EngineKind::Meta,
            severity,
            config_file,
            0,
            format!("Rule '{rule_id}' matched 0 repository files (globs: {glob_list})"),
        )
        .with_fingerprint_key(format!("empty-rule:{rule_id}"))
        .with_why(
            "Rules matching zero files silently pass CI and can mask moved directories or typos.",
        )
        .with_hint("Update the rule's `paths` globs or remove the obsolete rule.");
        if severity == Severity::Error {
            d = d.unsuppressible();
        }
        diags.push(d);
    }
    diags
}
