mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn jvm_wildcard_and_inline_fqn_blocked_by_dot_prefix_forbid_imports() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    fs::create_dir_all(repo.path().join("src/main/java/com/acme/web")).unwrap();
    fs::create_dir_all(repo.path().join("src/main/kotlin/com/acme/web")).unwrap();
    fs::create_dir_all(repo.path().join("src/main/scala/com/acme/web")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "graph:\n",
            "  forbid_imports:\n",
            "    - name: no-jpa\n",
            "      from: [\"src/main/**\"]\n",
            "      to: [\"jakarta.persistence\"]\n",
        ),
    )
    .unwrap();

    fs::write(
        repo.path().join("src/main/java/com/acme/web/WildcardCtrl.java"),
        "package com.acme.web;\nimport jakarta.persistence.*;\npublic class WildcardCtrl {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/main/java/com/acme/web/FqnCtrl.java"),
        "package com.acme.web;\n@jakarta.persistence.Entity\npublic class FqnCtrl { jakarta.persistence.EntityManager em; }\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/main/java/com/acme/web/SafeCtrl.java"),
        "package com.acme.web;\nimport com.acme.web.*;\nimport jakarta.persistence_ext.Safe;\npublic class SafeCtrl {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/main/kotlin/com/acme/web/KtCtrl.kt"),
        "package com.acme.web\nimport jakarta.persistence.*\nclass KtCtrl\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/main/scala/com/acme/web/ScCtrl.scala"),
        "package com.acme.web\nimport jakarta.persistence._\nclass ScCtrl\n",
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let files: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["file"].as_str().unwrap())
        .collect();

    assert!(files.contains(&"src/main/java/com/acme/web/WildcardCtrl.java"), "got {files:?}");
    assert!(files.contains(&"src/main/java/com/acme/web/FqnCtrl.java"), "got {files:?}");
    assert!(files.contains(&"src/main/kotlin/com/acme/web/KtCtrl.kt"), "got {files:?}");
    assert!(files.contains(&"src/main/scala/com/acme/web/ScCtrl.scala"), "got {files:?}");
    assert!(!files.contains(&"src/main/java/com/acme/web/SafeCtrl.java"), "SafeCtrl must not trigger: {files:?}");
}

#[test]
fn masked_and_multiline_pattern_rules_work_end_to_end_and_reject_invalid_query_flags() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "pattern:\n",
            "  rules:\n",
            "    - id: no-raw-sql\n",
            "      paths: [\"src/**/*.java\"]\n",
            "      regex: 'rawSql\\s*\\(\\s*\\)\\s*;'\n",
            "      mask_comments_and_strings: true\n",
            "      multiline: true\n",
            "      message: \"Use parameterized query builder\"\n",
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("src/Dao.java"),
        concat!(
            "class Dao {\n",
            "  // rawSql(\n",
            "  //   \"comment\"\n",
            "  // );\n",
            "  String doc = \"rawSql();\";\n",
            "  void legacy() {\n",
            "    rawSql(\n",
            "      \"SELECT 1\"\n",
            "    );\n",
            "  }\n",
            "}\n",
        ),
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    // Diff mode on clean tree passes (legacy untouched)
    let clean_diff = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(clean_diff.status.code(), Some(0));

    // Full mode catches only line 7 (comments and string literal are masked)
    let full = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(full.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    let lines: Vec<u64> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![7]);

    // Invalid combo: query rule with mask_comments_and_strings must fail with exit code 2
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "pattern:\n",
            "  rules:\n",
            "    - id: bad-combo\n",
            "      paths: [\"src/**/*.java\"]\n",
            "      query: '(identifier) @id'\n",
            "      language: java\n",
            "      mask_comments_and_strings: true\n",
            "      message: \"invalid\"\n",
        ),
    )
    .unwrap();
    let invalid = common::run_cli(repo.path(), cfg_dir.path(), &["check"]);
    assert_eq!(invalid.status.code(), Some(2));
}
