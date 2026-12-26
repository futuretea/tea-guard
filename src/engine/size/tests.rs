use super::*;
use crate::config::{LanguagesConfig, SizeOverride};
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
fn parallel_history_requires_two_included_sources() {
    let cfg = SizeConfig {
        exclude_tests: true,
        exclude: vec!["gen/**".into()],
        ..SizeConfig::default()
    };
    let exclude = build_exclude_set(&cfg.exclude).unwrap();
    let mut base = DiffBaseline::default();
    assert!(!has_parallel_history(&cfg, &exclude, None));
    for path in ["README.md", "guide.md", "gen/a.ts", "b.test.ts", "src/a.ts"] {
        base.changed_files.insert(path.into());
        base.base_contents.insert(path.into(), String::new());
        assert!(!has_parallel_history(&cfg, &exclude, Some(&base)), "{path}");
    }
    base.changed_files.insert("src/b.go".into());
    base.base_contents.insert("src/b.go".into(), String::new());
    assert!(has_parallel_history(&cfg, &exclude, Some(&base)));
}

#[test]
fn diff_ratchets_use_per_file_history_and_preserve_input_order() {
    let cfg = SizeConfig {
        max_file_lines: 2,
        max_func_lines: 2,
        max_cyclomatic: 1,
        ..SizeConfig::default()
    };
    let current = "function run() {\n  if (ready) return;\n}\n";
    let mut baseline = DiffBaseline::default();
    let mut files = Vec::new();
    for (path, previous) in [
        ("z.ts", "function run() {}\n"),
        ("legacy.ts", "function run() {\n  if (old) return;\n}\n"),
        ("a.ts", "function run() { return; }\n"),
    ] {
        files.push(FileSnapshot {
            rel_path: path.into(),
            content: current.into(),
            line_count: current.lines().count(),
        });
        baseline.changed_files.insert(path.into());
        baseline.changed_hunks.insert(path.into(), vec![LineRange { start: 2, end: 2 }]);
        baseline.base_line_counts.insert(path.into(), previous.lines().count());
        baseline.base_contents.insert(path.into(), previous.into());
    }
    let parsed = parse_all(&files, &ResolverContext::default());
    let parsed_map = parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();
    let diags = run_size(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
    let findings: Vec<_> = diags.iter().map(|d| (d.file.as_str(), d.rule_id.as_str())).collect();
    assert_eq!(findings, [
        ("z.ts", "size/file-lines"),
        ("z.ts", "size/func-lines"),
        ("z.ts", "size/func-cyclomatic"),
        ("a.ts", "size/file-lines"),
        ("a.ts", "size/func-lines"),
        ("a.ts", "size/func-cyclomatic"),
    ]);
    assert!(diags.iter().all(|d| d.message.contains("crossed limit")));
}

#[test]
fn diff_function_warnings_keep_occurrences_after_in_limit_methods() {
    let cfg = SizeConfig {
        warn_func_lines: Some(2),
        warn_cyclomatic: Some(1),
        ..SizeConfig::default()
    };
    let base = "class A { run() {} }\nclass B { run() {} }\nclass C { run() {} }";
    let current = "class A { run() {} }\nclass B { run() { if (ok) return; } }\nclass C { run() {\n  return;\n} }";
    let diags = run_func_diff(&cfg, base, current, LineRange { start: 1, end: 5 });
    assert_eq!(diags.len(), 2);
    for diag in &diags {
        assert_eq!(diag.severity, Severity::Warn);
        assert!(diag.message.contains("crossed limit"));
    }
    assert_eq!(diags[0].rule_id, "size/func-cyclomatic");
    assert_eq!(diags[0].fingerprint_key.as_deref(), Some("fn:run#1:warn"));
    assert_eq!(diags[1].rule_id, "size/func-lines");
    assert_eq!(diags[1].fingerprint_key.as_deref(), Some("fn:run#2:warn"));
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

#[test]
fn stale_overrides_skip_mixed_tightening_and_exclude_tests_masks_test_overrides() {
    let cfg = SizeConfig {
        max_file_lines: 600,
        max_func_lines: 80,
        exclude_tests: true,
        overrides: vec![
            SizeOverride {
                paths: vec!["src/mixed.ts".into()],
                max_file_lines: Some(300),
                max_func_lines: Some(120),
                ..Default::default()
            },
            SizeOverride {
                paths: vec!["src/stale.ts".into()],
                max_file_lines: Some(900),
                ..Default::default()
            },
            SizeOverride {
                paths: vec!["tests/**".into()],
                max_file_lines: Some(1500),
                ..Default::default()
            },
        ],
        ..SizeConfig::default()
    };
    let files = vec![
        FileSnapshot { rel_path: "src/mixed.ts".into(), content: "export const a = 1;\n".into(), line_count: 1 },
        FileSnapshot { rel_path: "src/stale.ts".into(), content: "export const b = 1;\n".into(), line_count: 1 },
        FileSnapshot { rel_path: "tests/a.spec.ts".into(), content: "export const c = 1;\n".into(), line_count: 1 },
    ];
    let stale = collect_stale_overrides(&cfg, &files, &HashMap::new());
    assert_eq!(stale.len(), 1, "only pure relaxing override should be stale: {stale:?}");
    assert_eq!(stale[0].target, "src/stale.ts");

    let paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    let matches = collect_rule_matches(&cfg, &paths);
    let test_ov = matches.iter().find(|m| m.glob == "tests/**").unwrap();
    assert_eq!(test_ov.matched_files, 0, "exclude_tests should make tests/** override a zombie");
}

#[test]
fn dual_thresholds_emit_warn_with_distinct_fingerprint_and_error_without_duplicate() {
    use crate::model::assign_fingerprints;

    let cfg = SizeConfig {
        warn_file_lines: Some(10),
        max_file_lines: 20,
        warn_func_lines: Some(4),
        max_func_lines: 8,
        warn_cyclomatic: Some(2),
        max_cyclomatic: 4,
        ..SizeConfig::default()
    };

    // 1. 15 lines -> Warn only; 25 lines -> Error only, with distinct fingerprint from Warn
    let f_warn = vec![FileSnapshot { rel_path: "src/a.rs".into(), content: make_lines(15), line_count: 15 }];
    let mut d_warn = run_size(&cfg, &f_warn, &HashMap::new(), None).unwrap();
    assign_fingerprints(&mut d_warn);
    assert_eq!(d_warn.len(), 1);
    assert_eq!(d_warn[0].rule_id, "size/file-lines");
    assert_eq!(d_warn[0].severity, Severity::Warn);

    let f_err = vec![FileSnapshot { rel_path: "src/a.rs".into(), content: make_lines(25), line_count: 25 }];
    let mut d_err = run_size(&cfg, &f_err, &HashMap::new(), None).unwrap();
    assign_fingerprints(&mut d_err);
    assert_eq!(d_err.len(), 1, "should not emit duplicate warn when error fires: {d_err:?}");
    assert_eq!(d_err[0].severity, Severity::Error);
    assert_ne!(
        d_warn[0].fingerprint, d_err[0].fingerprint,
        "Warn and Error fingerprints must differ so baselined Warn never masks upgraded Error"
    );

    // 2. Function warn_func_lines & warn_cyclomatic
    let src = "export function mid(x: number) {\n  if (x === 1) return 1;\n  if (x === 2) return 2;\n  const y = x + 1;\n  return y;\n}\n";
    let dir = TempDir::new().unwrap();
    let files = vec![FileSnapshot {
        rel_path: "src/fn.ts".into(),
        line_count: src.lines().count(),
        content: src.to_string(),
    }];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> = parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();
    let f_diags = run_size(&cfg, &files, &parsed_map, None).unwrap();
    assert!(f_diags.iter().any(|d| d.rule_id == "size/func-lines" && d.severity == Severity::Warn));
    assert!(f_diags.iter().any(|d| d.rule_id == "size/func-cyclomatic" && d.severity == Severity::Warn));
}

#[test]
fn size_skips_non_source_data_and_doc_files() {
    let cfg = SizeConfig {
        max_file_lines: 10,
        ..SizeConfig::default()
    };
    let files = vec![
        FileSnapshot {
            rel_path: "locales/en.json".into(),
            content: make_lines(50),
            line_count: 50,
        },
        FileSnapshot {
            rel_path: "docs/guide.md".into(),
            content: make_lines(50),
            line_count: 50,
        },
        FileSnapshot {
            rel_path: "testdata/fixture.golden".into(),
            content: make_lines(50),
            line_count: 50,
        },
        FileSnapshot {
            rel_path: "src/big.go".into(),
            content: make_lines(15),
            line_count: 15,
        },
    ];
    let diags = run_size(&cfg, &files, &HashMap::new(), None).unwrap();
    assert_eq!(diags.len(), 1, "only source files should trigger size/file-lines: {diags:?}");
    assert_eq!(diags[0].file, "src/big.go");
}
