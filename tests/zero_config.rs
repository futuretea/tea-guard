mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn zero_config_blocks_only_new_violations_and_respects_disable_override() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();

    // Commit legacy cycle + legacy bare toThrow()
    fs::write(
        repo.path().join("src/old_a.ts"),
        "import { b } from './old_b';\nexport const a = b;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/old_b.ts"),
        "import { a } from './old_a';\nexport const b = a;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/old.test.ts"),
        "expect(() => foo()).toThrow();\n",
    )
    .unwrap();
    common::git_commit_all(repo.path(), "feat: legacy baseline");

    // Add new 620-line file, new cycle, and new bare toThrow()
    let big_content: String = (1..=620).map(|i| format!("export const v{i} = {i};\n")).collect();
    fs::write(repo.path().join("src/new_big.ts"), big_content).unwrap();
    fs::write(
        repo.path().join("src/new_a.ts"),
        "import { nb } from './new_b';\nexport const na = nb;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/new_b.ts"),
        "import { na } from './new_a';\nexport const nb = na;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/new.test.ts"),
        "expect(() => bar()).toThrow();\n",
    )
    .unwrap();

    // First run: zero config
    let first = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(first.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&first.stderr));
    let json: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    let rules: Vec<&str> = diags.iter().map(|d| d["rule_id"].as_str().unwrap()).collect();
    let files: Vec<&str> = diags.iter().map(|d| d["file"].as_str().unwrap()).collect();

    assert!(rules.contains(&"size/file-lines"), "diags: {diags:?}");
    assert!(rules.contains(&"graph/no-cycles"), "diags: {diags:?}");
    assert!(rules.contains(&"pattern/no-bare-to-throw"), "diags: {diags:?}");
    // Legacy files must NOT be flagged
    assert!(!files.contains(&"src/old_a.ts"), "legacy cycle leaked: {diags:?}");
    assert!(!files.contains(&"src/old_b.ts"), "legacy cycle leaked: {diags:?}");
    assert!(!files.contains(&"src/old.test.ts"), "legacy toThrow leaked: {diags:?}");

    // Second run: disable no-bare-to-throw in tea-guard.yaml
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\ndisable:\n  - no-bare-to-throw\n",
    )
    .unwrap();
    let second = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(second.status.code(), Some(1));
    let json2: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    let rules2: Vec<&str> = json2["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    assert!(!rules2.contains(&"pattern/no-bare-to-throw"));
    assert!(rules2.contains(&"size/file-lines"));
    assert!(rules2.contains(&"graph/no-cycles"));
}
