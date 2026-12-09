mod common;

use common::{git_commit_all, init_git_repo, run_cli};
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn write_file(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

#[test]
fn primitives_enforce_imports_pattern_query_severity_and_normalized_entry() {
    let dir = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"version: 1
primitives:
  - name: console-link
    entry: "./src/widgets/ConsoleLink.tsx"
    scope: ["src/features/**"]
    forbid_imports: ["next/link"]
    severity: warn
  - name: url-sync
    entry: "src\\lib\\url-sync.ts"
    scope: ["src/**"]
    forbid_pattern: 'history\??\.replaceState\s*\('
  - name: safe-eval
    entry: "src/lib/eval-safe.ts"
    scope: ["src/**"]
    forbid_query: '(call_expression function: (identifier) @fn (#eq? @fn "eval"))'
    language: typescript
"#,
    );
    write_file(
        dir.path(),
        "src/widgets/ConsoleLink.tsx",
        "import Link from 'next/link';\nexport const ConsoleLink = () => Link;\n",
    );
    write_file(
        dir.path(),
        "src/lib/url-sync.ts",
        "export function replaceUrl(u: string) { window.history.replaceState(null, '', u); }\n",
    );
    write_file(
        dir.path(),
        "src/lib/eval-safe.ts",
        "export function runSafe(s: string) { return eval(s); }\n",
    );
    write_file(
        dir.path(),
        "src/features/a/Page.tsx",
        "import { ConsoleLink } from '../../widgets/ConsoleLink';\nimport { replaceUrl } from '../../lib/url-sync';\nexport const Page = () => [ConsoleLink, replaceUrl];\n",
    );
    git_commit_all(dir.path(), "init");

    // Normalized ./ and \\ entries must match and auto-exclude themselves
    let ok = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ok.stdout));

    // Warning-only forbid_imports primitive must emit WARN and exit 0
    write_file(
        dir.path(),
        "src/features/b/WarnOnly.tsx",
        "import Link from 'next/link';\nexport const WarnOnly = () => Link;\n",
    );
    let warn_res = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(warn_res.status.code(), Some(0), "warn severity should not fail:\n{}", String::from_utf8_lossy(&warn_res.stdout));
    let warn_out = String::from_utf8_lossy(&warn_res.stdout);
    assert!(warn_out.contains("WARN graph/forbid/console-link src/features/b/WarnOnly.tsx:1"), "out:\n{warn_out}");
    assert!(warn_out.contains("src/widgets/ConsoleLink.tsx"), "expected auto-hint:\n{warn_out}");

    // Pattern and Tree-sitter query primitives must fail with ERROR
    write_file(
        dir.path(),
        "src/features/b/Bad.ts",
        "export function Bad(s: string) { window.history.replaceState(null, '', '/b'); return eval(s); }\n",
    );
    let fail = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(fail.status.code(), Some(1));
    let out = String::from_utf8_lossy(&fail.stdout);
    assert!(out.contains("ERROR pattern/url-sync src/features/b/Bad.ts:1"), "out:\n{out}");
    assert!(out.contains("src/lib/url-sync.ts"), "expected auto-hint:\n{out}");
    assert!(out.contains("ERROR pattern/safe-eval src/features/b/Bad.ts:1"), "out:\n{out}");
    assert!(out.contains("src/lib/eval-safe.ts"), "expected auto-hint:\n{out}");
}

#[test]
fn missing_primitive_entry_fails_check_reports_zombie_and_respects_ignore_in_stale_check() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"version: 1
primitives:
  - name: ghost-link
    entry: "src/widgets/Deleted.tsx"
    scope: ["src/features/**"]
    forbid_imports: ["next/link"]
"#,
    );
    write_file(dir.path(), "src/features/a/Page.tsx", "export const x = 1;\n");

    let check = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("ERROR meta/missing-primitive-entry/ghost-link"));

    let rep = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(rep.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&rep.stdout).contains("ZOMBIE primitive/ghost-link"));

    // Suppressing the diagnostic in tea-guard.yaml must work in check and NOT be reported as STALE_IGNORE
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"# tea-guard:ignore meta/missing-primitive-entry/ghost-link -- planned migration slice
version: 1
primitives:
  - name: ghost-link
    entry: "src/widgets/Deleted.tsx"
    scope: ["src/features/**"]
    forbid_imports: ["next/link"]
"#,
    );
    let sup_check = run_cli(dir.path(), cfg_dir.path(), &["check", "--all", "--format", "agent"]);
    assert_eq!(sup_check.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&sup_check.stdout));
    let sup_rep = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(sup_rep.status.code(), Some(0));
    assert!(
        !String::from_utf8_lossy(&sup_rep.stdout).contains("STALE_IGNORE tea-guard.yaml"),
        "active ignore on missing-primitive-entry must not be flagged stale:\n{}",
        String::from_utf8_lossy(&sup_rep.stdout)
    );
}

#[test]
fn invalid_primitive_and_radar_configs_exit_2() {
    let cases = [
        (
            "missing targets",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n",
            "must specify at least one",
        ),
        (
            "dot entry",
            "version: 1\nprimitives:\n  - name: p\n    entry: \".\"\n    forbid_imports: [foo]\n",
            "must be a non-empty repository-relative path",
        ),
        (
            "backslash traversal",
            "version: 1\nprimitives:\n  - name: p\n    entry: \"src\\\\..\\\\secret.ts\"\n    forbid_imports: [foo]\n",
            "must be a non-empty repository-relative path",
        ),
        (
            "empty forbid_imports item",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n    forbid_imports: [\"  \"]\n",
            "forbid_imports[0]",
        ),
        (
            "symbols without forbid_imports",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n    forbid_pattern: foo\n    symbols: [bar]\n",
            "without `forbid_imports`",
        ),
        (
            "language without forbid_query",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n    forbid_pattern: foo\n    language: typescript\n",
            "without `forbid_query`",
        ),
        (
            "message without pattern/query",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n    forbid_imports: [foo]\n    message: custom\n",
            "without `forbid_pattern`/`forbid_query`",
        ),
        (
            "forbid_query missing language cites primitives",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n    forbid_query: \"(identifier)\"\n",
            "`primitives[0]` (id 'p') with `forbid_query` requires `language`",
        ),
        (
            "duplicate with graph.forbid_imports",
            "version: 1\ngraph:\n  forbid_imports:\n    - name: dup\n      to: [foo]\nprimitives:\n  - name: dup\n    entry: src/a.ts\n    forbid_imports: [bar]\n",
            "collides with an existing `graph.forbid_imports`",
        ),
        (
            "invalid radar.bypass_ignore glob",
            "version: 1\nradar:\n  bypass_ignore: [\"[unclosed\"]\n",
            "radar.bypass_ignore",
        ),
        (
            "empty message with forbid_pattern cites primitives",
            "version: 1\nprimitives:\n  - name: p\n    entry: src/a.ts\n    forbid_pattern: foo\n    message: \"   \"\n",
            "`primitives[0].message` (name 'p') must not be empty",
        ),
        (
            "duplicate with pattern.rules (including pattern/ prefix)",
            "version: 1\npattern:\n  rules:\n    - id: pattern/dup\n      regex: foo\n      message: bad\nprimitives:\n  - name: dup\n    entry: src/a.ts\n    forbid_pattern: bar\n",
            "collides with an existing `pattern.rules`",
        ),
        (
            "cross_domain_fix_threshold below 2",
            "version: 1\nradar:\n  cross_domain_fix_threshold: 1\n",
            "cross_domain_fix_threshold",
        ),
        (
            "bypass_min_wrapper_callers below 3",
            "version: 1\nradar:\n  bypass_min_wrapper_callers: 2\n",
            "bypass_min_wrapper_callers",
        ),
    ];

    for (label, yaml, expected_err) in cases {
        let dir = TempDir::new().unwrap();
        let cfg_dir = TempDir::new().unwrap();
        write_file(dir.path(), "tea-guard.yaml", yaml);
        write_file(dir.path(), "src/a.ts", "export const a = 1;\n");
        let res = run_cli(dir.path(), cfg_dir.path(), &["check", "--all"]);
        assert_eq!(res.status.code(), Some(2), "case '{label}' expected exit 2");
        let stderr = String::from_utf8_lossy(&res.stderr);
        assert!(stderr.contains(expected_err), "case '{label}' stderr: {stderr}");
    }
}

#[test]
fn radar_cross_domain_fixes_and_bypasses_respect_symbols_prefixes_shared_and_top_down_layers() {
    let dir = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    // Note: top-down layer declaration using explicit `can_import` + symbol-scoped forbid rule
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  isolate:
    - name: feature-domains
      pattern: "src/features/*/**"
      allow_shared: ["src/features/_shared/**"]
  layer_stacks:
    - name: app-layers
      scope: "src/**"
      layers:
        - name: features
          paths: ["src/features/**"]
          can_import: ["infra"]
        - name: infra
          paths: ["src/infra/**"]
          can_import: []
  forbid_imports:
    - name: only-delete-symbol
      from: ["src/features/**"]
      to: ["unsafe-http"]
      symbols: ["deleteAll"]
"#,
    );
    write_file(
        dir.path(),
        "src/infra/http.ts",
        "import { fetchRaw } from 'unsafe-http';\nimport { sub } from 'pkg-sub/client';\nimport React from 'react';\nexport const safeFetch = () => [fetchRaw, sub, React];\n",
    );
    for (dom, name) in [("a", "A"), ("b", "B"), ("c", "C"), ("d", "D")] {
        write_file(
            dir.path(),
            &format!("src/features/{dom}/{name}.ts"),
            "import { safeFetch } from '../../infra/http';\nimport React from 'react';\nexport const v = [safeFetch, React];\n",
        );
    }
    write_file(
        dir.path(),
        "src/features/e/Rogue.ts",
        "import { fetchRaw } from 'unsafe-http';\nimport { sub } from 'pkg-sub/client';\nexport const rogue = [fetchRaw, sub];\n",
    );
    git_commit_all(dir.path(), "feat: initial setup");

    // Fix touching only 2 real domains + _shared must NOT trigger threshold=3
    write_file(dir.path(), "src/features/a/t1.ts", "export const a = 1;\n");
    write_file(dir.path(), "src/features/b/t1.ts", "export const b = 1;\n");
    write_file(dir.path(), "src/features/_shared/t1.ts", "export const s = 1;\n");
    git_commit_all(dir.path(), "fix: shared plus two domains");

    // Non-fix feat touching 4 domains must NOT trigger CROSS_DOMAIN_FIX
    for dom in ["a", "b", "c", "d"] {
        write_file(dir.path(), &format!("src/features/{dom}/feat.ts"), "export const f = 1;\n");
    }
    git_commit_all(dir.path(), "feat: four domains new feature");

    // Real fix touching 3 isolated domains must trigger
    for dom in ["a", "b", "c"] {
        write_file(dir.path(), &format!("src/features/{dom}/fix.ts"), "export const fixed = true;\n");
    }
    git_commit_all(dir.path(), "fix(ui): patch RBAC links across a, b, c");

    let agent = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(agent.status.code(), Some(0));
    let out = String::from_utf8_lossy(&agent.stdout);
    // Agent line puts list= before free-text commit=
    assert!(
        out.contains("CROSS_DOMAIN_FIX feature-domains | domains=3 files=3 list=a,b,c commit="),
        "out:\n{out}"
    );
    // Symbol-scoped forbid_imports must NOT hide whole-package BYPASS on unsafe-http
    assert!(
        out.contains("BYPASS unsafe-http | stack=app-layers wrapper=src/infra/http.ts callers=4 bypassed_by=1 sample=src/features/e/Rogue.ts"),
        "out:\n{out}"
    );
    assert!(!out.contains("BYPASS react"), "react should be ignored:\n{out}");

    // Human format renders both new sections
    let human = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "human"]);
    assert_eq!(human.status.code(), Some(0));
    let hout = String::from_utf8_lossy(&human.stdout);
    assert!(hout.contains("Cross-domain fix clusters"), "human:\n{hout}");
    assert!(hout.contains("Potential primitive bypasses"), "human:\n{hout}");

    let json_res = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(json_res.status.code(), Some(0));
    let parsed: Value = serde_json::from_slice(&json_res.stdout).unwrap();
    assert_eq!(parsed["cross_domain_fix_count"].as_u64(), Some(1));

    // Package-prefix primitive lock (`pkg-sub` covers `pkg-sub/client`) and radar.bypass_ignore suppress BYPASS
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"version: 1
primitives:
  - name: safe-sub
    entry: "src/infra/http.ts"
    scope: ["src/features/**"]
    forbid_imports: ["pkg-sub"]
radar:
  bypass_ignore: ["unsafe-http"]
graph:
  isolate:
    - name: feature-domains
      pattern: "src/features/*/**"
  layer_stacks:
    - name: app-layers
      scope: "src/**"
      layers:
        - name: features
          paths: ["src/features/**"]
          can_import: ["infra"]
        - name: infra
          paths: ["src/infra/**"]
          can_import: []
"#,
    );
    let gated = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(gated.status.code(), Some(0));
    let gout = String::from_utf8_lossy(&gated.stdout);
    assert!(!gout.contains("BYPASS pkg-sub/client"), "prefix forbid should suppress bypass:\n{gout}");
    assert!(!gout.contains("BYPASS unsafe-http"), "bypass_ignore should suppress bypass:\n{gout}");
}

#[test]
fn bypass_respects_narrow_path_can_import_and_rejects_unallowed_sibling_path_in_lower_layer() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  layer_stacks:
    - name: fine-grained
      scope: "src/**"
      layers:
        - name: foundation
          paths: ["src/config/**", "src/fs/**"]
          can_import: []
        - name: app
          paths: ["src/app/**"]
          can_import: ["src/config/http.ts"]
"#,
    );
    // Allowed narrow wrapper inside foundation
    write_file(
        dir.path(),
        "src/config/http.ts",
        "import { send } from 'raw-net';\nexport const safeSend = () => send;\n",
    );
    // Unallowed sibling path inside foundation (engine/app may NOT import src/fs/**)
    write_file(
        dir.path(),
        "src/fs/disk.ts",
        "import { read } from 'raw-fs';\nexport const safeRead = () => read;\n",
    );
    for idx in 1..=3 {
        write_file(
            dir.path(),
            &format!("src/app/ok{idx}.ts"),
            "import { safeSend } from '../config/http';\nexport const v = safeSend;\n",
        );
    }
    write_file(
        dir.path(),
        "src/app/rogue.ts",
        "import { send } from 'raw-net';\nimport { read } from 'raw-fs';\nexport const r = [send, read];\n",
    );

    let rep = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(rep.status.code(), Some(0));
    let out = String::from_utf8_lossy(&rep.stdout);
    // Narrow glob `src/config/http.ts` MUST detect bypass on `raw-net`
    assert!(
        out.contains("BYPASS raw-net | stack=fine-grained wrapper=src/config/http.ts callers=3 bypassed_by=1"),
        "expected narrow-glob can_import bypass:\n{out}"
    );
    // Unallowed `src/fs/disk.ts` MUST NOT trigger false bypass on `raw-fs`
    assert!(!out.contains("BYPASS raw-fs"), "unallowed sibling path must not trigger bypass:\n{out}");
}

#[test]
fn dual_target_primitive_and_absolute_config_path_ignore_work_together() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    let cfg_path = dir.path().join("tea-guard.yaml");
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"# tea-guard:ignore meta/missing-primitive-entry/missing-one -- pending migration
version: 1
primitives:
  - name: dual-net
    entry: "src/net/client.ts"
    scope: ["src/app/**"]
    forbid_imports: ["raw-http"]
    forbid_pattern: 'globalFetch\s*\('
  - name: missing-one
    entry: "src/net/not-yet.ts"
    scope: ["src/app/**"]
    forbid_imports: ["legacy-pkg"]
"#,
    );
    write_file(
        dir.path(),
        "src/net/client.ts",
        "import raw from 'raw-http';\nexport const call = () => [raw, globalFetch()];\n",
    );
    write_file(
        dir.path(),
        "src/app/bad.ts",
        "import raw from 'raw-http';\nexport const bad = () => [raw, globalFetch()];\n",
    );

    let abs_cfg = cfg_path.to_string_lossy().into_owned();
    let res = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["--config", &abs_cfg, "check", "--all", "--format", "agent"],
    );
    assert_eq!(res.status.code(), Some(1));
    let out = String::from_utf8_lossy(&res.stdout);
    assert!(out.contains("ERROR graph/forbid/dual-net src/app/bad.ts:1"), "out:\n{out}");
    assert!(out.contains("ERROR pattern/dual-net src/app/bad.ts:2"), "out:\n{out}");
    // Absolute --config inside repo must normalize so the ignore suppresses missing-one cleanly
    assert!(!out.contains("missing-primitive-entry/missing-one"), "ignore should match:\n{out}");

    // Relative --config containing `..` must also collapse to match inline ignores
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    let rel_parent_res = run_cli(
        dir.path(),
        cfg_dir.path(),
        &["--config", "./sub/../tea-guard.yaml", "check", "--all", "--format", "agent"],
    );
    assert_eq!(rel_parent_res.status.code(), Some(1));
    let rel_out = String::from_utf8_lossy(&rel_parent_res.stdout);
    assert!(
        rel_out.contains("ERROR graph/forbid/dual-net src/app/bad.ts:1"),
        "expected dual-net violation under relative parent --config:\n{rel_out}"
    );
    assert!(
        !rel_out.contains("missing-primitive-entry/missing-one"),
        "relative parent --config should normalize:\n{rel_out}"
    );
}

#[test]
fn bypass_detects_go_os_exec_and_matches_bare_go_package_can_import() {
    let dir = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    write_file(dir.path(), "go.mod", "module example.com/demo\n\ngo 1.22\n");
    write_file(
        dir.path(),
        "tea-guard.yaml",
        r#"version: 1
graph:
  layer_stacks:
    - name: go-layers
      layers:
        - name: svc
          paths: ["internal/svc/**"]
          can_import: ["internal/proc"]
        - name: low
          paths: ["internal/proc/**"]
          can_import: []
"#,
    );
    write_file(
        dir.path(),
        "internal/proc/run.go",
        "package proc\nimport \"os/exec\"\nfunc Run() *exec.Cmd { return exec.Command(\"true\") }\n",
    );
    for name in ["a", "b", "c"] {
        write_file(
            dir.path(),
            &format!("internal/svc/{name}.go"),
            &format!("package svc\nimport \"example.com/demo/internal/proc\"\nfunc Call{name}() {{ _ = proc.Run() }}\n"),
        );
    }
    write_file(
        dir.path(),
        "internal/svc/bypass.go",
        "package svc\nimport \"os/exec\"\nfunc Raw() *exec.Cmd { return exec.Command(\"true\") }\n",
    );

    let res = run_cli(dir.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert_eq!(res.status.code(), Some(0));
    let out = String::from_utf8_lossy(&res.stdout);
    assert!(
        out.contains("BYPASS os/exec | stack=go-layers wrapper=internal/proc/run.go callers=3 bypassed_by=1"),
        "expected Go os/exec bypass with bare package dir can_import:\n{out}"
    );
}
