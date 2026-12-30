mod sections;
mod sync;

pub(crate) use sync::{expand_locked_package_hardening, expand_locked_sync};

use crate::config::schema::{
    is_known_preset, is_rule_locked, DocsCoverageRule, EffectiveConfig, LockedConfig, PrimitiveRule,
};
use crate::model::AppError;
use std::collections::{BTreeSet, HashSet};

pub(super) fn section_is_locked(locked: &LockedConfig, engine: &str) -> bool {
    let prefix = format!("{engine}/");
    locked
        .rules
        .iter()
        .any(|r| r == engine || r.starts_with(&prefix))
}

/// Expand `primitive` / `primitive/<name>` lock entries into the concrete expanded rule IDs
/// (`graph/forbid/<name>`, `pattern/<name>`, `meta/missing-primitive-entry/<name>`) so disable,
/// inline-ignore, and baseline enforcement cover primitives uniformly in both directions.
pub(crate) fn expand_locked_primitives(locked: &mut LockedConfig, primitives: &[PrimitiveRule]) {
    if locked.rules.is_empty() || primitives.is_empty() {
        return;
    }
    let mut extra = Vec::new();
    for prim in primitives {
        let prim_id = format!("primitive/{}", prim.name);
        if is_rule_locked(locked, &prim_id) {
            extra.push(format!("meta/missing-primitive-entry/{}", prim.name));
            if !prim.forbid_imports.is_empty() {
                extra.push(format!("graph/forbid/{}", prim.name));
            }
            if prim.forbid_pattern.is_some() || prim.forbid_query.is_some() {
                extra.push(format!("pattern/{}", prim.name));
            }
        }
    }
    let mut seen: HashSet<String> = locked.rules.iter().cloned().collect();
    for r in extra {
        if seen.insert(r.clone()) {
            locked.rules.push(r);
        }
    }
}

/// Expand `docs/coverage` / `docs/coverage/<name>` and `docs/coverage-stale-allowlist` lock
/// entries symmetrically so locking coverage rules also protects their companion stale-allowlist
/// diagnostics against `disable`, inline ignore, and baseline bypasses.
pub(crate) fn expand_locked_docs_coverage(
    locked: &mut LockedConfig,
    coverage: &[DocsCoverageRule],
) {
    if locked.rules.is_empty() {
        return;
    }
    let mut extra = Vec::new();
    let any_family_locked = is_rule_locked(locked, "docs/coverage")
        || is_rule_locked(locked, "docs/coverage-stale-allowlist")
        || is_rule_locked(locked, "docs/coverage-dangling");
    if any_family_locked {
        extra.push("docs/coverage".to_string());
        extra.push("docs/coverage-stale-allowlist".to_string());
        extra.push("docs/coverage-dangling".to_string());
    }
    for rule in coverage {
        let rid = format!("docs/coverage/{}", rule.name);
        let stale_rid = format!("docs/coverage-stale-allowlist/{}", rule.name);
        let dangling_rid = format!("docs/coverage-dangling/{}", rule.name);
        let any_rule_locked = is_rule_locked(locked, &rid)
            || is_rule_locked(locked, &stale_rid)
            || is_rule_locked(locked, &dangling_rid);
        if any_rule_locked {
            extra.push(rid);
            extra.push(stale_rid);
            if rule.forbid_dangling_targets || is_rule_locked(locked, &dangling_rid) {
                extra.push(dangling_rid);
            }
        }
    }
    let mut seen: HashSet<String> = locked.rules.iter().cloned().collect();
    for r in extra {
        if seen.insert(r.clone()) {
            locked.rules.push(r);
        }
    }
}

fn disable_canonical_candidates(dis: &str) -> Vec<String> {
    let mut out = vec![dis.to_string()];
    if dis == "no-cycles" {
        out.push("graph/no-cycles".to_string());
    }
    if is_known_preset(dis) {
        out.push(format!("pattern/{dis}"));
    }
    out
}

/// Enforce that `disable` entries (including unprefixed aliases like `no-cycles` and built-in
/// preset names) never disable any rule covered by `locked.rules`.
pub(crate) fn check_disable_against_locked(
    disabled: &BTreeSet<String>,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if locked.rules.is_empty() {
        return Ok(());
    }
    for dis in disabled {
        for cand in disable_canonical_candidates(dis) {
            let prefix = format!("{cand}/");
            let conflicts = is_rule_locked(locked, &cand)
                || locked.rules.iter().any(|lr| lr.starts_with(&prefix));
            if conflicts {
                return Err(AppError::Config(format!(
                    "cannot disable locked rule or engine '{dis}'"
                )));
            }
        }
    }
    Ok(())
}

/// Verify that `merged_eff` preserves every locked rule and policy declared by `ancestor_eff`,
/// regardless of parent ordering or diamond inheritance.
pub(crate) fn enforce_locked_against_ancestor(
    ancestor_eff: &EffectiveConfig,
    merged_eff: &EffectiveConfig,
) -> Result<(), AppError> {
    let locked = &ancestor_eff.locked;
    if locked.is_empty() {
        return Ok(());
    }
    check_disable_against_locked(&merged_eff.disabled, locked)?;
    check_global_exclude_lock(ancestor_eff, merged_eff, locked)?;
    check_keyed_rules_lock(ancestor_eff, merged_eff, locked)?;
    check_graph_lock(ancestor_eff, merged_eff, locked)?;
    sections::check_size_lock(ancestor_eff, merged_eff, locked)?;
    sync::check_clones_lock(ancestor_eff, merged_eff, locked)?;
    sections::check_sql_lock(ancestor_eff, merged_eff, locked)?;
    sections::check_openapi_lock(ancestor_eff, merged_eff, locked)?;
    sections::check_class_lock(ancestor_eff, merged_eff, locked)?;
    sections::check_structure_lock(ancestor_eff, merged_eff, locked)?;
    sync::check_package_hardening_lock(ancestor_eff, merged_eff, locked)?;
    sync::check_sync_lock(ancestor_eff, merged_eff, locked)?;
    sections::check_docs_and_meta_lock(ancestor_eff, merged_eff, locked)?;
    Ok(())
}

pub(super) fn check_no_extra_items(
    ancestor: &[String],
    merged: &[String],
    label: &str,
) -> Result<(), AppError> {
    let allowed: HashSet<&str> = ancestor.iter().map(String::as_str).collect();
    for item in merged {
        if !allowed.contains(item.as_str()) {
            return Err(AppError::Config(format!(
                "cannot add {label} '{item}' when locked"
            )));
        }
    }
    Ok(())
}

pub(super) fn check_retained_items(
    ancestor: &[String],
    merged: &[String],
    label: &str,
) -> Result<(), AppError> {
    let present: HashSet<&str> = merged.iter().map(String::as_str).collect();
    for item in ancestor {
        if !present.contains(item.as_str()) {
            return Err(AppError::Config(format!(
                "cannot remove {label} '{item}' when locked"
            )));
        }
    }
    Ok(())
}

pub(super) fn check_override_precedence<T: PartialEq>(
    ancestor: &[T],
    merged: &[T],
    label: &str,
) -> Result<(), AppError> {
    if ancestor.is_empty() {
        return Ok(());
    }
    let mut max_pos = 0usize;
    for item in ancestor {
        let Some(pos) = merged.iter().position(|m| m == item) else {
            return Err(AppError::Config(format!("cannot remove locked `{label}` entry")));
        };
        max_pos = max_pos.max(pos);
    }
    for (idx, item) in merged.iter().enumerate() {
        if idx < max_pos && !ancestor.contains(item) {
            return Err(AppError::Config(format!(
                "cannot prepend `{label}` entry ahead of locked parent overrides"
            )));
        }
    }
    Ok(())
}

fn check_global_exclude_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if locked.forbid_global_exclude {
        check_no_extra_items(&ancestor.exclude, &merged.exclude, "top-level `exclude` glob")?;
    }
    Ok(())
}

fn check_locked_keyed_list<T, K, F>(
    ancestor: &[T],
    merged: &[T],
    label: &str,
    key_fn: K,
    is_locked_fn: F,
) -> Result<(), AppError>
where
    T: PartialEq,
    K: Fn(&T) -> &str,
    F: Fn(&T) -> Option<String>,
{
    for item in ancestor {
        let Some(rid) = is_locked_fn(item) else {
            continue;
        };
        let k = key_fn(item);
        if merged.iter().find(|m| key_fn(m) == k) != Some(item) {
            return Err(AppError::Config(format!(
                "cannot modify or remove locked {label} '{rid}'"
            )));
        }
    }
    Ok(())
}

fn check_keyed_rules_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    check_locked_keyed_list(
        &ancestor.pattern.rules,
        &merged.pattern.rules,
        "pattern rule",
        |r| &r.id,
        |r| {
            let rid = if r.id.starts_with("pattern/") {
                r.id.clone()
            } else {
                format!("pattern/{}", r.id)
            };
            (is_rule_locked(locked, &rid) || is_rule_locked(locked, &r.id)).then_some(rid)
        },
    )?;
    for preset in &ancestor.pattern.presets {
        let rid = format!("pattern/{preset}");
        if (is_rule_locked(locked, &rid) || is_rule_locked(locked, preset))
            && !merged.pattern.presets.contains(preset)
        {
            return Err(AppError::Config(format!("cannot drop locked pattern preset '{rid}'")));
        }
    }
    check_locked_keyed_list(
        &ancestor.co_change,
        &merged.co_change,
        "co-change rule",
        |r| &r.id,
        |r| {
            let rid = format!("co-change/{}", r.id);
            (is_rule_locked(locked, &rid) || is_rule_locked(locked, &r.id)).then_some(rid)
        },
    )?;
    check_locked_keyed_list(
        &ancestor.plugins,
        &merged.plugins,
        "plugin",
        |p| &p.id,
        |p| {
            let rid = format!("plugin/{}", p.id);
            is_rule_locked(locked, &rid).then_some(rid)
        },
    )?;
    check_locked_keyed_list(
        &ancestor.primitives,
        &merged.primitives,
        "primitive",
        |p| &p.name,
        |prim| primitive_lock_id(prim, locked),
    )
}

fn primitive_lock_id(prim: &PrimitiveRule, locked: &LockedConfig) -> Option<String> {
    let prim_id = format!("primitive/{}", prim.name);
    let locked_hit = is_rule_locked(locked, &prim_id)
        || is_rule_locked(locked, &format!("meta/missing-primitive-entry/{}", prim.name))
        || (!prim.forbid_imports.is_empty()
            && is_rule_locked(locked, &format!("graph/forbid/{}", prim.name)))
        || ((prim.forbid_pattern.is_some() || prim.forbid_query.is_some())
            && is_rule_locked(locked, &format!("pattern/{}", prim.name)));
    locked_hit.then_some(prim_id)
}

fn check_graph_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    check_locked_keyed_list(
        &ancestor.graph.forbid_imports,
        &merged.graph.forbid_imports,
        "graph rule",
        |r| &r.name,
        |r| {
            let rid = format!("graph/forbid/{}", r.name);
            is_rule_locked(locked, &rid).then_some(rid)
        },
    )?;
    check_locked_keyed_list(
        &ancestor.graph.layer_stacks,
        &merged.graph.layer_stacks,
        "layer stack",
        |r| &r.name,
        |r| {
            let rid = format!("graph/layer/{}", r.name);
            is_rule_locked(locked, &rid).then_some(rid)
        },
    )?;
    check_locked_keyed_list(
        &ancestor.graph.isolate,
        &merged.graph.isolate,
        "isolate rule",
        |r| &r.name,
        |r| {
            let rid = format!("graph/isolate/{}", r.name);
            is_rule_locked(locked, &rid).then_some(rid)
        },
    )?;
    check_locked_keyed_list(
        &ancestor.graph.no_cycles,
        &merged.graph.no_cycles,
        "cycle rule",
        |c| &c.name,
        |c| {
            let rid = format!("graph/no-cycles/{}", c.name);
            (is_rule_locked(locked, "graph/no-cycles") || is_rule_locked(locked, &rid))
                .then_some(rid)
        },
    )?;
    check_locked_keyed_list(
        &ancestor.graph.no_unreachable,
        &merged.graph.no_unreachable,
        "unreachable rule",
        |u| &u.name,
        |u| {
            let rid = format!("graph/no-unreachable/{}", u.name);
            (is_rule_locked(locked, "graph/no-unreachable") || is_rule_locked(locked, &rid))
                .then_some(rid)
        },
    )?;
    if is_rule_locked(locked, "graph/no-relative-parent")
        && ancestor
            .graph
            .no_relative_parent
            .iter()
            .any(|r| !merged.graph.no_relative_parent.contains(r))
    {
        return Err(AppError::Config(
            "cannot modify or remove locked `graph/no-relative-parent` rule".into(),
        ));
    }
    Ok(())
}
