use super::governance::{is_rule_locked, LockedConfig};
use super::types::{EffectiveConfig, PrimitiveRule, SizeConfig, SizeOverride};
use crate::model::AppError;
use std::collections::{BTreeSet, HashSet};

const BUILTIN_PRESETS: &[&str] = &["no-bare-to-throw", "no-empty-catch", "no-only-tests"];

fn section_is_locked(locked: &LockedConfig, engine: &str) -> bool {
    let prefix = format!("{engine}/");
    locked
        .rules
        .iter()
        .any(|r| r == engine || r.starts_with(&prefix))
}

/// Expand `primitive` / `primitive/<name>` lock entries into the concrete expanded rule IDs
/// (`graph/forbid/<name>`, `pattern/<name>`, `meta/missing-primitive-entry/<name>`) so disable,
/// inline-ignore, and baseline enforcement cover primitives uniformly in both directions.
pub(super) fn expand_locked_primitives(locked: &mut LockedConfig, primitives: &[PrimitiveRule]) {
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

fn disable_canonical_candidates(dis: &str) -> Vec<String> {
    let mut out = vec![dis.to_string()];
    if dis == "no-cycles" {
        out.push("graph/no-cycles".to_string());
    }
    if BUILTIN_PRESETS.contains(&dis) {
        out.push(format!("pattern/{dis}"));
    }
    out
}

/// Enforce that `disable` entries (including unprefixed aliases like `no-cycles` and built-in
/// preset names) never disable any rule covered by `locked.rules`.
pub(super) fn check_disable_against_locked(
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
pub(super) fn enforce_locked_against_ancestor(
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
    check_size_lock(ancestor_eff, merged_eff, locked)?;
    check_sql_lock(ancestor_eff, merged_eff, locked)?;
    check_openapi_lock(ancestor_eff, merged_eff, locked)?;
    check_structure_lock(ancestor_eff, merged_eff, locked)?;
    check_docs_and_meta_lock(ancestor_eff, merged_eff, locked)?;
    Ok(())
}

fn check_no_extra_items(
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

fn check_retained_items(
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
            let rid = if r.id.starts_with("pattern/") { r.id.clone() } else { format!("pattern/{}", r.id) };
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
            (is_rule_locked(locked, "graph/no-cycles") || is_rule_locked(locked, &rid)).then_some(rid)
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

fn check_size_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "size") {
        return Ok(());
    }
    let ps = &ancestor.size;
    let ms = &merged.size;
    if ps.enabled && !ms.enabled {
        return Err(AppError::Config("cannot disable locked `size` engine".into()));
    }
    if !ps.exclude_tests && ms.exclude_tests {
        return Err(AppError::Config(
            "cannot set `size.exclude_tests: true` on locked `size`".into(),
        ));
    }
    check_size_thresholds(ps, ms, locked)?;
    check_no_extra_items(&ps.exclude, &ms.exclude, "`size.exclude` glob")?;
    check_size_overrides(ps, ms, locked)
}

fn check_size_thresholds(
    ps: &SizeConfig,
    ms: &SizeConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if is_rule_locked(locked, "size/file-lines")
        && (ms.max_file_lines > ps.max_file_lines || ms.legacy_growth_limit > ps.legacy_growth_limit)
    {
        return Err(AppError::Config("cannot relax locked `size/file-lines` threshold".into()));
    }
    if is_rule_locked(locked, "size/func-lines")
        && (ms.max_func_lines > ps.max_func_lines
            || ms.legacy_func_growth_limit > ps.legacy_func_growth_limit)
    {
        return Err(AppError::Config("cannot relax locked `size/func-lines` threshold".into()));
    }
    if is_rule_locked(locked, "size/func-cyclomatic") && ms.max_cyclomatic > ps.max_cyclomatic {
        return Err(AppError::Config(
            "cannot relax locked `size/func-cyclomatic` threshold".into(),
        ));
    }
    Ok(())
}

fn override_relaxes_locked_size(ps: &SizeConfig, ov: &SizeOverride, locked: &LockedConfig) -> bool {
    let relaxes_file = is_rule_locked(locked, "size/file-lines")
        && (ov.max_file_lines.is_some_and(|v| v > ps.max_file_lines)
            || ov.legacy_growth_limit.is_some_and(|v| v > ps.legacy_growth_limit));
    let relaxes_func = is_rule_locked(locked, "size/func-lines")
        && (ov.max_func_lines.is_some_and(|v| v > ps.max_func_lines)
            || ov
                .legacy_func_growth_limit
                .is_some_and(|v| v > ps.legacy_func_growth_limit));
    let relaxes_cc = is_rule_locked(locked, "size/func-cyclomatic")
        && ov.max_cyclomatic.is_some_and(|v| v > ps.max_cyclomatic);
    relaxes_file || relaxes_func || relaxes_cc
}

fn check_override_precedence<T: PartialEq>(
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

fn check_size_overrides(
    ps: &SizeConfig,
    ms: &SizeConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    check_override_precedence(&ps.overrides, &ms.overrides, "size.overrides")?;
    for ov in &ms.overrides {
        if !ps.overrides.contains(ov) && override_relaxes_locked_size(ps, ov, locked) {
            return Err(AppError::Config(
                "cannot add relaxing `size.overrides` when `size` is locked".into(),
            ));
        }
    }
    Ok(())
}

fn check_sql_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "sql") {
        return Ok(());
    }
    let p = &ancestor.sql;
    let m = &merged.sql;
    if m.severity > p.severity {
        return Err(AppError::Config("cannot downgrade `sql.severity` when SQL rules are locked".into()));
    }
    if p.dialect != m.dialect {
        return Err(AppError::Config("cannot change `sql.dialect` when SQL rules are locked".into()));
    }
    check_retained_items(&p.paths, &m.paths, "`sql.paths` glob")?;
    check_no_extra_items(&p.exclude, &m.exclude, "`sql.exclude` glob")?;
    check_retained_items(&p.forbid_foreign_keys_on, &m.forbid_foreign_keys_on, "`sql.forbid_foreign_keys_on` entry")?;
    if p.multi_tenant.is_some() && m.multi_tenant != p.multi_tenant {
        return Err(AppError::Config("cannot modify `sql.multi_tenant` when SQL rules are locked".into()));
    }
    if m.schema_snapshot != p.schema_snapshot {
        return Err(AppError::Config(
            "cannot set or modify `sql.schema_snapshot` when SQL rules are locked".into(),
        ));
    }
    for idx in &p.required_indexes {
        if !m.required_indexes.contains(idx) {
            return Err(AppError::Config("cannot remove `sql.required_indexes` entry when SQL rules are locked".into()));
        }
    }
    check_sql_boolean_guards(p, m, locked)
}

fn check_sql_boolean_guards(
    p: &super::sql::SqlConfig,
    m: &super::sql::SqlConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    let guards: &[(&[&str], bool, bool)] = &[
        (&["sql/destructive-ddl"], p.forbid_destructive_ddl, m.forbid_destructive_ddl),
        (&["sql/unqualified-dml"], p.forbid_unqualified_dml, m.forbid_unqualified_dml),
        (&["sql/missing-if-not-exists"], p.require_if_not_exists, m.require_if_not_exists),
        (&["sql/missing-primary-key"], p.require_primary_key, m.require_primary_key),
        (&["sql/implicit-nullability"], p.require_explicit_nullability, m.require_explicit_nullability),
        (&["sql/missing-table-comment"], p.require_table_comment, m.require_table_comment),
        (&["sql/missing-column-comment"], p.require_column_comment, m.require_column_comment),
        (&["sql/invalid-fk-set-null", "sql/invalid-fk-target"], p.check_foreign_key_integrity, m.check_foreign_key_integrity),
        (&["sql/missing-fk-index"], p.require_foreign_key_index, m.require_foreign_key_index),
        (&["sql/cascade-delete"], p.forbid_cascade_delete, m.forbid_cascade_delete),
        (&["sql/redundant-index"], p.forbid_redundant_indexes, m.forbid_redundant_indexes),
        (&["sql/fk-cycle"], p.forbid_fk_cycles, m.forbid_fk_cycles),
        (&["sql/check-constraint"], p.forbid_check_constraints, m.forbid_check_constraints),
        (&["sql/composite-foreign-key"], p.forbid_composite_foreign_keys, m.forbid_composite_foreign_keys),
        (&["sql/modified-migration"], p.forbid_modify_existing_migrations, m.forbid_modify_existing_migrations),
        (&["sql/duplicate-migration-version"], p.forbid_duplicate_migration_versions, m.forbid_duplicate_migration_versions),
        (&["sql/concurrent-in-transaction", "sql/ddl-dml-mixed-transaction"], p.check_transaction_safety, m.check_transaction_safety),
        (&["sql/non-concurrent-index"], p.require_concurrent_index, m.require_concurrent_index),
        (&["sql/missing-lock-timeout"], p.require_lock_timeout, m.require_lock_timeout),
        (&["sql/missing-not-valid"], p.require_not_valid_constraints, m.require_not_valid_constraints),
        (&["sql/table-rewrite-ddl"], p.forbid_table_rewrite_ddl, m.forbid_table_rewrite_ddl),
        (&["sql/legacy-utf8-charset"], p.require_utf8mb4, m.require_utf8mb4),
        (&["sql/non-strict-table", "sql/invalid-strict-type"], p.require_strict_tables, m.require_strict_tables),
        (&["sql/float-type"], p.forbid_float_types, m.forbid_float_types),
        (&["sql/timestamp-without-tz"], p.require_timestamptz, m.require_timestamptz),
    ];
    for &(rule_ids, p_on, m_on) in guards {
        if p_on && !m_on {
            if let Some(hit) = rule_ids.iter().find(|rid| is_rule_locked(locked, rid)) {
                return Err(AppError::Config(format!(
                    "cannot disable locked SQL rule '{hit}'"
                )));
            }
        }
    }
    Ok(())
}

fn check_openapi_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "openapi") {
        return Ok(());
    }
    let p = &ancestor.openapi;
    let m = &merged.openapi;
    if m.severity > p.severity {
        return Err(AppError::Config("cannot downgrade `openapi.severity` when OpenAPI rules are locked".into()));
    }
    check_retained_items(&p.paths, &m.paths, "`openapi.paths` glob")?;
    check_no_extra_items(&p.exclude, &m.exclude, "`openapi.exclude` glob")?;
    if p.route_prefixes != m.route_prefixes {
        return Err(AppError::Config("cannot alter `openapi.route_prefixes` when OpenAPI rules are locked".into()));
    }
    if !p.allowed_tags.is_empty() && p.allowed_tags != m.allowed_tags {
        return Err(AppError::Config("cannot alter `openapi.allowed_tags` when OpenAPI rules are locked".into()));
    }
    if !p.require_response_envelope.is_empty() && p.require_response_envelope != m.require_response_envelope {
        return Err(AppError::Config("cannot alter `openapi.require_response_envelope` when OpenAPI rules are locked".into()));
    }
    check_retained_items(&p.require_enum_parameters, &m.require_enum_parameters, "`openapi.require_enum_parameters` entry")?;
    for pg in &p.groups {
        if m.groups.iter().find(|g| g.name == pg.name) != Some(pg) {
            return Err(AppError::Config(format!(
                "cannot modify or remove locked `openapi.groups` entry '{}'",
                pg.name
            )));
        }
    }
    let guards: &[(&str, bool, bool)] = &[
        ("openapi/missing-operation-id", p.require_operation_id, m.require_operation_id),
        ("openapi/missing-security", p.require_security, m.require_security),
        ("openapi/route-overlap", p.forbid_route_overlap, m.forbid_route_overlap),
        ("openapi/implicit-response-fields", p.require_explicit_response_fields, m.require_explicit_response_fields),
        ("openapi/remote-ref", p.forbid_remote_refs, m.forbid_remote_refs),
    ];
    for &(rule_id, p_on, m_on) in guards {
        if p_on && !m_on && is_rule_locked(locked, rule_id) {
            return Err(AppError::Config(format!("cannot disable locked OpenAPI rule '{rule_id}'")));
        }
    }
    Ok(())
}

fn check_structure_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "structure") {
        return Ok(());
    }
    let p = &ancestor.structure;
    let m = &merged.structure;
    if p.paths.is_empty() && !m.paths.is_empty() {
        return Err(AppError::Config("cannot narrow `structure.paths` when `structure` is locked".into()));
    }
    check_retained_items(&p.paths, &m.paths, "`structure.paths` glob")?;
    check_no_extra_items(&p.exclude, &m.exclude, "`structure.exclude` glob")?;
    check_retained_items(&p.forbid_dir_names, &m.forbid_dir_names, "`structure.forbid_dir_names` entry")?;
    check_retained_items(&p.forbid_paths, &m.forbid_paths, "`structure.forbid_paths` entry")?;
    if p.max_files_per_dir.is_some_and(|pl| m.max_files_per_dir.is_none_or(|ml| ml > pl))
        || p.max_subdirs_per_dir.is_some_and(|pl| m.max_subdirs_per_dir.is_none_or(|ml| ml > pl))
        || p.max_depth.is_some_and(|pl| m.max_depth.is_none_or(|ml| ml > pl))
    {
        return Err(AppError::Config("cannot relax locked `structure` limits".into()));
    }
    check_override_precedence(&p.overrides, &m.overrides, "structure.overrides")?;
    for ov in &m.overrides {
        if !p.overrides.contains(ov) {
            let relaxes_files = p.max_files_per_dir.is_some_and(|pl| ov.max_files.is_some_and(|v| v > pl));
            let relaxes_subdirs = p.max_subdirs_per_dir.is_some_and(|pl| ov.max_subdirs.is_some_and(|v| v > pl));
            if relaxes_files || relaxes_subdirs {
                return Err(AppError::Config(
                    "cannot add relaxing `structure.overrides` when `structure` is locked".into(),
                ));
            }
        }
    }
    Ok(())
}

fn check_docs_and_meta_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if section_is_locked(locked, "docs") {
        let p = &ancestor.docs;
        let m = &merged.docs;
        check_retained_items(&p.paths, &m.paths, "`docs.paths` glob")?;
        check_no_extra_items(&p.exclude, &m.exclude, "`docs.exclude` glob")?;
        check_no_extra_items(&p.ignore_patterns, &m.ignore_patterns, "`docs.ignore_patterns` entry")?;
        if p.roots.is_empty() && !m.roots.is_empty() {
            return Err(AppError::Config("cannot restrict `docs.roots` when `docs` is locked".into()));
        }
        check_retained_items(&p.roots, &m.roots, "`docs.roots` entry")?;
    }
    if is_rule_locked(locked, "meta/baseline-stale")
        && ancestor.baseline.fail_on_stale
        && !merged.baseline.fail_on_stale
    {
        return Err(AppError::Config(
            "cannot set `baseline.fail_on_stale: false` when `meta/baseline-stale` is locked".into(),
        ));
    }
    if is_rule_locked(locked, "meta/empty-rule-match")
        && merged.governance.on_empty_rule < ancestor.governance.on_empty_rule
    {
        return Err(AppError::Config(
            "cannot weaken `governance.on_empty_rule` when `meta/empty-rule-match` is locked".into(),
        ));
    }
    Ok(())
}
