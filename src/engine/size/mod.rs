mod assets;

pub use assets::{collect_asset_rule_matches, run_asset_budgets};

use crate::config::SizeConfig;
use crate::lang::{extract_functions_from_str, ParsedFile};
use crate::model::{
    is_test_path, normalize_rel_path, AppError, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    FunctionMetric, Language, RuleMatchCount, Severity, StaleOverrideEntry,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use std::collections::HashMap;

struct EffectiveSizeLimits {
    warn_file_lines: Option<usize>,
    max_file_lines: usize,
    warn_func_lines: Option<usize>,
    max_func_lines: usize,
    warn_cyclomatic: Option<usize>,
    max_cyclomatic: usize,
    legacy_growth_limit: usize,
    legacy_func_growth_limit: usize,
}

fn resolve_limits(cfg: &SizeConfig, compiled_overrides: &[(GlobSet, EffectiveSizeLimits)], rel: &str) -> EffectiveSizeLimits {
    for (set, limits) in compiled_overrides {
        if set.is_match(rel) {
            return EffectiveSizeLimits { ..*limits };
        }
    }
    EffectiveSizeLimits {
        warn_file_lines: cfg.warn_file_lines,
        max_file_lines: cfg.max_file_lines,
        warn_func_lines: cfg.warn_func_lines,
        max_func_lines: cfg.max_func_lines,
        warn_cyclomatic: cfg.warn_cyclomatic,
        max_cyclomatic: cfg.max_cyclomatic,
        legacy_growth_limit: cfg.legacy_growth_limit,
        legacy_func_growth_limit: cfg.legacy_func_growth_limit,
    }
}

fn compile_overrides(cfg: &SizeConfig) -> Result<Vec<(GlobSet, EffectiveSizeLimits)>, AppError> {
    cfg.overrides
        .iter()
        .enumerate()
        .map(|(i, ov)| {
            let mut b = GlobSetBuilder::new();
            for (j, pat) in ov.paths.iter().enumerate() {
                let g = GlobBuilder::new(pat)
                    .literal_separator(true)
                    .build()
                    .map_err(|err| AppError::Config(format!("invalid glob '{pat}' in `size.overrides[{i}].paths[{j}]`: {err}")))?;
                b.add(g);
            }
            let set = b.build().map_err(|err| AppError::Config(format!("failed to build `size.overrides[{i}]`: {err}")))?;
            let limits = EffectiveSizeLimits {
                warn_file_lines: ov.warn_file_lines.or(cfg.warn_file_lines),
                max_file_lines: ov.max_file_lines.unwrap_or(cfg.max_file_lines),
                warn_func_lines: ov.warn_func_lines.or(cfg.warn_func_lines),
                max_func_lines: ov.max_func_lines.unwrap_or(cfg.max_func_lines),
                warn_cyclomatic: ov.warn_cyclomatic.or(cfg.warn_cyclomatic),
                max_cyclomatic: ov.max_cyclomatic.unwrap_or(cfg.max_cyclomatic),
                legacy_growth_limit: ov.legacy_growth_limit.unwrap_or(cfg.legacy_growth_limit),
                legacy_func_growth_limit: ov.legacy_func_growth_limit.unwrap_or(cfg.legacy_func_growth_limit),
            };
            Ok((set, limits))
        })
        .collect()
}

pub fn run_size(
    cfg: &SizeConfig,
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    baseline: Option<&DiffBaseline>,
) -> Result<Vec<Diagnostic>, AppError> {
    run_with_metrics(
        cfg,
        files,
        |path| parsed_map.get(path).map(|p| p.functions.as_slice()),
        baseline,
    )
}

pub(crate) fn run_with_metrics<'a>(
    cfg: &SizeConfig,
    files: &[FileSnapshot],
    functions: impl Fn(&str) -> Option<&'a [FunctionMetric]> + Sync,
    baseline: Option<&DiffBaseline>,
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let exclude = build_exclude_set(&cfg.exclude)?;
    let overrides = compile_overrides(cfg)?;
    let check_file = |file: &FileSnapshot, diags: &mut Vec<Diagnostic>| {
        let rel = normalize_rel_path(&file.rel_path);
        if baseline.is_some_and(|b| !b.changed_files.contains(&rel))
            || !is_size_source(cfg, &exclude, &rel)
        {
            return;
        }
        let limits = resolve_limits(cfg, &overrides, &rel);
        let base_lines = baseline.and_then(|b| {
            (!b.added_files.contains(&rel)).then(|| b.base_line_counts.get(&rel).copied()).flatten()
        });
        emit_dual_ratchet(
            MetricKind::FileLines,
            &rel,
            1,
            "file",
            "File",
            "lines",
            base_lines,
            file.line_count,
            limits.warn_file_lines,
            limits.max_file_lines,
            limits.legacy_growth_limit,
            diags,
        );
        if let Some(metrics) = functions(&rel).or_else(|| functions(&file.rel_path)) {
            check_functions(&limits, &rel, metrics, baseline, diags);
        }
    };

    if has_parallel_history(cfg, &exclude, baseline) {
        // Keep file order independent of when each historical parse completes.
        return Ok(files
            .par_iter()
            .flat_map_iter(|file| {
                let mut diags = Vec::new();
                check_file(file, &mut diags);
                diags
            })
            .collect());
    }
    let mut diags = Vec::new();
    for file in files {
        check_file(file, &mut diags);
    }
    Ok(diags)
}

fn is_size_source(cfg: &SizeConfig, exclude: &GlobSet, rel: &str) -> bool {
    Language::from_path(rel).is_some()
        && !(cfg.exclude_tests && is_test_path(rel))
        && !exclude.is_match(rel)
}

fn has_parallel_history(cfg: &SizeConfig, exclude: &GlobSet, baseline: Option<&DiffBaseline>) -> bool {
    // Git snapshots cover modified text files, including docs and excluded sources.
    baseline.is_some_and(|base| {
        base.base_contents
            .keys()
            .filter(|rel| is_size_source(cfg, exclude, rel))
            .nth(1)
            .is_some()
    })
}

pub fn collect_rule_matches(cfg: &SizeConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    if !cfg.enabled {
        return Vec::new();
    }
    let mut out: Vec<RuleMatchCount> = cfg
        .exclude
        .iter()
        .map(|glob_str| RuleMatchCount {
            rule_id: "size/exclude".into(),
            engine: EngineKind::Size,
            glob: glob_str.clone(),
            matched_files: count_glob_matches(glob_str, file_paths),
        })
        .collect();
    let exclude = build_exclude_set(&cfg.exclude).ok();
    for (idx, ov) in cfg.overrides.iter().enumerate() {
        for glob_str in &ov.paths {
            let matched_files = GlobBuilder::new(glob_str)
                .literal_separator(true)
                .build()
                .ok()
                .map(|g| {
                    let m = g.compile_matcher();
                    file_paths
                        .iter()
                        .filter(|p| {
                            let rel = normalize_rel_path(p);
                            let skipped = Language::from_path(&rel).is_none()
                                || exclude.as_ref().is_some_and(|e| e.is_match(rel.as_str()))
                                || (cfg.exclude_tests && is_test_path(&rel));
                            !skipped && m.is_match(rel.as_str())
                        })
                        .count()
                })
                .unwrap_or(0);
            out.push(RuleMatchCount {
                rule_id: format!("size/override[{idx}]"),
                engine: EngineKind::Size,
                glob: glob_str.clone(),
                matched_files,
            });
        }
    }
    out
}

#[derive(Clone, Copy)]
struct RelaxFlags {
    file: bool,
    warn_file: bool,
    func: bool,
    warn_func: bool,
    cc: bool,
    warn_cc: bool,
    file_growth: bool,
    func_growth: bool,
    tightens: bool,
}

impl RelaxFlags {
    fn from_override(cfg: &SizeConfig, ov: &crate::config::SizeOverride) -> Self {
        let tightens = ov.max_file_lines.is_some_and(|v| v <= cfg.max_file_lines)
            || ov.max_func_lines.is_some_and(|v| v <= cfg.max_func_lines)
            || ov.max_cyclomatic.is_some_and(|v| v <= cfg.max_cyclomatic)
            || ov.legacy_growth_limit.is_some_and(|v| v <= cfg.legacy_growth_limit)
            || ov.legacy_func_growth_limit.is_some_and(|v| v <= cfg.legacy_func_growth_limit)
            || ov.warn_file_lines.is_some_and(|v| cfg.warn_file_lines.is_none_or(|b| v <= b))
            || ov.warn_func_lines.is_some_and(|v| cfg.warn_func_lines.is_none_or(|b| v <= b))
            || ov.warn_cyclomatic.is_some_and(|v| cfg.warn_cyclomatic.is_none_or(|b| v <= b));
        Self {
            file: ov.max_file_lines.is_some_and(|v| v > cfg.max_file_lines),
            warn_file: ov.warn_file_lines.zip(cfg.warn_file_lines).is_some_and(|(o, b)| o > b),
            func: ov.max_func_lines.is_some_and(|v| v > cfg.max_func_lines),
            warn_func: ov.warn_func_lines.zip(cfg.warn_func_lines).is_some_and(|(o, b)| o > b),
            cc: ov.max_cyclomatic.is_some_and(|v| v > cfg.max_cyclomatic),
            warn_cc: ov.warn_cyclomatic.zip(cfg.warn_cyclomatic).is_some_and(|(o, b)| o > b),
            file_growth: ov.legacy_growth_limit.is_some_and(|v| v > cfg.legacy_growth_limit),
            func_growth: ov
                .legacy_func_growth_limit
                .is_some_and(|v| v > cfg.legacy_func_growth_limit),
            tightens,
        }
    }

    fn only_relaxes(self) -> bool {
        !self.tightens
            && (self.file
                || self.warn_file
                || self.func
                || self.warn_func
                || self.cc
                || self.warn_cc
                || self.file_growth
                || self.func_growth)
    }
}

fn func_exceeds_relaxed_base(cfg: &SizeConfig, flags: RelaxFlags, f: &FunctionMetric) -> bool {
    let func_growth_floor = cfg.warn_func_lines.unwrap_or(cfg.max_func_lines);
    (flags.func && f.line_count > cfg.max_func_lines)
        || (flags.func_growth && f.line_count > func_growth_floor)
        || (flags.warn_func && cfg.warn_func_lines.is_some_and(|w| f.line_count > w))
        || (flags.cc && f.cyclomatic > cfg.max_cyclomatic)
        || (flags.warn_cc && cfg.warn_cyclomatic.is_some_and(|w| f.cyclomatic > w))
}

fn file_exceeds_relaxed_base(
    cfg: &SizeConfig,
    flags: RelaxFlags,
    file: &FileSnapshot,
    functions: &[FunctionMetric],
) -> bool {
    let file_growth_floor = cfg.warn_file_lines.unwrap_or(cfg.max_file_lines);
    let file_hit = (flags.file && file.line_count > cfg.max_file_lines)
        || (flags.file_growth && file.line_count > file_growth_floor)
        || (flags.warn_file && cfg.warn_file_lines.is_some_and(|w| file.line_count > w));
    file_hit || functions.iter().any(|f| func_exceeds_relaxed_base(cfg, flags, f))
}

pub fn collect_stale_overrides(
    cfg: &SizeConfig,
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
) -> Vec<StaleOverrideEntry> {
    stale_overrides_with_metrics(cfg, files, |path| {
        parsed_map.get(path).map(|p| p.functions.as_slice())
    })
}

pub(crate) fn stale_overrides_with_metrics<'a>(
    cfg: &SizeConfig,
    files: &[FileSnapshot],
    functions: impl Fn(&str) -> Option<&'a [FunctionMetric]>,
) -> Vec<StaleOverrideEntry> {
    if !cfg.enabled || cfg.overrides.is_empty() {
        return Vec::new();
    }
    let (Ok(exclude), Ok(compiled)) = (build_exclude_set(&cfg.exclude), compile_overrides(cfg)) else {
        return Vec::new();
    };
    let mut stale = Vec::new();
    for (idx, (set, _)) in compiled.iter().enumerate() {
        let ov = &cfg.overrides[idx];
        let flags = RelaxFlags::from_override(cfg, ov);
        if !flags.only_relaxes() {
            continue;
        }
        let matched: Vec<&FileSnapshot> = files
            .iter()
            .filter(|f| {
                let rel = normalize_rel_path(&f.rel_path);
                let skip = Language::from_path(&rel).is_none()
                    || exclude.is_match(rel.as_str())
                    || (cfg.exclude_tests && is_test_path(&rel));
                !skip && set.is_match(rel.as_str())
            })
            .collect();
        let needed = matched.iter().any(|f| {
            let rel = normalize_rel_path(&f.rel_path);
            let metrics = functions(&rel).or_else(|| functions(&f.rel_path)).unwrap_or_default();
            file_exceeds_relaxed_base(cfg, flags, f, metrics)
        });
        if !matched.is_empty() && !needed {
            stale.push(StaleOverrideEntry {
                engine: EngineKind::Size,
                rule_id: format!("size/override[{idx}]"),
                target: ov.paths.join(", "),
                reason: "all matched files fit within base size limits".to_string(),
            });
        }
    }
    stale
}

fn count_glob_matches(glob_str: &str, file_paths: &[String]) -> usize {
    GlobBuilder::new(glob_str)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g| {
            let m = g.compile_matcher();
            file_paths
                .iter()
                .filter(|p| {
                    let rel = normalize_rel_path(p);
                    Language::from_path(&rel).is_some() && m.is_match(rel)
                })
                .count()
        })
        .unwrap_or(0)
}

fn build_exclude_set(patterns: &[String]) -> Result<GlobSet, AppError> {
    let mut builder = GlobSetBuilder::new();
    for (idx, pattern) in patterns.iter().enumerate() {
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|err| AppError::Config(format!("invalid glob '{pattern}' in `size.exclude[{idx}]`: {err}")))?;
        builder.add(glob);
    }
    builder.build().map_err(|err| AppError::Config(format!("failed to build `size.exclude` globset: {err}")))
}

#[derive(Clone, Copy)]
enum MetricKind {
    FileLines,
    FuncLines,
    FuncCyclomatic,
}

impl MetricKind {
    fn diag(self, rel: &str, line: usize, severity: Severity, msg: String) -> Diagnostic {
        let (rule_id, why, hint) = match self {
            Self::FileLines => (
                "size/file-lines",
                "Oversized files mix unrelated responsibilities and slow review.",
                "Split this file into smaller cohesive modules by responsibility.",
            ),
            Self::FuncLines => (
                "size/func-lines",
                "Long functions are harder to reason about, test, and modify.",
                "Extract cohesive helper functions with clear responsibilities.",
            ),
            Self::FuncCyclomatic => (
                "size/func-cyclomatic",
                "High cyclomatic complexity multiplies execution paths and defect risk.",
                "Simplify branching with early returns, lookup tables, or helpers.",
            ),
        };
        Diagnostic::new(rule_id, EngineKind::Size, severity, rel, line, msg).with_why(why).with_hint(hint)
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_dual_ratchet(
    kind: MetricKind,
    rel: &str,
    line: usize,
    fp_key: &str,
    subject: &str,
    unit: &str,
    base: Option<usize>,
    cur: usize,
    warn_limit: Option<usize>,
    max_limit: usize,
    growth_limit: usize,
    diags: &mut Vec<Diagnostic>,
) {
    if let Some(msg) = ratchet_violation(subject, unit, base, cur, max_limit, growth_limit) {
        diags.push(kind.diag(rel, line, Severity::Error, msg).with_fingerprint_key(fp_key));
    } else if let Some(warn) = warn_limit {
        if let Some(msg) = ratchet_violation(subject, unit, base, cur, warn, growth_limit) {
            diags.push(
                kind.diag(rel, line, Severity::Warn, msg)
                    .with_fingerprint_key(format!("{fp_key}:warn")),
            );
        }
    }
}

fn ratchet_violation(
    subject: &str,
    unit: &str,
    base: Option<usize>,
    cur: usize,
    limit: usize,
    growth_limit: usize,
) -> Option<String> {
    match base {
        None if cur > limit => Some(format!("{subject} has {cur} {unit} (limit {limit})")),
        Some(b) if b <= limit && cur > limit => Some(format!("{subject} crossed limit: {b} -> {cur} {unit} (limit {limit})")),
        Some(b) if b > limit && cur > b.saturating_add(growth_limit) => {
            let delta = cur - b;
            Some(format!("Legacy {subject} grew beyond limit: {b} -> {cur} {unit} (+{delta} > limit +{growth_limit}, limit {limit})"))
        }
        _ => None,
    }
}

fn ratchet_candidates<'a>(
    limits: &EffectiveSizeLimits,
    rel: &str,
    functions: &'a [FunctionMetric],
    baseline: Option<&DiffBaseline>,
) -> Vec<(&'a FunctionMetric, usize)> {
    let line_limit = limits.warn_func_lines.unwrap_or(usize::MAX).min(limits.max_func_lines);
    let cc_limit = limits.warn_cyclomatic.unwrap_or(usize::MAX).min(limits.max_cyclomatic);
    let mut name_occ = HashMap::new();
    let mut candidates = Vec::new();
    for f in functions {
        // Only over-limit functions can violate the ratchet, but all occurrences
        // contribute to the fingerprint of later functions with the same name.
        let occ = name_occ.entry(f.name.as_str()).or_insert(0);
        if (f.line_count > line_limit || f.cyclomatic > cc_limit)
            && baseline.is_none_or(|b| b.overlaps_range(rel, f.start_line, f.end_line))
        {
            candidates.push((f, *occ));
        }
        *occ += 1;
    }
    candidates
}

fn check_functions(
    limits: &EffectiveSizeLimits,
    rel: &str,
    functions: &[FunctionMetric],
    baseline: Option<&DiffBaseline>,
    diags: &mut Vec<Diagnostic>,
) {
    let candidates = ratchet_candidates(limits, rel, functions, baseline);
    if candidates.is_empty() {
        return;
    }

    let base_funcs = baseline
        .filter(|b| !b.added_files.contains(rel))
        .and_then(|b| b.base_contents.get(rel))
        .map(|src| extract_functions_from_str(rel, src))
        .unwrap_or_default();

    let mut base_by_name: HashMap<&str, Vec<&FunctionMetric>> = HashMap::new();
    for bf in &base_funcs {
        base_by_name.entry(bf.name.as_str()).or_default().push(bf);
    }

    for (func, occ) in candidates {
        let base_fn = base_by_name
            .get(func.name.as_str())
            .and_then(|cs| cs.iter().copied().min_by_key(|bf| bf.start_line.abs_diff(func.start_line)));
        let subject = format!("Function '{}'", func.name);
        let fp_key = if occ == 0 {
            format!("fn:{}", func.name)
        } else {
            format!("fn:{}#{occ}", func.name)
        };
        emit_dual_ratchet(
            MetricKind::FuncLines,
            rel,
            func.start_line,
            &fp_key,
            &subject,
            "lines",
            base_fn.map(|b| b.line_count),
            func.line_count,
            limits.warn_func_lines,
            limits.max_func_lines,
            limits.legacy_func_growth_limit,
            diags,
        );
        emit_dual_ratchet(
            MetricKind::FuncCyclomatic,
            rel,
            func.start_line,
            &fp_key,
            &subject,
            "cyclomatic complexity",
            base_fn.map(|b| b.cyclomatic),
            func.cyclomatic,
            limits.warn_cyclomatic,
            limits.max_cyclomatic,
            0,
            diags,
        );
    }
}


#[cfg(test)]
mod tests;
