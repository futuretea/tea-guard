use crate::model::DiffBaseline;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;

pub(super) fn load(
    repo_root: &Path,
    resolved_sha: &str,
    prefix: &str,
    baseline: &mut DiffBaseline,
) {
    let modified = baseline.changed_files.difference(&baseline.added_files);
    let specs: Vec<_> = modified
        .clone()
        .map(|rel| format!("{resolved_sha}:{prefix}{rel}"))
        .collect();
    // A newline cannot be sent as part of a line-delimited Git request.
    // If a batch fails, use the original independent reads for the entire set.
    let batch = if specs.len() > 1 && !specs.iter().any(|s| s.contains('\n')) {
        read_batch(repo_root, &specs).ok()
    } else {
        None
    };
    let mut replies = batch.unwrap_or_default().into_iter();
    for (rel, spec) in modified.zip(specs) {
        let text = replies
            .next()
            .unwrap_or_else(|| super::show_snapshot(repo_root, &spec));
        if let Some(text) = text {
            baseline
                .base_line_counts
                .insert(rel.clone(), text.lines().count());
            baseline.base_contents.insert(rel.clone(), text);
        }
    }
}

pub(super) fn read_batch(repo_root: &Path, specs: &[String]) -> io::Result<Vec<Option<String>>> {
    let mut child = super::spawn_blob_batch(repo_root)?;
    let replies = {
        let mut stdin = child.stdin.take().expect("piped git stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped git stdout"));
        // Git flushes each reply by default. Drain it before sending the next request
        // so neither pipe can fill up while the other side is still writing.
        specs
            .iter()
            .map(|spec| {
                writeln!(stdin, "{spec}")?;
                read_blob(&mut stdout)
            })
            .collect()
    };
    if !child.wait()?.success() {
        return Err(io::Error::other("git cat-file --batch failed"));
    }
    replies
}

fn read_blob(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut header = String::new();
    reader.read_line(&mut header)?;
    if header.ends_with(" missing\n") {
        return Ok(None);
    }
    let size = header
        .strip_prefix("blob ")
        .and_then(|s| s.trim_end().parse::<u64>().ok())
        .ok_or_else(|| io::Error::other("expected git blob header"))?;
    let mut bytes = Vec::new();
    let count = reader.take(size).read_to_end(&mut bytes)?;
    let mut separator = [0];
    reader.read_exact(&mut separator)?;
    if count as u64 != size || separator != *b"\n" {
        return Err(io::Error::other("invalid git blob framing"));
    }
    Ok(String::from_utf8(bytes).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests::{init_temp_git_repo, run_git};
    use crate::fs::{git, scan_repo};

    #[test]
    fn diff_snapshots_keep_blob_boundaries_and_skip_non_utf8_and_added_files() {
        let repo = init_temp_git_repo();
        let root = repo.path().join("web app");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(".gitattributes"), "*.ts -text\n").unwrap();
        let large = "blob 42\n".repeat(20_000);
        let originals = [
            ("a empty.ts", ""),
            ("b large.ts", large.as_str()),
            ("d ü.ts", "one\r\ntwo"),
        ];
        for (path, text) in originals {
            std::fs::write(root.join(path), text).unwrap();
        }
        std::fs::write(root.join("c.bin"), [0xff, 0xfe]).unwrap();
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-m", "initial blobs"]);
        for name in ["a empty.ts", "b large.ts", "c.bin", "d ü.ts", "new.ts"] {
            std::fs::write(root.join(name), "changed\n").unwrap();
        }

        // Check Git's actual batch path directly: independent reads could mask a broken batch.
        let mut specs = vec![
            "HEAD:web app/b large.ts".into(),
            "HEAD:web app/c.bin".into(),
        ];
        // Exceed typical pipe capacity in both directions without creating thousands of files.
        specs.resize(1024, format!("HEAD:web app/{}", "x".repeat(160)));
        specs.push("HEAD:web app/d ü.ts".into());
        let blobs = read_batch(&root, &specs).unwrap();
        assert_eq!(blobs.len(), specs.len());
        assert_eq!(blobs[0].as_deref(), Some(large.as_str()));
        assert!(blobs[1..1024].iter().all(Option::is_none));
        assert_eq!(blobs[1024].as_deref(), Some("one\r\ntwo"));

        let files = scan_repo(&root, &[]).unwrap();
        let base = git::load_diff_baseline(&root, "HEAD", &files, &[]).unwrap();
        assert_eq!(base.base_contents.len(), originals.len());
        assert_eq!(base.base_line_counts.len(), originals.len());
        for (path, text) in originals {
            assert_eq!(base.base_contents[path], text);
            assert_eq!(base.base_line_counts[path], text.lines().count());
        }
    }

    #[test]
    fn non_blob_in_batch_preserves_independent_git_show_results() {
        let repo = init_temp_git_repo();
        let root = repo.path();
        std::fs::create_dir(root.join("dir")).unwrap();
        for name in ["a", "dir/nested", "z"] {
            std::fs::write(root.join(name), name).unwrap();
        }
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-m", "tree and blobs"]);
        let mut base = DiffBaseline::default();
        base.changed_files
            .extend(["a".into(), "dir".into(), "z".into()]);
        load(root, "HEAD", "", &mut base);
        assert_eq!(base.base_contents["a"], "a");
        assert_eq!(base.base_contents["z"], "z");
        assert_eq!(
            base.base_contents["dir"],
            git::show_snapshot(root, "HEAD:dir").unwrap()
        );
    }

    #[test]
    fn incomplete_or_misaligned_replies_invalidate_the_batch() {
        assert!(read_blob(&mut &b"blob 8\nshort\n"[..]).is_err());
        assert!(read_blob(&mut &b"blob 1\nxy\n"[..]).is_err());
    }
}
