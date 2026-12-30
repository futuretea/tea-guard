use crate::model::normalize_rel_path;
use globset::{GlobBuilder, GlobMatcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttrValue {
    Set,
    Unset,
}

#[derive(Debug, Clone)]
struct AttrRule {
    matcher: GlobMatcher,
    generated: Option<AttrValue>,
    vendored: Option<AttrValue>,
}

/// Evaluates `.gitattributes` and `$GIT_DIR/info/attributes` `linguist-generated` and
/// `linguist-vendored` flags following `gitattributes(5)` precedence:
/// ancestor `.gitattributes` -> repo `.gitattributes` -> nested `.gitattributes` -> `info/attributes` (highest).
#[derive(Debug, Default)]
pub struct GitAttributes {
    canon_boundary: Option<PathBuf>,
    repo_prefix_from_git_root: String,
    ancestor_rules: Vec<(String, Vec<AttrRule>)>,
    rules_by_dir: HashMap<String, Vec<AttrRule>>,
    info_rules: Vec<AttrRule>,
}

impl GitAttributes {
    pub fn load_for_repo(repo_root: &Path) -> Self {
        let canon_repo = std::fs::canonicalize(repo_root).ok();
        let git_root = canon_repo
            .as_deref()
            .and_then(find_git_top_root);
        let boundary = git_root.clone().or(canon_repo.clone());
        let repo_prefix = match (&canon_repo, &git_root) {
            (Some(r), Some(g)) => r
                .strip_prefix(g)
                .ok()
                .map(|p| normalize_rel_path(&p.to_string_lossy()))
                .unwrap_or_default(),
            _ => String::new(),
        };

        let mut out = Self {
            canon_boundary: boundary,
            repo_prefix_from_git_root: repo_prefix,
            ancestor_rules: Vec::new(),
            rules_by_dir: HashMap::new(),
            info_rules: Vec::new(),
        };

        if let (Some(ref g), Some(ref r)) = (&git_root, &canon_repo) {
            out.load_ancestor_gitattributes(g, r);
            if let Some((info_attr, boundary)) = find_git_info_attributes(g) {
                if let Some(rules) = out.read_confined_rules(&info_attr, Some(&boundary)) {
                    out.info_rules = rules;
                }
            }
        }
        out.load_file("", &repo_root.join(".gitattributes"));
        out
    }

    pub fn load_dir_if_present(&mut self, repo_root: &Path, rel_dir: &str) {
        let norm_dir = normalize_rel_path(rel_dir);
        if self.rules_by_dir.contains_key(&norm_dir) {
            return;
        }
        let attr_path = if norm_dir.is_empty() {
            repo_root.join(".gitattributes")
        } else {
            repo_root.join(&norm_dir).join(".gitattributes")
        };
        if attr_path.exists() {
            self.load_file(&norm_dir, &attr_path);
        } else {
            self.rules_by_dir.insert(norm_dir, Vec::new());
        }
    }

    pub fn is_generated_or_vendored(&self, rel_path: &str) -> bool {
        let norm = normalize_rel_path(rel_path);
        if norm.is_empty() {
            return false;
        }
        let git_rel = if self.repo_prefix_from_git_root.is_empty() {
            norm.clone()
        } else {
            format!("{}/{norm}", self.repo_prefix_from_git_root)
        };
        let mut generated = false;
        let mut vendored = false;

        // 1. Ancestor `.gitattributes` above `--root <subdir>`
        for (anc_dir, rules) in &self.ancestor_rules {
            if let Some(local) = strip_dir_prefix(&git_rel, anc_dir) {
                apply_rules(rules, local, &mut generated, &mut vendored);
            }
        }

        // 2. Repo-root and nested `.gitattributes`
        for dir in collect_parent_dirs(&norm) {
            let Some(rules) = self.rules_by_dir.get(&dir) else {
                continue;
            };
            if let Some(local) = strip_dir_prefix(&norm, &dir) {
                apply_rules(rules, local, &mut generated, &mut vendored);
            }
        }

        // 3. `$GIT_DIR/info/attributes` has highest precedence per gitattributes(5)
        apply_rules(&self.info_rules, &git_rel, &mut generated, &mut vendored);

        generated || vendored
    }

    fn load_ancestor_gitattributes(&mut self, git_root: &Path, canon_repo: &Path) {
        let Ok(rel_repo) = canon_repo.strip_prefix(git_root) else {
            return;
        };
        if rel_repo.as_os_str().is_empty() {
            return;
        }
        let mut dirs: Vec<(String, PathBuf)> = vec![(String::new(), git_root.to_path_buf())];
        let mut cur = git_root.to_path_buf();
        let mut acc = String::new();
        let comps: Vec<_> = rel_repo.components().collect();
        // Exclude the final repo_root itself (loaded via `rules_by_dir[""]`).
        for comp in comps.iter().take(comps.len().saturating_sub(1)) {
            cur.push(comp);
            let seg = comp.as_os_str().to_string_lossy();
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(&seg);
            dirs.push((acc.clone(), cur.clone()));
        }
        for (rel_dir, abs_dir) in dirs {
            let attr_path = abs_dir.join(".gitattributes");
            if let Some(rules) = self.read_confined_rules(&attr_path, self.canon_boundary.as_deref())
            {
                self.ancestor_rules.push((rel_dir, rules));
            }
        }
    }

    fn load_file(&mut self, rel_dir: &str, path: &Path) {
        let rules = self
            .read_confined_rules(path, self.canon_boundary.as_deref())
            .unwrap_or_default();
        self.rules_by_dir
            .entry(rel_dir.to_string())
            .or_default()
            .extend(rules);
    }

    fn read_confined_rules(&self, path: &Path, boundary: Option<&Path>) -> Option<Vec<AttrRule>> {
        let canon = std::fs::canonicalize(path).ok()?;
        if !canon.is_file() {
            return None;
        }
        if let Some(b) = boundary {
            if !canon.starts_with(b) {
                return None;
            }
        }
        let content = std::fs::read_to_string(&canon).ok()?;
        Some(parse_gitattributes(&content))
    }
}

fn apply_rules(rules: &[AttrRule], local_path: &str, generated: &mut bool, vendored: &mut bool) {
    for rule in rules {
        if rule.matcher.is_match(local_path) {
            if let Some(v) = rule.generated {
                *generated = v == AttrValue::Set;
            }
            if let Some(v) = rule.vendored {
                *vendored = v == AttrValue::Set;
            }
        }
    }
}

fn strip_dir_prefix<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(dir)?.strip_prefix('/')
    }
}

fn collect_parent_dirs(norm: &str) -> Vec<String> {
    let mut dirs = vec![String::new()];
    if let Some((parent, _)) = norm.rsplit_once('/') {
        let mut acc = String::new();
        for seg in parent.split('/') {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            dirs.push(acc.clone());
        }
    }
    dirs
}

fn find_git_top_root(canon_repo: &Path) -> Option<PathBuf> {
    for anc in canon_repo.ancestors() {
        if anc.join(".git").exists() {
            return Some(anc.to_path_buf());
        }
    }
    None
}

fn canonicalize_rel(base: &Path, raw: &str) -> Option<PathBuf> {
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    std::fs::canonicalize(joined).ok()
}

fn find_git_info_attributes(git_root: &Path) -> Option<(PathBuf, PathBuf)> {
    let dot_git = git_root.join(".git");
    let meta = std::fs::symlink_metadata(&dot_git).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    if meta.file_type().is_dir() {
        let canon_git = std::fs::canonicalize(&dot_git).ok()?;
        let candidate = canon_git.join("info/attributes");
        return candidate.is_file().then_some((candidate, canon_git));
    }
    if !meta.file_type().is_file() {
        return None;
    }
    // Linked git worktree: verify bidirectional gitdir <-> worktree registration before reading.
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir_raw = text.lines().next()?.trim().strip_prefix("gitdir:")?.trim();
    let canon_gitdir = canonicalize_rel(git_root, gitdir_raw)?;
    let backref_raw = std::fs::read_to_string(canon_gitdir.join("gitdir")).ok()?;
    let backref_path = canonicalize_rel(&canon_gitdir, backref_raw.trim())?;
    if backref_path.parent() != Some(git_root) {
        return None;
    }
    let wt_attr = canon_gitdir.join("info/attributes");
    if wt_attr.is_file() {
        return Some((wt_attr, canon_gitdir));
    }
    let commondir_raw = std::fs::read_to_string(canon_gitdir.join("commondir")).ok()?;
    let canon_common = canonicalize_rel(&canon_gitdir, commondir_raw.trim())?;
    let worktrees_dir = std::fs::canonicalize(canon_common.join("worktrees")).ok()?;
    if canon_gitdir.parent() != Some(worktrees_dir.as_path()) {
        return None;
    }
    let common_attr = canon_common.join("info/attributes");
    common_attr.is_file().then_some((common_attr, canon_common))
}

fn parse_gitattributes(content: &str) -> Vec<AttrRule> {
    let mut rules = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((pattern, attrs_str)) = split_pattern_and_attrs(line) else {
            continue;
        };
        if pattern.starts_with('!') || pattern.ends_with('/') {
            continue;
        }
        let (generated, vendored) = parse_linguist_attrs(attrs_str);
        if generated.is_none() && vendored.is_none() {
            continue;
        }
        if let Some(matcher) = compile_attr_pattern(pattern) {
            rules.push(AttrRule {
                matcher,
                generated,
                vendored,
            });
        }
    }
    rules
}

fn split_pattern_and_attrs(line: &str) -> Option<(&str, &str)> {
    if let Some(rest) = line.strip_prefix('"') {
        let mut escaped = false;
        for (idx, ch) in rest.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                let pat = &rest[..idx];
                let attrs = rest[idx + 1..].trim();
                return (!pat.is_empty() && !attrs.is_empty()).then_some((pat, attrs));
            }
        }
        return None;
    }
    let idx = line.find(char::is_whitespace)?;
    let pat = &line[..idx];
    let attrs = line[idx..].trim();
    (!pat.is_empty() && !attrs.is_empty()).then_some((pat, attrs))
}

fn parse_linguist_attrs(attrs_str: &str) -> (Option<AttrValue>, Option<AttrValue>) {
    let mut generated = None;
    let mut vendored = None;
    for token in attrs_str.split_whitespace() {
        if let Some(val) = parse_single_attr(token, "linguist-generated") {
            generated = Some(val);
        } else if let Some(val) = parse_single_attr(token, "linguist-vendored") {
            vendored = Some(val);
        }
    }
    (generated, vendored)
}

fn parse_single_attr(token: &str, name: &str) -> Option<AttrValue> {
    if token == name {
        return Some(AttrValue::Set);
    }
    if token == format!("-{name}") || token == format!("!{name}") {
        return Some(AttrValue::Unset);
    }
    if let Some(val) = token.strip_prefix(&format!("{name}=")) {
        return match val.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(AttrValue::Set),
            "false" | "0" | "no" => Some(AttrValue::Unset),
            _ => None,
        };
    }
    None
}

fn compile_attr_pattern(raw_pattern: &str) -> Option<GlobMatcher> {
    let stripped = raw_pattern.strip_prefix('/').unwrap_or(raw_pattern);
    if stripped.is_empty() {
        return None;
    }
    let glob_pat = if raw_pattern.contains('/') {
        stripped.to_string()
    } else {
        format!("**/{stripped}")
    };
    GlobBuilder::new(&glob_pat)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g| g.compile_matcher())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_linguist_generated_vendored_negation_info_precedence_and_confinement() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join(".git/info")).unwrap();
        std::fs::write(
            dir.path().join(".gitattributes"),
            concat!(
                "# comment\n",
                "*.pb.go linguist-generated=true\n",
                "gen/** linguist-generated\n",
                "gen/handwritten.ts -linguist-generated\n",
                "vendor-lib/** linguist-vendored\n",
                "override-me.ts linguist-generated=true\n",
            ),
        )
        .unwrap();
        // info/attributes has HIGHEST precedence per gitattributes(5)
        std::fs::write(
            dir.path().join(".git/info/attributes"),
            "override-me.ts -linguist-generated\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("pkg/sub")).unwrap();
        std::fs::write(
            dir.path().join("pkg/.gitattributes"),
            "keep.pb.go linguist-generated=false\n*.snap linguist-generated\n",
        )
        .unwrap();

        let mut attrs = GitAttributes::load_for_repo(dir.path());
        attrs.load_dir_if_present(dir.path(), "pkg");
        attrs.load_dir_if_present(dir.path(), "pkg/sub");

        assert!(attrs.is_generated_or_vendored("api/user.pb.go"));
        assert!(attrs.is_generated_or_vendored("gen/types.ts"));
        assert!(!attrs.is_generated_or_vendored("gen/handwritten.ts"));
        assert!(attrs.is_generated_or_vendored("vendor-lib/a.js"));
        assert!(!attrs.is_generated_or_vendored("pkg/keep.pb.go"));
        assert!(attrs.is_generated_or_vendored("pkg/sub/a.snap"));
        assert!(!attrs.is_generated_or_vendored("override-me.ts"));
        assert!(!attrs.is_generated_or_vendored("src/app.ts"));
    }
}
