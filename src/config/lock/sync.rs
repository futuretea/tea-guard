use super::{check_no_extra_items, check_retained_items, section_is_locked};
use crate::config::schema::{
    is_rule_locked, EffectiveConfig, FrozenPathRule, KeyParityRule, LockedConfig, MirrorRule,
    SyncConfig,
};
use crate::model::AppError;
use std::collections::HashSet;

pub(crate) fn expand_locked_sync(locked: &mut LockedConfig, sync: &SyncConfig) {
    if locked.rules.is_empty() {
        return;
    }
    let mut extra = Vec::new();
    if is_rule_locked(locked, "sync/key-parity") {
        extra.push("sync/key-parity-stale-allowlist".to_string());
    }
    if is_rule_locked(locked, "sync/key-parity-stale-allowlist") {
        extra.push("sync/key-parity".to_string());
    }
    for rule in &sync.key_parity {
        let rid = format!("sync/key-parity/{}", rule.name);
        let stale_rid = format!("sync/key-parity-stale-allowlist/{}", rule.name);
        if is_rule_locked(locked, &rid) {
            extra.push(stale_rid.clone());
        }
        if is_rule_locked(locked, &stale_rid) {
            extra.push(rid);
        }
    }
    let mut seen: HashSet<String> = locked.rules.iter().cloned().collect();
    for r in extra {
        if seen.insert(r.clone()) {
            locked.rules.push(r);
        }
    }
}

pub(super) fn check_frozen_paths_lock(
    parent: &[FrozenPathRule],
    merged: &[FrozenPathRule],
    locked: &LockedConfig,
) -> Result<(), AppError> {
    for pr in parent {
        let rid = format!("structure/frozen-path/{}", pr.name);
        if !is_rule_locked(locked, &rid) && !is_rule_locked(locked, "structure/frozen-path") {
            continue;
        }
        let Some(mr) = merged.iter().find(|r| r.name == pr.name) else {
            return Err(AppError::Config(format!(
                "cannot remove locked frozen_paths rule '{rid}'"
            )));
        };
        if (!pr.allow_delete && mr.allow_delete) || mr.severity > pr.severity {
            return Err(AppError::Config(format!(
                "cannot relax locked frozen_paths rule '{rid}'"
            )));
        }
        check_retained_items(&pr.paths, &mr.paths, "`structure.frozen_paths[].paths` glob")?;
        check_no_extra_items(&pr.exclude, &mr.exclude, "`structure.frozen_paths[].exclude` glob")?;
    }
    Ok(())
}

pub(super) fn check_sync_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "sync") {
        return Ok(());
    }
    check_mirrors_lock(&ancestor.sync.mirrors, &merged.sync.mirrors, locked)?;
    check_key_parity_lock(&ancestor.sync.key_parity, &merged.sync.key_parity, locked)
}

fn check_mirrors_lock(
    parent: &[MirrorRule],
    merged: &[MirrorRule],
    locked: &LockedConfig,
) -> Result<(), AppError> {
    for pr in parent {
        let rid = format!("sync/mirror/{}", pr.name);
        if !is_rule_locked(locked, &rid) && !is_rule_locked(locked, "sync/mirror") {
            continue;
        }
        let Some(mr) = merged.iter().find(|r| r.name == pr.name) else {
            return Err(AppError::Config(format!(
                "cannot remove locked sync mirror rule '{rid}'"
            )));
        };
        if mr.source != pr.source
            || mr.target != pr.target
            || (!pr.ignore_line_endings && mr.ignore_line_endings)
            || mr.severity > pr.severity
        {
            return Err(AppError::Config(format!(
                "cannot relax locked sync mirror rule '{rid}'"
            )));
        }
        check_no_extra_items(&pr.exclude, &mr.exclude, "`sync.mirrors[].exclude` glob")?;
    }
    Ok(())
}

fn check_key_parity_lock(
    parent: &[KeyParityRule],
    merged: &[KeyParityRule],
    locked: &LockedConfig,
) -> Result<(), AppError> {
    for pr in parent {
        let rid = format!("sync/key-parity/{}", pr.name);
        let stale_rid = format!("sync/key-parity-stale-allowlist/{}", pr.name);
        if !is_rule_locked(locked, &rid) && !is_rule_locked(locked, &stale_rid) {
            continue;
        }
        let Some(mr) = merged.iter().find(|r| r.name == pr.name) else {
            return Err(AppError::Config(format!(
                "cannot remove locked sync key_parity rule '{rid}'"
            )));
        };
        if mr.base != pr.base
            || (pr.forbid_extra && !mr.forbid_extra)
            || (pr.forbid_empty && !mr.forbid_empty)
            || mr.severity > pr.severity
        {
            return Err(AppError::Config(format!(
                "cannot relax locked sync key_parity rule '{rid}'"
            )));
        }
        check_retained_items(&pr.targets, &mr.targets, "`sync.key_parity[].targets` glob")?;
        check_no_extra_items(&pr.exclude, &mr.exclude, "`sync.key_parity[].exclude` glob")?;
        check_no_extra_items(&pr.allowlist, &mr.allowlist, "`sync.key_parity[].allowlist` entry")?;
        check_no_extra_items(
            &pr.ignore_plural_suffixes,
            &mr.ignore_plural_suffixes,
            "`sync.key_parity[].ignore_plural_suffixes` entry",
        )?;
    }
    Ok(())
}

pub(super) fn check_clones_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "clones") {
        return Ok(());
    }
    let p = &ancestor.clones;
    let m = &merged.clones;
    if p.enabled && !m.enabled {
        return Err(AppError::Config(
            "cannot disable locked `clones` engine".into(),
        ));
    }
    if p.enabled
        && ((!p.exclude_tests && m.exclude_tests)
            || (!p.diff_new_only && m.diff_new_only)
            || m.min_nodes > p.min_nodes
            || m.min_lines > p.min_lines
            || m.min_occurrences > p.min_occurrences
            || m.severity > p.severity)
    {
        return Err(AppError::Config(
            "cannot relax locked `clones` thresholds or severity".into(),
        ));
    }
    if p.enabled {
        check_retained_items(&p.paths, &m.paths, "`clones.paths` glob")?;
        check_no_extra_items(&p.exclude, &m.exclude, "`clones.exclude` glob")?;
    }
    Ok(())
}

pub(crate) fn expand_locked_package_hardening(locked: &mut LockedConfig) {
    if locked.rules.is_empty() {
        return;
    }
    let mut extra = Vec::new();
    if is_rule_locked(locked, "structure/exotic-dependency") {
        extra.push("structure/package-hardening-stale-allowlist".to_string());
    }
    if is_rule_locked(locked, "structure/package-hardening-stale-allowlist") {
        extra.push("structure/exotic-dependency".to_string());
    }
    let mut seen: HashSet<String> = locked.rules.iter().cloned().collect();
    for r in extra {
        if seen.insert(r.clone()) {
            locked.rules.push(r);
        }
    }
}

const HARDENING_RULES: &[&str] = &[
    "structure/pnpm-minimum-release-age",
    "structure/pnpm-exotic-subdeps",
    "structure/pnpm-trust-policy",
    "structure/exotic-dependency",
    "structure/package-hardening-stale-allowlist",
];

fn hardening_relaxed(
    p: &crate::config::schema::PackageHardeningConfig,
    m: &crate::config::schema::PackageHardeningConfig,
    locked: &LockedConfig,
) -> bool {
    let checks = [
        (
            "structure/pnpm-minimum-release-age",
            m.pnpm_min_release_age_minutes < p.pnpm_min_release_age_minutes,
        ),
        (
            "structure/pnpm-exotic-subdeps",
            p.require_pnpm_block_exotic_subdeps && !m.require_pnpm_block_exotic_subdeps,
        ),
        (
            "structure/pnpm-trust-policy",
            p.require_pnpm_trust_policy && !m.require_pnpm_trust_policy,
        ),
        (
            "structure/exotic-dependency",
            p.forbid_exotic_deps && !m.forbid_exotic_deps,
        ),
    ];
    m.severity > p.severity
        || checks
            .iter()
            .any(|&(rid, weakened)| weakened && is_rule_locked(locked, rid))
}

pub(super) fn check_package_hardening_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    let p = &ancestor.structure.package_hardening;
    let m = &merged.structure.package_hardening;
    if !p.enabled || !HARDENING_RULES.iter().any(|r| is_rule_locked(locked, r)) {
        return Ok(());
    }
    if !m.enabled {
        return Err(AppError::Config(
            "cannot disable locked `structure.package_hardening`".into(),
        ));
    }
    if hardening_relaxed(p, m, locked) {
        return Err(AppError::Config(
            "cannot relax locked `structure.package_hardening` policy".into(),
        ));
    }
    if is_rule_locked(locked, "structure/exotic-dependency")
        || is_rule_locked(locked, "structure/package-hardening-stale-allowlist")
    {
        check_no_extra_items(
            &p.allowlist,
            &m.allowlist,
            "`structure.package_hardening.allowlist` entry",
        )?;
    }
    Ok(())
}
