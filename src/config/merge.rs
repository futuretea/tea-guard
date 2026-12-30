use super::schema::class::RawClassConfig;
use super::schema::clones::RawClonesConfig;
use super::schema::governance::{RawBaselineConfig, RawGovernanceConfig};
use super::schema::hardening::RawPackageHardeningConfig;
use super::schema::openapi::RawOpenApiConfig;
use super::schema::sql::RawSqlConfig;
use super::schema::sync::RawSyncConfig;
use super::schema::{
    AssetBudgetRule, CLangConfig, ClassArchRule, CoChangeRule, DocsCoverageRule, ExtendsEntry,
    FrozenPathRule, GoLangConfig, GraphConfig, KeyParityRule, LanguagesConfig, LockedConfig,
    MirrorRule, PatternConfig, PluginConfig, PrimitiveRule, PythonLangConfig, RadarConfig,
    RawDocsConfig, RawStructureConfig, RawWorkspaceDepsConfig, SizeOverride, SourceRootsLangConfig,
    SwiftLangConfig, TypeScriptLangConfig,
};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSizeConfig {
    pub(super) enabled: Option<bool>,
    pub(super) warn_file_lines: Option<usize>,
    pub(super) max_file_lines: Option<usize>,
    pub(super) warn_func_lines: Option<usize>,
    pub(super) max_func_lines: Option<usize>,
    pub(super) warn_cyclomatic: Option<usize>,
    pub(super) max_cyclomatic: Option<usize>,
    pub(super) legacy_growth_limit: Option<usize>,
    pub(super) legacy_func_growth_limit: Option<usize>,
    pub(super) exclude_tests: Option<bool>,
    pub(super) exclude: Option<Vec<String>>,
    pub(super) overrides: Option<Vec<SizeOverride>>,
    pub(super) asset_budgets: Option<Vec<AssetBudgetRule>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawConfig {
    pub(super) version: Option<u32>,
    #[serde(default)]
    pub(super) extends: Vec<ExtendsEntry>,
    #[serde(default)]
    pub(super) extends_defaults: Option<bool>,
    #[serde(default)]
    pub(super) disable: Vec<String>,
    #[serde(default)]
    pub(super) exclude: Vec<String>,
    #[serde(default)]
    pub(super) languages: Option<LanguagesConfig>,
    #[serde(default)]
    pub(super) plugins: Vec<PluginConfig>,
    #[serde(default)]
    pub(super) primitives: Vec<PrimitiveRule>,
    #[serde(default)]
    pub(super) graph: GraphConfig,
    #[serde(default)]
    pub(super) size: Option<RawSizeConfig>,
    #[serde(default)]
    pub(super) clones: Option<RawClonesConfig>,
    #[serde(default)]
    pub(super) pattern: PatternConfig,
    #[serde(default)]
    pub(super) structure: Option<RawStructureConfig>,
    #[serde(default)]
    pub(super) docs: Option<RawDocsConfig>,
    #[serde(default)]
    pub(super) co_change: Vec<CoChangeRule>,
    #[serde(default)]
    pub(super) sync: Option<RawSyncConfig>,
    #[serde(default)]
    pub(super) openapi: Option<RawOpenApiConfig>,
    #[serde(default)]
    pub(super) sql: Option<RawSqlConfig>,
    #[serde(default)]
    pub(super) class: Option<RawClassConfig>,
    #[serde(default)]
    pub(super) radar: Option<RadarConfig>,
    #[serde(default)]
    pub(super) baseline: Option<RawBaselineConfig>,
    #[serde(default)]
    pub(super) governance: Option<RawGovernanceConfig>,
    #[serde(default)]
    pub(super) locked: LockedConfig,
}

pub(super) fn merge_raw_configs(parent: RawConfig, child: RawConfig) -> RawConfig {
    let mut merged = RawConfig {
        version: child.version.or(parent.version),
        extends: Vec::new(),
        extends_defaults: child.extends_defaults.or(parent.extends_defaults),
        disable: union_strings(parent.disable, child.disable),
        exclude: union_strings(parent.exclude, child.exclude),
        languages: merge_languages(parent.languages, child.languages),
        plugins: merge_by_key(parent.plugins, child.plugins, |p: &PluginConfig| p.id.clone()),
        primitives: merge_by_key(parent.primitives, child.primitives, |p: &PrimitiveRule| p.name.clone()),
        graph: merge_graph(parent.graph, child.graph),
        size: merge_raw_size(parent.size, child.size),
        clones: merge_clones(parent.clones, child.clones),
        pattern: merge_pattern(parent.pattern, child.pattern),
        structure: merge_structure(parent.structure, child.structure),
        docs: merge_docs(parent.docs, child.docs),
        co_change: merge_by_key(parent.co_change, child.co_change, |r: &CoChangeRule| r.id.clone()),
        sync: merge_sync(parent.sync, child.sync),
        openapi: merge_openapi(parent.openapi, child.openapi),
        sql: merge_raw_sql(parent.sql, child.sql),
        class: merge_raw_class(parent.class, child.class),
        radar: child.radar.or(parent.radar),
        baseline: merge_baseline(parent.baseline, child.baseline),
        governance: merge_governance(parent.governance, child.governance),
        locked: merge_locked(parent.locked, child.locked),
    };
    merged.locked.rules.sort();
    merged.locked.rules.dedup();
    merged
}

fn union_strings(mut a: Vec<String>, b: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = a.iter().cloned().collect();
    for s in b {
        if seen.insert(s.clone()) {
            a.push(s);
        }
    }
    a
}

fn dedup_extend<T: PartialEq>(mut a: Vec<T>, b: Vec<T>) -> Vec<T> {
    for item in b {
        if !a.contains(&item) {
            a.push(item);
        }
    }
    a
}

fn merge_by_key<T, F>(parent: Vec<T>, child: Vec<T>, key_fn: F) -> Vec<T>
where
    F: Fn(&T) -> String,
{
    let mut out = parent;
    for item in child {
        let k = key_fn(&item);
        if let Some(pos) = out.iter().position(|existing| key_fn(existing) == k) {
            out[pos] = item;
        } else {
            out.push(item);
        }
    }
    out
}

fn merge_source_roots(
    parent: SourceRootsLangConfig,
    child: SourceRootsLangConfig,
) -> SourceRootsLangConfig {
    SourceRootsLangConfig {
        source_roots: union_strings(parent.source_roots, child.source_roots),
    }
}

fn merge_languages(
    parent: Option<LanguagesConfig>,
    child: Option<LanguagesConfig>,
) -> Option<LanguagesConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(LanguagesConfig {
            typescript: TypeScriptLangConfig {
                tsconfig: c.typescript.tsconfig.or(p.typescript.tsconfig),
            },
            go: GoLangConfig {
                go_mod: c.go.go_mod.or(p.go.go_mod),
            },
            python: PythonLangConfig {
                source_roots: union_strings(p.python.source_roots, c.python.source_roots),
            },
            java: merge_source_roots(p.java, c.java),
            kotlin: merge_source_roots(p.kotlin, c.kotlin),
            scala: merge_source_roots(p.scala, c.scala),
            swift: SwiftLangConfig {
                module_roots: union_strings(p.swift.module_roots, c.swift.module_roots),
            },
            php: merge_source_roots(p.php, c.php),
            ruby: merge_source_roots(p.ruby, c.ruby),
            c: CLangConfig {
                include_dirs: union_strings(p.c.include_dirs, c.c.include_dirs),
            },
            cpp: CLangConfig {
                include_dirs: union_strings(p.cpp.include_dirs, c.cpp.include_dirs),
            },
            lua: merge_source_roots(p.lua, c.lua),
        }),
    }
}

fn merge_graph(mut parent: GraphConfig, child: GraphConfig) -> GraphConfig {
    parent.no_relative_parent = dedup_extend(parent.no_relative_parent, child.no_relative_parent);
    parent.layer_stacks = merge_by_key(parent.layer_stacks, child.layer_stacks, |s| s.name.clone());
    parent.isolate = merge_by_key(parent.isolate, child.isolate, |i| i.name.clone());
    parent.no_cycles = merge_by_key(parent.no_cycles, child.no_cycles, |c| c.name.clone());
    parent.forbid_imports = merge_by_key(parent.forbid_imports, child.forbid_imports, |f| f.name.clone());
    parent.no_unreachable = merge_by_key(parent.no_unreachable, child.no_unreachable, |u| u.name.clone());
    parent
}

fn merge_pattern(parent: PatternConfig, child: PatternConfig) -> PatternConfig {
    PatternConfig {
        presets: union_strings(parent.presets, child.presets),
        rules: merge_by_key(parent.rules, child.rules, |r| r.id.clone()),
    }
}

fn merge_opt_vec<T, F>(parent: Option<Vec<T>>, child: Option<Vec<T>>, combine: F) -> Option<Vec<T>>
where
    F: FnOnce(Vec<T>, Vec<T>) -> Vec<T>,
{
    match (parent, child) {
        (None, None) => None,
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (Some(a), Some(b)) => Some(combine(a, b)),
    }
}

fn merge_raw_size(
    parent: Option<RawSizeConfig>,
    child: Option<RawSizeConfig>,
) -> Option<RawSizeConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawSizeConfig {
            enabled: c.enabled.or(p.enabled),
            warn_file_lines: c.warn_file_lines.or(p.warn_file_lines),
            max_file_lines: c.max_file_lines.or(p.max_file_lines),
            warn_func_lines: c.warn_func_lines.or(p.warn_func_lines),
            max_func_lines: c.max_func_lines.or(p.max_func_lines),
            warn_cyclomatic: c.warn_cyclomatic.or(p.warn_cyclomatic),
            max_cyclomatic: c.max_cyclomatic.or(p.max_cyclomatic),
            legacy_growth_limit: c.legacy_growth_limit.or(p.legacy_growth_limit),
            legacy_func_growth_limit: c.legacy_func_growth_limit.or(p.legacy_func_growth_limit),
            exclude_tests: c.exclude_tests.or(p.exclude_tests),
            exclude: merge_opt_vec(p.exclude, c.exclude, union_strings),
            overrides: merge_opt_vec(p.overrides, c.overrides, dedup_extend),
            asset_budgets: merge_opt_vec(p.asset_budgets, c.asset_budgets, |a, b| {
                merge_by_key(a, b, |r| r.name.clone())
            }),
        }),
    }
}

fn merge_clones(
    parent: Option<RawClonesConfig>,
    child: Option<RawClonesConfig>,
) -> Option<RawClonesConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawClonesConfig {
            enabled: c.enabled.or(p.enabled),
            paths: merge_opt_vec(p.paths, c.paths, union_strings),
            exclude: union_strings(p.exclude, c.exclude),
            exclude_tests: c.exclude_tests.or(p.exclude_tests),
            min_nodes: c.min_nodes.or(p.min_nodes),
            min_lines: c.min_lines.or(p.min_lines),
            min_occurrences: c.min_occurrences.or(p.min_occurrences),
            diff_new_only: c.diff_new_only.or(p.diff_new_only),
            severity: c.severity.or(p.severity),
            why: c.why.or(p.why),
            hint: c.hint.or(p.hint),
        }),
    }
}

fn merge_workspace_deps(
    parent: Option<RawWorkspaceDepsConfig>,
    child: Option<RawWorkspaceDepsConfig>,
) -> Option<RawWorkspaceDepsConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawWorkspaceDepsConfig {
            enabled: c.enabled.or(p.enabled),
            check_version_drift: c.check_version_drift.or(p.check_version_drift),
            require_catalog: c.require_catalog.or(p.require_catalog),
            exclude_workspaces: union_strings(p.exclude_workspaces, c.exclude_workspaces),
            allowlist: union_strings(p.allowlist, c.allowlist),
            severity: c.severity.or(p.severity),
        }),
    }
}

fn merge_package_hardening(
    parent: Option<RawPackageHardeningConfig>,
    child: Option<RawPackageHardeningConfig>,
) -> Option<RawPackageHardeningConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawPackageHardeningConfig {
            enabled: c.enabled.or(p.enabled),
            pnpm_min_release_age_minutes: c
                .pnpm_min_release_age_minutes
                .or(p.pnpm_min_release_age_minutes),
            require_pnpm_block_exotic_subdeps: c
                .require_pnpm_block_exotic_subdeps
                .or(p.require_pnpm_block_exotic_subdeps),
            require_pnpm_trust_policy: c
                .require_pnpm_trust_policy
                .or(p.require_pnpm_trust_policy),
            forbid_exotic_deps: c.forbid_exotic_deps.or(p.forbid_exotic_deps),
            allowlist: union_strings(p.allowlist, c.allowlist),
            severity: c.severity.or(p.severity),
        }),
    }
}

fn merge_structure(
    parent: Option<RawStructureConfig>,
    child: Option<RawStructureConfig>,
) -> Option<RawStructureConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawStructureConfig {
            paths: if c.paths.is_empty() { p.paths } else { union_strings(p.paths, c.paths) },
            exclude: union_strings(p.exclude, c.exclude),
            forbid_dir_names: union_strings(p.forbid_dir_names, c.forbid_dir_names),
            forbid_paths: union_strings(p.forbid_paths, c.forbid_paths),
            frozen_paths: merge_by_key(p.frozen_paths, c.frozen_paths, |r: &FrozenPathRule| {
                r.name.clone()
            }),
            max_files_per_dir: c.max_files_per_dir.or(p.max_files_per_dir),
            max_subdirs_per_dir: c.max_subdirs_per_dir.or(p.max_subdirs_per_dir),
            max_depth: c.max_depth.or(p.max_depth),
            overrides: dedup_extend(p.overrides, c.overrides),
            workspace_deps: merge_workspace_deps(p.workspace_deps, c.workspace_deps),
            package_hardening: merge_package_hardening(p.package_hardening, c.package_hardening),
        }),
    }
}

fn merge_sync(
    parent: Option<RawSyncConfig>,
    child: Option<RawSyncConfig>,
) -> Option<RawSyncConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawSyncConfig {
            mirrors: merge_by_key(p.mirrors, c.mirrors, |r: &MirrorRule| r.name.clone()),
            key_parity: merge_by_key(p.key_parity, c.key_parity, |r: &KeyParityRule| {
                r.name.clone()
            }),
        }),
    }
}

fn merge_docs(
    parent: Option<RawDocsConfig>,
    child: Option<RawDocsConfig>,
) -> Option<RawDocsConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawDocsConfig {
            paths: union_strings(p.paths, c.paths),
            exclude: union_strings(p.exclude, c.exclude),
            roots: union_strings(p.roots, c.roots),
            ignore_patterns: union_strings(p.ignore_patterns, c.ignore_patterns),
            check_unrendered_bold: c.check_unrendered_bold.or(p.check_unrendered_bold),
            coverage: merge_by_key(p.coverage, c.coverage, |r: &DocsCoverageRule| r.name.clone()),
        }),
    }
}

fn merge_openapi(
    parent: Option<RawOpenApiConfig>,
    child: Option<RawOpenApiConfig>,
) -> Option<RawOpenApiConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawOpenApiConfig {
            paths: union_strings(p.paths, c.paths),
            exclude: union_strings(p.exclude, c.exclude),
            groups: merge_by_key(p.groups, c.groups, |g| g.name.clone()),
            route_prefixes: union_strings(p.route_prefixes, c.route_prefixes),
            require_operation_id: c.require_operation_id.or(p.require_operation_id),
            allowed_tags: if c.allowed_tags.is_empty() { p.allowed_tags } else { c.allowed_tags },
            require_security: c.require_security.or(p.require_security),
            forbid_route_overlap: c.forbid_route_overlap.or(p.forbid_route_overlap),
            require_explicit_response_fields: c
                .require_explicit_response_fields
                .or(p.require_explicit_response_fields),
            require_enum_parameters: union_strings(
                p.require_enum_parameters,
                c.require_enum_parameters,
            ),
            require_response_envelope: if c.require_response_envelope.is_empty() {
                p.require_response_envelope
            } else {
                c.require_response_envelope
            },
            forbid_remote_refs: c.forbid_remote_refs.or(p.forbid_remote_refs),
            severity: c.severity.or(p.severity),
        }),
    }
}

fn merge_raw_sql(
    parent: Option<RawSqlConfig>,
    child: Option<RawSqlConfig>,
) -> Option<RawSqlConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawSqlConfig {
            preset: c.preset.or(p.preset),
            dialect: c.dialect.or(p.dialect),
            paths: union_strings(p.paths, c.paths),
            exclude: union_strings(p.exclude, c.exclude),
            min_version: c.min_version.or(p.min_version),
            implicit_transaction: c.implicit_transaction.or(p.implicit_transaction),
            forbid_destructive_ddl: c.forbid_destructive_ddl.or(p.forbid_destructive_ddl),
            forbid_unqualified_dml: c.forbid_unqualified_dml.or(p.forbid_unqualified_dml),
            require_if_not_exists: c.require_if_not_exists.or(p.require_if_not_exists),
            require_primary_key: c.require_primary_key.or(p.require_primary_key),
            require_explicit_nullability: c.require_explicit_nullability.or(p.require_explicit_nullability),
            require_table_comment: c.require_table_comment.or(p.require_table_comment),
            require_column_comment: c.require_column_comment.or(p.require_column_comment),
            required_indexes: dedup_extend(p.required_indexes, c.required_indexes),
            check_foreign_key_integrity: c.check_foreign_key_integrity.or(p.check_foreign_key_integrity),
            require_foreign_key_index: c.require_foreign_key_index.or(p.require_foreign_key_index),
            forbid_cascade_delete: c.forbid_cascade_delete.or(p.forbid_cascade_delete),
            forbid_cascade_update: c.forbid_cascade_update.or(p.forbid_cascade_update),
            forbid_redundant_indexes: c.forbid_redundant_indexes.or(p.forbid_redundant_indexes),
            forbid_fk_cycles: c.forbid_fk_cycles.or(p.forbid_fk_cycles),
            forbid_check_constraints: c.forbid_check_constraints.or(p.forbid_check_constraints),
            forbid_composite_foreign_keys: c.forbid_composite_foreign_keys.or(p.forbid_composite_foreign_keys),
            forbid_foreign_keys_on: union_strings(p.forbid_foreign_keys_on, c.forbid_foreign_keys_on),
            multi_tenant: c.multi_tenant.or(p.multi_tenant),
            forbid_modify_existing_migrations: c.forbid_modify_existing_migrations.or(p.forbid_modify_existing_migrations),
            forbid_duplicate_migration_versions: c.forbid_duplicate_migration_versions.or(p.forbid_duplicate_migration_versions),
            require_down_migration: c.require_down_migration.or(p.require_down_migration),
            check_transaction_safety: c.check_transaction_safety.or(p.check_transaction_safety),
            require_concurrent_index: c.require_concurrent_index.or(p.require_concurrent_index),
            require_concurrent_drop_index: c.require_concurrent_drop_index.or(p.require_concurrent_drop_index),
            require_single_statement_concurrent_index: c.require_single_statement_concurrent_index.or(p.require_single_statement_concurrent_index),
            require_lock_timeout: c.require_lock_timeout.or(p.require_lock_timeout),
            require_statement_timeout: c.require_statement_timeout.or(p.require_statement_timeout),
            max_altered_tables_per_migration: c.max_altered_tables_per_migration.or(p.max_altered_tables_per_migration),
            require_not_valid_constraints: c.require_not_valid_constraints.or(p.require_not_valid_constraints),
            forbid_table_rewrite_ddl: c.forbid_table_rewrite_ddl.or(p.forbid_table_rewrite_ddl),
            require_utf8mb4: c.require_utf8mb4.or(p.require_utf8mb4),
            require_strict_tables: c.require_strict_tables.or(p.require_strict_tables),
            forbid_float_types: c.forbid_float_types.or(p.forbid_float_types),
            require_timestamptz: c.require_timestamptz.or(p.require_timestamptz),
            schema_snapshot: c.schema_snapshot.or(p.schema_snapshot),
            severity: c.severity.or(p.severity),
        }),
    }
}

fn merge_raw_class(
    parent: Option<RawClassConfig>,
    child: Option<RawClassConfig>,
) -> Option<RawClassConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawClassConfig {
            classes_dirs: union_strings(p.classes_dirs, c.classes_dirs),
            require_bytecode: c.require_bytecode.or(p.require_bytecode),
            packages: union_strings(p.packages, c.packages),
            exclude_packages: union_strings(p.exclude_packages, c.exclude_packages),
            exclude_tests: c.exclude_tests.or(p.exclude_tests),
            severity: c.severity.or(p.severity),
            forbid_reflection: c.forbid_reflection.or(p.forbid_reflection),
            forbid_field_injection: c.forbid_field_injection.or(p.forbid_field_injection),
            forbid_package_cycles: c.forbid_package_cycles.or(p.forbid_package_cycles),
            rules: merge_by_key(p.rules, c.rules, |r: &ClassArchRule| r.id.clone()),
        }),
    }
}

fn merge_baseline(
    parent: Option<RawBaselineConfig>,
    child: Option<RawBaselineConfig>,
) -> Option<RawBaselineConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawBaselineConfig {
            path: c.path.or(p.path),
            fail_on_stale: c.fail_on_stale.or(p.fail_on_stale),
            require_reason: match (p.require_reason, c.require_reason) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                _ => c.require_reason.or(p.require_reason),
            },
            require_owner: match (p.require_owner, c.require_owner) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                _ => c.require_owner.or(p.require_owner),
            },
        }),
    }
}

fn merge_governance(
    parent: Option<RawGovernanceConfig>,
    child: Option<RawGovernanceConfig>,
) -> Option<RawGovernanceConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(RawGovernanceConfig {
            on_empty_rule: c.on_empty_rule.or(p.on_empty_rule),
            on_stale_ignore: c.on_stale_ignore.or(p.on_stale_ignore),
            on_stale_override: c.on_stale_override.or(p.on_stale_override),
            fixtures_dir: c.fixtures_dir.or(p.fixtures_dir),
        }),
    }
}

fn merge_locked(parent: LockedConfig, child: LockedConfig) -> LockedConfig {
    LockedConfig {
        rules: union_strings(parent.rules, child.rules),
        forbid_inline_ignore: parent.forbid_inline_ignore || child.forbid_inline_ignore,
        forbid_baseline: parent.forbid_baseline || child.forbid_baseline,
        forbid_global_exclude: parent.forbid_global_exclude || child.forbid_global_exclude,
    }
}
