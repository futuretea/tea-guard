use crate::config::DocsConfig;
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, EngineKind, FileSnapshot,
    RuleMatchCount, Severity,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path};

const BUILTIN_IGNORED_ROOTS: &[&str] = &[
    "node_modules",
    "vendor",
    "dist",
    "target",
    "__pycache__",
];

pub fn run_docs(
    repo_root: &Path,
    cfg: &DocsConfig,
    files: &[FileSnapshot],
) -> Result<Vec<Diagnostic>, AppError> {
    if cfg.paths.is_empty() {
        return Ok(Vec::new());
    }
    let paths = compile_glob_set(&cfg.paths, "docs.paths")?;
    let exclude = compile_glob_set(&cfg.exclude, "docs.exclude")?;
    let ignore_patterns = compile_glob_set(&cfg.ignore_patterns, "docs.ignore_patterns")?;
    let roots = resolve_roots(repo_root, &cfg.roots);
    if roots.is_empty() {
        return Ok(Vec::new());
    }

    let (known_files, known_dirs) = build_known_sets(files);
    let canon_root = std::fs::canonicalize(repo_root).ok();
    let mut diags = Vec::new();

    for file in files {
        let rel = normalize_rel_path(&file.rel_path);
        if !paths.is_match(&rel) || exclude.is_match(&rel) {
            continue;
        }
        check_doc_file(
            repo_root,
            canon_root.as_deref(),
            &rel,
            &file.content,
            &roots,
            &ignore_patterns,
            &known_files,
            &known_dirs,
            &mut diags,
        );
    }

    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(cfg: &DocsConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    let exclude = compile_glob_set(&cfg.exclude, "docs.exclude").ok();
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    cfg.paths
        .iter()
        .map(|pat| {
            let matched_files = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .ok()
                .map(|g| {
                    let m = g.compile_matcher();
                    norm.iter()
                        .filter(|p| {
                            m.is_match(p.as_str())
                                && !exclude.as_ref().is_some_and(|e| e.is_match(p.as_str()))
                        })
                        .count()
                })
                .unwrap_or(0);
            RuleMatchCount {
                rule_id: "docs/broken-path".to_string(),
                engine: EngineKind::Docs,
                glob: pat.clone(),
                matched_files,
            }
        })
        .collect()
}

fn compile_glob_set(patterns: &[String], field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for (idx, pat) in patterns.iter().enumerate() {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `{field}[{idx}]`: {e}")))?,
        );
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile `{field}` globset: {e}")))
}

fn resolve_roots(repo_root: &Path, configured: &[String]) -> Vec<String> {
    if !configured.is_empty() {
        return configured
            .iter()
            .map(|r| normalize_rel_path(r))
            .filter(|r| !r.is_empty())
            .collect();
    }
    let mut roots = BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(repo_root) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || BUILTIN_IGNORED_ROOTS.contains(&name.as_str()) {
                continue;
            }
            roots.insert(name);
        }
    }
    roots.into_iter().collect()
}

fn build_known_sets(files: &[FileSnapshot]) -> (HashSet<String>, HashSet<String>) {
    let mut known_files = HashSet::with_capacity(files.len());
    let mut known_dirs = HashSet::new();
    for f in files {
        let norm = normalize_rel_path(&f.rel_path);
        let mut cur = norm.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if !known_dirs.insert(parent.to_string()) {
                break;
            }
            cur = parent;
        }
        known_files.insert(norm);
    }
    (known_files, known_dirs)
}

#[allow(clippy::too_many_arguments)]
fn check_doc_file(
    repo_root: &Path,
    canon_root: Option<&Path>,
    rel_doc: &str,
    content: &str,
    roots: &[String],
    ignore_patterns: &GlobSet,
    known_files: &HashSet<String>,
    known_dirs: &HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let mut open_fence: Option<(u8, usize)> = None;
    for (idx, line) in content.lines().enumerate() {
        if update_fence_state(line, &mut open_fence) || open_fence.is_some() {
            continue;
        }
        let line_no = idx + 1;
        let mut seen_on_line = HashSet::new();
        for raw_token in extract_inline_code_spans(line) {
            let Some(candidate) = normalize_candidate_path(raw_token, roots) else {
                continue;
            };
            if ignore_patterns.is_match(&candidate) || !seen_on_line.insert(candidate.clone()) {
                continue;
            }
            let exists = path_exists(repo_root, canon_root, &candidate, known_files, known_dirs)
                || strip_uppercase_symbol_dir(&candidate).is_some_and(|dir| {
                    known_dirs.contains(dir) || confined_disk_exists(repo_root, canon_root, dir)
                });
            if !exists {
                diags.push(
                    Diagnostic::new(
                        "docs/broken-path",
                        EngineKind::Docs,
                        Severity::Error,
                        rel_doc,
                        line_no,
                        format!("Broken repository path reference '{raw_token}' (resolved '{candidate}')"),
                    )
                    .with_why("Stale paths in docs, AGENTS.md, or project skills mislead agents and developers.")
                    .with_hint("Update or remove the broken path, or exclude archived docs under `docs.exclude`."),
                );
            }
        }
    }
}

fn update_fence_state(line: &str, open_fence: &mut Option<(u8, usize)>) -> bool {
    let leading_spaces = line.bytes().take(4).take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let trimmed = &line[leading_spaces..];
    let Some(&ch) = trimmed.as_bytes().first() else {
        return false;
    };
    if ch != b'`' && ch != b'~' {
        return false;
    }
    let len = trimmed.bytes().take_while(|&b| b == ch).count();
    if len < 3 {
        return false;
    }
    let rest = &trimmed[len..];
    match *open_fence {
        None if !(ch == b'`' && rest.contains('`')) => {
            *open_fence = Some((ch, len));
            true
        }
        Some((open_ch, open_len))
            if ch == open_ch && len >= open_len && rest.trim().is_empty() =>
        {
            *open_fence = None;
            true
        }
        _ => false,
    }
}

fn extract_inline_code_spans(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let mut tick_len = 0;
        while i + tick_len < bytes.len() && bytes[i + tick_len] == b'`' {
            tick_len += 1;
        }
        let start = i + tick_len;
        let mut j = start;
        let mut found = None;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let mut close_len = 0;
                while j + close_len < bytes.len() && bytes[j + close_len] == b'`' {
                    close_len += 1;
                }
                if close_len == tick_len {
                    found = Some((j, j + close_len));
                    break;
                }
                j += close_len;
            } else {
                j += 1;
            }
        }
        if let Some((end, next_i)) = found {
            spans.push(&line[start..end]);
            i = next_i;
        } else {
            i = start;
        }
    }
    spans
}

fn strip_line_suffix(s: &str) -> &str {
    let Some((prefix, suffix)) = s.rsplit_once(':') else {
        return s;
    };
    if !suffix.is_empty()
        && suffix.chars().next().is_some_and(|c| c.is_ascii_digit())
        && suffix.chars().all(|c| c.is_ascii_digit() || c == '-')
    {
        return strip_line_suffix(prefix);
    }
    s
}

fn normalize_candidate_path(raw: &str, roots: &[String]) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '*' | '?' | '<' | '>' | '{' | '}' | '[' | ']' | '$' | '|' | '\'' | '"' | ',' | ';' | '(' | ')'
                )
        })
    {
        return None;
    }
    let replaced = trimmed.replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    if let Some((before_hash, _)) = s.split_once('#') {
        s = before_hash;
    }
    s = strip_line_suffix(s).trim_end_matches('/');
    if !s.contains('/') || s.split('/').any(|seg| seg == ".." || seg == "...") {
        return None;
    }
    let norm = normalize_rel_path(s);
    if norm.is_empty() || !norm.contains('/') {
        return None;
    }
    let matches_root = roots.iter().any(|root| {
        norm == *root
            || norm
                .strip_prefix(root.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    });
    matches_root.then_some(norm)
}

fn path_exists(
    repo_root: &Path,
    canon_root: Option<&Path>,
    candidate: &str,
    known_files: &HashSet<String>,
    known_dirs: &HashSet<String>,
) -> bool {
    known_files.contains(candidate)
        || known_dirs.contains(candidate)
        || confined_disk_exists(repo_root, canon_root, candidate)
}

fn strip_uppercase_symbol_dir(candidate: &str) -> Option<&str> {
    let (parent, leaf) = candidate.rsplit_once('/')?;
    let (pkg_name, sym) = leaf.split_once('.')?;
    if !pkg_name.is_empty() && sym.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        let end = parent.len() + 1 + pkg_name.len();
        return Some(&candidate[..end]);
    }
    None
}

fn confined_disk_exists(repo_root: &Path, canon_root: Option<&Path>, rel: &str) -> bool {
    let Some(canon_root) = canon_root else {
        return false;
    };
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return false;
    }
    let mut cur = repo_root.to_path_buf();
    for comp in rel_path.components() {
        cur.push(comp);
        if std::fs::symlink_metadata(&cur).is_err() {
            return false;
        }
        let Ok(canon) = std::fs::canonicalize(&cur) else {
            return false;
        };
        if !canon.starts_with(canon_root) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn snap(rel: &str, content: &str) -> FileSnapshot {
        FileSnapshot {
            rel_path: rel.into(),
            content: content.into(),
            line_count: content.lines().count(),
        }
    }

    #[test]
    fn detects_broken_paths_skips_fences_and_ignores_non_root_tokens() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("src/core")).unwrap();
        std::fs::create_dir_all(dir.path().join("docs/archive")).unwrap();
        std::fs::write(dir.path().join("src/core/app.ts"), "export const x = 1;\n").unwrap();

        let readme = concat!(
            "Valid file `src/core/app.ts:1-5` and dir `src/core/` and anchor `./src/core/app.ts#L2`.\n",
            "Valid Go pkg symbol `src/core.Session` and ellipsis `src/core/...`.\n",
            "Non-path prose `application/json`, `v1/secrets`, `https://example.com/src/missing.ts`, `src/*.ts`.\n",
            "Broken ref `src/core/deleted.ts:42`, broken Go pkg `src/deleted_pkg.Session`, and ignored `src/example/demo.ts`.\n",
            "```bash\n",
            "echo `src/core/inside_fence.ts`\n",
            "```\n",
            "~~~\n",
            "`src/core/inside_tilde.ts`\n",
            "~~~\n",
            "Second broken `src/old/gone.ts`.\n",
        );
        let archived = "Archived broken `src/core/very_old.ts`.\n";
        let files = vec![
            snap("src/core/app.ts", "export const x = 1;\n"),
            snap("README.md", readme),
            snap("docs/archive/old.md", archived),
        ];
        let cfg = DocsConfig {
            paths: vec!["README.md".into(), "docs/**/*.md".into()],
            exclude: vec!["docs/archive/**".into()],
            roots: vec![],
            ignore_patterns: vec!["src/example/**".into()],
        };

        let diags = run_docs(dir.path(), &cfg, &files).unwrap();
        assert_eq!(diags.len(), 3, "got: {diags:?}");
        assert_eq!((diags[0].file.as_str(), diags[0].line), ("README.md", 4));
        assert!(diags[0].message.contains("src/core/deleted.ts"));
        assert_eq!((diags[1].file.as_str(), diags[1].line), ("README.md", 4));
        assert!(diags[1].message.contains("src/deleted_pkg.Session"));
        assert_eq!((diags[2].file.as_str(), diags[2].line), ("README.md", 11));
        assert!(diags[2].message.contains("src/old/gone.ts"));

        let matches = collect_rule_matches(
            &cfg,
            &["README.md".into(), "docs/archive/old.md".into()],
        );
        assert_eq!(matches[0].matched_files, 1);
        assert_eq!(matches[1].matched_files, 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escaping_repo_is_treated_as_missing() {
        use std::os::unix::fs::symlink;
        let outside = TempDir::new().unwrap();
        let secret = outside.path().join("host.txt");
        std::fs::write(&secret, "secret").unwrap();

        let repo = TempDir::new().unwrap();
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        symlink(&secret, repo.path().join("src/escape.txt")).unwrap();

        let files = vec![snap("README.md", "See `src/escape.txt`.\n")];
        let cfg = DocsConfig {
            paths: vec!["README.md".into()],
            ..Default::default()
        };
        let diags = run_docs(repo.path(), &cfg, &files).unwrap();
        assert_eq!(diags.len(), 1, "escaping symlink must not count as existing: {diags:?}");
    }
}
