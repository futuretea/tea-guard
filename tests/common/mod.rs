#![allow(dead_code)]

use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

pub fn tea_guard_bin() -> &'static str {
    env!("CARGO_BIN_EXE_tea-guard")
}

pub fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git must execute");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

pub fn init_git_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    run_git(dir.path(), &["init"]);
    run_git(dir.path(), &["config", "user.email", "test@example.com"]);
    run_git(dir.path(), &["config", "user.name", "Test User"]);
    dir
}

pub fn git_commit_all(dir: &Path, msg: &str) {
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", msg]);
}

pub fn run_cli(dir: &Path, config_dir: &Path, args: &[&str]) -> Output {
    Command::new(tea_guard_bin())
        .args(args)
        .current_dir(dir)
        .env("TEA_GUARD_CONFIG_DIR", config_dir)
        .output()
        .expect("tea-guard binary must execute")
}
