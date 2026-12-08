mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn untrusted_plugin_blocked_even_with_ignore_comment_and_never_executes() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    let probe = repo.path().join("probe.ran");
    let script = repo.path().join("check.sh");
    fs::write(&script, format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", probe.display())).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        format!(
            "# tea-guard:ignore plugin/untrusted -- bypass\nversion: 1\nplugins:\n  - id: probe\n    argv: [\"/bin/sh\", \"{}\"]\n    protocol: exit-code\n",
            script.display()
        ),
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["check"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("plugin/untrusted"), "stdout: {stdout}");
    assert!(stdout.contains("tea-guard trust"), "stdout: {stdout}");
    assert!(!probe.exists(), "untrusted plugin script must NOT run");

    // Report mode must also never execute plugins and exit 0
    let rep = common::run_cli(repo.path(), cfg_dir.path(), &["report"]);
    assert_eq!(rep.status.code(), Some(0));
    assert!(!probe.exists(), "report mode must NOT run plugins");
}

#[test]
fn trusted_json_and_exit_code_plugins_aggregate_in_agent_format() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    let json_script = repo.path().join("json_check.sh");
    fs::write(
        &json_script,
        "#!/bin/sh\nprintf '[{\"file\":\"src/app.ts\",\"line\":3,\"message\":\"json rule violation\",\"hint\":\"fix json\"}]'\nexit 1\n",
    )
    .unwrap();
    let exit_script = repo.path().join("exit_check.sh");
    fs::write(&exit_script, "#!/bin/sh\necho 'drift failure' >&2\nexit 1\n").unwrap();

    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/app.ts"), "export const a = 1;\n").unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        format!(
            "version: 1\nplugins:\n  - id: schema\n    argv: [\"/bin/sh\", \"{}\"]\n    protocol: json\n  - id: drift\n    argv: [\"/bin/sh\", \"{}\"]\n    protocol: exit-code\n",
            json_script.display(),
            exit_script.display()
        ),
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    let trust = common::run_cli(repo.path(), cfg_dir.path(), &["trust"]);
    assert_eq!(trust.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&trust.stderr));

    let check = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "agent"]);
    assert_eq!(check.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&check.stdout);
    assert!(stdout.contains("plugin/schema"), "stdout: {stdout}");
    assert!(stdout.contains("json rule violation"), "stdout: {stdout}");
    assert!(stdout.contains("plugin/drift"), "stdout: {stdout}");
    assert!(stdout.contains("drift failure"), "stdout: {stdout}");
}

#[test]
fn plugin_argv_mutation_invalidates_trust_until_explicit_override() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    let probe = repo.path().join("ran.flag");
    let script = repo.path().join("ok.sh");
    fs::write(&script, format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", probe.display())).unwrap();

    fs::write(
        repo.path().join("tea-guard.yaml"),
        format!(
            "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"{}\"]\n    protocol: exit-code\n",
            script.display()
        ),
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    let trust = common::run_cli(repo.path(), cfg_dir.path(), &["trust"]);
    assert_eq!(trust.status.code(), Some(0));

    // Mutate argv by adding an argument
    fs::write(
        repo.path().join("tea-guard.yaml"),
        format!(
            "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"{}\", \"--changed\"]\n    protocol: exit-code\n",
            script.display()
        ),
    )
    .unwrap();

    let blocked = common::run_cli(repo.path(), cfg_dir.path(), &["check"]);
    assert_eq!(blocked.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&blocked.stdout).contains("plugin/untrusted"));
    assert!(!probe.exists(), "drifted plugin must not execute without re-trust");

    let allowed = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--trust-plugins"]);
    assert_eq!(allowed.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&allowed.stdout));
    assert!(probe.exists(), "--trust-plugins must explicitly allow execution");
}
