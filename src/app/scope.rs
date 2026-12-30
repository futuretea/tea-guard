use crate::model::{normalize_rel_path, AppError, Diagnostic, EngineKind};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::path::{Component, Path};

#[derive(Debug, Clone)]
pub struct ScopeFilter {
    raw_patterns: Vec<String>,
    literal_prefixes: Vec<String>,
    glob_set: GlobSet,
    has_globs: bool,
}

fn is_glob_pattern(pat: &str) -> bool {
    pat.contains('*') || pat.contains('?') || pat.contains('[') || pat.contains('{')
}

fn validate_scope_pattern(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Config("`--scope` pattern must not be empty".into()));
    }
    let p = Path::new(trimmed);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(AppError::Config(format!(
            "`--scope` must be a repository-relative path or glob without '..': '{raw}'"
        )));
    }
    let norm = normalize_rel_path(trimmed);
    if norm.is_empty() {
        return Err(AppError::Config(format!(
            "`--scope` pattern '{raw}' resolves to repository root; omit `--scope` for full repository checks"
        )));
    }
    Ok(norm)
}

impl ScopeFilter {
    pub fn compile(patterns: &[String]) -> Result<Option<Self>, AppError> {
        if patterns.is_empty() {
            return Ok(None);
        }
        let mut raw_patterns = Vec::with_capacity(patterns.len());
        let mut literal_prefixes = Vec::new();
        let mut builder = GlobSetBuilder::new();
        let mut has_globs = false;

        for raw in patterns {
            let norm = validate_scope_pattern(raw)?;
            raw_patterns.push(norm.clone());
            if is_glob_pattern(&norm) {
                let glob = GlobBuilder::new(&norm)
                    .literal_separator(true)
                    .build()
                    .map_err(|e| AppError::Config(format!("invalid `--scope` glob '{raw}': {e}")))?;
                builder.add(glob);
                has_globs = true;
            } else {
                literal_prefixes.push(norm);
            }
        }
        let glob_set = builder
            .build()
            .map_err(|e| AppError::Config(format!("failed to compile `--scope` globs: {e}")))?;

        Ok(Some(Self {
            raw_patterns,
            literal_prefixes,
            glob_set,
            has_globs,
        }))
    }

    pub fn raw_patterns(&self) -> &[String] {
        &self.raw_patterns
    }

    pub fn matches_file(&self, rel: &str) -> bool {
        let norm = normalize_rel_path(rel);
        if norm.is_empty() {
            return false;
        }
        if self.literal_prefixes.iter().any(|p| {
            norm == *p
                || (norm.len() > p.len()
                    && norm.starts_with(p.as_str())
                    && norm.as_bytes()[p.len()] == b'/')
        }) {
            return true;
        }
        self.has_globs && self.glob_set.is_match(&norm)
    }

    pub fn matches_dir(&self, dir: &str) -> bool {
        let norm = normalize_rel_path(dir);
        if norm.is_empty() {
            return false;
        }
        if self.literal_prefixes.iter().any(|p| {
            norm == *p
                || (norm.len() > p.len()
                    && norm.starts_with(p.as_str())
                    && norm.as_bytes()[p.len()] == b'/')
        }) {
            return true;
        }
        if self.has_globs {
            let probe = format!("{norm}/_");
            return self.glob_set.is_match(&norm) || self.glob_set.is_match(&probe);
        }
        false
    }

    /// Directory node match for directory-level dependency cycles: matches either the directory
    /// being inside scope OR a literal file/subdir scope residing inside that directory.
    pub fn matches_cycle_dir(&self, dir: &str) -> bool {
        if self.matches_dir(dir) {
            return true;
        }
        let norm = normalize_rel_path(dir);
        if norm.is_empty() {
            return false;
        }
        self.literal_prefixes.iter().any(|p| {
            p.len() > norm.len()
                && p.starts_with(norm.as_str())
                && p.as_bytes()[norm.len()] == b'/'
        })
    }

    pub fn matches_baseline_path(&self, path: &str) -> bool {
        self.matches_file(path) || self.matches_dir(path)
    }

    fn matches_structure_diagnostic(&self, diag: &Diagnostic) -> bool {
        if diag.rule_id == "structure/forbid-path" {
            self.matches_file(&diag.file) || self.matches_dir(&diag.file)
        } else if diag.rule_id.starts_with("structure/frozen-path/")
            || diag.rule_id.starts_with("structure/pnpm-")
            || matches!(
                diag.rule_id.as_str(),
                "structure/exotic-dependency" | "structure/package-hardening-stale-allowlist"
            )
        {
            self.matches_file(&diag.file)
        } else if diag.rule_id.starts_with("structure/workspace-dep-") {
            self.matches_file(&diag.file)
                || diag.related_files.iter().any(|r| self.matches_file(r))
        } else {
            self.matches_dir(&diag.file)
        }
    }

    pub fn matches_diagnostic(&self, diag: &Diagnostic) -> bool {
        if super::is_unsuppressible(diag) {
            return true;
        }
        if diag.engine == EngineKind::Structure {
            return self.matches_structure_diagnostic(diag);
        }
        if diag.rule_id == "meta/baseline-stale" {
            return diag
                .related_files
                .iter()
                .any(|r| self.matches_baseline_path(r));
        }
        if diag.rule_id == "meta/stale-override" {
            return true;
        }
        if diag.rule_id == "graph/no-cycles" {
            return self.matches_file(&diag.file)
                || self.matches_cycle_dir(&diag.file)
                || diag
                    .related_files
                    .iter()
                    .any(|r| self.matches_file(r) || self.matches_cycle_dir(r));
        }
        self.matches_file(&diag.file)
            || diag.related_files.iter().any(|r| self.matches_file(r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Severity;

    #[test]
    fn scope_rejects_invalid_and_escaping_patterns() {
        assert!(ScopeFilter::compile(&["".into()]).is_err());
        assert!(ScopeFilter::compile(&["../outside".into()]).is_err());
        assert!(ScopeFilter::compile(&["/abs/path".into()]).is_err());
        assert!(ScopeFilter::compile(&[".".into()]).is_err());
        assert!(ScopeFilter::compile(&["src/[unclosed".into()]).is_err());
    }

    #[test]
    fn scope_matches_files_dirs_globs_cycles_and_preserves_unsuppressible() {
        let lit = ScopeFilter::compile(&["src/auth/".into()]).unwrap().unwrap();
        assert!(lit.matches_file("src/auth/login.rs"));
        assert!(!lit.matches_file("src/auth_extra/login.rs"));
        assert!(lit.matches_dir("src/auth"));
        assert!(lit.matches_dir("src/auth/sub"));
        assert!(!lit.matches_dir("src"));

        let glob = ScopeFilter::compile(&["src/auth/**".into()]).unwrap().unwrap();
        assert!(glob.matches_file("src/auth/login.rs"));
        assert!(glob.matches_dir("src/auth"));
        assert!(glob.matches_dir("src/auth/sub"));

        let cycle = Diagnostic::new("graph/no-cycles", EngineKind::Graph, Severity::Error, "src/b/x.rs", 1, "cycle")
            .with_related_files(vec!["src/b/x.rs".into(), "src/auth/login.rs".into()]);
        assert!(lit.matches_diagnostic(&cycle));

        let file_scope = ScopeFilter::compile(&["src/auth/login.rs".into()]).unwrap().unwrap();
        let dir_cycle = Diagnostic::new("graph/no-cycles", EngineKind::Graph, Severity::Error, "src/b/x.rs", 1, "dir cycle")
            .with_related_files(vec!["src/b".into(), "src/auth".into()]);
        assert!(file_scope.matches_diagnostic(&dir_cycle));

        let untrusted = Diagnostic::new("plugin/untrusted", EngineKind::Plugin, Severity::Error, "tea-guard.yaml", 0, "untrusted")
            .unsuppressible();
        assert!(lit.matches_diagnostic(&untrusted));
    }
}
