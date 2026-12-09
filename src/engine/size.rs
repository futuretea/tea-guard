use crate::config::SizeConfig;
use crate::lang::{extract_functions_from_str, ParsedFile};
use crate::model::{
    normalize_rel_path, AppError, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    FunctionMetric, RuleMatchCount, Severity,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::HashMap;

struct EffectiveSizeLimits {
    max_file_lines: usize,
    max_func_lines: usize,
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
        max_file_lines: cfg.max_file_lines,
        max_func_lines: cfg.max_func_lines,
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
                max_file_lines: ov.max_file_lines.unwrap_or(cfg.max_file_lines),
                max_func_lines: ov.max_func_lines.unwrap_or(cfg.max_func_lines),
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
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let exclude = build_exclude_set(&cfg.exclude)?;
    let overrides = compile_overrides(cfg)?;
    let mut diags = Vec::new();

    for file in files {
        let rel = normalize_rel_path(&file.rel_path);
        if exclude.is_match(rel.as_str()) || baseline.is_some_and(|b| !b.changed_files.contains(&rel)) {
            continue;
        }
        let limits = resolve_limits(cfg, &overrides, &rel);
        let base_lines = baseline.and_then(|b| {
            (!b.added_files.contains(&rel)).then(|| b.base_line_counts.get(&rel).copied()).flatten()
        });
        if let Some(msg) = ratchet_violation(
            "File", "lines", base_lines, file.line_count, limits.max_file_lines, limits.legacy_growth_limit,
        ) {
            diags.push(MetricKind::FileLines.diag(&rel, 1, msg));
        }
        let parsed = parsed_map.get(rel.as_str()).or_else(|| parsed_map.get(file.rel_path.as_str())).copied();
        if let Some(pf) = parsed {
            check_functions(&limits, &rel, pf, baseline, &mut diags);
        }
    }
    Ok(diags)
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
    for (idx, ov) in cfg.overrides.iter().enumerate() {
        for glob_str in &ov.paths {
            out.push(RuleMatchCount {
                rule_id: format!("size/override[{idx}]"),
                engine: EngineKind::Size,
                glob: glob_str.clone(),
                matched_files: count_glob_matches(glob_str, file_paths),
            });
        }
    }
    out
}

fn count_glob_matches(glob_str: &str, file_paths: &[String]) -> usize {
    GlobBuilder::new(glob_str)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g| {
            let m = g.compile_matcher();
            file_paths.iter().filter(|p| m.is_match(normalize_rel_path(p))).count()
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
    fn diag(self, rel: &str, line: usize, msg: String) -> Diagnostic {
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
        Diagnostic::new(rule_id, EngineKind::Size, Severity::Error, rel, line, msg).with_why(why).with_hint(hint)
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

fn check_functions(
    limits: &EffectiveSizeLimits,
    rel: &str,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    diags: &mut Vec<Diagnostic>,
) {
    let touched: Vec<&FunctionMetric> = parsed
        .functions
        .iter()
        .filter(|f| baseline.is_none_or(|b| b.overlaps_range(rel, f.start_line, f.end_line)))
        .collect();
    if touched.is_empty() {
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

    for func in touched {
        let base_fn = base_by_name
            .get(func.name.as_str())
            .and_then(|cs| cs.iter().copied().min_by_key(|bf| bf.start_line.abs_diff(func.start_line)));
        let subject = format!("Function '{}'", func.name);
        if let Some(msg) = ratchet_violation(
            &subject, "lines", base_fn.map(|b| b.line_count), func.line_count, limits.max_func_lines, limits.legacy_func_growth_limit,
        ) {
            diags.push(MetricKind::FuncLines.diag(rel, func.start_line, msg));
        }
        if let Some(msg) = ratchet_violation(
            &subject, "cyclomatic complexity", base_fn.map(|b| b.cyclomatic), func.cyclomatic, limits.max_cyclomatic, 0,
        ) {
            diags.push(MetricKind::FuncCyclomatic.diag(rel, func.start_line, msg));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::lang::{parse_all, ResolverContext};
    use crate::model::LineRange;
    use tempfile::TempDir;

    fn make_lines(n: usize) -> String {
        (1..=n).map(|i| format!("// line {i}\n")).collect()
    }

    #[test]
    fn diff_mode_four_state_file_ratchet() {
        let cfg = SizeConfig::default();
        let files = vec![
            FileSnapshot {
                rel_path: "src/added_big.ts".into(),
                content: make_lines(601),
                line_count: 601,
            },
            FileSnapshot {
                rel_path: "src/newly_crossed.ts".into(),
                content: make_lines(605),
                line_count: 605,
            },
            FileSnapshot {
                rel_path: "src/legacy_small_edit.ts".into(),
                content: make_lines(710),
                line_count: 710,
            },
            FileSnapshot {
                rel_path: "src/legacy_big_growth.ts".into(),
                content: make_lines(735),
                line_count: 735,
            },
            FileSnapshot {
                rel_path: "src/untouched_big.ts".into(),
                content: make_lines(900),
                line_count: 900,
            },
        ];

        let mut baseline = DiffBaseline::default();
        baseline.added_files.insert("src/added_big.ts".into());
        baseline.changed_files.insert("src/added_big.ts".into());

        baseline.changed_files.insert("src/newly_crossed.ts".into());
        baseline.base_line_counts.insert("src/newly_crossed.ts".into(), 590);

        baseline.changed_files.insert("src/legacy_small_edit.ts".into());
        baseline.base_line_counts.insert("src/legacy_small_edit.ts".into(), 700);

        baseline.changed_files.insert("src/legacy_big_growth.ts".into());
        baseline.base_line_counts.insert("src/legacy_big_growth.ts".into(), 700);

        let diags = run_size(&cfg, &files, &HashMap::new(), Some(&baseline)).unwrap();
        let flagged: Vec<&str> = diags.iter().map(|d| d.file.as_str()).collect();
        assert!(flagged.contains(&"src/added_big.ts"));
        assert!(flagged.contains(&"src/newly_crossed.ts"));
        assert!(flagged.contains(&"src/legacy_big_growth.ts"));
        assert!(!flagged.contains(&"src/legacy_small_edit.ts"));
        assert!(!flagged.contains(&"src/untouched_big.ts"));
    }

    #[test]
    fn diff_mode_function_ratchet_for_lines_and_cyclomatic() {
        let dir = TempDir::new().unwrap();
        let cfg = SizeConfig {
            max_func_lines: 10,
            max_cyclomatic: 3,
            legacy_func_growth_limit: 2,
            ..SizeConfig::default()
        };

        let base_src = r#"export function untouchedBig() {
  const a1 = 1;
  const a2 = 2;
  const a3 = 3;
  const a4 = 4;
  const a5 = 5;
  const a6 = 6;
  const a7 = 7;
  const a8 = 8;
  const a9 = 9;
  const a10 = 10;
  return a1 + a10;
}

export function legacyComplex(x: number) {
  if (x === 1) return 1;
  if (x === 2) return 2;
  if (x === 3) return 3;
  return 0;
}
"#;
        // Modify legacyComplex adding one more branch (cyclomatic 4 -> 5) while leaving untouchedBig untouched
        let cur_src = format!(
            "{}\n",
            base_src.replace(
                "  return 0;",
                "  if (x === 4) return 4;\n  return 0;"
            )
        );
        let snap = FileSnapshot {
            rel_path: "src/funcs.ts".into(),
            line_count: cur_src.lines().count(),
            content: cur_src.clone(),
        };
        let files = vec![snap];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> = parsed
            .iter()
            .map(|p| (p.rel_path.as_str(), p))
            .collect();

        let mut baseline = DiffBaseline::default();
        baseline.changed_files.insert("src/funcs.ts".into());
        baseline
            .base_line_counts
            .insert("src/funcs.ts".into(), base_src.lines().count());
        baseline
            .base_contents
            .insert("src/funcs.ts".into(), base_src.to_string());
        baseline.changed_hunks.insert(
            "src/funcs.ts".into(),
            vec![LineRange { start: 18, end: 20 }],
        );

        let diags = run_size(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
        assert!(
            diags.iter().any(|d| d.rule_id == "size/func-cyclomatic" && d.message.contains("legacyComplex")),
            "net cyclomatic increase in legacyComplex must fail; got {:?}",
            diags
        );
        assert!(
            !diags.iter().any(|d| d.message.contains("untouchedBig")),
            "untouched legacy big function must not be flagged"
        );
    }

    #[test]
    fn all_mode_checks_all_files_strictly_including_non_ast_text_files() {
        let cfg = SizeConfig::default();
        let files = vec![FileSnapshot {
            rel_path: "src/big.rs".into(),
            content: make_lines(605),
            line_count: 605,
        }];
        let diags = run_size(&cfg, &files, &HashMap::new(), None).unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].rule_id, "size/file-lines");
        assert_eq!(diags[0].file, "src/big.rs");
    }

    fn run_func_diff(cfg: &SizeConfig, base_src: &str, cur_src: &str, hunk: LineRange) -> Vec<Diagnostic> {
        let dir = TempDir::new().unwrap();
        let files = vec![FileSnapshot {
            rel_path: "src/ratchet.ts".into(),
            line_count: cur_src.lines().count(),
            content: cur_src.to_string(),
        }];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> =
            parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();
        let mut baseline = DiffBaseline::default();
        baseline.changed_files.insert("src/ratchet.ts".into());
        baseline.base_line_counts.insert("src/ratchet.ts".into(), base_src.lines().count());
        baseline.base_contents.insert("src/ratchet.ts".into(), base_src.to_string());
        baseline.changed_hunks.insert("src/ratchet.ts".into(), vec![hunk]);
        run_size(cfg, &files, &parsed_map, Some(&baseline)).unwrap()
    }

    #[test]
    fn diff_mode_legacy_func_small_growth_passes_and_excess_growth_fails() {
        let cfg = SizeConfig { max_func_lines: 6, legacy_func_growth_limit: 2, ..SizeConfig::default() };
        let base_src = "export function legacyLong() {\n  const a = 1;\n  const b = 2;\n  const c = 3;\n  const d = 4;\n  const e = 5;\n  return a + b + c + d + e;\n}\n";
        let small_growth = base_src.replace("  return ", "  const f = 6;\n  const g = 7;\n  return ");
        let excess_growth = base_src.replace("  return ", "  const f = 6;\n  const g = 7;\n  const h = 8;\n  return ");

        let ok = run_func_diff(&cfg, base_src, &small_growth, LineRange { start: 7, end: 9 });
        assert!(ok.is_empty(), "small growth (+2 <= +2) should pass; got {ok:?}");

        let fail = run_func_diff(&cfg, base_src, &excess_growth, LineRange { start: 7, end: 10 });
        assert!(
            fail.iter().any(|d| d.rule_id == "size/func-lines" && d.message.contains("legacyLong")),
            "excess growth (+3 > +2) should fail; got {fail:?}"
        );
    }

    #[test]
    fn diff_mode_legacy_complex_non_increasing_passes_and_exclude_globs_work() {
        let cfg = SizeConfig { max_cyclomatic: 3, exclude: vec!["gen/**".into(), "dead/**".into()], ..SizeConfig::default() };
        let base_src = "export function legacyComplex(x: number) {\n  if (x === 1) return 1;\n  if (x === 2) return 2;\n  if (x === 3) return 3;\n  return 0;\n}\n";
        let same_cc = base_src.replace("return 0;", "const out = 0;\n  return out;");
        let diags = run_func_diff(&cfg, base_src, &same_cc, LineRange { start: 5, end: 6 });
        assert!(diags.is_empty(), "non-increasing cyclomatic complexity should pass; got {diags:?}");

        let paths = vec!["gen/a.ts".into(), "src/b.ts".into()];
        let matches = collect_rule_matches(&cfg, &paths);
        assert_eq!(matches.len(), 2);
        assert_eq!((matches[0].glob.as_str(), matches[0].matched_files), ("gen/**", 1));
        assert_eq!((matches[1].glob.as_str(), matches[1].matched_files), ("dead/**", 0));
    }
}
