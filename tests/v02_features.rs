mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn rust_adapter_enforces_layers_functions_and_inline_ignores() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/model")).unwrap();
    fs::create_dir_all(repo.path().join("src/engine")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
graph:
  layer_stacks:
    - name: rust-layers
      scope: "src/**"
      exclude: ["src/lib.rs"]
      layers:
        - name: model
          paths: ["src/model/**"]
        - name: engine
          paths: ["src/engine/**"]
size:
  max_func_lines: 5
  max_cyclomatic: 3
"#,
    )
    .unwrap();
    fs::write(repo.path().join("src/lib.rs"), "pub mod model;\npub mod engine;\n").unwrap();
    fs::write(
        repo.path().join("src/engine/mod.rs"),
        "pub fn helper() -> usize { 1 }\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/model/mod.rs"),
        r#"
use crate::engine::helper;

pub fn too_complex(a: bool, b: bool, c: bool) -> usize {
    if a && b || c {
        helper()
    } else {
        0
    }
}
"#,
    )
    .unwrap();
    common::git_commit_all(repo.path(), "feat: rust sample");

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("graph/layer/rust-layers src/model/mod.rs"), "stdout: {stdout}");
    assert!(stdout.contains("size/func-lines src/model/mod.rs"), "stdout: {stdout}");
    assert!(stdout.contains("size/func-cyclomatic src/model/mod.rs"), "stdout: {stdout}");

    // Inline ignore directives work in Rust // comments
    fs::write(
        repo.path().join("src/model/mod.rs"),
        "// tea-guard:ignore graph/layer/rust-layers -- temporary bridge\nuse crate::engine::helper;\npub fn ok() -> usize { helper() }\n",
    )
    .unwrap();
    let out2 = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(out2.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&out2.stdout));
}

#[test]
fn monorepo_auto_discovers_nested_tsconfigs_and_enforces_dir_cycles_and_transitive_forbid() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("web/src/a")).unwrap();
    fs::create_dir_all(repo.path().join("web/src/b")).unwrap();
    fs::create_dir_all(repo.path().join("web/src/shared")).unwrap();
    fs::create_dir_all(repo.path().join("web/src/secret")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
graph:
  no_cycles:
    - name: web-dir-cycles
      paths: ["web/src/**"]
      granularity: dir
  forbid_imports:
    - name: no-secret-leak
      from: ["web/src/a/**"]
      to: ["web/src/secret/**"]
      transitive: true
"#,
    )
    .unwrap();
    // Nested tsconfig with ZERO explicit languages.typescript.tsconfig configuration
    fs::write(
        repo.path().join("web/tsconfig.json"),
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }"#,
    )
    .unwrap();
    fs::write(repo.path().join("web/src/secret/key.ts"), "export const KEY = 'k';\n").unwrap();
    fs::write(repo.path().join("web/src/shared/bridge.ts"), "import { KEY } from '@/secret/key';\nexport const k = KEY;\n").unwrap();
    fs::write(repo.path().join("web/src/a/x.ts"), "import { y } from '@/b/y';\nimport { k } from '@/shared/bridge';\nexport const x = y + k;\n").unwrap();
    fs::write(repo.path().join("web/src/a/w.ts"), "export const w = 1;\n").unwrap();
    fs::write(repo.path().join("web/src/b/y.ts"), "export const y = 'y';\n").unwrap();
    fs::write(repo.path().join("web/src/b/z.ts"), "import { w } from '@/a/w';\nexport const z = w;\n").unwrap();
    common::git_commit_all(repo.path(), "feat: nested tsconfig monorepo");

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Directory circular dependency detected (web-dir-cycles)"), "stdout: {stdout}");
    assert!(stdout.contains("Transitive forbidden import 'web/src/secret/key.ts'"), "stdout: {stdout}");
}

#[test]
fn structure_engine_size_overrides_and_report_exclude_tests_work_end_to_end() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/utils")).unwrap();
    fs::create_dir_all(repo.path().join("legacy/facade")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
structure:
  paths: ["src/**"]
  forbid_dir_names: ["utils"]
  forbid_paths: ["legacy/facade"]
  max_files_per_dir: 1
size:
  max_file_lines: 5
  overrides:
    - paths: ["**/*.test.ts"]
      max_file_lines: 50
"#,
    )
    .unwrap();
    fs::write(repo.path().join("src/utils/a.ts"), "export const a = 1;\n").unwrap();
    fs::write(repo.path().join("src/utils/b.test.ts"), "export const t = 1;\n".repeat(12)).unwrap();
    common::git_commit_all(repo.path(), "feat: init");

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("structure/forbid-dir-name src/utils"), "stdout: {stdout}");
    assert!(stdout.contains("structure/forbid-path legacy/facade"), "stdout: {stdout}");
    assert!(stdout.contains("structure/max-files-per-dir src/utils"), "stdout: {stdout}");
    // b.test.ts has 12 lines (> 5 base limit, <= 50 override limit) -> must NOT trigger size/file-lines
    assert!(!stdout.contains("size/file-lines src/utils/b.test.ts"), "stdout: {stdout}");

    let rep = common::run_cli(
        repo.path(),
        cfg_dir.path(),
        &["report", "--exclude-tests", "--format", "agent"],
    );
    assert_eq!(rep.status.code(), Some(0));
    let rep_out = String::from_utf8_lossy(&rep.stdout);
    assert!(rep_out.contains("HOTSPOT src/utils/a.ts"), "rep_out: {rep_out}");
    assert!(!rep_out.contains("b.test.ts"), "test file should be excluded: {rep_out}");
}

#[test]
fn rust_grouped_use_symbols_super_item_and_forbid_paths_confinement() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src/pkg/sub")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
graph:
  forbid_imports:
    - name: no-forbidden-sym
      from: ["src/pkg/sub/**"]
      to: ["src/pkg/mod.rs"]
      symbols: ["SecretSym"]
"#,
    )
    .unwrap();
    fs::write(repo.path().join("src/lib.rs"), "pub mod pkg;\n").unwrap();
    fs::write(
        repo.path().join("src/pkg/mod.rs"),
        "pub mod sub;\npub fn OkSym() {}\npub fn SecretSym() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/pkg/sub/mod.rs"),
        "use super::{OkSym, SecretSym};\npub fn run() { OkSym(); SecretSym(); }\n",
    )
    .unwrap();
    common::git_commit_all(repo.path(), "feat: rust grouped super use");

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("graph/forbid/no-forbidden-sym src/pkg/sub/mod.rs"), "stdout: {stdout}");
    assert!(stdout.contains("SecretSym"), "stdout: {stdout}");

    // Repo confinement: forbid_paths rejects '..' and symlink escapes with exit code 2
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nstructure:\n  forbid_paths: [\"../../etc/passwd\"]\n",
    )
    .unwrap();
    let out_esc = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(out_esc.status.code(), Some(2));

    #[cfg(unix)]
    {
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret.txt"), "nope").unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join("escape_link")).unwrap();
        fs::write(
            repo.path().join("tea-guard.yaml"),
            "version: 1\nstructure:\n  forbid_paths: [\"escape_link/secret.txt\"]\n",
        )
        .unwrap();
        let out_sym = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
        assert_eq!(out_sym.status.code(), Some(2));
    }
}
