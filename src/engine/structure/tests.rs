use super::*;
use std::fs;
use tempfile::TempDir;

fn snap(rel: &str) -> FileSnapshot {
    FileSnapshot {
        rel_path: rel.into(),
        content: String::new(),
        line_count: 1,
    }
}

#[test]
fn enforces_vague_dir_names_tombstones_caps_overrides_and_depth() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("legacy/facade")).unwrap();

    let cfg = StructureConfig {
        paths: vec!["src/**".into()],
        exclude: vec!["**/*_test.go".into()],
        forbid_dir_names: vec!["utils".into(), "common".into()],
        forbid_paths: vec!["legacy/facade".into()],
        max_files_per_dir: Some(2),
        max_subdirs_per_dir: Some(1),
        max_depth: Some(3),
        overrides: vec![StructureDirOverride {
            path: "src/ok_many".into(),
            max_files: Some(4),
            max_subdirs: None,
        }],
        ..StructureConfig::default()
    };
    let files = vec![
        snap("src/utils/a.ts"),
        snap("src/crowded/1.ts"),
        snap("src/crowded/2.ts"),
        snap("src/crowded/3.ts"),
        snap("src/crowded/4_test.go"),
        snap("src/ok_many/1.ts"),
        snap("src/ok_many/2.ts"),
        snap("src/ok_many/3.ts"),
        snap("src/a/b/c/deep.ts"),
    ];

    let diags = run_structure(dir.path(), &cfg, &files).unwrap();
    let ids: Vec<&str> = diags.iter().map(|d| d.rule_id.as_str()).collect();
    assert!(ids.contains(&"structure/forbid-path"), "diags: {:?}", diags);
    assert!(ids.contains(&"structure/forbid-dir-name"), "diags: {:?}", diags);
    assert!(ids.contains(&"structure/max-files-per-dir"), "diags: {:?}", diags);
    assert!(ids.contains(&"structure/max-subdirs"), "diags: {:?}", diags);
    assert!(ids.contains(&"structure/max-depth"), "diags: {:?}", diags);
    assert!(!diags.iter().any(|d| d.file == "src/ok_many"), "override should allow src/ok_many");
    assert!(!diags.iter().any(|d| d.file.is_empty()), "out-of-scope root ancestor must not be flagged");
}

#[test]
fn skips_out_of_scope_ancestor_dirs_and_rejects_parent_traversal_forbid_paths() {
    let dir = TempDir::new().unwrap();
    let cfg_scope = StructureConfig {
        paths: vec!["packages/utils/src/**".into()],
        forbid_dir_names: vec!["utils".into()],
        max_subdirs_per_dir: Some(1),
        ..Default::default()
    };
    let diags = run_structure(dir.path(), &cfg_scope, &[snap("packages/utils/src/a.ts")]).unwrap();
    assert!(diags.is_empty(), "ancestor packages/utils outside scope must not trigger: {:?}", diags);

    let cfg_escape = StructureConfig {
        forbid_paths: vec!["../outside".into()],
        ..Default::default()
    };
    assert!(matches!(run_structure(dir.path(), &cfg_escape, &[]), Err(AppError::Config(_))));

    let cfg_ext = StructureConfig {
        paths: vec!["src/**/*.ts".into()],
        forbid_dir_names: vec!["utils".into()],
        max_files_per_dir: Some(1),
        ..Default::default()
    };
    let ext_diags = run_structure(
        dir.path(),
        &cfg_ext,
        &[snap("src/utils/sub/a.ts"), snap("src/utils/sub/b.ts")],
    )
    .unwrap();
    assert!(ext_diags.iter().any(|d| d.rule_id == "structure/forbid-dir-name" && d.file == "src/utils"), "diags: {:?}", ext_diags);
    assert!(ext_diags.iter().any(|d| d.rule_id == "structure/max-files-per-dir" && d.file == "src/utils/sub"), "diags: {:?}", ext_diags);

    let cfg_nonrec = StructureConfig {
        paths: vec!["packages/index.ts".into(), "packages/utils/src/**".into()],
        forbid_dir_names: vec!["utils".into()],
        ..Default::default()
    };
    let nonrec_diags = run_structure(
        dir.path(),
        &cfg_nonrec,
        &[snap("packages/index.ts"), snap("packages/utils/src/a.ts")],
    )
    .unwrap();
    assert!(nonrec_diags.is_empty(), "non-recursive pattern must not widen onto packages/utils: {:?}", nonrec_diags);

    let cfg_root_ov = StructureConfig {
        max_files_per_dir: Some(1),
        overrides: vec![StructureDirOverride { path: ".".into(), max_files: Some(3), max_subdirs: None }],
        ..Default::default()
    };
    let root_diags = run_structure(dir.path(), &cfg_root_ov, &[snap("a.ts"), snap("b.ts")]).unwrap();
    assert!(root_diags.is_empty(), "root '.' override should allow 2 root files: {:?}", root_diags);

    fs::write(dir.path().join("legacy_file"), "hi").unwrap();
    let cfg_enotdir = StructureConfig {
        forbid_paths: vec!["legacy_file/nested".into()],
        ..Default::default()
    };
    assert!(run_structure(dir.path(), &cfg_enotdir, &[]).unwrap().is_empty());
}

#[test]
fn detects_stale_relaxing_overrides_and_ignores_tightening_overrides() {
    let cfg = StructureConfig {
        paths: vec!["src/**".into()],
        max_files_per_dir: Some(5),
        overrides: vec![
            StructureDirOverride { path: "src/shrunk".into(), max_files: Some(10), max_subdirs: None },
            StructureDirOverride { path: "src/strict".into(), max_files: Some(2), max_subdirs: None },
            StructureDirOverride { path: "src/still_big".into(), max_files: Some(10), max_subdirs: None },
        ],
        ..Default::default()
    };
    let files = vec![
        snap("src/shrunk/a.ts"),
        snap("src/strict/a.ts"),
        snap("src/still_big/1.ts"),
        snap("src/still_big/2.ts"),
        snap("src/still_big/3.ts"),
        snap("src/still_big/4.ts"),
        snap("src/still_big/5.ts"),
        snap("src/still_big/6.ts"),
    ];
    let stale = collect_stale_overrides(&cfg, &files);
    assert_eq!(stale.len(), 1, "got: {stale:?}");
    assert_eq!(stale[0].target, "src/shrunk");
}
