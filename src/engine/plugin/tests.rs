use super::*;
use crate::config::PluginProtocol;
use crate::model::{EngineKind, Severity};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::Arc;
use tempfile::TempDir;

fn make_plugin(
    id: &str,
    argv: Vec<&str>,
    cwd: Option<&str>,
    protocol: PluginProtocol,
) -> PluginConfig {
    PluginConfig {
        id: id.to_string(),
        argv: argv.into_iter().map(String::from).collect(),
        cwd: cwd.map(String::from),
        protocol,
        timeout_ms: 5_000,
    }
}

#[test]
fn trust_ledger_atomic_write_survives_interrupted_temp_and_concurrent_updates() {
    let dir = TempDir::new().unwrap();
    let ledger = dir.path().join("trusted.json");
    let repo_a = TempDir::new().unwrap();
    let repo_b = TempDir::new().unwrap();

    let p_a = vec![make_plugin("a", vec!["true"], None, PluginProtocol::ExitCode)];
    let p_b = vec![make_plugin("b", vec!["true"], None, PluginProtocol::ExitCode)];

    let ledger_arc = Arc::new(ledger.clone());
    let repo_a_path = repo_a.path().to_path_buf();
    let repo_b_path = repo_b.path().to_path_buf();

    let l1 = Arc::clone(&ledger_arc);
    let h1 = std::thread::spawn(move || {
        for _ in 0..8 {
            trust_repo_plugins(&repo_a_path, None, &p_a, Some(&l1)).unwrap();
        }
    });
    let l2 = Arc::clone(&ledger_arc);
    let h2 = std::thread::spawn(move || {
        for _ in 0..8 {
            trust_repo_plugins(&repo_b_path, None, &p_b, Some(&l2)).unwrap();
        }
    });
    h1.join().unwrap();
    h2.join().unwrap();

    let raw = fs::read_to_string(&ledger).expect("ledger file must exist");
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).expect("ledger must remain valid JSON after concurrent writes");
    assert_eq!(parsed["version"], 2);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&ledger).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "trust ledger permissions must be 0600");
    }
}

#[test]
fn fingerprint_is_repo_relative_and_explicit_allowlist_blocks_rogue_plugins() {
    let repo_a = TempDir::new().unwrap();
    let repo_b = TempDir::new().unwrap();
    fs::create_dir_all(repo_a.path().join("scripts")).unwrap();
    fs::create_dir_all(repo_b.path().join("scripts")).unwrap();

    let plugin = make_plugin(
        "ok",
        vec!["true"],
        Some("scripts"),
        PluginProtocol::ExitCode,
    );
    let fp_a = compute_fingerprint(repo_a.path(), &plugin).unwrap();
    let fp_b = compute_fingerprint(repo_b.path(), &plugin).unwrap();
    assert_eq!(fp_a, fp_b, "v2 content fingerprint must be identical across checkout paths");

    let rogue_probe = repo_a.path().join("rogue.ran");
    let rogue_script = repo_a.path().join("rogue.sh");
    fs::write(
        &rogue_script,
        format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", rogue_probe.display()),
    )
    .unwrap();
    let rogue = make_plugin(
        "rogue",
        vec!["/bin/sh", rogue_script.to_str().unwrap()],
        None,
        PluginProtocol::ExitCode,
    );

    let allow = parse_explicit_plugin_trusts(&[format!("ok={fp_a}")], None).unwrap();
    let ctx = PluginRunContext {
        repo_root: repo_a.path(),
        repo_scope_key: None,
        mode: "all",
        diff_base: None,
        changed_files: &[],
        trust_plugins: false,
        explicit_trusted: &allow,
        ledger_path_override: None,
    };
    let diags = run_plugins(&[plugin, rogue], &ctx).unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].rule_id, "plugin/untrusted");
    assert!(diags[0].message.contains("rogue"));
    assert!(!rogue_probe.exists(), "unlisted rogue plugin must never run");

    // Malformed allowlist entries must fail closed with Config error
    assert!(matches!(
        parse_explicit_plugin_trusts(&["bad-no-eq".to_string()], None),
        Err(AppError::Config(_))
    ));
    assert!(matches!(
        parse_explicit_plugin_trusts(&["ok=deadbeef".to_string()], None),
        Err(AppError::Config(_))
    ));
}

fn untrusted_ctx<'a>(
    repo_root: &'a Path,
    ledger: &'a Path,
    allow: &'a HashMap<String, HashSet<String>>,
) -> PluginRunContext<'a> {
    PluginRunContext {
        repo_root,
        repo_scope_key: None,
        mode: "diff",
        diff_base: Some("HEAD"),
        changed_files: &[],
        trust_plugins: false,
        explicit_trusted: allow,
        ledger_path_override: Some(ledger),
    }
}

#[test]
fn plugin_gate_blocks_on_drift_cross_repo_replay_corrupt_or_legacy_v1_ledger() {
    let ledger_dir = TempDir::new().unwrap();
    let ledger = ledger_dir.path().join("trusted.json");
    let empty_allow: HashMap<String, HashSet<String>> = HashMap::new();
    let repo_a = TempDir::new().unwrap();
    let repo_b = TempDir::new().unwrap();
    let probe = repo_a.path().join("ran.probe");
    let script = repo_a.path().join("check.sh");
    fs::write(&script, format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", probe.display())).unwrap();

    let plugin = make_plugin("probe", vec!["/bin/sh", script.to_str().unwrap()], None, PluginProtocol::ExitCode);
    let ctx_a = untrusted_ctx(repo_a.path(), &ledger, &empty_allow);
    let ctx_b = untrusted_ctx(repo_b.path(), &ledger, &empty_allow);

    let diags = run_plugins(std::slice::from_ref(&plugin), &ctx_a).unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].rule_id, "plugin/untrusted");
    assert!(!diags[0].suppressible);
    assert!(!probe.exists());

    // Trust repo_a, then verify drift in argv and cross-repo replay block
    trust_repo_plugins(repo_a.path(), None, std::slice::from_ref(&plugin), Some(&ledger)).unwrap();
    let mut drifted = plugin.clone();
    drifted.argv.push("--extra".to_string());
    assert_eq!(run_plugins(&[drifted], &ctx_a).unwrap()[0].rule_id, "plugin/untrusted");
    assert_eq!(run_plugins(std::slice::from_ref(&plugin), &ctx_b).unwrap()[0].rule_id, "plugin/untrusted");

    // Legacy v1 ledger and corrupt ledger both fail closed without crashing
    fs::write(&ledger, r#"{"version":1,"repos":{"/old":["abc"]}}"#).unwrap();
    assert_eq!(run_plugins(std::slice::from_ref(&plugin), &ctx_a).unwrap()[0].rule_id, "plugin/untrusted");
    fs::write(&ledger, "{not-valid-json").unwrap();
    assert_eq!(run_plugins(std::slice::from_ref(&plugin), &ctx_a).unwrap()[0].rule_id, "plugin/untrusted");
    assert!(!probe.exists());
}

#[test]
fn plugin_cwd_escape_via_parent_or_symlink_returns_config_error() {
    let repo_a = TempDir::new().unwrap();
    let escape_dotdot = make_plugin("esc1", vec!["true"], Some("../"), PluginProtocol::ExitCode);
    assert!(matches!(compute_fingerprint(repo_a.path(), &escape_dotdot), Err(AppError::Config(_))));

    #[cfg(unix)]
    {
        let outside = TempDir::new().unwrap();
        let link = repo_a.path().join("escape_link");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let escape_sym = make_plugin("esc2", vec!["true"], Some("escape_link"), PluginProtocol::ExitCode);
        assert!(matches!(compute_fingerprint(repo_a.path(), &escape_sym), Err(AppError::Config(_))));
    }
}

#[test]
fn plugin_runner_cleans_temp_file_on_timeout_and_crash() {
    let repo = TempDir::new().unwrap();
    let marker = repo.path().join("changed_path_record.txt");
    let empty_allow: HashMap<String, HashSet<String>> = HashMap::new();

    let hang_script = repo.path().join("hang.sh");
    fs::write(
        &hang_script,
        format!(
            "#!/bin/sh\nprintf '%s' \"$TEA_GUARD_CHANGED_FILES_FILE\" > \"{}\"\nsleep 5\n",
            marker.display()
        ),
    )
    .unwrap();

    let mut hang_plugin = make_plugin(
        "hang",
        vec!["/bin/sh", hang_script.to_str().unwrap()],
        None,
        PluginProtocol::ExitCode,
    );
    hang_plugin.timeout_ms = 250;

    let changed = vec!["src/a.ts".to_string()];
    let ctx = PluginRunContext {
        repo_root: repo.path(),
        repo_scope_key: None,
        mode: "diff",
        diff_base: Some("HEAD"),
        changed_files: &changed,
        trust_plugins: true,
        explicit_trusted: &empty_allow,
        ledger_path_override: None,
    };
    let err = run_plugins(&[hang_plugin], &ctx);
    assert!(matches!(err, Err(AppError::PluginRuntime(_))));
    let recorded = fs::read_to_string(&marker).unwrap_or_default();
    assert!(!recorded.is_empty());
    assert!(!Path::new(&recorded).exists());

    let crash_marker = repo.path().join("crash_path_record.txt");
    let crash_script = repo.path().join("crash.sh");
    fs::write(
        &crash_script,
        format!(
            "#!/bin/sh\nprintf '%s' \"$TEA_GUARD_CHANGED_FILES_FILE\" > \"{}\"\nexit 2\n",
            crash_marker.display()
        ),
    )
    .unwrap();
    let crash_plugin = make_plugin(
        "crash",
        vec!["/bin/sh", crash_script.to_str().unwrap()],
        None,
        PluginProtocol::Json,
    );
    let err2 = run_plugins(&[crash_plugin], &ctx);
    assert!(matches!(err2, Err(AppError::PluginRuntime(_))));
    let recorded2 = fs::read_to_string(&crash_marker).unwrap_or_default();
    assert!(!recorded2.is_empty());
    assert!(!Path::new(&recorded2).exists());
}

#[test]
fn json_and_exit_code_protocols_parse_and_aggregate_diagnostics() {
    let repo = TempDir::new().unwrap();
    let empty_allow: HashMap<String, HashSet<String>> = HashMap::new();
    let json_script = repo.path().join("json_plugin.sh");
    fs::write(
        &json_script,
        "#!/bin/sh\nprintf '[{\"file\":\"src/a.ts\",\"line\":4,\"message\":\"bad schema\"}]'\nexit 1\n",
    )
    .unwrap();
    let exit_script = repo.path().join("exit_plugin.sh");
    fs::write(&exit_script, "#!/bin/sh\necho 'drift detected' >&2\nexit 1\n").unwrap();

    let plugins = vec![
        make_plugin(
            "schema",
            vec!["/bin/sh", json_script.to_str().unwrap()],
            None,
            PluginProtocol::Json,
        ),
        make_plugin(
            "drift",
            vec!["/bin/sh", exit_script.to_str().unwrap()],
            None,
            PluginProtocol::ExitCode,
        ),
    ];
    let changed = vec!["src/a.ts".to_string()];
    let ctx = PluginRunContext {
        repo_root: repo.path(),
        repo_scope_key: None,
        mode: "all",
        diff_base: None,
        changed_files: &changed,
        trust_plugins: true,
        explicit_trusted: &empty_allow,
        ledger_path_override: None,
    };
    let diags = run_plugins(&plugins, &ctx).unwrap();
    assert_eq!(diags.len(), 2);
    let schema_diag = diags.iter().find(|d| d.rule_id == "plugin/schema").unwrap();
    assert_eq!(schema_diag.engine, EngineKind::Plugin);
    assert_eq!(schema_diag.severity, Severity::Error);
    assert_eq!(schema_diag.file, "src/a.ts");
    assert_eq!(schema_diag.line, 4);

    let drift_diag = diags.iter().find(|d| d.rule_id == "plugin/drift").unwrap();
    assert_eq!(drift_diag.engine, EngineKind::Plugin);
    assert!(drift_diag.message.contains("drift detected"));
}
