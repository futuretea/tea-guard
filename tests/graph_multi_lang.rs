mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn multi_language_graph_rules_detect_violations_and_pass_blind_spots() {
    let cfg_dir = TempDir::new().unwrap();

    // 1. TypeScript fixture repo
    let ts_repo = TempDir::new().unwrap();
    fs::write(
        ts_repo.path().join("tsconfig.json"),
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["./src/*"]}}}"#,
    )
    .unwrap();
    fs::write(
        ts_repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
graph:
  layer_stacks:
    - name: app
      layers:
        - name: db
          paths: ["src/db/**"]
        - name: ui
          paths: ["src/ui/**"]
  isolate:
    - name: domains
      pattern: "src/domains/*/**"
  no_cycles:
    - name: ts-cycles
      paths: ["src/**"]
  forbid_imports:
    - name: no-pgenum
      from: ["src/**"]
      to: ["drizzle-orm/pg-core"]
      symbols: ["pgEnum"]
"#,
    )
    .unwrap();
    fs::create_dir_all(ts_repo.path().join("src/db")).unwrap();
    fs::create_dir_all(ts_repo.path().join("src/ui")).unwrap();
    fs::create_dir_all(ts_repo.path().join("src/domains/a")).unwrap();
    fs::create_dir_all(ts_repo.path().join("src/domains/b")).unwrap();
    fs::write(
        ts_repo.path().join("src/db/repo.ts"),
        "import { view } from '@/ui/view';\nimport { pgEnum } from 'drizzle-orm/pg-core';\nimport * as all from 'lodash';\nconst p = './' + 'x';\nvoid import(p);\nexport const r = [view, pgEnum, all];\n",
    )
    .unwrap();
    fs::write(
        ts_repo.path().join("src/ui/view.ts"),
        "import { r } from '@/db/repo';\nexport const view = r;\n",
    )
    .unwrap();
    fs::write(
        ts_repo.path().join("src/domains/a/index.ts"),
        "import { b } from '@/domains/b/index';\nexport const a = b;\n",
    )
    .unwrap();
    fs::write(ts_repo.path().join("src/domains/b/index.ts"), "export const b = 1;\n").unwrap();

    let ts_out = common::run_cli(ts_repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(ts_out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&ts_out.stderr));
    let ts_json: serde_json::Value = serde_json::from_slice(&ts_out.stdout).unwrap();
    let ts_rules: Vec<&str> = ts_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(ts_rules.contains(&"graph/layer/app"), "ts_rules: {ts_rules:?}");
    assert!(ts_rules.contains(&"graph/isolate/domains"), "ts_rules: {ts_rules:?}");
    assert!(ts_rules.contains(&"graph/no-cycles"), "ts_rules: {ts_rules:?}");
    assert!(ts_rules.contains(&"graph/forbid/no-pgenum"), "ts_rules: {ts_rules:?}");
    assert!(ts_json["unresolved_import_count"].as_u64().unwrap() >= 1);

    // 2. Go fixture repo
    let go_repo = TempDir::new().unwrap();
    fs::write(go_repo.path().join("go.mod"), "module example.com/app\n\ngo 1.22\n").unwrap();
    fs::write(
        go_repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
graph:
  layer_stacks:
    - name: go-layers
      layers:
        - name: db
          paths: ["internal/db/**"]
        - name: api
          paths: ["internal/api/**"]
  isolate:
    - name: go-domains
      pattern: "internal/domains/*/**"
  no_cycles:
    - name: go-cycles
      paths: ["internal/**"]
  forbid_imports:
    - name: no-bad-ext
      from: ["internal/**"]
      to: ["github.com/banned/pkg"]
"#,
    )
    .unwrap();
    for d in ["internal/db", "internal/api", "internal/domains/a", "internal/domains/b"] {
        fs::create_dir_all(go_repo.path().join(d)).unwrap();
    }
    fs::write(
        go_repo.path().join("internal/db/db.go"),
        "package db\nimport (\n\t\"example.com/app/internal/api\"\n\t. \"example.com/app/internal/api\"\n\t\"github.com/banned/pkg\"\n)\nvar _ = api.X\nvar _ = pkg.Y\n",
    )
    .unwrap();
    fs::write(
        go_repo.path().join("internal/api/api.go"),
        "package api\nimport \"example.com/app/internal/db\"\nvar X = db.DB\n",
    )
    .unwrap();
    fs::write(
        go_repo.path().join("internal/domains/a/a.go"),
        "package a\nimport \"example.com/app/internal/domains/b\"\nvar _ = b.B\n",
    )
    .unwrap();
    fs::write(go_repo.path().join("internal/domains/b/b.go"), "package b\nvar B = 1\n").unwrap();

    let go_out = common::run_cli(go_repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(go_out.status.code(), Some(1));
    let go_json: serde_json::Value = serde_json::from_slice(&go_out.stdout).unwrap();
    let go_rules: Vec<&str> = go_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(go_rules.contains(&"graph/layer/go-layers"), "go_rules: {go_rules:?}");
    assert!(go_rules.contains(&"graph/isolate/go-domains"), "go_rules: {go_rules:?}");
    assert!(go_rules.contains(&"graph/no-cycles"), "go_rules: {go_rules:?}");
    assert!(go_rules.contains(&"graph/forbid/no-bad-ext"), "go_rules: {go_rules:?}");
    assert!(go_json["unresolved_import_count"].as_u64().unwrap() >= 1);

    // 3. Python fixture repo
    let py_repo = TempDir::new().unwrap();
    fs::write(
        py_repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
graph:
  layer_stacks:
    - name: py-layers
      layers:
        - name: core
          paths: ["pkg/core/**"]
        - name: web
          paths: ["pkg/web/**"]
  isolate:
    - name: py-domains
      pattern: "pkg/domains/*/**"
  no_cycles:
    - name: py-cycles
      paths: ["pkg/**"]
  forbid_imports:
    - name: no-secret
      from: ["pkg/**"]
      to: ["ext_lib"]
      symbols: ["secret_fn"]
"#,
    )
    .unwrap();
    for d in ["pkg/core", "pkg/web", "pkg/domains/alpha", "pkg/domains/beta"] {
        fs::create_dir_all(py_repo.path().join(d)).unwrap();
    }
    fs::write(
        py_repo.path().join("pkg/core/mod_a.py"),
        "from ..web.view import render\nfrom ext_lib import secret_fn\nfrom ext_lib import *\n__import__('dyn_' + 'x')\n",
    )
    .unwrap();
    fs::write(
        py_repo.path().join("pkg/web/view.py"),
        "from ..core.mod_a import render\n",
    )
    .unwrap();
    fs::write(
        py_repo.path().join("pkg/domains/alpha/svc.py"),
        "from ..beta.repo import fetch\n",
    )
    .unwrap();
    fs::write(
        py_repo.path().join("pkg/domains/beta/repo.py"),
        "def fetch():\n    return 1\n",
    )
    .unwrap();

    let py_out = common::run_cli(py_repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(py_out.status.code(), Some(1));
    let py_json: serde_json::Value = serde_json::from_slice(&py_out.stdout).unwrap();
    let py_rules: Vec<&str> = py_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(py_rules.contains(&"graph/layer/py-layers"), "py_rules: {py_rules:?}");
    assert!(py_rules.contains(&"graph/isolate/py-domains"), "py_rules: {py_rules:?}");
    assert!(py_rules.contains(&"graph/no-cycles"), "py_rules: {py_rules:?}");
    assert!(py_rules.contains(&"graph/forbid/no-secret"), "py_rules: {py_rules:?}");
    assert!(py_json["unresolved_import_count"].as_u64().unwrap() >= 2);
}

#[test]
fn go_auto_discovers_multiple_nested_go_mod_modules_without_go_work() {
    let cfg_dir = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
graph:
  layer_stacks:
    - name: desktop-layers
      scope: "desktop/**"
      layers:
        - name: ledger
          paths: ["desktop/internal/ledger/**"]
        - name: app
          paths: ["desktop/internal/app/**"]
    - name: server-layers
      scope: "server/**"
      layers:
        - name: store
          paths: ["server/internal/store/**"]
        - name: api
          paths: ["server/internal/api/**"]
"#,
    )
    .unwrap();
    for d in [
        "desktop/internal/ledger",
        "desktop/internal/app",
        "server/internal/store",
        "server/internal/api",
    ] {
        fs::create_dir_all(repo.path().join(d)).unwrap();
    }
    fs::write(repo.path().join("desktop/go.mod"), "module example.com/acme/desktop\n\ngo 1.24\n").unwrap();
    fs::write(repo.path().join("server/go.mod"), "module example.com/acme/server\n\ngo 1.24\n").unwrap();
    // Reverse layer import inside desktop/
    fs::write(
        repo.path().join("desktop/internal/ledger/l.go"),
        "package ledger\nimport _ \"example.com/acme/desktop/internal/app\"\n",
    )
    .unwrap();
    fs::write(repo.path().join("desktop/internal/app/a.go"), "package app\n").unwrap();
    // Reverse layer import inside server/
    fs::write(
        repo.path().join("server/internal/store/s.go"),
        "package store\nimport _ \"example.com/acme/server/internal/api\"\n",
    )
    .unwrap();
    fs::write(repo.path().join("server/internal/api/h.go"), "package api\n").unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rules: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(rules.contains(&"graph/layer/desktop-layers"), "rules: {rules:?}");
    assert!(rules.contains(&"graph/layer/server-layers"), "rules: {rules:?}");
}
