use super::*;
use crate::config::{LanguagesConfig, PatternRule};
use crate::lang::{parse_all, ResolverContext};
use crate::model::{LineRange, Severity};
use tempfile::TempDir;

#[test]
fn invalid_custom_tree_sitter_query_returns_config_error() {
    let cfg = PatternConfig {
        presets: vec![],
        rules: vec![PatternRule {
            id: "bad-query".into(),
            paths: vec!["**/*.ts".into()],
            exclude: vec![],
            regex: None,
            query: Some("(not_a_real_node_kind_xyz @hit".into()),
            language: Some("typescript".into()),
            severity: Severity::Error,
            message: "bad".into(),
            why: None,
            hint: None,
        }],
    };
    let err = run_pattern(&cfg, &[], &HashMap::new(), None);
    assert!(matches!(err, Err(AppError::Config(_))));
}

#[test]
fn presets_and_regex_detect_violations_and_respect_diff_hunks() {
    let dir = TempDir::new().unwrap();
    let src = r#"describe.only("suite", () => {
  it("checks error", () => {
    try {
      expect(() => run()).toThrow();
    } catch (e) {}
  });
});
// legacy untouched line below
expect(() => oldRun()).toThrow();
"#;
    let files = vec![FileSnapshot {
        rel_path: "src/app.test.ts".into(),
        line_count: src.lines().count(),
        content: src.to_string(),
    }];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> =
        parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let cfg = PatternConfig {
        presets: vec![
            "no-bare-to-throw".into(),
            "no-empty-catch".into(),
            "no-only-tests".into(),
        ],
        rules: vec![PatternRule {
            id: "no-todo".into(),
            paths: vec!["**/*.ts".into()],
            exclude: vec![],
            regex: Some("FIXME".into()),
            query: None,
            language: None,
            severity: Severity::Warn,
            message: "no FIXME".into(),
            why: None,
            hint: None,
        }],
    };

    let mut baseline = DiffBaseline::default();
    baseline.changed_files.insert("src/app.test.ts".into());
    baseline
        .changed_hunks
        .insert("src/app.test.ts".into(), vec![LineRange { start: 1, end: 6 }]);

    let out = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
    let rule_ids: Vec<&str> = out.diagnostics.iter().map(|d| d.rule_id.as_str()).collect();
    assert!(rule_ids.contains(&"pattern/no-only-tests"), "got {:?}", out.diagnostics);
    assert!(rule_ids.contains(&"pattern/no-bare-to-throw"), "got {:?}", out.diagnostics);
    assert!(rule_ids.contains(&"pattern/no-empty-catch"), "got {:?}", out.diagnostics);
    assert!(
        !out.diagnostics.iter().any(|d| d.line == 9),
        "untouched legacy line 9 must not be flagged in diff mode"
    );
}

#[test]
fn multiline_ast_overlap_and_pure_deletion_inside_catch_block_detected_without_regex_false_positive() {
    let dir = TempDir::new().unwrap();
    let src = concat!(
        "// FIXME legacy untouched line 1\n",
        "try {\n",
        "  work();\n",
        "} catch (e) {\n",
        "  // removed body line below\n",
        "}\n",
        "eval(\n",
        "  'multi-line-arg'\n",
        ");\n",
    );
    let files = vec![FileSnapshot {
        rel_path: "src/del.ts".into(),
        line_count: src.lines().count(),
        content: src.to_string(),
    }];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> =
        parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let cfg = PatternConfig {
        presets: vec!["no-empty-catch".into()],
        rules: vec![
            PatternRule {
                id: "no-fixme".into(),
                paths: vec!["**/*.ts".into()],
                exclude: vec![],
                regex: Some("FIXME".into()),
                query: None,
                language: None,
                severity: Severity::Error,
                message: "no FIXME".into(),
                why: None,
                hint: None,
            },
            PatternRule {
                id: "no-eval".into(),
                paths: vec!["**/*.ts".into()],
                exclude: vec![],
                regex: None,
                query: Some("(call_expression function: (identifier) @fn (#eq? @fn \"eval\")) @call".into()),
                language: Some("typescript".into()),
                severity: Severity::Error,
                message: "no eval".into(),
                why: None,
                hint: None,
            },
        ],
    };

    // Simulate: deletion anchor at line 1 (next to untouched FIXME) and line 5 (inside catch lines 4..=6),
    // plus edited line 8 (inside multi-line eval call lines 7..=9).
    let mut baseline = DiffBaseline::default();
    baseline.changed_files.insert("src/del.ts".into());
    baseline.deletion_anchors.insert("src/del.ts".into(), vec![1, 5]);
    baseline
        .changed_hunks
        .insert("src/del.ts".into(), vec![LineRange { start: 8, end: 8 }]);

    let out = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
    assert!(
        out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-empty-catch" && d.line == 4),
        "deleting body inside catch block must trigger no-empty-catch; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-eval" && d.line == 7),
        "editing inner line of multi-line AST capture must trigger query rule; got {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-fixme"),
        "deletion anchor at line 1 must not false-trigger untouched regex line; got {:?}",
        out.diagnostics
    );
}

#[test]
fn repo_wide_ignore_directives_and_invalid_ignore_error() {
    let dir = TempDir::new().unwrap();
    let ts_src = concat!(
        "// tea-guard:ignore size/file-lines -- legacy generated header\n",
        "import { a } from \"./a\";\n",
        "// tea-guard:ignore graph/layer-stack -- intentional bridge\n",
        "import { b } from \"./b\";\n",
        "const x = 1; // tea-guard:ignore pattern/custom -- inline allow\n",
        "// tea-guard:ignore pattern/no-reason\n",
    );
    let rs_src = "// tea-guard:ignore size/file-lines -- rust file header\nfn main() {}\n";
    let files = vec![
        FileSnapshot {
            rel_path: "src/a.ts".into(),
            line_count: ts_src.lines().count(),
            content: ts_src.to_string(),
        },
        FileSnapshot {
            rel_path: "src/main.rs".into(),
            line_count: rs_src.lines().count(),
            content: rs_src.to_string(),
        },
    ];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> =
        parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let (ignores, errs) = collect_ignores(&files, &parsed_map);
    assert!(ignores
        .iter()
        .any(|i| i.file == "src/a.ts" && i.rule_id == "size/file-lines" && i.target_line.is_none()));
    assert!(ignores
        .iter()
        .any(|i| i.file == "src/a.ts" && i.rule_id == "graph/layer-stack" && i.target_line == Some(4)));
    assert!(ignores
        .iter()
        .any(|i| i.file == "src/a.ts" && i.rule_id == "pattern/custom" && i.target_line == Some(5)));
    assert!(ignores
        .iter()
        .any(|i| i.file == "src/main.rs" && i.rule_id == "size/file-lines" && i.target_line.is_none()));
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].rule_id, "meta/invalid-ignore");
    assert!(!errs[0].suppressible);
}

#[test]
fn custom_query_tsx_dedup_python_empty_except_and_rule_matches() {
    let dir = TempDir::new().unwrap();
    let tsx = "const a = eval('1'); eval('2');\nexpect(fn).not.toThrow();\nexpect(fn).toThrow('boom');\n";
    let py = "try:\n    work()\nexcept ValueError:\n    pass\ntry:\n    work()\nexcept KeyError:\n    ...\ntry:\n    work()\nexcept RuntimeError:\n    log()\n";
    let untouched = "// tea-guard:ignore graph/layer-stack -- untouched file keep\nconst z = 1;\n// tea-guard:ignore bad\n";
    let files = vec![
        FileSnapshot { rel_path: "src/view.tsx".into(), line_count: tsx.lines().count(), content: tsx.into() },
        FileSnapshot { rel_path: "src/job.py".into(), line_count: py.lines().count(), content: py.into() },
        FileSnapshot { rel_path: "src/old.ts".into(), line_count: untouched.lines().count(), content: untouched.into() },
    ];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> = parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let cfg = PatternConfig {
        presets: vec!["no-bare-to-throw".into(), "no-empty-catch".into()],
        rules: vec![
            PatternRule {
                id: "no-eval".into(), paths: vec!["src/**/*.tsx".into(), "legacy/**".into()], exclude: vec![],
                regex: None, query: Some("(call_expression function: (identifier) @fn (#eq? @fn \"eval\"))".into()),
                language: Some("typescript".into()), severity: Severity::Error, message: "no eval".into(),
                why: Some("security".into()), hint: None,
            },
            PatternRule {
                id: "no-z".into(), paths: vec!["**/*.ts".into()], exclude: vec!["src/old.ts".into()],
                regex: Some("const z".into()), query: None, language: None,
                severity: Severity::Warn, message: "no z".into(), why: None, hint: None,
            },
        ],
    };

    let mut baseline = DiffBaseline::default();
    baseline.added_files.insert("src/view.tsx".into());
    baseline.changed_files.insert("src/view.tsx".into());
    baseline.added_files.insert("src/job.py".into());
    baseline.changed_files.insert("src/job.py".into());

    let out = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
    assert_eq!(out.diagnostics.iter().filter(|d| d.rule_id == "pattern/no-eval" && d.line == 1).count(), 1);
    assert!(!out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-bare-to-throw"));
    let py_lines: Vec<usize> = out.diagnostics.iter()
        .filter(|d| d.file == "src/job.py" && d.rule_id == "pattern/no-empty-catch")
        .map(|d| d.line).collect();
    assert_eq!(py_lines, vec![3, 7]);
    assert!(out.ignores.iter().any(|i| i.file == "src/old.ts" && i.rule_id == "graph/layer-stack" && i.target_line.is_none()));
    assert!(out.diagnostics.iter().any(|d| d.file == "src/old.ts" && d.rule_id == "meta/invalid-ignore" && !d.suppressible));

    let paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
    let counts = collect_rule_matches(&cfg, &paths);
    assert_eq!(counts.iter().find(|c| c.glob == "src/**/*.tsx").unwrap().matched_files, 1);
    assert_eq!(counts.iter().find(|c| c.glob == "legacy/**").unwrap().matched_files, 0);
    assert_eq!(counts.iter().find(|c| c.glob == "**/*.ts").unwrap().matched_files, 0);
}
