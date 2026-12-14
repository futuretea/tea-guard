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

#[test]
fn openapi_contract_engine_enforces_groups_refs_and_reports_zombie_globs() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    fs::create_dir_all(repo.path().join("api/public")).unwrap();
    fs::create_dir_all(repo.path().join("api/internal")).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "openapi:\n",
            "  require_operation_id: true\n",
            "  allowed_tags: [\"users\"]\n",
            "  forbid_route_overlap: true\n",
            "  require_explicit_response_fields: true\n",
            "  require_enum_parameters: [\"sort\"]\n",
            "  groups:\n",
            "    - name: public\n",
            "      paths: [\"api/public/*.yaml\"]\n",
            "      require_response_envelope: [\"code\", \"data\"]\n",
            "    - name: internal\n",
            "      paths: [\"api/internal/*.yaml\"]\n",
            "      require_security: true\n",
            "    - name: empty-group\n",
            "      paths: [\"api/missing/*.yaml\"]\n",
        ),
    )
    .unwrap();

    fs::write(
        repo.path().join("api/public/users.yaml"),
        concat!(
            "openapi: \"3.0.3\"\n",
            "info: { title: Public, version: \"1.0\" }\n",
            "paths:\n",
            "  /api/v1/users/{id}:\n",
            "    get:\n",
            "      operationId: getUser\n",
            "      tags: [users]\n",
            "      parameters:\n",
            "        - name: sort\n",
            "          in: query\n",
            "          schema: { type: string }\n",
            "      responses:\n",
            "        \"200\":\n",
            "          description: ok\n",
            "          content:\n",
            "            application/json:\n",
            "              schema:\n",
            "                type: object\n",
            "                required: [code]\n",
            "                properties:\n",
            "                  code: { type: integer }\n",
        ),
    )
    .unwrap();

    fs::write(
        repo.path().join("api/internal/users.yaml"),
        concat!(
            "openapi: \"3.0.3\"\n",
            "info: { title: Internal, version: \"1.0\" }\n",
            "paths:\n",
            "  /api/v1/users/{userId}:\n",
            "    get:\n",
            "      operationId: getInternalUser\n",
            "      tags: [users]\n",
            "      responses:\n",
            "        \"204\": { description: ok }\n",
        ),
    )
    .unwrap();

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["engine"].as_str() == Some("openapi")),
        "expected JSON engine=='openapi', got {:?}",
        json["diagnostics"]
    );
    let rules: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    for expected in [
        "openapi/non-enum-parameter",
        "openapi/missing-response-envelope",
        "openapi/missing-security",
        "openapi/route-overlap",
    ] {
        assert!(rules.contains(&expected), "missing {expected} in {rules:?}");
    }

    // `report` surfaces the unmatched `empty-group` OpenAPI glob as a zombie rule
    let rep = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep.status.code(), Some(0));
    let rep_json: serde_json::Value = serde_json::from_slice(&rep.stdout).unwrap();
    assert!(
        rep_json["zombie_rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["rule_id"].as_str() == Some("openapi/group/empty-group")),
        "expected empty-group zombie rule in {:?}",
        rep_json["zombie_rules"]
    );

    // Invalid route prefix without leading `/` fails with exit code 2
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nopenapi:\n  paths: [\"api/**/*.yaml\"]\n  route_prefixes: [\"api/v1\"]\n",
    )
    .unwrap();
    let bad = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn sql_static_ddl_engine_enforces_diff_migration_safety_and_schema_index_contracts() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    fs::create_dir_all(repo.path().join("migrations")).unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "sql:\n",
            "  dialect: postgresql\n",
            "  paths: [\"migrations/**/*.sql\"]\n",
            "  forbid_destructive_ddl: true\n",
            "  forbid_unqualified_dml: true\n",
            "  require_if_not_exists: true\n",
            "  require_primary_key: true\n",
            "  require_table_comment: true\n",
            "  required_indexes:\n",
            "    - table: orders\n",
            "      columns: [\"tenant_id\", \"created_at\"]\n",
            "      leading_only: true\n",
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("migrations/V001__init.sql"),
        concat!(
            "CREATE TABLE orders (\n",
            "  id BIGINT PRIMARY KEY,\n",
            "  tenant_id BIGINT NOT NULL,\n",
            "  created_at TIMESTAMPTZ NOT NULL\n",
            ");\n",
            "CREATE INDEX idx_orders_tenant ON orders (tenant_id, created_at, id);\n",
            "COMMENT ON TABLE orders IS 'Orders table';\n",
        ),
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init migration");

    // In diff mode with clean tree: V001 missing IF NOT EXISTS is legacy (untouched) and schema/indexes are valid -> exit 0
    let clean = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(
        clean.status.code(),
        Some(0),
        "stdout: {}",
        String::from_utf8_lossy(&clean.stdout)
    );

    // Add V002 dropping the index and doing an unqualified UPDATE
    fs::write(
        repo.path().join("migrations/V002__bad.sql"),
        concat!(
            "DROP INDEX idx_orders_tenant;\n",
            "UPDATE orders SET tenant_id = 1;\n",
            "TRUNCATE TABLE orders;\n",
        ),
    )
    .unwrap();

    let failed = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(failed.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["engine"].as_str() == Some("sql")),
        "expected engine=='sql', got {:?}",
        json["diagnostics"]
    );
    let rules: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap())
        .collect();
    for expected in ["sql/unqualified-dml", "sql/destructive-ddl", "sql/missing-index"] {
        assert!(rules.contains(&expected), "missing {expected} in {rules:?}");
    }
    assert!(!rules.contains(&"sql/missing-if-not-exists"), "untouched V001 must not trigger in diff mode");

    // Invalid empty columns in required_indexes fails with exit code 2
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nsql:\n  paths: [\"migrations/**/*.sql\"]\n  required_indexes:\n    - table: orders\n      columns: []\n",
    )
    .unwrap();
    let bad_cfg = common::run_cli(repo.path(), cfg_dir.path(), &["check"]);
    assert_eq!(bad_cfg.status.code(), Some(2));
}
