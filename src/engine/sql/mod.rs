mod alter;
mod catalog;
mod rules;
#[cfg(test)]
mod tests;

use crate::config::SqlConfig;
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, DiffBaseline, EngineKind,
    FileSnapshot, RuleMatchCount,
};
use catalog::{parse_sql, SchemaCatalog};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rules::{check_catalog_rules, check_statement_rules};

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

    let mut matched: Vec<(String, &FileSnapshot)> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .filter(|(rel, _)| paths.is_match(rel) && !exclude.is_match(rel))
        .collect();
    matched.sort_by(|a, b| a.0.cmp(&b.0));

    let mut catalog = SchemaCatalog::default();
    let mut diags = Vec::new();

    for (rel, file) in matched {
        let stmt_rules_enabled = baseline.is_none_or(|b| {
            b.changed_files.contains(&rel) || b.added_files.contains(&rel)
        });
        let stmts = match parse_sql(cfg.dialect, &file.content) {
            Ok(s) => s,
            Err(err) => {
                diags.push(
                    Diagnostic::new(
                        "sql/parse-error",
                        EngineKind::Sql,
                        cfg.severity,
                        &rel,
                        1,
                        format!("Failed to parse SQL ({:?}): {err}", cfg.dialect),
                    )
                    .with_hint("Check SQL syntax or adjust `sql.dialect` (`generic` | `postgresql` | `mysql` | `sqlite`)."),
                );
                continue;
            }
        };
        for stmt in &stmts {
            if stmt_rules_enabled {
                check_statement_rules(&rel, stmt, cfg, &mut diags);
            }
            catalog.apply_statement(&rel, stmt);
        }
    }

    check_catalog_rules(&catalog, cfg, config_file, &mut diags);
    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(cfg: &SqlConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    if !cfg.is_active() {
        return Vec::new();
    }
    let exclude = compile_glob_set(&cfg.exclude, "sql.exclude").ok();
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
