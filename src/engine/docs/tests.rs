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
        ..DocsConfig::default()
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

#[test]
fn detects_broken_markdown_links_and_local_path_leaks() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("docs/images")).unwrap();
    std::fs::write(dir.path().join("README.md"), "# Hi\n").unwrap();
    std::fs::write(dir.path().join("docs/guide.md"), "# Guide\n").unwrap();
    std::fs::write(dir.path().join("docs/images/my shot.png"), "png").unwrap();

    let doc = concat!(
        "OK: [home](../README.md#top), [img](images/my%20shot.png \"title\"), [web](/docs/intro), [ext](https://example.com), [anchor](#sec).\n",
        "OK in code: `[bad](missing.md)` and `[leak](file:///Users/alice/shot.png)`.\n",
        "Broken rel: [gone](./missing.md#L1) and ![pic](images/missing.png) and [escape](../../outside.md).\n",
        "Leaks: [a](file:///Users/alice/a.png), [b](/Users/alice/b.png), [c](C:\\Users\\alice\\c.png), [d](~/secret.txt), <file:///tmp/x.log>.\n",
        "[ref-broken]: ./nope.md\n",
        "[ref-local]: /home/alice/notes.md\n",
        "```md\n",
        "[fenced](missing.md) [fenced-leak](/Users/alice/a.png)\n",
        "```\n",
    );
    let files = vec![
        snap("README.md", "# Hi\n"),
        snap("docs/guide.md", doc),
        snap("docs/images/my shot.png", "png"),
    ];
    let cfg = DocsConfig {
        paths: vec!["docs/**/*.md".into()],
        ..Default::default()
    };

    let diags = run_docs(dir.path(), &cfg, &files).unwrap();
    let summary: Vec<(&str, usize)> = diags.iter().map(|d| (d.rule_id.as_str(), d.line)).collect();
    assert_eq!(
        summary,
        vec![
            ("docs/broken-path", 3),
            ("docs/broken-path", 3),
            ("docs/broken-path", 3),
            ("docs/local-path-link", 4),
            ("docs/local-path-link", 4),
            ("docs/local-path-link", 4),
            ("docs/local-path-link", 4),
            ("docs/local-path-link", 4),
            ("docs/broken-path", 5),
            ("docs/local-path-link", 6),
        ],
        "got: {diags:#?}"
    );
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

    let files = vec![snap("README.md", "See `src/escape.txt` and [esc](src/escape.txt).\n")];
    let cfg = DocsConfig {
        paths: vec!["README.md".into()],
        ..Default::default()
    };
    let diags = run_docs(repo.path(), &cfg, &files).unwrap();
    assert_eq!(diags.len(), 1, "escaping symlink must not count as existing: {diags:?}");
}

#[test]
fn handles_gfm_footnotes_bracket_prose_escaped_links_and_comparison_before_autolink() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/ok.md"), "# OK\n").unwrap();

    let doc = concat!(
        "[^1]: Implemented in v2, see [broken](missing.md) and [ok](ok.md).\n",
        "[Note]: Always run migrations before deploying.\n",
        "Escaped example: \\[label\\](missing.md) and (not a link [x](a b c)).\n",
        "Guard condition: if x < y then check <file:///tmp/leaked.log>.\n",
    );
    let files = vec![snap("docs/ok.md", "# OK\n"), snap("docs/notes.md", doc)];
    let cfg = DocsConfig {
        paths: vec!["docs/notes.md".into()],
        ..Default::default()
    };

    let diags = run_docs(dir.path(), &cfg, &files).unwrap();
    let hits: Vec<(&str, usize, &str)> = diags
        .iter()
        .map(|d| (d.rule_id.as_str(), d.line, d.message.as_str()))
        .collect();
    assert_eq!(hits.len(), 2, "got: {diags:#?}");
    assert_eq!((hits[0].0, hits[0].1), ("docs/broken-path", 1));
    assert!(hits[0].2.contains("missing.md"), "{hits:#?}");
    assert_eq!((hits[1].0, hits[1].1), ("docs/local-path-link", 4));
    assert!(hits[1].2.contains("file:///tmp/leaked.log"), "{hits:#?}");
}

#[test]
fn inline_backtick_paths_fall_back_to_document_directory_in_subprojects() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
    std::fs::create_dir_all(dir.path().join("desktop-native/scripts")).unwrap();
    std::fs::write(dir.path().join("scripts/root.sh"), "#!/bin/sh\n").unwrap();
    std::fs::write(dir.path().join("desktop-native/scripts/package.sh"), "#!/bin/sh\n").unwrap();

    let doc = concat!(
        "Run `scripts/package.sh` from desktop-native, or `scripts/root.sh` from repo root.\n",
        "Missing script: `scripts/does-not-exist.sh`.\n",
    );
    let files = vec![
        snap("scripts/root.sh", "#!/bin/sh\n"),
        snap("desktop-native/scripts/package.sh", "#!/bin/sh\n"),
        snap("desktop-native/PACKAGING.md", doc),
    ];
    let cfg = DocsConfig {
        paths: vec!["desktop-native/PACKAGING.md".into()],
        ..Default::default()
    };

    let diags = run_docs(dir.path(), &cfg, &files).unwrap();
    assert_eq!(diags.len(), 1, "subproject-relative backtick path must resolve: {diags:#?}");
    assert_eq!(diags[0].rule_id, "docs/broken-path");
    assert!(diags[0].message.contains("does-not-exist.sh"), "{diags:#?}");
}
