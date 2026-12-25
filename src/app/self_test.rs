use crate::cli::{OutputFormat, TestArgs};
use crate::config::{self, resolve_confined_rel_path, EffectiveConfig};
use crate::engine::{class, co_change, docs, graph, openapi, pattern, size, sql, structure, sync};
use crate::fs::{self, classfiles};
use crate::lang::{self, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, ImportEdge, Severity,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const DEFAULT_FIXTURES_DIR: &str = ".tea-guard/tests";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseSpec {
    #[serde(default)]
    rule: Option<String>,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    fail_expect: Vec<ExpectedDiag>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedDiag {
    #[serde(default)]
    rule_id: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    line: Option<usize>,
    #[serde(default)]
    severity: Option<Severity>,
    #[serde(default)]
    message_contains: Option<String>,
    #[serde(default)]
    fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct CaseResult {
    name: String,
    rule: String,
    passed: bool,
    failures: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo_existing_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repo_samples: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SelfTestReport {
    schema_version: u32,
    fixtures_dir: String,
    total: usize,
    passed: usize,
    failed: usize,
    cases: Vec<CaseResult>,
    exit_code: i32,
}

pub(super) fn cmd_test(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &TestArgs,
) -> Result<(String, i32), AppError> {
    let base_cfg = config::load_config(repo_root, explicit_config)?;
    let fixtures_rel = resolve_fixtures_rel(&base_cfg, args)?;
    let fixtures_root = resolve_confined_dir(repo_root, &fixtures_rel, "fixtures directory")?;

    let mut case_dirs = Vec::new();
    discover_case_dirs(&fixtures_root, &mut case_dirs)?;
    case_dirs.sort();
    if case_dirs.is_empty() {
        return Err(AppError::Config(format!(
            "no rule test fixture cases found under '{fixtures_rel}'"
        )));
    }

    let mut cases = Vec::with_capacity(case_dirs.len());
    for case_dir in &case_dirs {
        let rel_case = case_dir
            .strip_prefix(&fixtures_root)
            .map(|p| normalize_rel_path(&p.to_string_lossy()))
            .unwrap_or_default();
        let spec = load_case_spec(case_dir, &rel_case)?;
        let rule = spec.rule.clone().unwrap_or_else(|| rel_case.clone());
        if !args.rule.is_empty() && !args.rule.iter().any(|want| want == &rule) {
            continue;
        }
        cases.push((case_dir.clone(), rel_case, spec, rule));
    }
    if cases.is_empty() {
        return Err(AppError::Config(format!(
            "no rule test fixture cases matched `--rule` filter: {}",
            args.rule.join(", ")
        )));
    }

    let fixture_exclude = format!("{fixtures_rel}/**");
    let mut cached_base_diags: Option<Vec<Diagnostic>> = None;
    let mut results = Vec::with_capacity(cases.len());
    for (case_dir, rel_case, spec, rule) in cases {
        let mut res = run_single_case(repo_root, &base_cfg, &case_dir, &rel_case, &spec, &rule)?;
        if args.scan_repo {
            let repo_diags = scan_repo_for_case(
                repo_root,
                &base_cfg,
                &spec,
                &rel_case,
                &fixture_exclude,
                &rule,
                &mut cached_base_diags,
            )?;
            attach_repo_scan_stats(&mut res, &repo_diags, args.sample_limit);
        }
        results.push(res);
    }

    let passed = results.iter().filter(|r| r.passed).count();
    let failed = results.len() - passed;
    let exit_code = if failed == 0 { 0 } else { 1 };
    let report = SelfTestReport {
        schema_version: 1,
        fixtures_dir: fixtures_rel,
        total: results.len(),
        passed,
        failed,
        cases: results,
        exit_code,
    };
    let rendered = render_self_test_report(&report, args.format);
    Ok((rendered, exit_code))
}

fn resolve_fixtures_rel(cfg: &EffectiveConfig, args: &TestArgs) -> Result<String, AppError> {
    if let Some(ref cli_path) = args.fixtures {
        let raw = cli_path.to_string_lossy();
        config::validate_rel_config_path(&raw, "`--fixtures`")?;
        return Ok(normalize_rel_path(&raw));
    }
    let raw = cfg
        .governance
        .fixtures_dir
        .as_deref()
        .unwrap_or(DEFAULT_FIXTURES_DIR);
    config::validate_rel_config_path(raw, "`governance.fixtures_dir`")?;
    Ok(normalize_rel_path(raw))
}

fn resolve_confined_dir(repo_root: &Path, rel: &str, label: &str) -> Result<PathBuf, AppError> {
    let candidate = repo_root.join(rel);
    let meta = match std::fs::symlink_metadata(&candidate) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::Config(format!("{label} '{rel}' does not exist")));
        }
        Err(e) => {
            return Err(AppError::Config(format!("failed to inspect {label} '{rel}': {e}")));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(AppError::Config(format!(
            "symlinks are not allowed for {label}: '{rel}'"
        )));
    }
    let canon_root = std::fs::canonicalize(repo_root).map_err(|e| {
        AppError::Config(format!(
            "failed to canonicalize repo root '{}': {e}",
            repo_root.display()
        ))
    })?;
    let canon_dir = std::fs::canonicalize(&candidate)
        .map_err(|e| AppError::Config(format!("invalid {label} '{rel}': {e}")))?;
    if !canon_dir.starts_with(&canon_root) {
        return Err(AppError::Config(format!(
            "{label} escapes repository root: '{rel}'"
        )));
    }
    if !canon_dir.is_dir() {
        return Err(AppError::Config(format!(
            "{label} '{rel}' is not a directory"
        )));
    }
    Ok(canon_dir)
}

fn reject_symlinks_recursive(dir: &Path, label: &str) -> Result<(), AppError> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| AppError::Io(format!("failed to read {label} '{}': {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| AppError::Io(format!("failed to inspect {label}: {e}")))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| AppError::Io(format!("failed to stat '{}': {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::Config(format!(
                "symlinks are not allowed inside {label}: '{}'",
                path.display()
            )));
        }
        if meta.is_dir() {
            reject_symlinks_recursive(&path, label)?;
        }
    }
    Ok(())
}

fn reject_symlink(path: &Path, label: &str) -> Result<(), AppError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(AppError::Config(format!(
            "symlinks are not allowed for {label}: '{}'",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppError::Io(format!(
            "failed to stat {label} '{}': {e}",
            path.display()
        ))),
    }
}

fn discover_case_dirs(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), AppError> {
    let case_yaml = dir.join("case.yaml");
    let pass_dir = dir.join("pass");
    let fail_dir = dir.join("fail");
    reject_symlink(&case_yaml, "fixture case.yaml")?;
    reject_symlink(&pass_dir, "fixture pass/ directory")?;
    reject_symlink(&fail_dir, "fixture fail/ directory")?;
    if case_yaml.is_file() || pass_dir.is_dir() || fail_dir.is_dir() {
        out.push(dir.to_path_buf());
        return Ok(());
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|e| AppError::Io(format!("failed to read fixture dir '{}': {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| AppError::Io(format!("failed to inspect fixture entry: {e}")))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| AppError::Io(format!("failed to stat '{}': {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::Config(format!(
                "symlinks are not allowed inside fixtures directory: '{}'",
                path.display()
            )));
        }
        if meta.is_dir() {
            discover_case_dirs(&path, out)?;
        }
    }
    Ok(())
}

fn run_single_case(
    repo_root: &Path,
    base_cfg: &EffectiveConfig,
    case_dir: &Path,
    rel_case: &str,
    spec: &CaseSpec,
    rule: &str,
) -> Result<CaseResult, AppError> {
    if rule.trim().is_empty() {
        return Err(AppError::Config(format!(
            "fixture case '{rel_case}' must specify `rule` in case.yaml or be nested under a rule-named directory"
        )));
    }

    let case_cfg = load_case_config(repo_root, base_cfg, spec, rel_case)?;

    let mut failures = Vec::new();
    let pass_dir = case_dir.join("pass");
    let fail_dir = case_dir.join("fail");

    if pass_dir.is_dir() {
        reject_symlinks_recursive(&pass_dir, "fixture pass/ directory")?;
        let diags = run_static_check_on_tree(&pass_dir, &case_cfg, rule)?;
        verify_pass_tree(rule, &diags, &mut failures);
    }

    if !fail_dir.is_dir() {
        failures.push("missing required `fail/` directory".to_string());
    } else {
        reject_symlinks_recursive(&fail_dir, "fixture fail/ directory")?;
        let diags = run_static_check_on_tree(&fail_dir, &case_cfg, rule)?;
        verify_fail_tree(rule, &spec.fail_expect, &diags, &mut failures);
    }

    Ok(CaseResult {
        name: if rel_case.is_empty() {
            ".".to_string()
        } else {
            rel_case.to_string()
        },
        rule: rule.to_string(),
        passed: failures.is_empty(),
        failures,
        repo_existing_count: None,
        repo_samples: Vec::new(),
    })
}

fn load_case_config(
    repo_root: &Path,
    base_cfg: &EffectiveConfig,
    spec: &CaseSpec,
    rel_case: &str,
) -> Result<EffectiveConfig, AppError> {
    match spec.config.as_deref() {
        Some(cfg_rel) => {
            let confined = resolve_confined_rel_path(repo_root, cfg_rel, "fixture config")?
                .ok_or_else(|| {
                    AppError::Config(format!(
                        "fixture case '{rel_case}' references missing config '{cfg_rel}'"
                    ))
                })?;
            config::load_config(repo_root, Some(&confined))
        }
        None => Ok(base_cfg.clone()),
    }
}

fn scan_repo_for_case(
    repo_root: &Path,
    base_cfg: &EffectiveConfig,
    spec: &CaseSpec,
    rel_case: &str,
    fixture_exclude: &str,
    rule: &str,
    cached_base_diags: &mut Option<Vec<Diagnostic>>,
) -> Result<Vec<Diagnostic>, AppError> {
    if spec.config.is_none() {
        if cached_base_diags.is_none() {
            let mut scan_cfg = base_cfg.clone();
            if !scan_cfg.exclude.iter().any(|e| e == fixture_exclude) {
                scan_cfg.exclude.push(fixture_exclude.to_string());
            }
            *cached_base_diags = Some(run_static_check_on_tree(repo_root, &scan_cfg, rule)?);
        }
        return Ok(cached_base_diags.clone().unwrap_or_default());
    }
    let mut scan_cfg = load_case_config(repo_root, base_cfg, spec, rel_case)?;
    if !scan_cfg.exclude.iter().any(|e| e == fixture_exclude) {
        scan_cfg.exclude.push(fixture_exclude.to_string());
    }
    run_static_check_on_tree(repo_root, &scan_cfg, rule)
}

fn attach_repo_scan_stats(res: &mut CaseResult, repo_diags: &[Diagnostic], sample_limit: usize) {
    let matched: Vec<&Diagnostic> = repo_diags
        .iter()
        .filter(|d| d.rule_id == res.rule)
        .collect();
    res.repo_existing_count = Some(matched.len());
    res.repo_samples = matched
        .into_iter()
        .take(sample_limit)
        .map(|d| {
            if d.line > 0 {
                format!("{}:{} | {}", d.file, d.line, d.message)
            } else {
                format!("{} | {}", d.file, d.message)
            }
        })
        .collect();
}

fn load_case_spec(case_dir: &Path, rel_case: &str) -> Result<CaseSpec, AppError> {
    let path = case_dir.join("case.yaml");
    if !path.exists() {
        return Ok(CaseSpec::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| AppError::Config(format!("failed to read '{rel_case}/case.yaml': {e}")))?;
    serde_saphyr::from_str(&raw)
        .map_err(|e| AppError::Config(format!("failed to parse '{rel_case}/case.yaml': {e}")))
}

fn run_static_class_check(
    tree_root: &Path,
    cfg: &EffectiveConfig,
    files: &[crate::model::FileSnapshot],
    config_file: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.class.is_active() {
        return Ok(Vec::new());
    }
    let artifacts =
        classfiles::scan_class_files(tree_root, &cfg.class.classes_dirs, cfg.class.exclude_tests)?;
    let mtimes = classfiles::collect_jvm_source_mtimes(tree_root, files);
    let class_ctx = class::ClassRunContext {
        files,
        class_artifacts: &artifacts,
        source_mtimes: &mtimes,
        baseline: None,
        config_file,
        strict_bytecode: cfg.class.require_bytecode,
    };
    Ok(class::run_class(&cfg.class, &class_ctx)?.diagnostics)
}

/// Pure-static in-process check against a fixture tree (never executes external plugins).
fn run_static_check_on_tree(
    tree_root: &Path,
    cfg: &EffectiveConfig,
    target_rule: &str,
) -> Result<Vec<Diagnostic>, AppError> {
    let files = fs::scan_repo(tree_root, &cfg.exclude)?;
    let resolver_ctx = ResolverContext::build(tree_root, &files, &cfg.languages)?;
    let parsed_files = lang::parse_all(&files, &resolver_ctx);
    let parsed_map: HashMap<&str, &ParsedFile> =
        parsed_files.iter().map(|p| (p.rel_path.as_str(), p)).collect();
    let all_edges: Vec<ImportEdge> =
        parsed_files.iter().flat_map(|pf| pf.imports.iter().cloned()).collect();
    let config_file = cfg.config_path.as_deref().unwrap_or("tea-guard.yaml");
    let file_paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    let parsed_sources: Vec<String> = parsed_map.keys().map(|k| (*k).to_string()).collect();
    let rust_mod_edges = lang::rust::collect_declared_mod_edges(&files, &parsed_files);

    let mut raw_diags = Vec::new();
    raw_diags.extend(graph::run_graph(&cfg.graph, &all_edges, None)?);
    raw_diags.extend(graph::run_unreachable(&cfg.graph, &parsed_sources, &all_edges, &rust_mod_edges)?);
    raw_diags.extend(size::run_size(&cfg.size, &files, &parsed_map, None)?);
    let (asset_diags, asset_paths) = super::run_asset_budget_checks(tree_root, cfg, None)?;
    raw_diags.extend(asset_diags);
    let pat = pattern::run_pattern(&cfg.pattern, &files, &parsed_map, None)?;
    raw_diags.extend(pat.diagnostics);
    raw_diags.extend(structure::run_structure(tree_root, &cfg.structure, &files)?);
    raw_diags.extend(structure::run_workspace_deps(
        &cfg.structure.workspace_deps,
        &files,
        config_file,
    )?);
    raw_diags.extend(docs::run_docs(tree_root, &cfg.docs, &files)?);
    raw_diags.extend(docs::run_coverage(&cfg.docs, &files, None, config_file)?);
    raw_diags.extend(co_change::run_co_change(&cfg.co_change, &files, None)?);
    raw_diags.extend(sync::run_sync(&cfg.sync, &files, None, config_file)?);
    raw_diags.extend(openapi::run_openapi(&cfg.openapi, &files)?);
    raw_diags.extend(sql::run_sql(&cfg.sql, &files, None, config_file)?);
    raw_diags.extend(run_static_class_check(tree_root, cfg, &files, config_file)?);
    raw_diags.extend(super::check_primitive_entries(cfg, &files));
    raw_diags.extend(super::rule_health::collect_empty_rule_diagnostics(cfg, &file_paths, &asset_paths));
    raw_diags.extend(super::rule_health::collect_stale_governance_diagnostics(
        cfg, &files, &parsed_map, &raw_diags, &pat.ignores, None, true,
    ));

    let (after_inline, _) = super::filter_disabled_and_suppressed(cfg, raw_diags, &pat.ignores, None);
    let should_apply_baseline = cfg.baseline.path.as_deref().is_some_and(|rel| {
        target_rule.starts_with("meta/baseline-") || std::fs::symlink_metadata(tree_root.join(rel)).is_ok()
    });
    let mut final_diags = if should_apply_baseline {
        super::baseline::apply_baseline(
            tree_root, &cfg.baseline, &cfg.locked, after_inline, &files, config_file,
            super::baseline::BaselineStaleMode::FullRepo, None, |d| !super::is_unsuppressible(d),
        )?
        .diagnostics
    } else {
        after_inline
    };
    sort_diagnostics(&mut final_diags);
    Ok(final_diags)
}

fn verify_pass_tree(target_rule: &str, diags: &[Diagnostic], failures: &mut Vec<String>) {
    for d in diags {
        let is_meta_failure = d.rule_id == "meta/invalid-ignore"
            || d.rule_id.starts_with("meta/baseline-")
            || d.rule_id.starts_with("meta/locked-");
        if d.rule_id == target_rule || is_meta_failure {
            failures.push(format!(
                "pass/ produced unexpected '{}' at {}:{} ({})",
                d.rule_id, d.file, d.line, d.message
            ));
        }
    }
}

fn verify_fail_tree(
    target_rule: &str,
    expected: &[ExpectedDiag],
    diags: &[Diagnostic],
    failures: &mut Vec<String>,
) {
    if expected.is_empty() {
        if !diags.iter().any(|d| d.rule_id == target_rule) {
            failures.push(format!(
                "fail/ produced 0 diagnostics matching '{target_rule}'"
            ));
        }
        return;
    }
    for (idx, exp) in expected.iter().enumerate() {
        let want_rule = exp.rule_id.as_deref().unwrap_or(target_rule);
        let want_file = exp.file.as_deref().map(normalize_rel_path);
        let matched = diags.iter().any(|d| {
            d.rule_id == want_rule
                && want_file.as_deref().is_none_or(|f| d.file == f)
                && exp.line.is_none_or(|l| d.line == l)
                && exp.severity.is_none_or(|s| d.severity == s)
                && exp
                    .message_contains
                    .as_deref()
                    .is_none_or(|sub| d.message.contains(sub))
                && exp
                    .fingerprint
                    .as_deref()
                    .is_none_or(|fp| d.fingerprint == fp)
        });
        if !matched {
            failures.push(format!(
                "fail/ did not match fail_expect[{idx}] (rule='{want_rule}', file={:?}, line={:?})",
                want_file, exp.line
            ));
        }
    }
}

fn render_self_test_report(report: &SelfTestReport, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Agent => render_agent(report),
        OutputFormat::Human => render_human(report),
    }
}

fn render_agent(report: &SelfTestReport) -> String {
    let mut out = String::new();
    for c in &report.cases {
        let status = if c.passed { "PASS" } else { "FAIL" };
        if let Some(cnt) = c.repo_existing_count {
            let _ = writeln!(out, "{status} {} | rule={} repo_existing={cnt}", c.name, c.rule);
        } else {
            let _ = writeln!(out, "{status} {} | rule={}", c.name, c.rule);
        }
        for f in &c.failures {
            let _ = writeln!(out, "  detail: {f}");
        }
        for s in &c.repo_samples {
            let _ = writeln!(out, "  sample: {s}");
        }
    }
    let _ = writeln!(
        out,
        "SUMMARY fixtures={} total={} passed={} failed={} exit={}",
        report.fixtures_dir, report.total, report.passed, report.failed, report.exit_code
    );
    out
}

fn render_human(report: &SelfTestReport) -> String {
    let mut out = String::new();
    for c in &report.cases {
        let status = if c.passed { "PASS" } else { "FAIL" };
        if let Some(cnt) = c.repo_existing_count {
            let _ = writeln!(
                out,
                "[{status}] {} (rule: {}, repo existing: {cnt})",
                c.name, c.rule
            );
        } else {
            let _ = writeln!(out, "[{status}] {} (rule: {})", c.name, c.rule);
        }
        for f in &c.failures {
            let _ = writeln!(out, "  - {f}");
        }
        for s in &c.repo_samples {
            let _ = writeln!(out, "  sample: {s}");
        }
    }
    let _ = writeln!(
        out,
        "\ntea-guard test: {} passed, {} failed ({} total in {})",
        report.passed, report.failed, report.total, report.fixtures_dir
    );
    out
}
