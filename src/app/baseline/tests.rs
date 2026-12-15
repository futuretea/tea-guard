use super::*;
use crate::model::assign_fingerprints;
use tempfile::TempDir;

#[test]
fn round_trip_write_and_apply_preserves_reason_and_owner() {
    let dir = TempDir::new().unwrap();
    let cfg = BaselineConfig {
        path: Some("tea-guard-baseline.yaml".into()),
        fail_on_stale: true,
        require_reason: false,
        require_owner: false,
    };
    let mut diags = vec![Diagnostic::new(
        "openapi/missing-operation-id",
        EngineKind::OpenApi,
        Severity::Error,
        "api/openapi.json",
        10,
        "GET /users missing operationId",
    )];
    assign_fingerprints(&mut diags);

    let (rel, count) = write_baseline_file(dir.path(), &cfg, &diags, |_| true).unwrap();
    assert_eq!(rel, "tea-guard-baseline.yaml");
    assert_eq!(count, 1);

    // Manually add reason & owner, then refresh and ensure they are preserved.
    let path = dir.path().join(&rel);
    let updated = format!(
        "{}    reason: \"legacy v1\"\n    owner: \"team-api\"\n",
        std::fs::read_to_string(&path).unwrap()
    );
    std::fs::write(&path, updated).unwrap();

    let (_, count2) = write_baseline_file(dir.path(), &cfg, &diags, |_| true).unwrap();
    assert_eq!(count2, 1);
    let reread = io::parse_baseline_str(&std::fs::read_to_string(&path).unwrap(), &rel).unwrap();
    assert_eq!(reread.entries[0].reason.as_deref(), Some("legacy v1"));
    assert_eq!(reread.entries[0].owner.as_deref(), Some("team-api"));

    let outcome = apply_baseline(
        dir.path(),
        &cfg,
        &LockedConfig::default(),
        diags,
        &[],
        "tea-guard.yaml",
        BaselineStaleMode::FullRepo,
        None,
        |_| true,
    )
    .unwrap();
    assert_eq!(outcome.suppressed_count, 1);
    assert!(outcome.diagnostics.is_empty());
}

#[test]
fn baseline_stale_mode_respects_scoped_and_skip_modes() {
    let dir = TempDir::new().unwrap();
    let cfg = BaselineConfig {
        path: Some("tea-guard-baseline.yaml".into()),
        fail_on_stale: true,
        require_reason: false,
        require_owner: false,
    };
    let mut initial = vec![
        Diagnostic::new("pattern/a", EngineKind::Pattern, Severity::Error, "src/a/one.ts", 1, "m1"),
        Diagnostic::new("pattern/b", EngineKind::Pattern, Severity::Error, "src/other/two.ts", 1, "m2"),
    ];
    assign_fingerprints(&mut initial);
    write_baseline_file(dir.path(), &cfg, &initial, |_| true).unwrap();

    let is_in_a = |p: &str| p == "src/a" || p.starts_with("src/a/");
    let diag_in_a = |d: &Diagnostic| is_in_a(&d.file);
    let files = vec![
        FileSnapshot { rel_path: "src/a/one.ts".into(), content: "x\n".into(), line_count: 1 },
        FileSnapshot { rel_path: "src/other/two.ts".into(), content: "y\n".into(), line_count: 1 },
    ];
    // Keep only src/a diagnostic active; src/other is omitted from active diags in a scoped run.
    let active_a = vec![initial[0].clone()];
    let scoped = apply_baseline(
        dir.path(),
        &cfg,
        &LockedConfig::default(),
        active_a.clone(),
        &files,
        "tea-guard.yaml",
        BaselineStaleMode::ScopedAll(&is_in_a),
        Some(&diag_in_a),
        |_| true,
    )
    .unwrap();
    assert_eq!(scoped.suppressed_count, 1);
    assert!(scoped.diagnostics.is_empty(), "must not flag src/other as stale: {:?}", scoped.diagnostics);

    // Skip mode (--files fast path) with only a single file snapshot must not emit stale for src/other
    let skipped = apply_baseline(
        dir.path(),
        &cfg,
        &LockedConfig::default(),
        active_a,
        &files[..1],
        "tea-guard.yaml",
        BaselineStaleMode::Skip,
        None,
        |_| true,
    )
    .unwrap();
    assert_eq!(skipped.suppressed_count, 1);
    assert!(skipped.diagnostics.is_empty(), "Skip mode must not emit stale: {:?}", skipped.diagnostics);
}

#[test]
fn prune_baseline_never_adds_new_violations_and_preserves_metadata() {
    let dir = TempDir::new().unwrap();
    let cfg = BaselineConfig {
        path: Some("tea-guard-baseline.yaml".into()),
        fail_on_stale: true,
        require_reason: false,
        require_owner: false,
    };

    // Missing baseline file fails cleanly with Config error (never auto-creates)
    assert!(prune_baseline_file(dir.path(), &cfg, &[], |_| true).is_err());

    let mut initial = vec![
        Diagnostic::new("pattern/r1", EngineKind::Pattern, Severity::Error, "src/a.ts", 1, "fixed"),
        Diagnostic::new("pattern/r2", EngineKind::Pattern, Severity::Error, "src/b.ts", 1, "still active"),
    ];
    assign_fingerprints(&mut initial);
    write_baseline_file(dir.path(), &cfg, &initial, |_| true).unwrap();

    // Attach reason/owner to entry 2
    let path = dir.path().join("tea-guard-baseline.yaml");
    let raw = std::fs::read_to_string(&path).unwrap().replace(
        "message: \"still active\"\n",
        "message: \"still active\"\n    reason: \"legacy\"\n    owner: \"team-core\"\n",
    );
    std::fs::write(&path, raw).unwrap();

    // Now active diagnostics contain entry 2 + a brand-new violation 3 (entry 1 is fixed)
    let mut new_diag = Diagnostic::new("pattern/r3", EngineKind::Pattern, Severity::Error, "src/c.ts", 1, "brand new");
    assign_fingerprints(std::slice::from_mut(&mut new_diag));
    let active = vec![initial[1].clone(), new_diag];

    let pruned = prune_baseline_file(dir.path(), &cfg, &active, |_| true).unwrap();
    assert_eq!(pruned.removed_count, 1);
    assert_eq!(pruned.kept_count, 1);
    assert_eq!(pruned.unbaselined_errors, 1);
    assert!(pruned.changed);

    let reread = io::parse_baseline_str(&std::fs::read_to_string(&path).unwrap(), "tea-guard-baseline.yaml").unwrap();
    assert_eq!(reread.entries.len(), 1);
    assert_eq!(reread.entries[0].rule_id, "pattern/r2");
    assert_eq!(reread.entries[0].reason.as_deref(), Some("legacy"));
    assert_eq!(reread.entries[0].owner.as_deref(), Some("team-core"));

    // Running again with same active set does not rewrite file
    let second = prune_baseline_file(dir.path(), &cfg, &active, |_| true).unwrap();
    assert_eq!(second.removed_count, 0);
    assert!(!second.changed);
}
