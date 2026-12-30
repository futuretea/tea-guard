use super::analysis::{analyze, Mode};
use super::baseline::BaselineStaleMode;
use crate::cli::CheckArgs;
use crate::config;
use crate::engine::{docs, size};
use crate::fs::{self, git};
use crate::lang::ResolverContext;
use crate::model::{normalize_rel_path, AppError, DiffBaseline, FileSnapshot};
use crate::output;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const FAST_FILES_WARNING: &str = "Fast --files mode checked file-local engines (size, pattern, docs); skipped repo-wide engines (graph, clones, structure, co-change, sync, openapi, sql, class, plugins).";
const FAST_FILES_SKIPPED_ENGINES: &[&str] = &[
    "graph",
    "clones",
    "structure",
    "co-change",
    "sync",
    "openapi",
    "sql",
    "class",
    "plugins",
];

fn find_git_top_root(canon_root: &Path) -> PathBuf {
    for anc in canon_root.ancestors() {
        if anc.join(".git").exists() {
            return anc.to_path_buf();
        }
    }
    canon_root.to_path_buf()
}

fn load_single_gitignore(base_dir: &Path, ignore_file: &Path) -> Option<Gitignore> {
    if !ignore_file.is_file() {
        return None;
    }
    let mut builder = GitignoreBuilder::new(base_dir);
    let _ = builder.add(ignore_file);
    builder.build().ok()
}

struct GitignoreStack {
    top_root: PathBuf,
    info_exclude: Option<Gitignore>,
    cache: HashMap<PathBuf, Option<Gitignore>>,
}

impl GitignoreStack {
    fn new(canon_root: &Path) -> Self {
        let top_root = find_git_top_root(canon_root);
        let exclude_path = git::resolve_git_common_dir(&top_root)
            .map(|c| c.join("info/exclude"))
            .unwrap_or_else(|| top_root.join(".git/info/exclude"));
        let info_exclude = load_single_gitignore(&top_root, &exclude_path);
        Self {
            top_root,
            info_exclude,
            cache: HashMap::new(),
        }
    }

    fn dir_gitignore(&mut self, dir: &Path) -> Option<&Gitignore> {
        if !self.cache.contains_key(dir) {
            let loaded = load_single_gitignore(dir, &dir.join(".gitignore"));
            self.cache.insert(dir.to_path_buf(), loaded);
        }
        self.cache.get(dir).and_then(Option::as_ref)
    }

    fn match_in_dirs(&mut self, target: &Path, is_dir: bool, dirs: &[PathBuf]) -> bool {
        for dir in dirs.iter().rev() {
            if let Some(gi) = self.dir_gitignore(dir) {
                let m = gi.matched(target, is_dir);
                if m.is_ignore() {
                    return true;
                }
                if m.is_whitelist() {
                    return false;
                }
            }
        }
        self.info_exclude
            .as_ref()
            .is_some_and(|gi| gi.matched(target, is_dir).is_ignore())
    }

    fn is_ignored(&mut self, abs_file: &Path) -> bool {
        let Some(parent) = abs_file.parent() else {
            return false;
        };
        let Ok(rel_dir) = parent.strip_prefix(&self.top_root) else {
            return false;
        };
        let mut dirs = vec![self.top_root.clone()];
        let mut cur = self.top_root.clone();
        for comp in rel_dir.components() {
            cur.push(comp);
            dirs.push(cur.clone());
        }
        for i in 1..dirs.len() {
            if self.match_in_dirs(&dirs[i], true, &dirs[..i]) {
                return true;
            }
        }
        self.match_in_dirs(abs_file, false, &dirs)
    }
}

fn resolve_target_file(
    repo_root: &Path,
    canon_root: &Path,
    raw: &Path,
) -> Result<(String, PathBuf), AppError> {
    let raw_str = raw.to_string_lossy();
    if raw_str.trim().is_empty() {
        return Err(AppError::Config("`--files` path must not be empty".into()));
    }
    if !raw.is_absolute()
        && raw
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(AppError::Config(format!(
            "`--files` path must not contain '..': '{}'",
            raw.display()
        )));
    }
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        repo_root.join(raw)
    };
    let meta = std::fs::symlink_metadata(&candidate).map_err(|e| {
        AppError::Config(format!(
            "`--files` target '{}' does not exist or cannot be inspected: {e}",
            raw.display()
        ))
    })?;
    let canon_target = std::fs::canonicalize(&candidate).map_err(|e| {
        AppError::Config(format!(
            "invalid or dangling `--files` target '{}': {e}",
            raw.display()
        ))
    })?;
    if !canon_target.starts_with(canon_root) {
        return Err(AppError::Config(format!(
            "`--files` target escapes repository root: '{}'",
            raw.display()
        )));
    }
    if !canon_target.is_file() || meta.is_dir() {
        return Err(AppError::Config(format!(
            "`--files` target '{}' is not a regular file",
            raw.display()
        )));
    }
    let rel = canon_target
        .strip_prefix(canon_root)
        .map_err(|_| {
            AppError::Config(format!(
                "`--files` target escapes repository root: '{}'",
                raw.display()
            ))
        })?;
    Ok((normalize_rel_path(&rel.to_string_lossy()), canon_target))
}

fn load_parent_git_attrs(git_attrs: &mut fs::GitAttributes, canon_root: &Path, rel: &str) {
    let Some((parent, _)) = rel.rsplit_once('/') else {
        return;
    };
    let mut acc = String::new();
    for seg in parent.split('/') {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        git_attrs.load_dir_if_present(canon_root, &acc);
    }
}

fn load_target_snapshots(
    repo_root: &Path,
    raw_paths: &[PathBuf],
    extra_excludes: &[String],
    has_asset_budgets: bool,
    warnings: &mut Vec<String>,
) -> Result<(Vec<FileSnapshot>, Vec<String>), AppError> {
    let canon_root = std::fs::canonicalize(repo_root).map_err(|e| {
        AppError::Config(format!(
            "failed to canonicalize repo root '{}': {e}",
            repo_root.display()
        ))
    })?;
    let excluder = fs::PathExcluder::new(extra_excludes)?;
    let mut git_attrs = fs::GitAttributes::load_for_repo(&canon_root);
    let mut gitignore = GitignoreStack::new(&canon_root);
    let mut seen = BTreeSet::new();
    let mut snapshots = Vec::new();
    let mut target_rels = Vec::new();

    for raw in raw_paths {
        let (rel, abs) = resolve_target_file(repo_root, &canon_root, raw)?;
        if !seen.insert(rel.clone()) {
            continue;
        }
        load_parent_git_attrs(&mut git_attrs, &canon_root, &rel);
        if excluder.is_excluded(&rel) || gitignore.is_ignored(&abs) {
            warnings.push(format!("Skipped ignored or excluded file '{rel}'."));
            continue;
        }
        target_rels.push(rel.clone());
        if fs::is_builtin_minified_path(&rel) || git_attrs.is_generated_or_vendored(&rel) {
            if !has_asset_budgets {
                warnings.push(format!("Skipped generated/minified file '{rel}'."));
            }
            continue;
        }
        if is_binary_prefix(&abs)? {
            if !has_asset_budgets {
                warnings.push(format!("Skipped binary file '{rel}'."));
            }
            continue;
        }
        let bytes = std::fs::read(&abs).map_err(|e| {
            AppError::Io(format!("failed to read `--files` target '{rel}': {e}"))
        })?;
        if bytes.contains(&0) {
            if !has_asset_budgets {
                warnings.push(format!("Skipped binary file '{rel}'."));
            }
            continue;
        }
        let Ok(content) = String::from_utf8(bytes) else {
            if !has_asset_budgets {
                warnings.push(format!("Skipped non-UTF-8 file '{rel}'."));
            }
            continue;
        };
        let line_count = content.lines().count();
        snapshots.push(FileSnapshot {
            rel_path: rel,
            content,
            line_count,
        });
    }
    snapshots.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    target_rels.sort();
    Ok((snapshots, target_rels))
}

fn is_binary_prefix(abs: &Path) -> Result<bool, AppError> {
    let mut file = std::fs::File::open(abs).map_err(|e| {
        AppError::Io(format!("failed to open `--files` target '{}': {e}", abs.display()))
    })?;
    let mut probe = [0u8; 8192];
    let n = file.read(&mut probe).map_err(|e| {
        AppError::Io(format!("failed to read `--files` target '{}': {e}", abs.display()))
    })?;
    Ok(probe[..n].contains(&0))
}

fn resolve_files_diff_baseline(
    repo_root: &Path,
    args: &CheckArgs,
    files: &[FileSnapshot],
    extra_excludes: &[String],
    warnings: &mut Vec<String>,
) -> Result<(Option<DiffBaseline>, Option<String>), AppError> {
    if args.all {
        return Ok((None, None));
    }
    if let Some(ref rev) = args.diff {
        let base = git::load_diff_baseline_for_files(repo_root, rev, files, extra_excludes)?;
        return Ok((Some(base), Some(rev.clone())));
    }
    if git::is_git_repo(repo_root) && git::has_commits(repo_root) {
        let base = git::load_diff_baseline_for_files(repo_root, "HEAD", files, extra_excludes)?;
        Ok((Some(base), Some("HEAD".to_string())))
    } else {
        warnings.push(
            "No Git repository with commits detected; checking target files in full.".to_string(),
        );
        Ok((None, None))
    }
}

pub(super) fn cmd_check_files(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &CheckArgs,
) -> Result<(String, i32), AppError> {
    let cfg = config::load_config(repo_root, explicit_config)?;
    let mut warnings = Vec::new();
    if args.no_inline_ignores {
        warnings.push(
            "Audit mode (`--no-inline-ignores`): inline `tea-guard:ignore` suppressions are bypassed in memory."
                .to_string(),
        );
    }
    let has_asset_budgets = cfg.size.enabled && !cfg.size.asset_budgets.is_empty();
    let (files, target_rels) =
        load_target_snapshots(repo_root, &args.files, &cfg.exclude, has_asset_budgets, &mut warnings)?;
    let (baseline, diff_base) =
        resolve_files_diff_baseline(repo_root, args, &files, &cfg.exclude, &mut warnings)?;

    let resolver_ctx = ResolverContext::default();
    let (analysis, pattern_res) = analyze(&cfg, &files, &resolver_ctx, Mode::Files(baseline.as_ref()));
    let mut raw_diags = analysis.run_size(&cfg.size, &files, baseline.as_ref())?;
    if has_asset_budgets {
        let base_ref = baseline.as_ref().map(|b| b.base_ref.as_str());
        let assets = fs::assets::scan_target_asset_files(
            repo_root,
            &target_rels,
            &cfg.size.asset_budgets,
            base_ref,
        )?;
        raw_diags.extend(size::run_asset_budgets(&cfg.size, &assets, baseline.is_some())?);
    }
    raw_diags.extend(pattern_res?);
    raw_diags.extend(docs::run_docs(repo_root, &cfg.docs, &files)?);
    warnings.push(FAST_FILES_WARNING.to_string());

    let (after_inline, inline_suppressed) = super::filter_disabled_and_suppressed_opts(
        &cfg,
        raw_diags,
        &analysis.ignores,
        None,
        args.no_inline_ignores,
    );
    let skipped_engines = FAST_FILES_SKIPPED_ENGINES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let report = super::finalize_check_report(
        repo_root,
        &cfg,
        &files,
        after_inline,
        inline_suppressed,
        "files".to_string(),
        diff_base,
        None,
        BaselineStaleMode::Skip,
        0,
        warnings,
        skipped_engines,
        args.fail_on,
        args.warning_exit_code,
    )?;
    let exit_code = report.exit_code;
    let rendered = output::render_check(&report, args.format, args.verbose, &[]);
    let final_out = super::check::deliver_check_output(rendered, args.output.as_deref())?;
    Ok((final_out, exit_code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn files_mode_rejects_escape_paths_and_skips_gitignored_files() {
        let dir = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("secret.ts");
        std::fs::write(&outside_file, "const x = 1;\n").unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.ts\n").unwrap();
        std::fs::write(dir.path().join("ignored.ts"), "eval('1');\n").unwrap();
        std::fs::write(dir.path().join("ok.ts"), "export const ok = 1;\n").unwrap();

        let mut warnings = Vec::new();
        assert!(load_target_snapshots(dir.path(), &[PathBuf::from("../secret.ts")], &[], false, &mut warnings).is_err());
        assert!(load_target_snapshots(dir.path(), &[outside_file], &[], false, &mut warnings).is_err());

        let (snaps, _) = load_target_snapshots(
            dir.path(),
            &[PathBuf::from("ignored.ts"), PathBuf::from("ok.ts")],
            &[],
            false,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].rel_path, "ok.ts");
        assert!(warnings.iter().any(|w| w.contains("ignored.ts")));
    }

    #[test]
    fn files_mode_respects_nested_and_ancestor_git_root_gitignores() {
        let git_root = TempDir::new().unwrap();
        std::fs::create_dir_all(git_root.path().join(".git")).unwrap();
        std::fs::write(git_root.path().join(".gitignore"), "*.secret.ts\nbuild/\n").unwrap();

        let sub_root = git_root.path().join("packages/app");
        std::fs::create_dir_all(sub_root.join("src/nested")).unwrap();
        std::fs::create_dir_all(sub_root.join("build/deep")).unwrap();
        std::fs::write(
            sub_root.join("src/.gitignore"),
            "*.gen.ts\n!allowed.secret.ts\n",
        )
        .unwrap();
        std::fs::write(sub_root.join("build/.gitignore"), "!keep.ts\n").unwrap();

        std::fs::write(sub_root.join("src/a.secret.ts"), "eval('1');\n").unwrap();
        std::fs::write(sub_root.join("src/allowed.secret.ts"), "export const a = 1;\n").unwrap();
        std::fs::write(sub_root.join("src/nested/x.gen.ts"), "eval('2');\n").unwrap();
        std::fs::write(sub_root.join("build/deep/keep.ts"), "eval('3');\n").unwrap();
        std::fs::write(sub_root.join("src/nested/ok.ts"), "export const b = 2;\n").unwrap();

        let mut warnings = Vec::new();
        let (snaps, _) = load_target_snapshots(
            &sub_root,
            &[
                PathBuf::from("src/a.secret.ts"),
                PathBuf::from("src/allowed.secret.ts"),
                PathBuf::from("src/nested/x.gen.ts"),
                PathBuf::from("build/deep/keep.ts"),
                PathBuf::from("src/nested/ok.ts"),
            ],
            &[],
            false,
            &mut warnings,
        )
        .unwrap();

        let rels: Vec<&str> = snaps.iter().map(|s| s.rel_path.as_str()).collect();
        assert_eq!(rels, vec!["src/allowed.secret.ts", "src/nested/ok.ts"]);
        assert!(warnings.iter().any(|w| w.contains("src/a.secret.ts")));
        assert!(warnings.iter().any(|w| w.contains("src/nested/x.gen.ts")));
        assert!(warnings.iter().any(|w| w.contains("build/deep/keep.ts")));
    }
}
