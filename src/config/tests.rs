use super::*;
use crate::model::AppError;
use std::path::Path;
use tempfile::TempDir;

#[test]
fn missing_config_file_loads_builtin_defaults() {
    let dir = TempDir::new().unwrap();
    let cfg = load_config(dir.path(), None).expect("zero-config should succeed");
    assert_eq!(cfg.version, 1);
    assert!(cfg.used_defaults);
    assert!(cfg.config_path.is_none());
    assert!(cfg.size.enabled);
    assert_eq!(cfg.size.max_file_lines, 600);
    assert_eq!(cfg.size.max_func_lines, 80);
    assert_eq!(cfg.size.max_cyclomatic, 15);
    assert_eq!(cfg.size.legacy_growth_limit, 30);
    assert_eq!(cfg.size.legacy_func_growth_limit, 10);
    assert_eq!(cfg.graph.no_cycles.len(), 1);
    assert!(cfg.graph.no_cycles[0].from_default);
    assert!(cfg.pattern.presets.contains(&"no-bare-to-throw".to_string()));
    assert!(cfg.pattern.presets.contains(&"no-empty-catch".to_string()));
    assert!(cfg.pattern.presets.contains(&"no-only-tests".to_string()));
}

#[test]
fn explicit_missing_config_returns_config_error() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("does-not-exist.yaml");
    let err = load_config(dir.path(), Some(&missing));
    assert!(matches!(err, Err(AppError::Config(_))));
}

#[test]
fn extends_defaults_and_disable_merge_correctly() {
    let yaml = r#"
version: 1
disable:
  - no-bare-to-throw
size:
  max_file_lines: 450
"#;
    let cfg = parse_config_str(yaml, Some("tea-guard.yaml".into())).unwrap();
    assert!(!cfg.used_defaults);
    assert!(cfg.extends_defaults);
    assert_eq!(cfg.size.max_file_lines, 450);
    assert_eq!(cfg.size.max_func_lines, 80);
    assert!(!cfg.pattern.presets.contains(&"no-bare-to-throw".to_string()));
    assert!(cfg.pattern.presets.contains(&"no-empty-catch".to_string()));
    assert_eq!(cfg.graph.no_cycles.len(), 1);
    assert!(cfg.graph.no_cycles[0].from_default);
}

#[test]
fn extends_defaults_false_drops_builtin_presets_and_default_cycles() {
    let yaml = r#"
version: 1
extends_defaults: false
"#;
    let cfg = parse_config_str(yaml, Some("tea-guard.yaml".into())).unwrap();
    assert!(!cfg.extends_defaults);
    assert!(cfg.pattern.presets.is_empty());
    assert!(cfg.graph.no_cycles.is_empty());
    assert!(!cfg.size.enabled);
}

#[test]
fn invalid_version_glob_regex_query_language_or_plugin_timeout_rejected() {
    assert!(matches!(
        parse_config_str("version: 2\n", None),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str("version: 1\nexclude:\n  - \"[unclosed\"\n", None),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\npattern:\n  rules:\n    - id: bad-re\n      regex: \"(unclosed\"\n      message: bad\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\npattern:\n  rules:\n    - id: q1\n      query: \"(identifier)\"\n      message: bad\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\npattern:\n  rules:\n    - id: q2\n      query: \"(identifier)\"\n      language: cobol\n      message: bad\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\nplugins:\n  - id: slow\n    argv: [echo, hi]\n    protocol: exit-code\n    timeout_ms: 300001\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\nplugins:\n  - id: dup\n    argv: [echo, 1]\n    protocol: exit-code\n  - id: dup\n    argv: [echo, 2]\n    protocol: exit-code\n",
            None
        ),
        Err(AppError::Config(_))
    ));
}

#[test]
fn init_template_parses_cleanly() {
    let tmpl = render_init_template();
    let cfg = parse_config_str(tmpl, Some("tea-guard.yaml".into()))
        .expect("init template must be valid v1 config");
    assert_eq!(cfg.version, 1);
}

#[test]
fn discovers_dotfile_tea_guard_yaml_when_primary_absent() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join(".tea-guard.yaml"),
        "version: 1\nsize:\n  max_file_lines: 500\n",
    )
    .unwrap();
    let cfg = load_config(dir.path(), None).unwrap();
    assert_eq!(cfg.config_path.as_deref(), Some(".tea-guard.yaml"));
    assert_eq!(cfg.size.max_file_lines, 500);
}

#[test]
fn rejects_unknown_fields_and_missing_version() {
    assert!(matches!(
        parse_config_str("version: 1\nunknown_key: true\n", None),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str("version: 1\nsize:\n  max_lines: 100\n", None),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str("extends_defaults: true\n", None),
        Err(AppError::Config(_))
    ));
}

#[test]
fn validates_graph_isolate_layer_stacks_and_disable_rules() {
    assert!(matches!(
        parse_config_str(
            "version: 1\ngraph:\n  isolate:\n    - name: bad\n      pattern: \"src/features/**\"\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\ngraph:\n  layer_stacks:\n    - name: empty\n      layers: []\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\ngraph:\n  layer_stacks:\n    - name: dup\n      layers:\n        - name: core\n          paths: [\"src/core/**\"]\n        - name: core\n          paths: [\"src/other/**\"]\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    let cfg = parse_config_str(
        "version: 1\ndisable:\n  - size\n  - graph/no-cycles\n",
        None,
    )
    .unwrap();
    assert!(!cfg.size.enabled);
    assert!(cfg.graph.no_cycles.is_empty());
    assert!(cfg.disabled.contains("size"));
    assert!(cfg.disabled.contains("graph/no-cycles"));
}

#[test]
fn validates_pattern_rules_xor_language_normalization_and_presets() {
    let cfg = parse_config_str(
        "version: 1\npattern:\n  rules:\n    - id: q-ok\n      query: \"(not_even_valid_ts_query\"\n      language: TypeScript\n      message: ok\n",
        None,
    )
    .unwrap();
    assert_eq!(cfg.pattern.rules[0].language.as_deref(), Some("typescript"));

    assert!(matches!(
        parse_config_str(
            "version: 1\npattern:\n  rules:\n    - id: both\n      regex: foo\n      query: \"(id)\"\n      language: go\n      message: bad\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\npattern:\n  rules:\n    - id: neither\n      message: bad\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str("version: 1\npattern:\n  presets:\n    - unknown-preset\n", None),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\npattern:\n  rules:\n    - id: r1\n      regex: a\n      message: m1\n    - id: r1\n      regex: b\n      message: m2\n",
            None
        ),
        Err(AppError::Config(_))
    ));
}

#[test]
fn validates_plugins_and_explicit_relative_config_loading() {
    assert!(matches!(
        parse_config_str(
            "version: 1\nplugins:\n  - id: zero\n    argv: [echo]\n    protocol: exit-code\n    timeout_ms: 0\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_config_str(
            "version: 1\nplugins:\n  - id: empty\n    argv: []\n    protocol: json\n",
            None
        ),
        Err(AppError::Config(_))
    ));
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("custom.yaml"),
        "version: 1\nextends_defaults: false\nsize:\n  max_file_lines: 420\n",
    )
    .unwrap();
    let cfg = load_config(dir.path(), Some(Path::new("custom.yaml"))).unwrap();
    assert!(cfg.size.enabled);
    assert_eq!(cfg.size.max_file_lines, 420);
    assert_eq!(cfg.size.max_func_lines, 80);
}

#[test]
fn primary_config_takes_precedence_and_explicit_no_cycles_is_not_from_default() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        "version: 1\ngraph:\n  no_cycles:\n    - name: src-only\n      paths: [\"src/**\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".tea-guard.yaml"),
        "version: 1\nsize:\n  max_file_lines: 123\n",
    )
    .unwrap();
    let cfg = load_config(dir.path(), None).unwrap();
    assert_eq!(cfg.config_path.as_deref(), Some("tea-guard.yaml"));
    assert_eq!(cfg.graph.no_cycles.len(), 1);
    assert_eq!(cfg.graph.no_cycles[0].name, "src-only");
    assert!(!cfg.graph.no_cycles[0].from_default);
    assert!(matches!(parse_config_str("", None), Err(AppError::Config(_))));
    assert!(matches!(
        parse_config_str("version: [unclosed", None),
        Err(AppError::Config(_))
    ));
}

#[test]
fn sql_presets_expand_by_dialect_and_respect_explicit_overrides() {
    let safe = parse_config_str(
        "version: 1\nsql:\n  dialect: postgresql\n  paths: [\"db/*.sql\"]\n  preset: safe\n",
        None,
    )
    .unwrap();
    assert_eq!(safe.sql.preset, Some(SqlPresetKind::Safe));
    assert!(safe.sql.check_foreign_key_integrity);
    assert!(safe.sql.check_transaction_safety);
    assert!(safe.sql.forbid_unqualified_dml);
    assert!(safe.sql.forbid_duplicate_migration_versions);
    assert!(!safe.sql.require_primary_key);
    assert!(!safe.sql.require_concurrent_index);

    let pg = parse_config_str(
        "version: 1\nsql:\n  dialect: postgresql\n  paths: [\"db/*.sql\"]\n  preset: recommended\n  forbid_float_types: false\n  forbid_fk_cycles: true\n",
        None,
    )
    .unwrap();
    assert!(pg.sql.forbid_destructive_ddl);
    assert!(pg.sql.require_concurrent_index);
    assert!(pg.sql.require_lock_timeout);
    assert!(pg.sql.require_not_valid_constraints);
    assert!(pg.sql.forbid_table_rewrite_ddl);
    assert!(pg.sql.require_timestamptz);
    assert!(!pg.sql.require_utf8mb4);
    assert!(!pg.sql.require_strict_tables);
    assert!(!pg.sql.forbid_float_types);
    assert!(pg.sql.forbid_fk_cycles);

    let mysql = parse_config_str(
        "version: 1\nsql:\n  dialect: mysql\n  paths: [\"db/*.sql\"]\n  preset: recommended\n",
        None,
    )
    .unwrap();
    assert!(mysql.sql.require_utf8mb4);
    assert!(!mysql.sql.require_concurrent_index);
    assert!(!mysql.sql.require_strict_tables);

    let sqlite = parse_config_str(
        "version: 1\nsql:\n  dialect: sqlite\n  paths: [\"db/*.sql\"]\n  preset: recommended\n",
        None,
    )
    .unwrap();
    assert!(sqlite.sql.require_strict_tables);
    assert!(!sqlite.sql.require_utf8mb4);

    let generic = parse_config_str(
        "version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  preset: recommended\n",
        None,
    )
    .unwrap();
    assert!(generic.sql.forbid_destructive_ddl);
    assert!(!generic.sql.require_concurrent_index);
    assert!(!generic.sql.require_utf8mb4);
    assert!(!generic.sql.require_strict_tables);

    assert!(parse_config_str(
        "version: 1\nsql:\n  dialect: sqlite\n  paths: [\"db/*.sql\"]\n  preset: recommended\n  require_lock_timeout: true\n",
        None,
    )
    .is_err());
    assert!(parse_config_str(
        "version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  preset: strict\n",
        None,
    )
    .is_err());
    assert!(parse_config_str(
        "version: 1\nsql:\n  paths: [\"db/*.sql\"]\n  nonexistent_flag: true\n",
        None,
    )
    .is_err());
}

#[test]
fn extends_merges_languages_per_language_without_clobbering_parent() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join(".tea-guard")).unwrap();
    std::fs::write(
        dir.path().join(".tea-guard/base.yaml"),
        r#"version: 1
extends_defaults: false
languages:
  typescript:
    tsconfig: tsconfig.base.json
  go:
    go_mod: backend/go.mod
  python:
    source_roots: ["py-shared"]
  java:
    source_roots: ["services/a/src/main/java"]
  cpp:
    include_dirs: ["include"]
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("tea-guard.yaml"),
        r#"version: 1
extends: [.tea-guard/base.yaml]
languages:
  typescript:
    tsconfig: apps/web/tsconfig.json
  python:
    source_roots: ["py-app", "py-shared"]
  swift:
    module_roots: ["Sources"]
"#,
    )
    .unwrap();

    let cfg = load_config(dir.path(), None).unwrap();
    assert_eq!(
        cfg.languages.typescript.tsconfig.as_deref(),
        Some("apps/web/tsconfig.json")
    );
    assert_eq!(cfg.languages.go.go_mod.as_deref(), Some("backend/go.mod"));
    assert_eq!(cfg.languages.python.source_roots, vec!["py-shared", "py-app"]);
    assert_eq!(
        cfg.languages.java.source_roots,
        vec!["services/a/src/main/java"]
    );
    assert_eq!(cfg.languages.swift.module_roots, vec!["Sources"]);
    assert_eq!(cfg.languages.cpp.include_dirs, vec!["include"]);
}
