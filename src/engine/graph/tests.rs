use super::*;
use crate::config::{
    CycleGranularity, ForbidImportRule, IsolateRule, LayerDef, LayerStack, NoCyclesRule,
    NoRelativeParentRule,
};
use crate::model::{ImportTarget, Severity};

fn edge(from: &str, target: ImportTarget, line: usize) -> ImportEdge {
    ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target,
        raw_specifier: String::new(),
        line,
        symbols: Vec::new(),
        is_type_only: false,
        is_relative_parent: false,
    }
}

#[test]
fn no_relative_parent_blocks_parent_traversal() {
    let cfg = GraphConfig {
        no_relative_parent: vec![NoRelativeParentRule {
            paths: vec!["src/**".into()],
            exclude: vec![],
            severity: Severity::Error,
            why: Some("use path alias".into()),
            hint: None,
        }],
        ..Default::default()
    };
    let mut e = edge("src/app/main.ts", ImportTarget::InternalFile("src/lib/u.ts".into()), 2);
    e.is_relative_parent = true;
    e.raw_specifier = "../lib/u".into();
    let diags = run_graph(&cfg, &[e], None).unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].rule_id, "graph/no-relative-parent");
}

#[test]
fn layer_stacks_enforces_direction_scope_same_layer_and_can_import_overrides() {
    let cfg = GraphConfig {
        layer_stacks: vec![LayerStack {
            name: "server".into(),
            scope: Some("src/server/**".into()),
            exclude: vec!["**/*_test.ts".into()],
            allow_same_layer: false,
            layers: vec![
                LayerDef {
                    name: "db".into(),
                    paths: vec!["src/server/db/**".into()],
                    can_import: None,
                    allow_same_layer: Some(true),
                },
                LayerDef {
                    name: "service".into(),
                    paths: vec!["src/server/auth/**".into(), "src/server/billing/**".into()],
                    can_import: Some(vec!["src/server/db/errors.ts".into()]),
                    allow_same_layer: None,
                },
                LayerDef {
                    name: "routes".into(),
                    paths: vec!["src/server/routes/**".into()],
                    can_import: None,
                    allow_same_layer: None,
                },
            ],
        }],
        ..Default::default()
    };

    let edges = vec![
        edge("src/server/db/client.ts", ImportTarget::InternalFile("src/server/routes/api.ts".into()), 1),
        edge("src/server/auth/svc.ts", ImportTarget::InternalFile("src/server/db/client.ts".into()), 2),
        edge("src/server/auth/svc.ts", ImportTarget::InternalFile("src/server/db/errors.ts".into()), 3),
        edge("src/server/auth/svc.ts", ImportTarget::InternalFile("src/server/billing/charge.ts".into()), 4),
        edge("src/server/routes/api.ts", ImportTarget::InternalFile("src/server/auth/svc.ts".into()), 5),
        edge("src/server/db/client_test.ts", ImportTarget::InternalFile("src/server/routes/api.ts".into()), 6),
    ];

    let diags = run_graph(&cfg, &edges, None).unwrap();
    assert_eq!(diags.len(), 3, "expected 3 layer violations, got {:?}", diags);
}

#[test]
fn isolate_blocks_cross_sibling_imports_and_allows_same_sibling() {
    let cfg = GraphConfig {
        isolate: vec![IsolateRule {
            name: "domains".into(),
            pattern: "src/domains/*/**".into(),
            exclude: vec!["**/*_test.ts".into()],
            allow_shared: vec![],
            why: Some("keep domains decoupled".into()),
        }],
        ..Default::default()
    };
    let edges = vec![
        edge("src/domains/orders/service.ts", ImportTarget::InternalFile("src/domains/users/repo.ts".into()), 10),
        edge("src/domains/orders/service.ts", ImportTarget::InternalFile("src/domains/orders/repo.ts".into()), 11),
        edge("src/domains/orders/service_test.ts", ImportTarget::InternalFile("src/domains/users/repo.ts".into()), 12),
    ];

    let diags = run_graph(&cfg, &edges, None).unwrap();
    assert_eq!(diags.len(), 1);
    assert!(diags[0].rule_id.contains("isolate"));
    assert_eq!(diags[0].file, "src/domains/orders/service.ts");
}

#[test]
fn no_cycles_finds_shortest_cycle_including_go_packages_dir_granularity_and_diff_filter() {
    let cfg_default = GraphConfig {
        no_cycles: vec![NoCyclesRule {
            name: "no-cycles".into(),
            paths: vec!["**/*".into()],
            exclude: vec![],
            granularity: CycleGranularity::File,
            ignore_type_only: false,
            from_default: true,
        }],
        ..Default::default()
    };
    let edges = vec![
        edge("src/old_a.ts", ImportTarget::InternalFile("src/old_b.ts".into()), 1),
        edge("src/old_b.ts", ImportTarget::InternalFile("src/old_a.ts".into()), 1),
        edge("src/new_a.ts", ImportTarget::InternalFile("src/new_b.ts".into()), 1),
        edge("src/new_b.ts", ImportTarget::InternalFile("src/new_a.ts".into()), 1),
    ];
    let changed = BTreeSet::from(["src/new_a.ts".to_string()]);
    let diags = run_graph(&cfg_default, &edges, Some(&changed)).unwrap();
    assert_eq!(diags.len(), 1);
    assert!(diags[0].message.contains("src/new_a.ts"));

    // Directory-level cycle: dirA/x.ts -> dirB/y.ts and dirB/z.ts -> dirA/w.ts (acyclic at file level!)
    let cfg_dir = GraphConfig {
        no_cycles: vec![NoCyclesRule {
            name: "ts-dir-cycles".into(),
            paths: vec!["web/src/**".into()],
            exclude: vec!["**/*.test.ts".into()],
            granularity: CycleGranularity::Dir,
            ignore_type_only: false,
            from_default: false,
        }],
        ..Default::default()
    };
    let dir_edges = vec![
        edge("web/src/a/x.ts", ImportTarget::InternalFile("web/src/b/y.ts".into()), 1),
        edge("web/src/b/z.ts", ImportTarget::InternalFile("web/src/a/w.ts".into()), 2),
        edge("web/src/c/t.test.ts", ImportTarget::InternalFile("web/src/d/u.ts".into()), 3),
        edge("web/src/d/u.ts", ImportTarget::InternalFile("web/src/c/t.test.ts".into()), 4),
    ];
    let dir_diags = run_graph(&cfg_dir, &dir_edges, None).unwrap();
    assert_eq!(dir_diags.len(), 1, "expected 1 dir cycle (test excluded), got {:?}", dir_diags);
    assert!(dir_diags[0].message.contains("web/src/a -> web/src/b -> web/src/a"));
}

#[test]
fn forbid_imports_checks_direct_symbols_except_from_and_transitive_paths() {
    let cfg = GraphConfig {
        forbid_imports: vec![
            ForbidImportRule {
                name: "no-pgenum".into(),
                from: vec!["src/**".into()],
                except_from: vec!["src/db/schema.ts".into()],
                to: vec!["drizzle-orm/pg-core".into()],
                symbols: vec!["pgEnum".into()],
                ignore_type_only: false,
                transitive: false,
                severity: Severity::Error,
                why: Some("avoid pgEnum migrations".into()),
                hint: None,
            },
            ForbidImportRule {
                name: "no-transitive-managed".into(),
                from: vec!["api-gateway/internal/forward/**".into()],
                except_from: vec![],
                to: vec!["api-gateway/internal/managed/**".into()],
                symbols: vec![],
                ignore_type_only: false,
                transitive: true,
                severity: Severity::Error,
                why: Some("no transitive domain leak".into()),
                hint: None,
            },
        ],
        ..Default::default()
    };

    let mut bad_enum = edge("src/feature/x.ts", ImportTarget::External("drizzle-orm/pg-core".into()), 1);
    bad_enum.symbols = vec!["pgEnum".into()];
    let mut allowed_schema = edge("src/db/schema.ts", ImportTarget::External("drizzle-orm/pg-core".into()), 1);
    allowed_schema.symbols = vec!["pgEnum".into()];

    let mut hop1 = edge(
        "api-gateway/internal/forward/batches/h.go",
        ImportTarget::InternalPackage("api-gateway/internal/shared".into()),
        4,
    );
    hop1.from_pkg = Some("api-gateway/internal/forward/batches".into());
    let mut hop2 = edge(
        "api-gateway/internal/shared/helper.go",
        ImportTarget::InternalPackage("api-gateway/internal/managed/agents".into()),
        9,
    );
    hop2.from_pkg = Some("api-gateway/internal/shared".into());

    let diags = run_graph(&cfg, &[bad_enum, allowed_schema, hop1, hop2], None).unwrap();
    assert_eq!(diags.len(), 2, "expected direct + transitive forbid, got {:?}", diags);
    assert!(diags.iter().any(|d| d.message.contains("Transitive forbidden import")
        && d.message.contains("api-gateway/internal/shared")
        && d.message.contains("api-gateway/internal/managed/agents")));
}

#[test]
fn collect_rule_matches_subtracts_exclude_except_from_and_intersects_scope() {
    let cfg = GraphConfig {
        layer_stacks: vec![LayerStack {
            name: "web".into(),
            scope: Some("web/src/**".into()),
            exclude: vec!["**/*.test.ts".into()],
            allow_same_layer: true,
            layers: vec![LayerDef {
                name: "db".into(),
                paths: vec!["**/db/**".into()],
                can_import: None,
                allow_same_layer: None,
            }],
        }],
        isolate: vec![IsolateRule {
            name: "domains".into(),
            pattern: "src/domains/*/**".into(),
            exclude: vec!["**/*_test.ts".into()],
            allow_shared: vec![],
            why: None,
        }],
        forbid_imports: vec![ForbidImportRule {
            name: "no-zod".into(),
            from: vec!["src/a/**".into()],
            except_from: vec!["src/a/ok.ts".into()],
            to: vec!["zod".into()],
            symbols: vec![],
            ignore_type_only: true,
            transitive: false,
            severity: Severity::Error,
            why: None,
            hint: None,
        }],
        ..Default::default()
    };

    let files = vec![
        "other/db/outside.ts".to_string(),
        "src/domains/a/only_test.ts".to_string(),
        "src/a/ok.ts".to_string(),
    ];
    let counts = collect_rule_matches(&cfg, &files);
    assert!(counts.iter().any(|c| c.rule_id == "graph/layer/web/db" && c.matched_files == 0));
    assert!(counts.iter().any(|c| c.rule_id == "graph/isolate/domains" && c.matched_files == 0));
    assert!(counts.iter().any(|c| c.rule_id == "graph/forbid/no-zod" && c.matched_files == 0));
}

#[test]
fn forbid_imports_matches_dot_and_colon_external_prefixes_without_substring_false_positives() {
    let cfg = GraphConfig {
        forbid_imports: vec![
            ForbidImportRule {
                name: "no-jpa".into(),
                from: vec!["src/**".into()],
                except_from: vec![],
                to: vec!["jakarta.persistence".into()],
                symbols: vec![],
                ignore_type_only: false,
                transitive: false,
                severity: Severity::Error,
                why: None,
                hint: None,
            },
            ForbidImportRule {
                name: "no-lodash".into(),
                from: vec!["src/**".into()],
                except_from: vec![],
                to: vec!["lodash".into()],
                symbols: vec![],
                ignore_type_only: false,
                transitive: false,
                severity: Severity::Error,
                why: None,
                hint: None,
            },
            ForbidImportRule {
                name: "no-cpp-string".into(),
                from: vec!["src/**".into()],
                except_from: vec![],
                to: vec!["string".into()],
                symbols: vec![],
                ignore_type_only: false,
                transitive: false,
                severity: Severity::Error,
                why: None,
                hint: None,
            },
            ForbidImportRule {
                name: "no-ffi".into(),
                from: vec!["src/**".into()],
                except_from: vec![],
                to: vec!["std::ffi".into()],
                symbols: vec![],
                ignore_type_only: false,
                transitive: false,
                severity: Severity::Error,
                why: None,
                hint: None,
            },
        ],
        ..Default::default()
    };

    let edges = vec![
        edge("src/A.java", ImportTarget::External("jakarta.persistence".into()), 1),
        edge("src/B.java", ImportTarget::External("jakarta.persistence.Entity".into()), 2),
        edge("src/C.java", ImportTarget::External("jakarta.persistence_ext.Safe".into()), 3),
        edge("src/d.rs", ImportTarget::External("std::ffi::OsStr".into()), 4),
        edge("src/e.rs", ImportTarget::External("std::ffix::Safe".into()), 5),
        edge("src/f.ts", ImportTarget::External("lodash.debounce".into()), 6),
        edge("src/g.ts", ImportTarget::External("lodash/fp".into()), 7),
        edge("src/h.cpp", ImportTarget::External("string.h".into()), 8),
    ];

    let diags = run_graph(&cfg, &edges, None).unwrap();
    let files: Vec<&str> = diags.iter().map(|d| d.file.as_str()).collect();
    assert_eq!(files, vec!["src/A.java", "src/B.java", "src/d.rs", "src/g.ts"]);
}
