mod common;

use std::fs;
use std::time::Instant;
use tempfile::TempDir;

fn extract_sorted_fingerprints(stdout: &[u8]) -> Vec<(String, String, String)> {
    let json: serde_json::Value = serde_json::from_slice(stdout).expect("valid JSON check report");
    let mut items: Vec<(String, String, String)> = json["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .map(|d| {
            (
                d["rule_id"].as_str().unwrap_or("").to_string(),
                d["file"].as_str().unwrap_or("").to_string(),
                d["fingerprint"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    items.sort();
    items
}

#[test]
fn crlf_and_comment_blank_line_insertion_preserve_fingerprints_and_clone_hashes() {
    let cfg_dir = TempDir::new().unwrap();
    let base_yaml = r#"
version: 1
extends_defaults: false
size:
  enabled: true
  max_file_lines: 500
  max_func_lines: 5
  max_cyclomatic: 15
clones:
  enabled: true
  min_nodes: 20
  min_lines: 5
pattern:
  presets: ["no-empty-catch", "no-bare-to-throw"]
  rules:
    - id: no-raw-eval
      paths: ["src/**"]
      regex: "\\beval\\("
      mask_comments_and_strings: true
      message: "Avoid eval"
"#;

    let src_a = concat!(
        "export function alpha(xs: number[], lim: number) {\n",
        "  let acc = 0;\n",
        "  for (let i = 0; i < xs.length; i++) {\n",
        "    const v = xs[i];\n",
        "    if (v > lim && v < 99) {\n",
        "      acc += v * 2;\n",
        "    } else {\n",
        "      acc += v;\n",
        "    }\n",
        "  }\n",
        "  try { eval('1'); } catch (e) {}\n",
        "  return acc;\n",
        "}\n",
    );
    let src_b = concat!(
        "export function beta(ys: number[], cap: number) {\n",
        "  let sum = 0;\n",
        "  for (let k = 0; k < ys.length; k++) {\n",
        "    const n = ys[k];\n",
        "    if (n > cap && n < 50) {\n",
        "      sum += n * 3;\n",
        "    } else {\n",
        "      sum += n;\n",
        "    }\n",
        "  }\n",
        "  try { eval('2'); } catch (err) {}\n",
        "  return sum;\n",
        "}\n",
    );

    // 1. LF baseline
    let lf_repo = TempDir::new().unwrap();
    fs::create_dir_all(lf_repo.path().join("src")).unwrap();
    fs::write(lf_repo.path().join("tea-guard.yaml"), base_yaml).unwrap();
    fs::write(lf_repo.path().join("src/a.ts"), src_a).unwrap();
    fs::write(lf_repo.path().join("src/b.ts"), src_b).unwrap();
    let lf_out = common::run_cli(lf_repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(lf_out.status.code(), Some(1));
    let lf_fps = extract_sorted_fingerprints(&lf_out.stdout);
    assert!(!lf_fps.is_empty());

    // 2. CRLF variant must produce identical rule IDs, files, and fingerprints
    let crlf_repo = TempDir::new().unwrap();
    fs::create_dir_all(crlf_repo.path().join("src")).unwrap();
    fs::write(crlf_repo.path().join("tea-guard.yaml"), base_yaml.replace('\n', "\r\n")).unwrap();
    fs::write(crlf_repo.path().join("src/a.ts"), src_a.replace('\n', "\r\n")).unwrap();
    fs::write(crlf_repo.path().join("src/b.ts"), src_b.replace('\n', "\r\n")).unwrap();
    let crlf_out = common::run_cli(crlf_repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(crlf_out.status.code(), Some(1));
    assert_eq!(
        extract_sorted_fingerprints(&crlf_out.stdout),
        lf_fps,
        "CRLF line endings must not alter diagnostic fingerprints"
    );

    // 3. Leading comments & blank lines shift line numbers without altering fingerprints
    let shifted_repo = TempDir::new().unwrap();
    fs::create_dir_all(shifted_repo.path().join("src")).unwrap();
    fs::write(shifted_repo.path().join("tea-guard.yaml"), base_yaml).unwrap();
    let header = "// header comment 1\n\n/* block comment */\n\n";
    fs::write(shifted_repo.path().join("src/a.ts"), format!("{header}{src_a}")).unwrap();
    fs::write(shifted_repo.path().join("src/b.ts"), format!("{header}{src_b}")).unwrap();
    let shifted_out = common::run_cli(shifted_repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(shifted_out.status.code(), Some(1));
    assert_eq!(
        extract_sorted_fingerprints(&shifted_out.stdout),
        lf_fps,
        "leading comments/blank lines must preserve line-independent fingerprints and clone hashes"
    );
}

#[test]
fn clone_hashing_distinguishes_operators_while_normalizing_identifiers_and_literals() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
clones:
  enabled: true
  min_nodes: 20
  min_lines: 5
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    // Same structure, DIFFERENT operator (`*` vs `/`) -> must NOT collide as clone!
    fs::write(
        repo.path().join("src/mul.ts"),
        r#"
export function mulScore(xs: number[], lim: number) {
  let acc = 0;
  for (let i = 0; i < xs.length; i++) {
    const v = xs[i];
    if (v > lim && v < 100) {
      acc += v * 2;
    } else {
      acc += v;
    }
  }
  return acc;
}
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("src/div.ts"),
        r#"
export function divScore(ys: number[], cap: number) {
  let sum = 0;
  for (let j = 0; j < ys.length; j++) {
    const u = ys[j];
    if (u > cap && u < 100) {
      sum += u / 2;
    } else {
      sum += u;
    }
  }
  return sum;
}
"#,
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0), "different operators must not falsely collide as clones");
}

#[test]
fn pathological_deep_wide_and_malformed_inputs_never_panic_or_stall() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: true
clones:
  enabled: true
  min_nodes: 20
  min_lines: 5
pattern:
  presets: ["no-empty-catch", "no-bare-todo"]
  rules:
    - id: scoped-combo
      paths: ["src/**"]
      within: function
      all_of: ["\\balpha\\(", "\\bbeta\\("]
      unless_matching: "\\bguard\\("
      mask_comments_and_strings: true
      message: "Scoped combo"
docs:
  paths: ["README.md"]
  check_unrendered_bold: true
sql:
  dialect: postgresql
  preset: safe
  paths: ["migrations/*.sql"]
openapi:
  paths: ["api/*.yaml"]
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::create_dir_all(repo.path().join("migrations")).unwrap();
    fs::create_dir_all(repo.path().join("api")).unwrap();

    // 1. Deeply nested TypeScript blocks + wide call args (depth 80, 220 args)
    let depth = 80usize;
    let mut deep_ts = String::from("export function deep(x: number) {\n");
    for _ in 0..depth {
        deep_ts.push_str("if (x > 0) { ");
    }
    deep_ts.push_str("x += 1;");
    for _ in 0..depth {
        deep_ts.push_str(" }");
    }
    deep_ts.push_str("\nconst wide = fn(");
    let args: Vec<String> = (0..220).map(|i| format!("a{i}")).collect();
    deep_ts.push_str(&args.join(", "));
    deep_ts.push_str(");\nreturn x + wide;\n}\n");
    fs::write(repo.path().join("src/deep.ts"), &deep_ts).unwrap();

    // 2. Malformed / unclosed syntax & comments in TS, Go, Python, Rust
    fs::write(
        repo.path().join("src/broken.ts"),
        "export function oops(a: { /* unclosed comment\nconst s = \"unclosed string\n(((((((\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/broken.go"),
        "package main\nfunc bad( { if true { /* unclosed\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/broken.py"),
        "def broken(:\n    \"\"\"unclosed docstring\n    if (((((((1:\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/broken.rs"),
        "fn broken() { let s = r###\"unclosed; {{{{{{\n",
    )
    .unwrap();

    // 3. Cyclic OpenAPI $ref + weird SQL + dense markdown
    fs::write(
        repo.path().join("api/cyclic.yaml"),
        concat!(
            "openapi: 3.0.3\ninfo:\n  title: Cyclic\n  version: 1.0.0\n",
            "paths:\n  /a:\n    get:\n      responses:\n        '200':\n          description: ok\n",
            "          content:\n            application/json:\n              schema:\n                $ref: '#/components/schemas/Node'\n",
            "components:\n  schemas:\n    Node:\n      $ref: '#/components/schemas/Node'\n",
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("migrations/001.sql"),
        "DO $$ BEGIN PERFORM 1; END $$;\nSELECT 1; -- malformed ((((\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("README.md"),
        format!("# Stress\n{}\n", "**bold（中文）**测试 ".repeat(200)),
    )
    .unwrap();

    let start = Instant::now();
    let check_out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    let elapsed = start.elapsed();
    assert!(
        matches!(check_out.status.code(), Some(0 | 1)),
        "pathological inputs must not panic or exit 2: code={:?} stderr={}",
        check_out.status.code(),
        String::from_utf8_lossy(&check_out.stderr)
    );
    let _: serde_json::Value = serde_json::from_slice(&check_out.stdout).expect("valid JSON");
    assert!(
        elapsed.as_secs() < 15,
        "pathological check took too long: {elapsed:?}"
    );

    let rep_out = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep_out.status.code(), Some(0));
    let _: serde_json::Value = serde_json::from_slice(&rep_out.stdout).expect("valid JSON report");
}
