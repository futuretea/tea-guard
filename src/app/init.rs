use super::init_detect::{detect_openapi_init, detect_sql_init};
use crate::cli::InitArgs;
use crate::config::{self, DocsConfig};
use crate::engine::{docs, graph};
use crate::fs;
use crate::lang::{self, ResolverContext};
use crate::model::{is_test_path, normalize_rel_path, AppError, Language, RepoInitProfile};
use rayon::prelude::*;
use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::Path;

pub(super) fn cmd_init(repo_root: &Path, args: &InitArgs) -> Result<(String, i32), AppError> {
    let target = repo_root.join("tea-guard.yaml");
    let mut replace_existing = false;
    match std::fs::symlink_metadata(&target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AppError::Config(
                    "refusing to write through symlink at tea-guard.yaml".to_string(),
                ));
            }
            if !args.force {
                return Err(AppError::Config(
                    "tea-guard.yaml already exists (pass --force to overwrite)".to_string(),
                ));
            }
            replace_existing = true;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(AppError::Io(format!(
                "failed to inspect tea-guard.yaml: {e}"
            )));
        }
    }
    let profile = if args.minimal {
        RepoInitProfile::default()
    } else {
        build_init_profile(repo_root)
    };
    let rendered = if args.minimal {
        config::render_init_template().to_string()
    } else {
        config::render_smart_init(&profile)
    };
    if replace_existing {
        let meta = std::fs::symlink_metadata(&target)
            .map_err(|e| AppError::Io(format!("failed to inspect tea-guard.yaml: {e}")))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::Config(
                "refusing to write through symlink at tea-guard.yaml".to_string(),
            ));
        }
        std::fs::remove_file(&target)
            .map_err(|e| AppError::Io(format!("failed to replace tea-guard.yaml: {e}")))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| AppError::Io(format!("failed to create tea-guard.yaml: {e}")))?;
    file.write_all(rendered.as_bytes())
        .map_err(|e| AppError::Io(format!("failed to write tea-guard.yaml: {e}")))?;
    let summary = config::format_init_summary(&profile, args.minimal);
    Ok((format!("Created {}\n{summary}", target.display()), 0))
}

fn build_init_profile(repo_root: &Path) -> RepoInitProfile {
    let Ok(files) = fs::scan_repo(repo_root, &[]) else {
        return RepoInitProfile::default();
    };
    let (languages, code_roots, has_tests) = scan_init_basics(&files);
    let (has_oversized_tsx, existing_cycles) = probe_init_parsed(repo_root, &files);
    let doc_paths = detect_doc_paths(&files);
    let broken_doc_files = probe_broken_docs(repo_root, &doc_paths, &files);
    let sql_det = detect_sql_init(&files);
    let openapi_det = detect_openapi_init(&files);
    let mut size_excludes = sql_det.size_excludes;
    size_excludes.extend(openapi_det.size_excludes);

    RepoInitProfile {
        languages,
        code_roots,
        has_tests,
        has_oversized_tsx,
        doc_paths,
        broken_doc_files,
        existing_cycles,
        sql_paths: sql_det.paths,
        sql_exclude: sql_det.exclude,
        sql_dialect: sql_det.dialect,
        sql_preset: sql_det.preset,
        size_excludes,
        openapi_paths: openapi_det.paths,
        openapi_active: openapi_det.active,
    }
}

fn scan_init_basics(files: &[crate::model::FileSnapshot]) -> (Vec<String>, Vec<String>, bool) {
    let mut langs = BTreeSet::new();
    let mut roots = BTreeSet::new();
    let mut has_tests = false;
    for f in files {
        let rel = normalize_rel_path(&f.rel_path);
        if is_test_path(&rel) {
            has_tests = true;
            continue;
        }
        if let Some(lang) = Language::from_path(&rel) {
            langs.insert(lang.canonical_family().to_string());
            if let Some((top, _)) = rel.split_once('/') {
                if !top.starts_with('.') {
                    roots.insert(top.to_string());
                }
            }
        }
    }
    (langs.into_iter().collect(), roots.into_iter().collect(), has_tests)
}

fn probe_init_parsed(repo_root: &Path, files: &[crate::model::FileSnapshot]) -> (bool, usize) {
    let Ok(ctx) = ResolverContext::build(repo_root, files, &config::LanguagesConfig::default())
    else {
        return (false, 0);
    };
    let results: Vec<_> = files
        .par_iter()
        .filter_map(|file| {
            let pf = lang::parse_file(file, &ctx)?;
            let oversized = matches!(pf.language, Language::Tsx | Language::Jsx)
                && pf.functions.iter().any(|m| m.line_count > 80 || m.cyclomatic > 15);
            Some((pf.imports, oversized))
        })
        .collect();
    let mut all_edges = Vec::new();
    let mut has_oversized_tsx = false;
    for (imports, oversized) in results {
        all_edges.extend(imports);
        has_oversized_tsx |= oversized;
    }
    let default_cfg = config::default_config();
    let existing_cycles =
        graph::run_graph(&default_cfg.graph, &all_edges, None).map_or(0, |d| d.len());
    (has_oversized_tsx, existing_cycles)
}

fn probe_broken_docs(
    repo_root: &Path,
    doc_paths: &[String],
    files: &[crate::model::FileSnapshot],
) -> Vec<String> {
    if doc_paths.is_empty() {
        return Vec::new();
    }
    let probe_cfg = DocsConfig {
        paths: doc_paths.to_vec(),
        ..Default::default()
    };
    let mut broken = BTreeSet::new();
    if let Ok(diags) = docs::run_docs(repo_root, &probe_cfg, files) {
        for d in diags {
            broken.insert(d.file);
        }
    }
    broken.into_iter().collect()
}

fn detect_doc_paths(files: &[crate::model::FileSnapshot]) -> Vec<String> {
    let rels: BTreeSet<String> = files
        .iter()
        .map(|f| normalize_rel_path(&f.rel_path))
        .collect();
    let mut out = Vec::new();
    for single in ["README.md", "REVIEW.md", "AGENTS.md"] {
        if rels.contains(single) {
            out.push(single.to_string());
        }
    }
    if rels
        .iter()
        .any(|p| p.starts_with("docs/") && p.ends_with(".md"))
    {
        out.push("docs/**/*.md".to_string());
    }
    if rels
        .iter()
        .any(|p| p.starts_with("skills/") && p.ends_with("/SKILL.md"))
    {
        out.push("skills/**/SKILL.md".to_string());
    }
    out
}
