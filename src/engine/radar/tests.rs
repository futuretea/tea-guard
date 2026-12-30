use super::*;
use crate::model::{
    CommitEntry, EngineKind, GitHistory, IgnoreDirective, ImportEdge, RuleMatchCount,
    SourceFileMeta, UnresolvedImport,
};
use std::collections::BTreeMap;

#[test]
fn detects_fix_streak_hotspots_zombie_rules_ignores_and_unresolved() {
    let cfg = RadarConfig::default();
    let file_lines = BTreeMap::from([("src/db/repo.ts".into(), 400), ("src/ui/btn.ts".into(), 50)]);
    let input = RadarInput {
        file_lines,
        rule_matches: vec![
            RuleMatchCount { rule_id: "active-rule".into(), engine: EngineKind::Pattern, glob: "src/**/*.ts".into(), matched_files: 2 },
            RuleMatchCount { rule_id: "dead-rule".into(), engine: EngineKind::Graph, glob: "legacy/**/*.ts".into(), matched_files: 0 },
        ],
        ignores: vec![IgnoreDirective {
            file: "src/db/repo.ts".into(),
            comment_line: 10,
            target_line: Some(11),
            header_target_line: None,
            rule_id: "size/file-lines".into(),
            reason: "generated sql".into(),
        }],
        unresolved_imports: vec![UnresolvedImport {
            file: "src/db/repo.ts".into(),
            line: 2,
            specifier: "dyn".into(),
            reason: "dynamic import".into(),
        }],
        git_history: GitHistory {
            is_git_repo: true,
            has_commits: true,
            commits: vec![
                CommitEntry {
                    hash: "c3".into(),
                    subject: "fix(db): retry deadlock".into(),
                    is_fix: true,
                    files: vec![("src/db/repo.ts".into(), 20, 5)],
                    raw_file_count: 1,
                },
                CommitEntry {
                    hash: "c2".into(),
                    subject: "fix(db): null check".into(),
                    is_fix: true,
                    files: vec![("src/db/repo.ts".into(), 15, 2)],
                    raw_file_count: 1,
                },
                CommitEntry {
                    hash: "c1".into(),
                    subject: "fix: connection leak".into(),
                    is_fix: true,
                    files: vec![("src/db/repo.ts".into(), 10, 1)],
                    raw_file_count: 1,
                },
                CommitEntry {
                    hash: "c0".into(),
                    subject: "feat: button".into(),
                    is_fix: false,
                    files: vec![("src/ui/btn.ts".into(), 50, 0)],
                    raw_file_count: 1,
                },
            ],
        },
        ..Default::default()
    };

    let report = run_radar(&cfg, &GraphConfig::default(), &input);
    assert_eq!(report.schema_version, 1);
    assert!(report.git_available);
    assert_eq!(report.hotspots[0].file, "src/db/repo.ts");
    assert_eq!(report.hotspots[0].touches, 3);
    assert_eq!(report.hotspots[0].score, 1200);
    assert_eq!(report.fix_streak_alerts.len(), 1);
    assert_eq!(report.fix_streak_alerts[0].directory, "src/db");
    assert_eq!(report.fix_streak_alerts[0].consecutive_fixes, 3);
    assert_eq!(report.zombie_rules.len(), 1);
    assert_eq!(report.zombie_rules[0].rule_id, "dead-rule");
    assert_eq!(report.ignore_count, 1);
    assert_eq!(report.ignores_by_rule.get("size/file-lines"), Some(&1));
    assert_eq!(report.unresolved_import_count, 1);
}

#[test]
fn degrades_gracefully_when_git_unavailable() {
    let cfg = RadarConfig::default();
    let input = RadarInput {
        git_history: GitHistory {
            is_git_repo: false,
            has_commits: false,
            commits: Vec::new(),
        },
        rule_matches: vec![RuleMatchCount {
            rule_id: "orphan".into(),
            engine: EngineKind::Pattern,
            glob: "none/**".into(),
            matched_files: 0,
        }],
        ..Default::default()
    };

    let report = run_radar(&cfg, &GraphConfig::default(), &input);
    assert_eq!(report.schema_version, 1);
    assert!(!report.git_available);
    assert!(!report.warnings.is_empty());
    assert_eq!(report.zombie_rules.len(), 1);
}

fn mk_commit(hash: &str, subject: &str, is_fix: bool, files: Vec<(&str, usize, usize)>) -> CommitEntry {
    let raw_file_count = files.len();
    CommitEntry {
        hash: hash.into(),
        subject: subject.into(),
        is_fix,
        files: files.into_iter().map(|(p, a, d)| (p.into(), a, d)).collect(),
        raw_file_count,
    }
}

#[test]
fn fix_streak_resets_on_non_fix_commit_and_counts_each_commit_once_per_dir() {
    let cfg = RadarConfig::default();
    let input = RadarInput {
        git_history: GitHistory {
            is_git_repo: true,
            has_commits: true,
            commits: vec![
                mk_commit("c5", "fix: patch a+b", true, vec![("src/db/a.ts", 2, 1), ("src/db/b.ts", 1, 0)]),
                mk_commit("c4", "fix: patch a", true, vec![("src/db/a.ts", 3, 1)]),
                mk_commit("c3", "feat: schema", false, vec![("src/db/a.ts", 10, 0)]),
                mk_commit("c2", "fix: older 1", true, vec![("src/db/a.ts", 5, 0)]),
                mk_commit("c1", "fix: older 2", true, vec![("src/db/a.ts", 5, 0)]),
                mk_commit("r3", "fix: root 3", true, vec![("Cargo.toml", 1, 0)]),
                mk_commit("r2", "fix: root 2", true, vec![("Cargo.toml", 1, 0)]),
                mk_commit("r1", "fix: root 1", true, vec![("Cargo.toml", 1, 0)]),
            ],
        },
        ..Default::default()
    };

    let report = run_radar(&cfg, &GraphConfig::default(), &input);
    assert_eq!(report.fix_streak_alerts.len(), 1);
    let alert = &report.fix_streak_alerts[0];
    assert_eq!((alert.directory.as_str(), alert.consecutive_fixes, alert.recent_commits.len()), (".", 3, 3));
}

#[test]
fn large_file_growth_ranks_positive_net_growth_and_truncates() {
    let cfg = RadarConfig { top_hotspots: 2, ..RadarConfig::default() };
    let input = RadarInput {
        file_lines: BTreeMap::from([("src/a.ts".into(), 120), ("src/b.ts".into(), 200), ("src/c.ts".into(), 90)]),
        git_history: GitHistory {
            is_git_repo: true,
            has_commits: true,
            commits: vec![
                mk_commit("c2", "feat: grow", false, vec![("src/b.ts", 40, 10), ("src/a.ts", 30, 0)]),
                mk_commit("c1", "refactor: trim", false, vec![("src/c.ts", 5, 20), ("src/z.ts", 50, 0)]),
            ],
        },
        ..Default::default()
    };

    let report = run_radar(&cfg, &GraphConfig::default(), &input);
    assert_eq!(report.large_file_growth.len(), 2);
    assert_eq!(
        (&report.large_file_growth[0].file, report.large_file_growth[0].net_lines_added, report.large_file_growth[0].current_loc),
        (&"src/z.ts".to_string(), 50, 0)
    );
    assert_eq!(
        (&report.large_file_growth[1].file, report.large_file_growth[1].net_lines_added, report.large_file_growth[1].current_loc),
        (&"src/a.ts".to_string(), 30, 120)
    );

    let no_commits = RadarInput {
        git_history: GitHistory { is_git_repo: true, has_commits: false, commits: Vec::new() },
        ..Default::default()
    };
    let empty = run_radar(&cfg, &GraphConfig::default(), &no_commits);
    assert!(!empty.git_available);
    assert_eq!(empty.warnings, vec!["Git repository has no commits yet; skipping Git history metrics."]);
}

#[test]
fn detects_orphan_modules_respecting_go_packages_rust_mods_and_static_web_assets() {
    let cfg = RadarConfig {
        orphan_exclude: vec!["src/plugin_entry.ts".into()],
        ..RadarConfig::default()
    };
    let input = RadarInput {
        source_files: vec![
            SourceFileMeta { file: "src/index.ts".into(), loc: 10, language: "typescript".into() },
            SourceFileMeta { file: "src/used.ts".into(), loc: 40, language: "typescript".into() },
            SourceFileMeta { file: "src/dead.ts".into(), loc: 80, language: "typescript".into() },
            SourceFileMeta { file: "src/assets/unused.ts".into(), loc: 70, language: "typescript".into() },
            SourceFileMeta { file: "internal/gui/assets/app.js".into(), loc: 500, language: "javascript".into() },
            SourceFileMeta { file: "site/public/deck.js".into(), loc: 300, language: "javascript".into() },
            SourceFileMeta { file: "static/boot.ts".into(), loc: 50, language: "typescript".into() },
            SourceFileMeta { file: "src/plugin_entry.ts".into(), loc: 20, language: "typescript".into() },
            SourceFileMeta { file: "pkg/db/conn.go".into(), loc: 50, language: "go".into() },
            SourceFileMeta { file: "client.go".into(), loc: 45, language: "go".into() },
            SourceFileMeta { file: "pkg/unused/old.go".into(), loc: 60, language: "go".into() },
            SourceFileMeta { file: "src/sub.rs".into(), loc: 30, language: "rust".into() },
        ],
        import_edges: vec![
            ImportEdge {
                from_file: "src/index.ts".into(),
                from_pkg: None,
                is_external_test_pkg: false,
                target: ImportTarget::InternalFile("src/used.ts".into()),
                raw_specifier: "./used".into(),
                line: 1,
                symbols: vec![],
                is_type_only: false,
                is_relative_parent: false,
            },
            ImportEdge {
                from_file: "cmd/app/main.go".into(),
                from_pkg: Some("cmd/app".into()),
                is_external_test_pkg: false,
                target: ImportTarget::InternalPackage("pkg/db".into()),
                raw_specifier: "example.com/pkg/db".into(),
                line: 3,
                symbols: vec![],
                is_type_only: false,
                is_relative_parent: false,
            },
            ImportEdge {
                from_file: "cmd/app/main.go".into(),
                from_pkg: Some("cmd/app".into()),
                is_external_test_pkg: false,
                target: ImportTarget::InternalPackage(".".into()),
                raw_specifier: "example.com".into(),
                line: 4,
                symbols: vec![],
                is_type_only: false,
                is_relative_parent: false,
            },
        ],
        rust_mod_targets: BTreeSet::from(["src/sub.rs".to_string()]),
        ..Default::default()
    };
    let report = run_radar(&cfg, &GraphConfig::default(), &input);
    assert_eq!(report.orphan_count, 3, "got: {:?}", report.orphan_files);
    assert_eq!(report.orphan_files[0].file, "src/dead.ts");
    assert_eq!(report.orphan_files[1].file, "src/assets/unused.ts");
    assert_eq!(report.orphan_files[2].file, "pkg/unused/old.go");
}

#[test]
fn radar_computes_structure_dependency_todo_summaries_and_respects_scope_without_false_orphans() {
    use crate::model::CommentLine;

    let cfg = RadarConfig::default();
    let input = RadarInput {
        file_lines: BTreeMap::from([
            ("src/a/foo_bar.ts".into(), 20),
            ("src/a/baz-qux.ts".into(), 10),
            ("src/utils/deep/x/y/z/file.ts".into(), 5),
            ("src/b/app.ts".into(), 15),
        ]),
        source_files: vec![
            SourceFileMeta { file: "src/a/foo_bar.ts".into(), loc: 20, language: "typescript".into() },
            SourceFileMeta { file: "src/a/baz-qux.ts".into(), loc: 10, language: "typescript".into() },
            SourceFileMeta { file: "src/b/app.ts".into(), loc: 15, language: "typescript".into() },
        ],
        import_edges: vec![
            ImportEdge {
                from_file: "src/b/app.ts".into(),
                from_pkg: None,
                is_external_test_pkg: false,
                target: ImportTarget::InternalFile("src/a/foo_bar.ts".into()),
                raw_specifier: "../a/foo_bar".into(),
                line: 1,
                symbols: vec![],
                is_type_only: false,
                is_relative_parent: true,
            },
            ImportEdge {
                from_file: "src/a/foo_bar.ts".into(),
                from_pkg: None,
                is_external_test_pkg: false,
                target: ImportTarget::InternalFile("src/b/app.ts".into()),
                raw_specifier: "../b/app".into(),
                line: 1,
                symbols: vec![],
                is_type_only: false,
                is_relative_parent: true,
            },
        ],
        file_comments: BTreeMap::from([
            (
                "src/a/foo_bar.ts".into(),
                vec![
                    CommentLine { line: 2, text: "// TODO: bare".into(), is_inline: false },
                    CommentLine { line: 3, text: "// FIXME(#123): tracked".into(), is_inline: false },
                ],
            ),
            (
                "src/b/app.ts".into(),
                vec![CommentLine { line: 4, text: "// HACK: outside scope".into(), is_inline: false }],
            ),
        ]),
        ..Default::default()
    };

    let full = run_radar(&cfg, &GraphConfig::default(), &input);
    let st = full.structure_summary.as_ref().unwrap();
    assert_eq!(st.max_depth, 6);
    assert!(st.suspect_bucket_dirs.contains(&"src/utils".to_string()));
    assert!(st.mixed_naming_dirs.iter().any(|m| m.directory == "src/a"));
    let dep = full.dependency_summary.as_ref().unwrap();
    assert_eq!(dep.dir_cycles.len(), 1);
    assert_eq!(dep.dir_cycles[0].directories, vec!["src/a", "src/b"]);
    let td = full.todo_summary.as_ref().unwrap();
    assert_eq!((td.total, td.bare_count, td.linked_count), (3, 2, 1));

    // Scoped to src/a: src/a/foo_bar.ts is imported by src/b/app.ts -> NOT an orphan!
    let mut scoped_input = input;
    scoped_input.scope_patterns = vec!["src/a".into()];
    scoped_input.scope_files = Some(BTreeSet::from(["src/a/foo_bar.ts".into(), "src/a/baz-qux.ts".into()]));
    scoped_input.scope_dirs = Some(BTreeSet::from(["src/a".into()]));
    let scoped = run_radar(&cfg, &GraphConfig::default(), &scoped_input);
    assert!(!scoped.orphan_files.iter().any(|o| o.file == "src/a/foo_bar.ts"));
    assert!(scoped.orphan_files.iter().any(|o| o.file == "src/a/baz-qux.ts"));
    let scoped_td = scoped.todo_summary.as_ref().unwrap();
    assert_eq!((scoped_td.total, scoped_td.bare_count, scoped_td.linked_count), (2, 1, 1));
}

#[test]
fn radar_focuses_hotspots_and_mixed_naming_on_source_and_activates_swift_targets() {
    let cfg = RadarConfig::default();
    let input = RadarInput {
        file_lines: BTreeMap::from([
            ("ios-native/project.yml".into(), 100),
            ("ios-native/Alma/App/AlmaApp.swift".into(), 80),
            ("ios-native/Alma/Chat/ChatView.swift".into(), 300),
            ("ios-native/DeadTarget/Unused.swift".into(), 120),
            ("locales/en.json".into(), 9000),
            ("android/AndroidManifest.xml".into(), 50),
            ("android/baseline-prof.txt".into(), 20),
            ("android/app_screen.kt".into(), 60),
        ]),
        source_files: vec![
            SourceFileMeta { file: "ios-native/Alma/App/AlmaApp.swift".into(), loc: 80, language: "swift".into() },
            SourceFileMeta { file: "ios-native/Alma/Chat/ChatView.swift".into(), loc: 300, language: "swift".into() },
            SourceFileMeta { file: "ios-native/DeadTarget/Unused.swift".into(), loc: 120, language: "swift".into() },
            SourceFileMeta { file: "android/app_screen.kt".into(), loc: 60, language: "kotlin".into() },
        ],
        entrypoint_files: BTreeSet::from(["ios-native/Alma/App/AlmaApp.swift".into()]),
        git_history: GitHistory {
            is_git_repo: true,
            has_commits: true,
            commits: vec![
                mk_commit("c2", "feat: update ui and i18n", false, vec![("locales/en.json", 50, 0), ("ios-native/Alma/Chat/ChatView.swift", 10, 0)]),
                mk_commit("c1", "feat: i18n", false, vec![("locales/en.json", 40, 0)]),
            ],
        },
        ..Default::default()
    };

    let report = run_radar(&cfg, &GraphConfig::default(), &input);
    // Hotspots focus on source files when present (skipping locales/en.json)
    assert_eq!(report.hotspots.len(), 1, "hotspots: {:?}", report.hotspots);
    assert_eq!(report.hotspots[0].file, "ios-native/Alma/Chat/ChatView.swift");

    // Mixed naming ignores non-source config files (AndroidManifest.xml vs baseline-prof.txt)
    let st = report.structure_summary.as_ref().unwrap();
    assert!(
        !st.mixed_naming_dirs.iter().any(|m| m.directory == "android"),
        "non-source files must not trigger mixed naming: {:?}",
        st.mixed_naming_dirs
    );

    // Swift sibling inside target containing @main is alive; separate target without entry is orphan
    let orphans: Vec<&str> = report.orphan_files.iter().map(|o| o.file.as_str()).collect();
    assert!(!orphans.contains(&"ios-native/Alma/Chat/ChatView.swift"), "orphans: {orphans:?}");
    assert!(orphans.contains(&"ios-native/DeadTarget/Unused.swift"), "orphans: {orphans:?}");
}

#[test]
fn nested_swift_package_manifest_does_not_hide_dead_targets_and_non_source_scope_keeps_hotspots() {
    let cfg = RadarConfig::default();
    let pkg_input = RadarInput {
        file_lines: BTreeMap::from([
            ("ios-native/Package.swift".into(), 30),
            ("ios-native/Sources/DeadMod/Dead.swift".into(), 50),
            ("docs/guide.md".into(), 400),
        ]),
        source_files: vec![
            SourceFileMeta { file: "ios-native/Package.swift".into(), loc: 30, language: "swift".into() },
            SourceFileMeta { file: "ios-native/Sources/DeadMod/Dead.swift".into(), loc: 50, language: "swift".into() },
        ],
        git_history: GitHistory {
            is_git_repo: true,
            has_commits: true,
            commits: vec![mk_commit("c1", "docs: update", false, vec![("docs/guide.md", 20, 0)])],
        },
        ..Default::default()
    };
    let pkg_rep = run_radar(&cfg, &GraphConfig::default(), &pkg_input);
    assert!(
        pkg_rep.orphan_files.iter().any(|o| o.file == "ios-native/Sources/DeadMod/Dead.swift"),
        "nested Package.swift must not hide dead target: {:?}",
        pkg_rep.orphan_files
    );

    let mut scoped_docs = pkg_input;
    scoped_docs.scope_patterns = vec!["docs/**".into()];
    scoped_docs.scope_files = Some(BTreeSet::from(["docs/guide.md".into()]));
    scoped_docs.scope_dirs = Some(BTreeSet::from(["docs".into()]));
    let scoped_rep = run_radar(&cfg, &GraphConfig::default(), &scoped_docs);
    assert_eq!(scoped_rep.hotspots.len(), 1);
    assert_eq!(scoped_rep.hotspots[0].file, "docs/guide.md");
}

fn build_hidden_co_change_input() -> RadarInput {
    let bulk_commit = CommitEntry {
        hash: "bulk".into(),
        subject: "chore: repo-wide format".into(),
        is_fix: false,
        files: vec![("src/busy_x.ts".into(), 1, 0), ("src/busy_y.ts".into(), 1, 0)],
        raw_file_count: 25,
    };

    let file_lines = BTreeMap::from([
        ("src/a.ts".into(), 50),
        ("src/b.ts".into(), 40),
        ("docs/API.md".into(), 30),
        ("src/covered_a.ts".into(), 30),
        ("src/covered_b.ts".into(), 30),
        ("docs/foo.md".into(), 20),
        ("docs/foo.zh.md".into(), 20),
        ("docs/bar.zh.md".into(), 20),
        ("locales/en.json".into(), 20),
        ("locales/zh.json".into(), 20),
        ("mirror/en.json".into(), 20),
        ("mirror/src.txt".into(), 10),
        ("mirror/dst.txt".into(), 10),
        ("src/busy_x.ts".into(), 50),
        ("src/busy_y.ts".into(), 50),
    ]);

    RadarInput {
        file_lines,
        git_history: GitHistory {
            is_git_repo: true,
            has_commits: true,
            commits: vec![
                mk_commit("rel2", "v1.2.3", false, vec![("src/a.ts", 1, 1)]),
                mk_commit("rel1", "1.2.2", false, vec![("src/a.ts", 1, 1)]),
                mk_commit("h3", "Revert \"feat: broken parser\"", false, vec![("src/a.ts", 10, 2), ("src/b.ts", 8, 1), ("docs/API.md", 2, 0)]),
                mk_commit("h2", "revert!: breaking rollback", false, vec![("src/a.ts", 5, 1), ("src/b.ts", 4, 1), ("docs/API.md", 2, 0)]),
                mk_commit("h1", "feat: pair 1", false, vec![("src/a.ts", 5, 1), ("src/b.ts", 4, 1), ("docs/API.md", 2, 0)]),
                mk_commit("d3", "feat: d3", false, vec![("src/covered_a.ts", 2, 0), ("src/covered_b.ts", 2, 0)]),
                mk_commit("d2", "feat: d2", false, vec![("src/covered_a.ts", 2, 0), ("src/covered_b.ts", 2, 0)]),
                mk_commit("d1", "feat: d1", false, vec![("src/covered_a.ts", 2, 0), ("src/covered_b.ts", 2, 0)]),
                mk_commit("p3", "docs: p3", false, vec![("docs/foo.md", 1, 0), ("docs/foo.zh.md", 1, 0), ("docs/bar.zh.md", 1, 0)]),
                mk_commit("p2", "docs: p2", false, vec![("docs/foo.md", 1, 0), ("docs/foo.zh.md", 1, 0), ("docs/bar.zh.md", 1, 0)]),
                mk_commit("p1", "docs: p1", false, vec![("docs/foo.md", 1, 0), ("docs/foo.zh.md", 1, 0), ("docs/bar.zh.md", 1, 0)]),
                // locales/en.json <-> locales/zh.json (key_parity) + locales/en.json <-> mirror/en.json (mirror)
                // transitively covers mirror/en.json <-> locales/zh.json!
                mk_commit("k3", "i18n: k3", false, vec![("locales/en.json", 1, 0), ("locales/zh.json", 1, 0), ("mirror/en.json", 1, 0)]),
                mk_commit("k2", "i18n: k2", false, vec![("locales/en.json", 1, 0), ("locales/zh.json", 1, 0), ("mirror/en.json", 1, 0)]),
                mk_commit("k1", "i18n: k1", false, vec![("locales/en.json", 1, 0), ("locales/zh.json", 1, 0), ("mirror/en.json", 1, 0)]),
                mk_commit("m3", "mirror: m3", false, vec![("mirror/src.txt", 1, 0), ("mirror/dst.txt", 1, 0)]),
                mk_commit("m2", "mirror: m2", false, vec![("mirror/src.txt", 1, 0), ("mirror/dst.txt", 1, 0)]),
                mk_commit("m1", "mirror: m1", false, vec![("mirror/src.txt", 1, 0), ("mirror/dst.txt", 1, 0)]),
                bulk_commit.clone(),
                bulk_commit.clone(),
                bulk_commit,
            ],
        },
        ..Default::default()
    }
}

fn build_declared_contracts() -> (Vec<crate::config::CoChangeRule>, crate::config::SyncConfig) {
    use crate::config::{CoChangeRule, KeyParityRule, MirrorRule, SyncConfig};
    use crate::model::Severity;

    let cc = |id: &str, when: &str, req: &str| CoChangeRule {
        id: id.into(),
        when: vec![when.into()],
        exclude: vec![],
        when_matching: None,
        require: vec![req.into()],
        require_all: false,
        severity: Severity::Error,
        message: "sync".into(),
        why: None,
        hint: None,
    };
    let mirror = |name: &str, source: &str, target: &str| MirrorRule {
        name: name.into(),
        source: source.into(),
        target: target.into(),
        exclude: vec![],
        ignore_line_endings: true,
        severity: Severity::Error,
        why: None,
        hint: None,
    };
    let co_changes = vec![
        cc("hub-api-docs", "src/*.ts", "docs/API.md"),
        cc("static-pair", "src/covered_a.ts", "src/covered_b.ts"),
        cc("param-docs", "docs/{stem}.md", "docs/{stem}.zh.md"),
    ];
    let sync = SyncConfig {
        mirrors: vec![
            mirror("m1", "mirror/src.txt", "mirror/dst.txt"),
            mirror("m-en", "locales/en.json", "mirror/en.json"),
        ],
        key_parity: vec![KeyParityRule {
            name: "i18n".into(),
            base: "locales/en.json".into(),
            targets: vec!["locales/*.json".into()],
            exclude: vec![],
            forbid_extra: true,
            forbid_empty: false,
            ignore_plural_suffixes: vec![],
            allowlist: vec![],
            severity: Severity::Error,
            why: None,
            hint: None,
        }],
    };
    (co_changes, sync)
}

#[test]
fn radar_filters_ignored_commits_and_detects_hidden_co_changes_and_revert_hotspots() {
    let cfg = RadarConfig {
        max_commits: 20,
        ignore_commit_patterns: vec![r"^v?\d+\.\d+\.\d+$".into()],
        co_change_min_commits: 3,
        co_change_min_confidence_pct: 70,
        top_hidden_co_changes: 10,
        ..RadarConfig::default()
    };
    let input = build_hidden_co_change_input();
    let (co_changes, sync) = build_declared_contracts();
    let report = run_radar_with_contracts(&cfg, &GraphConfig::default(), &co_changes, &sync, &input);

    assert!(
        report.revert_hotspots.iter().any(|r| r.directory == "src" && r.revert_count == 2),
        "revert_hotspots: {:?}",
        report.revert_hotspots
    );
    let pairs: Vec<(&str, &str)> = report
        .hidden_co_changes
        .iter()
        .map(|h| (h.file_a.as_str(), h.file_b.as_str()))
        .collect();
    assert!(
        pairs.contains(&("src/a.ts", "src/b.ts")),
        "broad co_change hub (docs/API.md) must not suppress src/a.ts <-> src/b.ts: {pairs:?}"
    );
    assert!(!pairs.contains(&("docs/API.md", "src/a.ts")), "direct hub edge should be suppressed: {pairs:?}");
    assert!(
        pairs.contains(&("docs/bar.zh.md", "docs/foo.md")),
        "mismatched parameterized stem must not be suppressed: {pairs:?}"
    );
    assert!(!pairs.contains(&("src/covered_a.ts", "src/covered_b.ts")), "pairs: {pairs:?}");
    assert!(!pairs.contains(&("docs/foo.md", "docs/foo.zh.md")), "pairs: {pairs:?}");
    assert!(!pairs.contains(&("locales/en.json", "locales/zh.json")), "pairs: {pairs:?}");
    assert!(!pairs.contains(&("locales/zh.json", "mirror/en.json")), "transitive mirror+key_parity should be suppressed: {pairs:?}");
    assert!(!pairs.contains(&("mirror/src.txt", "mirror/dst.txt")), "pairs: {pairs:?}");
    assert!(!pairs.contains(&("src/busy_x.ts", "src/busy_y.ts")), "pairs: {pairs:?}");
}
