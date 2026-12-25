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
            all_of: vec![],
            unless_matching: None,
            within: PatternScope::File,
            mask_comments_and_strings: false,
            multiline: false,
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
            all_of: vec![],
            unless_matching: None,
            within: PatternScope::File,
            mask_comments_and_strings: false,
            multiline: false,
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

fn regex_rule(id: &str, paths: &[&str], regex: &str, mask: bool, multiline: bool) -> PatternRule {
    PatternRule {
        id: id.into(),
        paths: paths.iter().map(|s| (*s).into()).collect(),
        exclude: vec![],
        regex: Some(regex.into()),
        all_of: vec![],
        unless_matching: None,
        within: PatternScope::File,
        mask_comments_and_strings: mask,
        multiline,
        query: None,
        language: None,
        severity: Severity::Error,
        message: format!("rule {id}"),
        why: None,
        hint: None,
    }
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
            regex_rule("no-fixme", &["**/*.ts"], "FIXME", false, false),
            PatternRule {
                id: "no-eval".into(),
                paths: vec!["**/*.ts".into()],
                exclude: vec![],
                regex: None,
                all_of: vec![],
                unless_matching: None,
                within: PatternScope::File,
                mask_comments_and_strings: false,
                multiline: false,
                query: Some("(call_expression function: (identifier) @fn (#eq? @fn \"eval\")) @call".into()),
                language: Some("typescript".into()),
                severity: Severity::Error,
                message: "no eval".into(),
                why: None,
                hint: None,
            },
        ],
    };

    let mut baseline = DiffBaseline::default();
    baseline.changed_files.insert("src/del.ts".into());
    baseline.deletion_anchors.insert("src/del.ts".into(), vec![1, 5]);
    baseline
        .changed_hunks
        .insert("src/del.ts".into(), vec![LineRange { start: 8, end: 8 }]);

    let out = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
    assert!(out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-empty-catch" && d.line == 4));
    assert!(out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-eval" && d.line == 7));
    assert!(!out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-fixme"));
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
                regex: None, all_of: vec![], unless_matching: None, within: PatternScope::File,
                mask_comments_and_strings: false, multiline: false,
                query: Some("(call_expression function: (identifier) @fn (#eq? @fn \"eval\"))".into()),
                language: Some("typescript".into()), severity: Severity::Error, message: "no eval".into(),
                why: Some("security".into()), hint: None,
            },
            PatternRule {
                id: "no-z".into(), paths: vec!["**/*.ts".into()], exclude: vec!["src/old.ts".into()],
                regex: Some("const z".into()), all_of: vec![], unless_matching: None, within: PatternScope::File,
                mask_comments_and_strings: false, multiline: false, query: None, language: None,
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

const MASK_FIXTURES: &[(&str, &str, usize)] = &[
    ("a.ts", "// BAD_CALL comment 中文\nconst s = \"BAD_CALL\";\nconst ok = `safe ${keep(\"BAD_CALL\")}`;\nconst t = `prefix ${BAD_CALL(\"BAD_CALL\")} suffix`;\n", 4),
    ("a.go", "package p\n// BAD_CALL\nvar s = `BAD_CALL\nBAD_CALL`\nfunc f() { BAD_CALL() }\n", 5),
    ("a.py", "# BAD_CALL\ns = \"\"\"BAD_CALL\nBAD_CALL\"\"\"\nx = f\"hi {BAD_CALL('BAD_CALL')}\"\n", 4),
    ("a.rs", "/* BAD_CALL\nBAD_CALL */\nconst S: &str = r#\"BAD_CALL\"#;\nfn f() { BAD_CALL(); }\n", 4),
    ("A.java", "class A {\n  // BAD_CALL 中文\n  String s = \"\"\"\n    BAD_CALL\n  \"\"\";\n  void f() { BAD_CALL(); }\n}\n", 6),
    ("A.kt", "// BAD_CALL\nval a = \"BAD_CALL\"\nval b = \"hi ${BAD_CALL()}\"\n", 3),
    ("A.scala", "object A {\n  // BAD_CALL\n  val a = \"BAD_CALL\"\n  val b = s\"hi ${BAD_CALL()}\"\n}\n", 4),
    ("a.swift", "// BAD_CALL\nlet a = \"BAD_CALL\"\nlet b = \"hi \\(BAD_CALL())\"\n", 3),
    ("a.php", "<?php\n// BAD_CALL\n$a = 'BAD_CALL';\n$b = \"BAD_CALL {$obj->BAD_CALL()}\";\n", 4),
    ("a.rb", "# BAD_CALL\na = 'BAD_CALL'\nb = \"hi #{BAD_CALL()}\"\n", 3),
    ("A.cs", "class A {\n  // BAD_CALL\n  string a = @\"BAD_CALL\";\n  string b = $\"hi {BAD_CALL()}\";\n}\n", 4),
    ("a.c", "/* BAD_CALL */\nconst char *s = \"BAD_CALL\";\nvoid f(void) { BAD_CALL(); }\n", 3),
    ("a.cpp", "// BAD_CALL\nconst char *s = R\"(BAD_CALL)\";\nvoid f() { BAD_CALL(); }\n", 3),
    ("a.lua", "-- BAD_CALL\nlocal s = [[BAD_CALL]]\nBAD_CALL()\n", 3),
];

#[test]
fn mask_comments_and_strings_hides_literals_preserves_interpolations_and_line_numbers_across_13_languages() {
    let dir = TempDir::new().unwrap();
    let files: Vec<FileSnapshot> = MASK_FIXTURES
        .iter()
        .map(|(path, src, _)| FileSnapshot {
            rel_path: (*path).into(),
            line_count: src.lines().count(),
            content: (*src).into(),
        })
        .collect();
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> =
        parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let cfg = PatternConfig {
        presets: vec![],
        rules: vec![regex_rule("no-bad-call", &["**"], "BAD_CALL", true, false)],
    };

    let out = run_pattern(&cfg, &files, &parsed_map, None).unwrap();
    for (path, _, expected_line) in MASK_FIXTURES {
        let hits: Vec<usize> = out
            .diagnostics
            .iter()
            .filter(|d| d.file == *path)
            .map(|d| d.line)
            .collect();
        assert_eq!(
            hits,
            vec![*expected_line],
            "unexpected masked hits for {path}: got {hits:?}, expected [{expected_line}]"
        );
    }
}

#[test]
fn multiline_masked_regex_matches_across_lines_and_respects_diff_hunks() {
    let dir = TempDir::new().unwrap();
    let src = concat!(
        "class Repo {\n",
        "  // legacy untouched multiline call:\n",
        "  void oldCall() {\n",
        "    rawQuery(\n",
        "      \"SELECT 1\"\n",
        "    );\n",
        "  }\n",
        "  // rawQuery(\n",
        "  //   \"inside comment\"\n",
        "  // );\n",
        "  void newCall() {\n",
        "    rawQuery(\n",
        "      \"SELECT 2\"\n",
        "    );\n",
        "  }\n",
        "}\n",
    );
    let files = vec![FileSnapshot {
        rel_path: "Repo.java".into(),
        line_count: src.lines().count(),
        content: src.into(),
    }];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> =
        parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let cfg = PatternConfig {
        presets: vec![],
        rules: vec![PatternRule {
            id: "no-raw-query".into(),
            paths: vec!["**/*.java".into()],
            exclude: vec![],
            regex: Some(r"^\s*rawQuery\s*\(\s*\)\s*;$".into()),
            all_of: vec![],
            unless_matching: None,
            within: PatternScope::File,
            mask_comments_and_strings: true,
            multiline: true,
            query: None,
            language: None,
            severity: Severity::Error,
            message: "Do not call rawQuery".into(),
            why: None,
            hint: None,
        }],
    };

    // Full scan: lines 4 and 12 match; comment on lines 8..=10 is masked.
    let full = run_pattern(&cfg, &files, &parsed_map, None).unwrap();
    let full_lines: Vec<usize> = full.diagnostics.iter().map(|d| d.line).collect();
    assert_eq!(full_lines, vec![4, 12]);

    // Diff mode: only line 13 (inside lines 12..=14) changed -> only line 12 reported.
    let mut baseline = DiffBaseline::default();
    baseline.changed_files.insert("Repo.java".into());
    baseline
        .changed_hunks
        .insert("Repo.java".into(), vec![LineRange { start: 13, end: 13 }]);
    let diff = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
    let diff_lines: Vec<usize> = diff.diagnostics.iter().map(|d| d.line).collect();
    assert_eq!(diff_lines, vec![12]);
}

#[test]
fn no_bare_todo_preset_runs_on_rust_and_go_and_allows_linked_or_string_literals() {
    let dir = TempDir::new().unwrap();
    let rs_src = "const S: &str = \"TODO: string literal\";\n// TODO: bare rust\n// FIXME(#42): linked\nfn f() {}\n";
    let go_src = "package p\n// HACK: bare go\n// TODO(PROJ-9): tracked\n// TODO: see https://example.com/1\nfunc f() {}\n";
    let files = vec![
        FileSnapshot { rel_path: "src/a.rs".into(), content: rs_src.into(), line_count: rs_src.lines().count() },
        FileSnapshot { rel_path: "pkg/b.go".into(), content: go_src.into(), line_count: go_src.lines().count() },
    ];
    let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    let parsed_map: HashMap<&str, &ParsedFile> = parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

    let cfg = PatternConfig {
        presets: vec!["no-bare-todo".into()],
        rules: vec![],
    };
    let out = run_pattern(&cfg, &files, &parsed_map, None).unwrap();
    let mut hits: Vec<(&str, usize)> = out.diagnostics.iter().map(|d| (d.file.as_str(), d.line)).collect();
    hits.sort();
    assert_eq!(hits, vec![("pkg/b.go", 2), ("src/a.rs", 2)], "got: {:?}", out.diagnostics);
    assert!(out.diagnostics.iter().all(|d| d.rule_id == "pattern/no-bare-todo"));
}
