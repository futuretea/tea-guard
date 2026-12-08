mod common;

use std::fs;
use tempfile::TempDir;

#[test]
fn legacy_oversized_file_allows_small_edit_and_blocks_excess_growth() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();

    let base: String = (1..=720).map(|i| format!("export const l{i} = {i};\n")).collect();
    let target = repo.path().join("src/legacy.ts");
    fs::write(&target, &base).unwrap();
    common::git_commit_all(repo.path(), "feat: legacy 720-line file");

    // Add 10 lines (<= default 30 legacy_growth_limit) -> exit 0
    let mut small = base.clone();
    for i in 1..=10 {
        small.push_str(&format!("export const s{i} = {i};\n"));
    }
    fs::write(&target, &small).unwrap();
    let pass_out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--diff", "HEAD"]);
    assert_eq!(
        pass_out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pass_out.stdout),
        String::from_utf8_lossy(&pass_out.stderr)
    );

    // Append 35 more lines (total +45 > 30) -> exit 1
    let mut big = small;
    for i in 1..=35 {
        big.push_str(&format!("export const g{i} = {i};\n"));
    }
    fs::write(&target, &big).unwrap();
    let fail_out = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--diff", "HEAD"]);
    assert_eq!(fail_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&fail_out.stdout).contains("size/file-lines"));
}
