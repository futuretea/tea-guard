mod decls;
pub mod java;
pub mod kotlin;
pub mod scala;
#[cfg(test)]
mod tests;

use decls::index_jvm_declarations;

use crate::config::SourceRootsLangConfig;
use crate::lang::syntax::parent_dir;
use crate::model::{normalize_rel_path, FileSnapshot, ImportEdge, ImportTarget, Language};
use std::collections::{BTreeMap, HashSet};

const JVM_EXTS: &[&str] = &[".java", ".kt", ".scala"];
const JVM_FALLBACK_ROOTS: &[&str] = &[
    "src/main/java",
    "src/main/kotlin",
    "src/main/scala",
    "src/test/java",
    "src/test/kotlin",
    "src/test/scala",
    "src",
    "",
];

#[derive(Debug, Default, Clone)]
pub(crate) struct JvmResolverConfig {
    /// Source roots across Java, Kotlin, and Scala, sorted longest first.
    source_roots: Vec<String>,
    /// Directories containing at least one JVM source file.
    package_dirs: HashSet<String>,
    /// Declared `package.Type` -> repository-relative file (supports multi-type JVM files).
    symbol_to_file: BTreeMap<String, String>,
    /// `package -> simple_type_name -> declaring files` for unambiguous same-package resolution.
    same_package_types: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl JvmResolverConfig {
    pub fn build(
        files: &[FileSnapshot],
        java_cfg: &SourceRootsLangConfig,
        kotlin_cfg: &SourceRootsLangConfig,
        scala_cfg: &SourceRootsLangConfig,
    ) -> Self {
        let mut package_dirs = HashSet::new();
        let mut roots = HashSet::new();
        let mut symbol_to_file = BTreeMap::new();
        let mut same_package_types: BTreeMap<String, BTreeMap<String, Vec<String>>> =
            BTreeMap::new();
        let has_explicit = !java_cfg.source_roots.is_empty()
            || !kotlin_cfg.source_roots.is_empty()
            || !scala_cfg.source_roots.is_empty();

        for f in files {
            let norm = normalize_rel_path(&f.rel_path);
            let Some(lang) = Language::from_path(&norm) else {
                continue;
            };
            if !matches!(lang, Language::Java | Language::Kotlin | Language::Scala) {
                continue;
            }
            let dir = parent_dir(&norm).to_string();
            package_dirs.insert(dir.clone());
            let pkg = scan_jvm_package(&f.content);
            if !has_explicit {
                if let Some(ref pkg_name) = pkg {
                    if let Some(inferred) = infer_root_from_package(&dir, pkg_name) {
                        roots.insert(inferred);
                    }
                }
            }
            index_jvm_declarations(
                &norm,
                pkg.as_deref(),
                &f.content,
                &mut symbol_to_file,
                &mut same_package_types,
            );
        }

        for r in java_cfg
            .source_roots
            .iter()
            .chain(kotlin_cfg.source_roots.iter())
            .chain(scala_cfg.source_roots.iter())
        {
            roots.insert(normalize_rel_path(r));
        }
        if !has_explicit {
            for &fallback in JVM_FALLBACK_ROOTS {
                roots.insert(fallback.to_string());
            }
        }

        let mut source_roots: Vec<String> = roots.into_iter().collect();
        source_roots.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Self {
            source_roots,
            package_dirs,
            symbol_to_file,
            same_package_types,
        }
    }

    /// Resolve a simple type name declared in the same JVM package only when unambiguous.
    pub fn resolve_same_package_type(
        &self,
        pkg: &str,
        simple_name: &str,
        from_file: &str,
    ) -> Option<String> {
        let files = self.same_package_types.get(pkg)?.get(simple_name)?;
        if files.len() != 1 {
            return None;
        }
        let target = &files[0];
        (target != from_file).then(|| target.clone())
    }

    fn ordered_roots<'a>(&'a self, from_file: &str) -> Vec<&'a str> {
        let norm = normalize_rel_path(from_file);
        let mut preferred = Vec::new();
        let mut rest = Vec::new();
        for root in &self.source_roots {
            if root.is_empty() || norm.starts_with(&format!("{root}/")) {
                preferred.push(root.as_str());
            } else {
                rest.push(root.as_str());
            }
        }
        preferred.extend(rest);
        preferred
    }

    pub fn probe_symbol(
        &self,
        from_file: &str,
        fqn: &str,
        scanned: &HashSet<String>,
    ) -> Option<String> {
        let segs: Vec<&str> = fqn.split('.').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return None;
        }
        for len in (1..=segs.len()).rev() {
            let key = segs[..len].join(".");
            if let Some(found) = self.symbol_to_file.get(&key) {
                return Some(found.clone());
            }
        }
        let roots = self.ordered_roots(from_file);
        for len in (1..=segs.len()).rev() {
            let rel_stem = segs[..len].join("/");
            for root in &roots {
                let prefix = if root.is_empty() {
                    rel_stem.clone()
                } else {
                    format!("{root}/{rel_stem}")
                };
                for ext in JVM_EXTS {
                    let cand = format!("{prefix}{ext}");
                    if scanned.contains(&cand) {
                        return Some(cand);
                    }
                }
            }
        }
        None
    }

    pub fn probe_package_dir(&self, from_file: &str, pkg: &str) -> Option<String> {
        let rel_pkg = pkg.replace('.', "/");
        if rel_pkg.is_empty() {
            return None;
        }
        for root in self.ordered_roots(from_file) {
            let cand = if root.is_empty() {
                rel_pkg.clone()
            } else {
                format!("{root}/{rel_pkg}")
            };
            if self.package_dirs.contains(&cand) {
                return Some(cand);
            }
        }
        None
    }
}

pub(crate) fn make_jvm_edge(
    from: &str,
    target: ImportTarget,
    raw_specifier: String,
    line: usize,
    symbols: Vec<String>,
) -> ImportEdge {
    ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target,
        raw_specifier,
        line,
        symbols,
        is_type_only: false,
        is_relative_parent: false,
    }
}

/// Resolve a JVM wildcard import (`pkg.*`, `static pkg.Type.*`, `pkg._`) to an internal target,
/// `None` for same-package/self wildcards, or `ImportTarget::External` when outside the repo.
pub(crate) fn resolve_wildcard_target(
    jvm: &JvmResolverConfig,
    from: &str,
    own_dir: &str,
    name: &str,
    is_static: bool,
    scanned: &HashSet<String>,
) -> Option<ImportTarget> {
    if is_static {
        return match jvm.probe_symbol(from, name, scanned) {
            Some(found) if found == from => None,
            Some(found) => Some(ImportTarget::InternalFile(found)),
            None => Some(ImportTarget::External(name.to_string())),
        };
    }
    if let Some(dir) = jvm.probe_package_dir(from, name) {
        return (dir != own_dir).then_some(ImportTarget::InternalPackage(dir));
    }
    if let Some(found) = jvm.probe_symbol(from, name, scanned) {
        return (found != from).then_some(ImportTarget::InternalFile(found));
    }
    Some(ImportTarget::External(name.to_string()))
}

/// Return true if `name` is a high-confidence JVM package-qualified type/annotation FQN
/// (e.g. `jakarta.persistence.Entity`), excluding nested types like `Map.Entry` and field chains.
pub(crate) fn is_lowercase_package_fqn(name: &str) -> bool {
    let mut segs = name.split('.');
    let Some(first) = segs.next() else {
        return false;
    };
    let rest: Vec<&str> = segs.collect();
    if rest.is_empty() {
        return false;
    }
    let valid_ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    };
    if !valid_ident(first) || !first.starts_with(|c: char| c.is_ascii_lowercase()) {
        return false;
    }
    if !rest.iter().all(|s| valid_ident(s)) {
        return false;
    }
    rest.last()
        .is_some_and(|last| last.starts_with(|c: char| c.is_ascii_uppercase()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_inline_fqn(
    fqn: &str,
    line: usize,
    from: &str,
    jvm: &JvmResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    seen: &mut HashSet<(usize, String)>,
) {
    if !is_lowercase_package_fqn(fqn) || !seen.insert((line, fqn.to_string())) {
        return;
    }
    let symbols = fqn
        .rsplit('.')
        .next()
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let target = match jvm.probe_symbol(from, fqn, scanned) {
        Some(found) if found == from => return,
        Some(found) => ImportTarget::InternalFile(found),
        None => ImportTarget::External(fqn.to_string()),
    };
    edges.push(make_jvm_edge(from, target, fqn.to_string(), line, symbols));
}

fn infer_root_from_package(dir: &str, pkg: &str) -> Option<String> {
    let pkg_path = pkg.replace('.', "/");
    if dir == pkg_path {
        return Some(String::new());
    }
    dir.strip_suffix(&format!("/{pkg_path}"))
        .map(ToString::to_string)
}

/// Extract a high-confidence package-qualified type prefix from an expression chain
/// (e.g. `java.sql.DriverManager.getConnection` -> `java.sql.DriverManager`).
pub(crate) fn extract_fqn_type_prefix(chain: &str) -> Option<String> {
    let segs: Vec<&str> = chain.split('.').collect();
    if segs.len() < 2 {
        return None;
    }
    let first = segs[0];
    if matches!(first, "this" | "super") {
        return None;
    }
    let valid_ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    };
    let class_idx = segs
        .iter()
        .position(|s| s.starts_with(|c: char| c.is_ascii_uppercase()))?;
    if class_idx == 0 {
        return None;
    }
    if !segs[..class_idx]
        .iter()
        .all(|s| valid_ident(s) && s.starts_with(|c: char| c.is_ascii_lowercase()))
    {
        return None;
    }
    let class_seg = segs[class_idx];
    if !valid_ident(class_seg) || is_screaming_snake_constant(class_seg) {
        return None;
    }
    Some(segs[..=class_idx].join("."))
}

fn is_screaming_snake_constant(seg: &str) -> bool {
    seg.contains('_') && !seg.chars().any(|c| c.is_ascii_lowercase())
}

pub(crate) fn scan_jvm_package(content: &str) -> Option<String> {
    let mut in_block_comment = false;
    for line in content.lines() {
        let mut s = line.trim();
        if in_block_comment {
            if let Some((_, after)) = s.split_once("*/") {
                in_block_comment = false;
                s = after.trim();
            } else {
                continue;
            }
        }
        if s.starts_with("/*") {
            if let Some((_, after)) = s[2..].split_once("*/") {
                s = after.trim();
            } else {
                in_block_comment = true;
                continue;
            }
        }
        if s.is_empty() || s.starts_with("//") {
            continue;
        }
        if let Some(rest) = s.strip_prefix("package") {
            if rest.starts_with(char::is_whitespace) {
                let pkg = rest
                    .split([';', '{'])
                    .next()
                    .unwrap_or("")
                    .split("//")
                    .next()
                    .unwrap_or("")
                    .trim()
                    .strip_prefix("object ")
                    .unwrap_or_else(|| {
                        rest.split([';', '{'])
                            .next()
                            .unwrap_or("")
                            .split("//")
                            .next()
                            .unwrap_or("")
                            .trim()
                    })
                    .split_whitespace()
                    .collect::<String>();
                if !pkg.is_empty() {
                    return Some(pkg);
                }
            }
        }
        if s.starts_with("import ") || s.starts_with("public ") || s.starts_with("class ") {
            break;
        }
    }
    None
}
