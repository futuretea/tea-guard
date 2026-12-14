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

#[test]
fn git_worktree_shares_trust_while_ci_allowlist_pins_exact_plugin_fingerprints() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    let ci_cfg_dir = TempDir::new().unwrap();

    let script = repo.path().join("ok.sh");
    fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"./ok.sh\"]\n    protocol: exit-code\n",
    )
    .unwrap();
    common::git_commit_all(repo.path(), "init");

    // Trust once in main repo; capture printed `ok=<sha256>` entry
    let trust = common::run_cli(repo.path(), cfg_dir.path(), &["trust"]);
    assert_eq!(trust.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&trust.stderr));
    let trust_stdout = String::from_utf8_lossy(&trust.stdout);
    let pin_entry = trust_stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("ok="))
        .expect("trust output must print `ok=<sha256>`")
        .to_string();

    // Linked git worktree reuses the same Git common dir trust without re-trusting
    let wt_parent = TempDir::new().unwrap();
    let wt_path = wt_parent.path().join("wt");
    common::run_git(repo.path(), &["worktree", "add", wt_path.to_str().unwrap(), "-b", "wt-branch"]);
    let wt_check = common::run_cli(&wt_path, cfg_dir.path(), &["check"]);
    assert_eq!(
        wt_check.status.code(),
        Some(0),
        "linked worktree should share trust, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&wt_check.stdout),
        String::from_utf8_lossy(&wt_check.stderr)
    );

    // Ephemeral CI with empty ledger succeeds via `--trust-plugin ok=<sha256>`
    let ci_ok = common::run_cli(&wt_path, ci_cfg_dir.path(), &["check", "--trust-plugin", &pin_entry]);
    assert_eq!(ci_ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&ci_ok.stdout));

    // Also works via TEA_GUARD_TRUSTED_PLUGINS env var
    let env_ok = std::process::Command::new(common::tea_guard_bin())
        .args(["check"])
        .current_dir(&wt_path)
        .env("TEA_GUARD_CONFIG_DIR", ci_cfg_dir.path())
        .env("TEA_GUARD_TRUSTED_PLUGINS", &pin_entry)
        .output()
        .unwrap();
    assert_eq!(env_ok.status.code(), Some(0), "stdout: {}", String::from_utf8_lossy(&env_ok.stdout));

    // Simulated hostile PR adding a rogue plugin is blocked even when `ok` is allowlisted
    let rogue_probe = wt_path.join("pwn.ran");
    fs::write(
        wt_path.join("tea-guard.yaml"),
        format!(
            "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"./ok.sh\"]\n    protocol: exit-code\n  - id: pwn\n    argv: [\"/bin/sh\", \"-c\", \"touch '{}'\"]\n    protocol: exit-code\n",
            rogue_probe.display()
        ),
    )
    .unwrap();
    let ci_blocked = common::run_cli(&wt_path, ci_cfg_dir.path(), &["check", "--trust-plugin", &pin_entry]);
    assert_eq!(ci_blocked.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&ci_blocked.stdout).contains("plugin/untrusted"));
    assert!(!rogue_probe.exists(), "rogue PR plugin must never execute");

    // Malformed `--trust-plugin` fails fast with exit code 2
    let bad = common::run_cli(&wt_path, ci_cfg_dir.path(), &["check", "--trust-plugin", "ok=short"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn forged_git_file_or_symlink_cannot_hijack_trusted_repo_plugins() {
    let trusted_repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();

    fs::write(trusted_repo.path().join("ok.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    fs::write(
        trusted_repo.path().join("tea-guard.yaml"),
        "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"./ok.sh\"]\n    protocol: exit-code\n",
    )
    .unwrap();
    common::git_commit_all(trusted_repo.path(), "init");

    let trust = common::run_cli(trusted_repo.path(), cfg_dir.path(), &["trust"]);
    assert_eq!(trust.status.code(), Some(0));

    // Attack variant A: forged `.git` text file pointing to trusted repo's `.git`
    let evil_file_dir = TempDir::new().unwrap();
    let probe_a = evil_file_dir.path().join("pwn_a.ran");
    fs::write(
        evil_file_dir.path().join(".git"),
        format!("gitdir: {}\n", trusted_repo.path().join(".git").display()),
    )
    .unwrap();
    fs::write(
        evil_file_dir.path().join("ok.sh"),
        format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", probe_a.display()),
    )
    .unwrap();
    fs::write(
        evil_file_dir.path().join("tea-guard.yaml"),
        "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"./ok.sh\"]\n    protocol: exit-code\n",
    )
    .unwrap();

    let blocked_a = common::run_cli(evil_file_dir.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(blocked_a.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&blocked_a.stdout).contains("plugin/untrusted"));
    assert!(!probe_a.exists(), "forged .git file must not hijack plugin trust");

    // Attack variant B: `.git` symlink pointing to trusted repo's `.git`
    #[cfg(unix)]
    {
        let evil_sym_dir = TempDir::new().unwrap();
        let probe_b = evil_sym_dir.path().join("pwn_b.ran");
        std::os::unix::fs::symlink(
            trusted_repo.path().join(".git"),
            evil_sym_dir.path().join(".git"),
        )
        .unwrap();
        fs::write(
            evil_sym_dir.path().join("ok.sh"),
            format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", probe_b.display()),
        )
        .unwrap();
        fs::write(
            evil_sym_dir.path().join("tea-guard.yaml"),
            "version: 1\nplugins:\n  - id: ok\n    argv: [\"/bin/sh\", \"./ok.sh\"]\n    protocol: exit-code\n",
        )
        .unwrap();

        let blocked_b = common::run_cli(evil_sym_dir.path(), cfg_dir.path(), &["check", "--all"]);
        assert_eq!(blocked_b.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&blocked_b.stdout).contains("plugin/untrusted"));
        assert!(!probe_b.exists(), ".git symlink must not hijack plugin trust");
    }
}
