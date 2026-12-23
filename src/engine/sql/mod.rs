mod alter;
mod ast_util;
mod catalog;
mod dialect_types;
mod integrity;
mod migration;
mod pg_online;
mod rules;
mod snapshot;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod v2_test;

use crate::config::{parse_sql_version_segments, SqlConfig};
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, DiffBaseline, EngineKind,
    FileSnapshot, RuleMatchCount,
};
use ast_util::parse_sql_with_meta;
use catalog::SchemaCatalog;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use integrity::check_integrity_rules;
use migration::{
    check_migration_file_rules, check_migration_statement, extract_migration_version,
    file_meets_min_version, is_migration_target, FileMigrationState,
};
use pg_online::check_single_statement_concurrent_index;
use rules::{check_catalog_rules, check_statement_rules};
use snapshot::check_schema_snapshot;
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub fn run_sql(
    cfg: &SqlConfig,
    files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
    config_file: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.is_active() {
        return Ok(Vec::new());
    }
    let paths = compile_glob_set(&cfg.paths, "sql.paths")?;
    let exclude = compile_glob_set(&cfg.exclude, "sql.exclude")?;
    let snapshot_rel = cfg
        .schema_snapshot
        .as_deref()
        .map(|p| normalize_rel_path(p.trim()));

    let mut matched: Vec<(String, &FileSnapshot)> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .filter(|(rel, _)| {
            paths.is_match(rel)
                && !exclude.is_match(rel)
                && snapshot_rel.as_deref() != Some(rel.as_str())
        })
        .collect();
    matched.sort_by(|a, b| a.0.cmp(&b.0));

    let mut diags = Vec::new();
    let matched_paths: Vec<String> = matched.iter().map(|(p, _)| p.clone()).collect();
    let locally_flagged = check_migration_file_rules(
        &matched_paths,
        &paths,
        &exclude,
        snapshot_rel.as_deref(),
        baseline,
        cfg,
        &mut diags,
    );
    if cfg.forbid_duplicate_migration_versions {
        if let Some(base) = baseline {
            check_cross_branch_version_collisions(
                &paths,
                &exclude,
                snapshot_rel.as_deref(),
                base,
                cfg,
                &locally_flagged,
                &mut diags,
            );
        }
    }
    if cfg.require_down_migration {
        check_down_migrations(&matched_paths, files, baseline, cfg, &mut diags);
    }

    let mut catalog = SchemaCatalog::default();
    for (rel, file) in matched {
        replay_sql_file(&rel, file, baseline, cfg, &mut catalog, &mut diags);
    }

    let pre_catalog_len = diags.len();
    check_catalog_rules(&catalog, cfg, config_file, &mut diags);
    check_integrity_rules(&catalog, cfg, &mut diags);
    filter_below_min_version(&mut diags, pre_catalog_len, config_file, cfg);
    check_schema_snapshot(cfg, files, &catalog, config_file, &mut diags);
    sort_diagnostics(&mut diags);
    Ok(diags)
}

fn replay_sql_file(
    rel: &str,
    file: &FileSnapshot,
    baseline: Option<&DiffBaseline>,
    cfg: &SqlConfig,
    catalog: &mut SchemaCatalog,
    diags: &mut Vec<Diagnostic>,
) {
    let meets_min = file_meets_min_version(rel, cfg);
    let stmt_rules_enabled = meets_min
        && baseline.is_none_or(|b| b.changed_files.contains(rel) || b.added_files.contains(rel));
    let parsed = match parse_sql_with_meta(cfg.dialect, &file.content) {
        Ok(p) => p,
        Err(err) => {
            if meets_min {
                diags.push(
                    Diagnostic::new(
                        "sql/parse-error",
                        EngineKind::Sql,
                        cfg.severity,
                        rel,
                        1,
                        format!("Failed to parse SQL ({:?}): {err}", cfg.dialect),
                    )
                    .with_hint("Check SQL syntax or adjust `sql.dialect` (`generic` | `postgresql` | `mysql` | `sqlite`)."),
                );
            }
            return;
        }
    };
    if stmt_rules_enabled {
        check_single_statement_concurrent_index(rel, &parsed, cfg, diags);
    }
    let mut file_state = FileMigrationState::new(cfg.implicit_transaction);
    for stmt in &parsed.statements {
        if stmt_rules_enabled {
            check_statement_rules(rel, stmt, cfg, diags);
        }
        check_migration_statement(rel, stmt, &mut file_state, &parsed, cfg, stmt_rules_enabled, diags);
        catalog.apply_statement(rel, stmt);
    }
}

fn filter_below_min_version(
    diags: &mut Vec<Diagnostic>,
    start_idx: usize,
    config_file: &str,
    cfg: &SqlConfig,
) {
    if cfg.min_version.is_none() {
        return;
    }
    let mut idx = 0;
    diags.retain(|d| {
        let keep = idx < start_idx || d.file == config_file || file_meets_min_version(&d.file, cfg);
        idx += 1;
        keep
    });
}

pub fn collect_rule_matches(cfg: &SqlConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    if !cfg.is_active() {
        return Vec::new();
    }
    let exclude = compile_glob_set(&cfg.exclude, "sql.exclude").ok();
    let snapshot_rel = cfg
        .schema_snapshot
        .as_deref()
        .map(|p| normalize_rel_path(p.trim()));
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    cfg.paths
        .iter()
        .map(|pat| {
            let matched_files = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map(|g| {
                    let m = g.compile_matcher();
                    norm.iter()
                        .filter(|p| {
                            m.is_match(p.as_str())
                                && !exclude.as_ref().is_some_and(|e| e.is_match(p.as_str()))
                                && snapshot_rel.as_deref() != Some(p.as_str())
                        })
                        .count()
                })
                .unwrap_or(0);
            RuleMatchCount {
                rule_id: "sql/ddl".to_string(),
                engine: EngineKind::Sql,
                glob: pat.clone(),
                matched_files,
            }
        })
        .collect()
}

fn compile_glob_set(patterns: &[String], field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `{field}`: {e}")))?,
        );
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile globs in `{field}`: {e}")))
}

fn check_cross_branch_version_collisions(
    paths: &GlobSet,
    exclude: &GlobSet,
    snapshot_rel: Option<&str>,
    base: &DiffBaseline,
    cfg: &SqlConfig,
    locally_flagged: &HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(tip_files) = &base.base_tip_files else {
        return;
    };
    let surviving_tip: BTreeSet<String> = tip_files
        .iter()
        .filter(|rel| {
            !base.deleted_files.contains(*rel)
                && is_migration_target(rel, paths, exclude, snapshot_rel)
        })
        .cloned()
        .collect();
    let mut added_targets: Vec<String> = base
        .added_files
        .iter()
        .filter(|rel| is_migration_target(rel, paths, exclude, snapshot_rel))
        .cloned()
        .collect();
    added_targets.sort();

    let (tip_by_key, mut max_first_num) = index_tip_versions(&surviving_tip, &added_targets);
    let tip_label = base.base_tip_ref.as_deref().unwrap_or(&base.base_ref);
    for rel in &added_targets {
        if locally_flagged.contains(rel) || !file_meets_min_version(rel, cfg) {
            continue;
        }
        let Some(ver) = extract_migration_version(rel) else { continue };
        let parent = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
        let Some(tip_for_ver) = tip_by_key.get(&(parent.clone(), ver.clone())) else { continue };
        let others: Vec<&str> = tip_for_ver.iter().filter(|o| *o != rel).map(String::as_str).collect();
        if others.is_empty() {
            continue;
        }
        let next = max_first_num.entry(parent).or_insert(0);
        *next += 1;
        diags.push(
            Diagnostic::new(
                "sql/duplicate-migration-version",
                EngineKind::Sql,
                cfg.severity,
                rel,
                1,
                format!(
                    "Migration version '{ver}' in '{rel}' collides with '{}' on '{tip_label}'",
                    others.join(", ")
                ),
            )
            .with_hint(format!(
                "Renumber this migration to {} (above the highest version on '{tip_label}').",
                *next
            )),
        );
    }
}

type VersionMap = BTreeMap<(String, String), Vec<String>>;

fn index_tip_versions(
    surviving_tip: &BTreeSet<String>,
    added_targets: &[String],
) -> (VersionMap, BTreeMap<String, u128>) {
    let mut tip_by_key: VersionMap = BTreeMap::new();
    let mut max_first_num: BTreeMap<String, u128> = BTreeMap::new();
    for rel in surviving_tip {
        let Some(ver) = extract_migration_version(rel) else { continue };
        let parent = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
        record_max_version(&mut max_first_num, &parent, &ver);
        tip_by_key.entry((parent, ver)).or_default().push(rel.clone());
    }
    for rel in added_targets {
        let Some(ver) = extract_migration_version(rel) else { continue };
        let parent = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
        record_max_version(&mut max_first_num, &parent, &ver);
    }
    (tip_by_key, max_first_num)
}

fn record_max_version(max_by_dir: &mut BTreeMap<String, u128>, parent: &str, ver: &str) {
    if let Some(first) = parse_sql_version_segments(ver).and_then(|v| v.first().copied()) {
        let entry = max_by_dir.entry(parent.to_string()).or_insert(0);
        *entry = (*entry).max(first);
    }
}

fn check_down_migrations(
    matched_paths: &[String],
    all_files: &[FileSnapshot],
    baseline: Option<&DiffBaseline>,
    cfg: &SqlConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let all_set: HashSet<String> = all_files
        .iter()
        .map(|f| normalize_rel_path(&f.rel_path))
        .collect();
    for rel in matched_paths {
        let Some(stem) = rel.strip_suffix(".up.sql") else { continue };
        if !file_meets_min_version(rel, cfg) {
            continue;
        }
        let expected_down = format!("{stem}.down.sql");
        if let Some(b) = baseline {
            let touched = b.changed_files.contains(rel)
                || b.added_files.contains(rel)
                || b.deleted_files.contains(&expected_down);
            if !touched {
                continue;
            }
        }
        if !all_set.contains(&expected_down) {
            diags.push(
                Diagnostic::new(
                    "sql/missing-down-migration",
                    EngineKind::Sql,
                    cfg.severity,
                    rel,
                    1,
                    format!("Migration '{rel}' is missing matching rollback file '{expected_down}'"),
                )
                .with_hint(format!("Add '{expected_down}' alongside '{rel}' so rollbacks stay paired.")),
            );
        }
    }
}
