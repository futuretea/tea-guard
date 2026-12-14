use super::governance::{
    normalize_sha256_hex, validate_extends, validate_locked, LockedConfig, RawBaselineConfig,
    RawGovernanceConfig,
};
use super::loader::{
    parse_raw_yaml, resolve_confined_rel_path, resolve_raw_config, RawConfig, RawSizeConfig,
};
use super::lock_check::enforce_locked_against_ancestor;
use super::openapi::RawOpenApiConfig;
use super::sql::RawSqlConfig;
use super::types::{
    CoChangeRule, DocsConfig, EffectiveConfig, GraphConfig, PatternConfig, PluginConfig,
    PrimitiveRule, StructureConfig,
};
use crate::model::{normalize_rel_path, AppError};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const MAX_EXTENDS_DEPTH: usize = 8;
const MAX_EXTENDS_NODES: usize = 64;

struct ChainState {
    active_stack: HashSet<PathBuf>,
    seen_digest_paths: HashSet<PathBuf>,
    chain_bytes: Vec<(String, Vec<u8>)>,
    locked_ancestors: Vec<EffectiveConfig>,
    visited_nodes: usize,
}

impl ChainState {
    fn new() -> Self {
        Self {
            active_stack: HashSet::new(),
            seen_digest_paths: HashSet::new(),
            chain_bytes: Vec::new(),
            locked_ancestors: Vec::new(),
            visited_nodes: 0,
        }
    }
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn compute_chain_digest(chain: &[(String, Vec<u8>)]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"tg-cfg-v1\0");
    for (rel, bytes) in chain {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Load a config file and recursively resolve any repository-confined `extends` chain,
/// verifying optional `sha256` digests on the single read buffer, enforcing EVERY locked
/// ancestor against the final merged `EffectiveConfig`, and computing `config_digest`.
pub(super) fn load_config_chain(
    repo_root: &Path,
    start_path: &Path,
    display_path: String,
) -> Result<EffectiveConfig, AppError> {
    let mut state = ChainState::new();
    let (_, mut effective) = resolve_node(repo_root, start_path, &display_path, None, 0, &mut state)?;
    // Enforce every locked ancestor against the final merged config regardless of parent order.
    for ancestor in &state.locked_ancestors {
        enforce_locked_against_ancestor(ancestor, &effective)?;
    }
    effective.config_path = Some(display_path);
    effective.config_digest = Some(compute_chain_digest(&state.chain_bytes));
    Ok(effective)
}

fn resolve_node(
    repo_root: &Path,
    file_path: &Path,
    display_path: &str,
    expected_sha256: Option<&str>,
    depth: usize,
    state: &mut ChainState,
) -> Result<(RawConfig, EffectiveConfig), AppError> {
    if depth > MAX_EXTENDS_DEPTH {
        return Err(AppError::Config(format!(
            "`extends` nesting depth exceeded maximum ({MAX_EXTENDS_DEPTH}) at '{display_path}'"
        )));
    }
    state.visited_nodes += 1;
    if state.visited_nodes > MAX_EXTENDS_NODES {
        return Err(AppError::Config(format!(
            "`extends` resolution exceeded maximum node count ({MAX_EXTENDS_NODES})"
        )));
    }
    let canon = std::fs::canonicalize(file_path).map_err(|err| {
        AppError::Config(format!(
            "failed to canonicalize config '{display_path}': {err}"
        ))
    })?;
    if !state.active_stack.insert(canon.clone()) {
        return Err(AppError::Config(format!(
            "circular `extends` detected involving '{display_path}'"
        )));
    }

    let result = resolve_node_inner(repo_root, &canon, display_path, expected_sha256, depth, state);
    state.active_stack.remove(&canon);
    result
}

fn resolve_node_inner(
    repo_root: &Path,
    canon_path: &Path,
    display_path: &str,
    expected_sha256: Option<&str>,
    depth: usize,
    state: &mut ChainState,
) -> Result<(RawConfig, EffectiveConfig), AppError> {
    // Single read: verify sha256, parse YAML, and compute config_digest from the exact same buffer.
    let bytes = std::fs::read(canon_path).map_err(|err| {
        AppError::Config(format!("failed to read config '{display_path}': {err}"))
    })?;
    if let Some(expected) = expected_sha256 {
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(AppError::Config(format!(
                "sha256 mismatch for `extends` '{display_path}': expected {expected}, got {actual}"
            )));
        }
    }
    let content = std::str::from_utf8(&bytes).map_err(|err| {
        AppError::Config(format!("config '{display_path}' is not valid UTF-8: {err}"))
    })?;
    let raw = parse_raw_yaml(content, Some(display_path))?;
    validate_extends(&raw.extends)?;
    validate_locked(&raw.locked)?;

    let mut seen_entries = HashSet::new();
    let mut parent_raw_acc: Option<RawConfig> = None;
    for entry in &raw.extends {
        let rel = normalize_rel_path(entry.path());
        if !seen_entries.insert(rel.clone()) {
            return Err(AppError::Config(format!(
                "duplicate `extends` entry '{rel}' in '{display_path}'"
            )));
        }
        let expected = match entry.sha256() {
            Some(s) => Some(normalize_sha256_hex(s, &format!("`extends` '{rel}'"))?),
            None => None,
        };
        let parent_path = resolve_confined_rel_path(repo_root, &rel, "`extends` config")?
            .ok_or_else(|| {
                AppError::Config(format!(
                    "`extends` target '{rel}' referenced by '{display_path}' does not exist"
                ))
            })?;
        let (p_raw, p_eff) =
            resolve_node(repo_root, &parent_path, &rel, expected.as_deref(), depth + 1, state)?;
        if !p_eff.locked.is_empty() {
            state.locked_ancestors.push(p_eff);
        }
        parent_raw_acc = Some(match parent_raw_acc {
            None => p_raw,
            Some(prev) => merge_raw_configs(prev, p_raw),
        });
    }

    if state.seen_digest_paths.insert(canon_path.to_path_buf()) {
        state.chain_bytes.push((normalize_rel_path(display_path), bytes));
    }

    let merged_raw = match parent_raw_acc {
        None => raw,
        Some(parent_raw) => merge_raw_configs(parent_raw, raw),
    };
    let merged_eff = resolve_raw_config(merged_raw.clone(), Some(display_path.to_string()))?;
    Ok((merged_raw, merged_eff))
}

fn merge_raw_configs(parent: RawConfig, child: RawConfig) -> RawConfig {
    let mut merged = RawConfig {
        version: child.version.or(parent.version),
        extends: Vec::new(),
        extends_defaults: child.extends_defaults.or(parent.extends_defaults),
        disable: union_strings(parent.disable, child.disable),
        exclude: union_strings(parent.exclude, child.exclude),
        languages: child.languages.or(parent.languages),
        plugins: merge_by_key(parent.plugins, child.plugins, |p: &PluginConfig| p.id.clone()),
        primitives: merge_by_key(parent.primitives, child.primitives, |p: &PrimitiveRule| p.name.clone()),
        graph: merge_graph(parent.graph, child.graph),
        size: merge_raw_size(parent.size, child.size),
        pattern: merge_pattern(parent.pattern, child.pattern),
        structure: merge_structure(parent.structure, child.structure),
        docs: merge_docs(parent.docs, child.docs),
        co_change: merge_by_key(parent.co_change, child.co_change, |r: &CoChangeRule| r.id.clone()),
        openapi: merge_openapi(parent.openapi, child.openapi),
        sql: merge_raw_sql(parent.sql, child.sql),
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

fn merge_graph(mut parent: GraphConfig, child: GraphConfig) -> GraphConfig {
    parent.no_relative_parent = dedup_extend(parent.no_relative_parent, child.no_relative_parent);
    parent.layer_stacks = merge_by_key(parent.layer_stacks, child.layer_stacks, |s| s.name.clone());
    parent.isolate = merge_by_key(parent.isolate, child.isolate, |i| i.name.clone());
    parent.no_cycles = merge_by_key(parent.no_cycles, child.no_cycles, |c| c.name.clone());
    parent.forbid_imports = merge_by_key(parent.forbid_imports, child.forbid_imports, |f| f.name.clone());
    parent
}

fn merge_pattern(parent: PatternConfig, child: PatternConfig) -> PatternConfig {
    PatternConfig {
        presets: union_strings(parent.presets, child.presets),
        rules: merge_by_key(parent.rules, child.rules, |r| r.id.clone()),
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
        (Some(p), Some(c)) => {
            let exclude = match (p.exclude, c.exclude) {
                (None, None) => None,
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (Some(a), Some(b)) => Some(union_strings(a, b)),
            };
            let overrides = match (p.overrides, c.overrides) {
                (None, None) => None,
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (Some(a), Some(b)) => Some(dedup_extend(a, b)),
            };
            Some(RawSizeConfig {
                enabled: c.enabled.or(p.enabled),
                max_file_lines: c.max_file_lines.or(p.max_file_lines),
                max_func_lines: c.max_func_lines.or(p.max_func_lines),
                max_cyclomatic: c.max_cyclomatic.or(p.max_cyclomatic),
                legacy_growth_limit: c.legacy_growth_limit.or(p.legacy_growth_limit),
                legacy_func_growth_limit: c.legacy_func_growth_limit.or(p.legacy_func_growth_limit),
                exclude_tests: c.exclude_tests.or(p.exclude_tests),
                exclude,
                overrides,
            })
        }
    }
}

fn merge_structure(
    parent: Option<StructureConfig>,
    child: Option<StructureConfig>,
) -> Option<StructureConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(StructureConfig {
            paths: if c.paths.is_empty() { p.paths } else { union_strings(p.paths, c.paths) },
            exclude: union_strings(p.exclude, c.exclude),
            forbid_dir_names: union_strings(p.forbid_dir_names, c.forbid_dir_names),
            forbid_paths: union_strings(p.forbid_paths, c.forbid_paths),
            max_files_per_dir: c.max_files_per_dir.or(p.max_files_per_dir),
            max_subdirs_per_dir: c.max_subdirs_per_dir.or(p.max_subdirs_per_dir),
            max_depth: c.max_depth.or(p.max_depth),
            overrides: dedup_extend(p.overrides, c.overrides),
        }),
    }
}

fn merge_docs(parent: Option<DocsConfig>, child: Option<DocsConfig>) -> Option<DocsConfig> {
    match (parent, child) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (Some(p), Some(c)) => Some(DocsConfig {
            paths: union_strings(p.paths, c.paths),
            exclude: union_strings(p.exclude, c.exclude),
            roots: union_strings(p.roots, c.roots),
            ignore_patterns: union_strings(p.ignore_patterns, c.ignore_patterns),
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
            require_enum_parameters: union_strings(p.require_enum_parameters, c.require_enum_parameters),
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
            forbid_redundant_indexes: c.forbid_redundant_indexes.or(p.forbid_redundant_indexes),
            forbid_fk_cycles: c.forbid_fk_cycles.or(p.forbid_fk_cycles),
            forbid_check_constraints: c.forbid_check_constraints.or(p.forbid_check_constraints),
            forbid_composite_foreign_keys: c.forbid_composite_foreign_keys.or(p.forbid_composite_foreign_keys),
            forbid_foreign_keys_on: union_strings(p.forbid_foreign_keys_on, c.forbid_foreign_keys_on),
            multi_tenant: c.multi_tenant.or(p.multi_tenant),
            forbid_modify_existing_migrations: c.forbid_modify_existing_migrations.or(p.forbid_modify_existing_migrations),
            forbid_duplicate_migration_versions: c.forbid_duplicate_migration_versions.or(p.forbid_duplicate_migration_versions),
            check_transaction_safety: c.check_transaction_safety.or(p.check_transaction_safety),
            require_concurrent_index: c.require_concurrent_index.or(p.require_concurrent_index),
            require_lock_timeout: c.require_lock_timeout.or(p.require_lock_timeout),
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
