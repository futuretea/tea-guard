use crate::config::{EffectiveConfig, EmptyRuleAction};
use crate::model::{Diagnostic, EngineKind, Severity};
use std::collections::BTreeMap;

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
    if engine == EngineKind::Graph {
        if let Some((stack, _layer)) = rule_id
            .strip_prefix("graph/layer/")
            .and_then(|rest| rest.split_once('/'))
        {
            return cfg.disabled.contains(&format!("graph/layer/{stack}"));
        }
    }
    false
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
