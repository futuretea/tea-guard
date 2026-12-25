use super::{
    check_no_extra_items, check_override_precedence, check_retained_items, section_is_locked,
};
use crate::config::schema::{
    is_rule_locked, EffectiveConfig, LockedConfig, SizeConfig, SizeOverride, SqlConfig,
};
use crate::model::AppError;

pub(super) fn check_size_lock(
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
    check_size_overrides(ps, ms, locked)?;
    check_asset_budgets_lock(ps, ms, locked)
}

fn check_asset_budgets_lock(
    ps: &SizeConfig,
    ms: &SizeConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    for pb in &ps.asset_budgets {
        let rid = format!("size/asset-budget/{}", pb.name);
        if !is_rule_locked(locked, &rid) && !is_rule_locked(locked, "size/asset-budget") {
            continue;
        }
        let Some(mb) = ms.asset_budgets.iter().find(|b| b.name == pb.name) else {
            return Err(AppError::Config(format!(
                "cannot remove locked asset budget rule '{rid}'"
            )));
        };
        let warn_rel = pb.warn_bytes.is_some_and(|pw| mb.warn_bytes.is_none_or(|mw| mw > pw));
        if mb.max_bytes > pb.max_bytes || warn_rel || mb.severity > pb.severity {
            return Err(AppError::Config(format!(
                "cannot relax locked asset budget rule '{rid}'"
            )));
        }
        check_retained_items(&pb.paths, &mb.paths, "`size.asset_budgets[].paths` glob")?;
        check_no_extra_items(&pb.exclude, &mb.exclude, "`size.asset_budgets[].exclude` glob")?;
    }
    Ok(())
}

fn warn_relaxed(parent: Option<usize>, child: Option<usize>) -> bool {
    parent.is_some_and(|pw| child.is_none_or(|cw| cw > pw))
}

fn check_size_thresholds(
    ps: &SizeConfig,
    ms: &SizeConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if is_rule_locked(locked, "size/file-lines")
        && (ms.max_file_lines > ps.max_file_lines
            || ms.legacy_growth_limit > ps.legacy_growth_limit
            || warn_relaxed(ps.warn_file_lines, ms.warn_file_lines))
    {
        return Err(AppError::Config("cannot relax locked `size/file-lines` threshold".into()));
    }
    if is_rule_locked(locked, "size/func-lines")
        && (ms.max_func_lines > ps.max_func_lines
            || ms.legacy_func_growth_limit > ps.legacy_func_growth_limit
            || warn_relaxed(ps.warn_func_lines, ms.warn_func_lines))
    {
        return Err(AppError::Config("cannot relax locked `size/func-lines` threshold".into()));
    }
    if is_rule_locked(locked, "size/func-cyclomatic")
        && (ms.max_cyclomatic > ps.max_cyclomatic
            || warn_relaxed(ps.warn_cyclomatic, ms.warn_cyclomatic))
    {
        return Err(AppError::Config(
            "cannot relax locked `size/func-cyclomatic` threshold".into(),
        ));
    }
    Ok(())
}

fn override_relaxes_locked_size(ps: &SizeConfig, ov: &SizeOverride, locked: &LockedConfig) -> bool {
    let relaxes_file = is_rule_locked(locked, "size/file-lines")
        && (ov.max_file_lines.is_some_and(|v| v > ps.max_file_lines)
            || ov.legacy_growth_limit.is_some_and(|v| v > ps.legacy_growth_limit)
            || ps.warn_file_lines.is_some_and(|pw| ov.warn_file_lines.is_some_and(|cw| cw > pw)));
    let relaxes_func = is_rule_locked(locked, "size/func-lines")
        && (ov.max_func_lines.is_some_and(|v| v > ps.max_func_lines)
            || ov
                .legacy_func_growth_limit
                .is_some_and(|v| v > ps.legacy_func_growth_limit)
            || ps.warn_func_lines.is_some_and(|pw| ov.warn_func_lines.is_some_and(|cw| cw > pw)));
    let relaxes_cc = is_rule_locked(locked, "size/func-cyclomatic")
        && (ov.max_cyclomatic.is_some_and(|v| v > ps.max_cyclomatic)
            || ps.warn_cyclomatic.is_some_and(|pw| ov.warn_cyclomatic.is_some_and(|cw| cw > pw)));
    relaxes_file || relaxes_func || relaxes_cc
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

pub(super) fn check_sql_lock(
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
        return Err(AppError::Config(
            "cannot downgrade `sql.severity` when SQL rules are locked".into(),
        ));
    }
    if p.dialect != m.dialect {
        return Err(AppError::Config(
            "cannot change `sql.dialect` when SQL rules are locked".into(),
        ));
    }
    if p.implicit_transaction != m.implicit_transaction {
        return Err(AppError::Config(
            "cannot change `sql.implicit_transaction` when SQL rules are locked".into(),
        ));
    }
    check_sql_version_and_alter_locks(p, m, locked)?;
    check_retained_items(&p.paths, &m.paths, "`sql.paths` glob")?;
    check_no_extra_items(&p.exclude, &m.exclude, "`sql.exclude` glob")?;
    check_retained_items(
        &p.forbid_foreign_keys_on,
        &m.forbid_foreign_keys_on,
        "`sql.forbid_foreign_keys_on` entry",
    )?;
    if p.multi_tenant.is_some() && m.multi_tenant != p.multi_tenant {
        return Err(AppError::Config(
            "cannot modify `sql.multi_tenant` when SQL rules are locked".into(),
        ));
    }
    if m.schema_snapshot != p.schema_snapshot {
        return Err(AppError::Config(
            "cannot set or modify `sql.schema_snapshot` when SQL rules are locked".into(),
        ));
    }
    for idx in &p.required_indexes {
        if !m.required_indexes.contains(idx) {
            return Err(AppError::Config(
                "cannot remove `sql.required_indexes` entry when SQL rules are locked".into(),
            ));
        }
    }
    check_sql_boolean_guards(p, m, locked)
}

fn check_sql_boolean_guards(
    p: &SqlConfig,
    m: &SqlConfig,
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
        (&["sql/cascade-update"], p.forbid_cascade_update, m.forbid_cascade_update),
        (&["sql/redundant-index"], p.forbid_redundant_indexes, m.forbid_redundant_indexes),
        (&["sql/fk-cycle"], p.forbid_fk_cycles, m.forbid_fk_cycles),
        (&["sql/check-constraint"], p.forbid_check_constraints, m.forbid_check_constraints),
        (&["sql/composite-foreign-key"], p.forbid_composite_foreign_keys, m.forbid_composite_foreign_keys),
        (&["sql/modified-migration"], p.forbid_modify_existing_migrations, m.forbid_modify_existing_migrations),
        (&["sql/duplicate-migration-version"], p.forbid_duplicate_migration_versions, m.forbid_duplicate_migration_versions),
        (&["sql/missing-down-migration"], p.require_down_migration, m.require_down_migration),
        (&["sql/concurrent-in-transaction", "sql/ddl-dml-mixed-transaction"], p.check_transaction_safety, m.check_transaction_safety),
        (&["sql/non-concurrent-index"], p.require_concurrent_index, m.require_concurrent_index),
        (&["sql/non-concurrent-drop-index"], p.require_concurrent_drop_index, m.require_concurrent_drop_index),
        (&["sql/concurrent-not-single-statement"], p.require_single_statement_concurrent_index, m.require_single_statement_concurrent_index),
        (&["sql/missing-lock-timeout"], p.require_lock_timeout, m.require_lock_timeout),
        (&["sql/missing-statement-timeout"], p.require_statement_timeout, m.require_statement_timeout),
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

fn check_sql_version_and_alter_locks(
    p: &SqlConfig,
    m: &SqlConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if p.max_altered_tables_per_migration.is_some_and(|pl| {
        m.max_altered_tables_per_migration.is_none_or(|ml| ml > pl)
    }) && is_rule_locked(locked, "sql/multi-table-alter")
    {
        return Err(AppError::Config(
            "cannot relax locked `sql.max_altered_tables_per_migration`".into(),
        ));
    }
    let min_relaxed = match (&p.min_version, &m.min_version) {
        (None, Some(_)) => true,
        (Some(pv), Some(mv)) => {
            use crate::config::schema::sql::parse_sql_version_segments;
            parse_sql_version_segments(mv) > parse_sql_version_segments(pv)
        }
        _ => false,
    };
    if min_relaxed {
        return Err(AppError::Config(
            "cannot raise `sql.min_version` when SQL rules are locked".into(),
        ));
    }
    Ok(())
}

pub(super) fn check_openapi_lock(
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
        return Err(AppError::Config(
            "cannot downgrade `openapi.severity` when OpenAPI rules are locked".into(),
        ));
    }
    check_retained_items(&p.paths, &m.paths, "`openapi.paths` glob")?;
    check_no_extra_items(&p.exclude, &m.exclude, "`openapi.exclude` glob")?;
    if p.route_prefixes != m.route_prefixes {
        return Err(AppError::Config(
            "cannot alter `openapi.route_prefixes` when OpenAPI rules are locked".into(),
        ));
    }
    if !p.allowed_tags.is_empty() && p.allowed_tags != m.allowed_tags {
        return Err(AppError::Config(
            "cannot alter `openapi.allowed_tags` when OpenAPI rules are locked".into(),
        ));
    }
    if !p.require_response_envelope.is_empty()
        && p.require_response_envelope != m.require_response_envelope
    {
        return Err(AppError::Config(
            "cannot alter `openapi.require_response_envelope` when OpenAPI rules are locked".into(),
        ));
    }
    check_retained_items(
        &p.require_enum_parameters,
        &m.require_enum_parameters,
        "`openapi.require_enum_parameters` entry",
    )?;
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
            return Err(AppError::Config(format!(
                "cannot disable locked OpenAPI rule '{rule_id}'"
            )));
        }
    }
    Ok(())
}

pub(super) fn check_structure_lock(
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
        return Err(AppError::Config(
            "cannot narrow `structure.paths` when `structure` is locked".into(),
        ));
    }
    check_retained_items(&p.paths, &m.paths, "`structure.paths` glob")?;
    check_no_extra_items(&p.exclude, &m.exclude, "`structure.exclude` glob")?;
    check_retained_items(
        &p.forbid_dir_names,
        &m.forbid_dir_names,
        "`structure.forbid_dir_names` entry",
    )?;
    check_retained_items(
        &p.forbid_paths,
        &m.forbid_paths,
        "`structure.forbid_paths` entry",
    )?;
    if p.max_files_per_dir.is_some_and(|pl| m.max_files_per_dir.is_none_or(|ml| ml > pl))
        || p.max_subdirs_per_dir.is_some_and(|pl| m.max_subdirs_per_dir.is_none_or(|ml| ml > pl))
        || p.max_depth.is_some_and(|pl| m.max_depth.is_none_or(|ml| ml > pl))
    {
        return Err(AppError::Config("cannot relax locked `structure` limits".into()));
    }
    check_override_precedence(&p.overrides, &m.overrides, "structure.overrides")?;
    for ov in &m.overrides {
        if !p.overrides.contains(ov) {
            let relaxes_files = p
                .max_files_per_dir
                .is_some_and(|pl| ov.max_files.is_some_and(|v| v > pl));
            let relaxes_subdirs = p
                .max_subdirs_per_dir
                .is_some_and(|pl| ov.max_subdirs.is_some_and(|v| v > pl));
            if relaxes_files || relaxes_subdirs {
                return Err(AppError::Config(
                    "cannot add relaxing `structure.overrides` when `structure` is locked".into(),
                ));
            }
        }
    }
    super::sync::check_frozen_paths_lock(&p.frozen_paths, &m.frozen_paths, locked)?;
    check_workspace_deps_lock(&p.workspace_deps, &m.workspace_deps, locked)
}

fn check_workspace_deps_lock(
    p: &crate::config::schema::WorkspaceDepsConfig,
    m: &crate::config::schema::WorkspaceDepsConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    let any_locked = is_rule_locked(locked, "structure/workspace-dep-drift")
        || is_rule_locked(locked, "structure/workspace-dep-catalog")
        || is_rule_locked(locked, "structure/workspace-dep-stale-allowlist");
    if !any_locked || !p.enabled {
        return Ok(());
    }
    if !m.enabled {
        return Err(AppError::Config(
            "cannot disable locked `structure.workspace_deps`".into(),
        ));
    }
    if is_rule_locked(locked, "structure/workspace-dep-drift")
        && p.check_version_drift
        && !m.check_version_drift
    {
        return Err(AppError::Config(
            "cannot disable `structure.workspace_deps.check_version_drift` when locked".into(),
        ));
    }
    if is_rule_locked(locked, "structure/workspace-dep-catalog")
        && p.require_catalog
        && !m.require_catalog
    {
        return Err(AppError::Config(
            "cannot disable `structure.workspace_deps.require_catalog` when locked".into(),
        ));
    }
    if m.severity > p.severity {
        return Err(AppError::Config(
            "cannot downgrade `structure.workspace_deps.severity` when locked".into(),
        ));
    }
    check_no_extra_items(
        &p.exclude_workspaces,
        &m.exclude_workspaces,
        "`structure.workspace_deps.exclude_workspaces` entry",
    )?;
    check_no_extra_items(
        &p.allowlist,
        &m.allowlist,
        "`structure.workspace_deps.allowlist` entry",
    )
}

pub(super) fn check_docs_and_meta_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if section_is_locked(locked, "docs") {
        let p = &ancestor.docs;
        let m = &merged.docs;
        check_retained_items(&p.paths, &m.paths, "`docs.paths` glob")?;
        check_no_extra_items(&p.exclude, &m.exclude, "`docs.exclude` glob")?;
        check_no_extra_items(
            &p.ignore_patterns,
            &m.ignore_patterns,
            "`docs.ignore_patterns` entry",
        )?;
        if p.roots.is_empty() && !m.roots.is_empty() {
            return Err(AppError::Config(
                "cannot restrict `docs.roots` when `docs` is locked".into(),
            ));
        }
        check_retained_items(&p.roots, &m.roots, "`docs.roots` entry")?;
        if p.check_unrendered_bold
            && !m.check_unrendered_bold
            && is_rule_locked(locked, "docs/unrendered-bold")
        {
            return Err(AppError::Config(
                "cannot disable `docs.check_unrendered_bold` when locked".into(),
            ));
        }
        check_docs_coverage_lock(&p.coverage, &m.coverage, locked)?;
    }
    if is_rule_locked(locked, "meta/baseline-stale")
        && ancestor.baseline.fail_on_stale
        && !merged.baseline.fail_on_stale
    {
        return Err(AppError::Config(
            "cannot set `baseline.fail_on_stale: false` when `meta/baseline-stale` is locked".into(),
        ));
    }
    let meta_gates = [
        ("meta/empty-rule-match", "on_empty_rule", ancestor.governance.on_empty_rule, merged.governance.on_empty_rule),
        ("meta/stale-ignore", "on_stale_ignore", ancestor.governance.on_stale_ignore, merged.governance.on_stale_ignore),
        ("meta/stale-override", "on_stale_override", ancestor.governance.on_stale_override, merged.governance.on_stale_override),
    ];
    for (rid, field, p_act, m_act) in meta_gates {
        if is_rule_locked(locked, rid) && m_act < p_act {
            return Err(AppError::Config(format!(
                "cannot weaken `governance.{field}` when `{rid}` is locked"
            )));
        }
    }
    Ok(())
}

fn check_docs_coverage_lock(
    parent: &[crate::config::schema::DocsCoverageRule],
    merged: &[crate::config::schema::DocsCoverageRule],
    locked: &LockedConfig,
) -> Result<(), AppError> {
    for pr in parent {
        let rid = format!("docs/coverage/{}", pr.name);
        let stale_rid = format!("docs/coverage-stale-allowlist/{}", pr.name);
        let dangling_rid = format!("docs/coverage-dangling/{}", pr.name);
        if !is_rule_locked(locked, &rid)
            && !is_rule_locked(locked, &stale_rid)
            && !is_rule_locked(locked, &dangling_rid)
        {
            continue;
        }
        let Some(mr) = merged.iter().find(|r| r.name == pr.name) else {
            return Err(AppError::Config(format!(
                "cannot remove locked docs coverage rule '{rid}'"
            )));
        };
        if mr.extract != pr.extract
            || mr.extract_template != pr.extract_template
            || mr.mask_comments != pr.mask_comments
            || (!pr.diff_new_only && mr.diff_new_only)
            || (pr.forbid_dangling_targets && !mr.forbid_dangling_targets)
            || mr.severity > pr.severity
        {
            return Err(AppError::Config(format!(
                "cannot relax locked docs coverage rule '{rid}'"
            )));
        }
        check_retained_items(&pr.from, &mr.from, "`docs.coverage[].from` glob")?;
        check_no_extra_items(&pr.exclude, &mr.exclude, "`docs.coverage[].exclude` glob")?;
        check_no_extra_items(&pr.allowlist, &mr.allowlist, "`docs.coverage[].allowlist` entry")?;
        for pt in &pr.require_in {
            if !mr.require_in.contains(pt) {
                return Err(AppError::Config(format!(
                    "cannot remove or relax `require_in` target in locked rule '{rid}'"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn check_class_lock(
    ancestor: &EffectiveConfig,
    merged: &EffectiveConfig,
    locked: &LockedConfig,
) -> Result<(), AppError> {
    if !section_is_locked(locked, "class") {
        return Ok(());
    }
    let p = &ancestor.class;
    let m = &merged.class;
    if m.severity > p.severity {
        return Err(AppError::Config(
            "cannot downgrade `class.severity` when class rules are locked".into(),
        ));
    }
    if p.classes_dirs.is_empty() && !m.classes_dirs.is_empty() {
        return Err(AppError::Config(
            "cannot override auto-discovered `class.classes_dirs` when class rules are locked".into(),
        ));
    }
    check_retained_items(&p.classes_dirs, &m.classes_dirs, "`class.classes_dirs` entry")?;
    check_no_extra_items(&p.classes_dirs, &m.classes_dirs, "`class.classes_dirs` entry")?;
    if p.packages.is_empty() && !m.packages.is_empty() {
        return Err(AppError::Config(
            "cannot restrict `class.packages` when class rules are locked".into(),
        ));
    }
    check_retained_items(&p.packages, &m.packages, "`class.packages` pattern")?;
    check_no_extra_items(
        &p.exclude_packages,
        &m.exclude_packages,
        "`class.exclude_packages` pattern",
    )?;
    if !p.exclude_tests && m.exclude_tests {
        return Err(AppError::Config(
            "cannot set `class.exclude_tests: true` when class rules are locked".into(),
        ));
    }
    if p.require_bytecode && !m.require_bytecode {
        return Err(AppError::Config(
            "cannot disable `class.require_bytecode` when class rules are locked".into(),
        ));
    }
    let guards: &[(&str, bool, bool)] = &[
        ("class/forbid-reflection", p.forbid_reflection, m.forbid_reflection),
        ("class/forbid-field-injection", p.forbid_field_injection, m.forbid_field_injection),
        ("class/forbid-package-cycles", p.forbid_package_cycles, m.forbid_package_cycles),
    ];
    check_class_locked_rules(p, m, guards, locked)
}

fn check_class_locked_rules(
    p: &crate::config::schema::ClassConfig,
    m: &crate::config::schema::ClassConfig,
    guards: &[(&str, bool, bool)],
    locked: &LockedConfig,
) -> Result<(), AppError> {
    for &(rule_id, p_on, m_on) in guards {
        if p_on && !m_on && is_rule_locked(locked, rule_id) {
            return Err(AppError::Config(format!(
                "cannot disable locked class rule '{rule_id}'"
            )));
        }
    }
    for pr in &p.rules {
        let rule_id = format!("class/{}", pr.id);
        if is_rule_locked(locked, &rule_id)
            && m.rules.iter().find(|r| r.id == pr.id) != Some(pr)
        {
            return Err(AppError::Config(format!(
                "cannot modify or remove locked `class.rules` entry '{}'",
                pr.id
            )));
        }
    }
    Ok(())
}
