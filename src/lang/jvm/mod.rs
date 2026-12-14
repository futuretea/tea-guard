pub mod java;
pub mod kotlin;
pub mod scala;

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
    /// Declared `package.Type` -> repository-relative file (supports multi-type Kotlin/Scala files).
    symbol_to_file: BTreeMap<String, String>,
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
            if matches!(lang, Language::Kotlin | Language::Scala) {
                index_jvm_declarations(&norm, pkg.as_deref(), &f.content, &mut symbol_to_file);
            }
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
        }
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

fn scan_jvm_package(content: &str) -> Option<String> {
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

const JVM_DECL_MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "open",
    "final",
    "abstract",
    "sealed",
    "data",
    "value",
    "inline",
    "case",
    "implicit",
    "lazy",
    "override",
    "expect",
    "actual",
    "suspend",
    "tailrec",
    "operator",
    "infix",
];

fn index_jvm_declarations(
    rel_path: &str,
    pkg: Option<&str>,
    content: &str,
    out: &mut BTreeMap<String, String>,
) {
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        if let Some(name) = parse_jvm_decl_name(trimmed) {
            let fqn = match pkg {
                Some(p) => format!("{p}.{name}"),
                None => name,
            };
            out.entry(fqn).or_insert_with(|| rel_path.to_string());
        }
    }
}

fn parse_jvm_decl_name(trimmed: &str) -> Option<String> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        if matches!(tok, "class" | "interface" | "object" | "trait" | "enum" | "fun" | "def") {
            let mut next = idx + 1;
            if tok == "enum" && tokens.get(next) == Some(&"class") {
                next += 1;
            }
            let raw = tokens.get(next)?;
            let name: String = raw
                .trim_start_matches('<')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            return (!name.is_empty()).then_some(name);
        }
        if !JVM_DECL_MODIFIERS.contains(&tok) {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::fs::scan_repo;
    use crate::lang::{parse_all, ResolverContext};

    fn parse_fixture(entries: &[(&str, &str)]) -> Vec<crate::lang::ParsedFile> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (rel, content) in entries {
            let p = root.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(p, content).unwrap();
        }
        let files = scan_repo(root, &[]).unwrap();
        let ctx = ResolverContext::build(root, &files, &LanguagesConfig::default()).unwrap();
        parse_all(&files, &ctx)
    }

    #[test]
    fn jvm_wildcards_emit_external_edges_without_misclassifying_same_package() {
        let parsed = parse_fixture(&[
            (
                "src/main/java/com/acme/svc/Service.java",
                concat!(
                    "package com.acme.svc;\n",
                    "import com.acme.svc.*;\n",
                    "import jakarta.persistence.*;\n",
                    "import static org.mockito.Mockito.*;\n",
                    "public class Service {}\n",
                ),
            ),
            (
                "src/main/kotlin/com/acme/svc/KtService.kt",
                concat!(
                    "package com.acme.svc\n",
                    "import com.acme.svc.*\n",
                    "import jakarta.persistence.*\n",
                    "class KtService\n",
                ),
            ),
            (
                "src/main/scala/com/acme/svc/ScService.scala",
                concat!(
                    "package com.acme.svc\n",
                    "import com.acme.svc._\n",
                    "import jakarta.persistence._\n",
                    "class ScService\n",
                ),
            ),
        ]);

        for suffix in ["Service.java", "KtService.kt", "ScService.scala"] {
            let pf = parsed.iter().find(|p| p.rel_path.ends_with(suffix)).unwrap();
            assert!(
                pf.imports
                    .iter()
                    .any(|e| e.target == ImportTarget::External("jakarta.persistence".into())),
                "{suffix} missing external wildcard edge: {:?}",
                pf.imports
            );
            assert!(
                !pf.imports
                    .iter()
                    .any(|e| e.target == ImportTarget::External("com.acme.svc".into())),
                "{suffix} misclassified same-package wildcard as External: {:?}",
                pf.imports
            );
            assert!(
                pf.unresolved_imports.len() >= 2,
                "{suffix} should still record unresolved wildcards: {:?}",
                pf.unresolved_imports
            );
        }

        let java = parsed.iter().find(|p| p.rel_path.ends_with("Service.java")).unwrap();
        assert!(java
            .imports
            .iter()
            .any(|e| e.target == ImportTarget::External("org.mockito.Mockito".into())));
    }

    #[test]
    fn jvm_inline_fqn_annotations_and_types_extracted_without_nested_type_false_positives() {
        let parsed = parse_fixture(&[
            (
                "src/main/java/com/acme/web/Controller.java",
                concat!(
                    "package com.acme.web;\n",
                    "@jakarta.persistence.Entity\n",
                    "public class Controller {\n",
                    "  jakarta.persistence.EntityManager em;\n",
                    "  java.util.List<jakarta.persistence.Table> tables;\n",
                    "  Map.Entry<String, String> entry;\n",
                    "  public String run() { return this.em.toString(); }\n",
                    "}\n",
                ),
            ),
            (
                "src/main/kotlin/com/acme/web/KtController.kt",
                concat!(
                    "package com.acme.web\n",
                    "@jakarta.persistence.Entity\n",
                    "class KtController(val em: jakarta.persistence.EntityManager) {\n",
                    "  val entry: Map.Entry<String, String>? = null\n",
                    "}\n",
                ),
            ),
            (
                "src/main/scala/com/acme/web/ScController.scala",
                concat!(
                    "package com.acme.web\n",
                    "@jakarta.persistence.Entity\n",
                    "class ScController(em: jakarta.persistence.EntityManager)\n",
                ),
            ),
        ]);

        assert_external_fqns(
            &parsed,
            "Controller.java",
            &[
                "jakarta.persistence.Entity",
                "jakarta.persistence.EntityManager",
                "jakarta.persistence.Table",
            ],
            &["Map.Entry", "em"],
        );
        assert_external_fqns(
            &parsed,
            "KtController.kt",
            &["jakarta.persistence.Entity", "jakarta.persistence.EntityManager"],
            &["Map.Entry"],
        );
        assert_external_fqns(
            &parsed,
            "ScController.scala",
            &["jakarta.persistence.Entity", "jakarta.persistence.EntityManager"],
            &[],
        );
    }

    fn assert_external_fqns(
        parsed: &[crate::lang::ParsedFile],
        suffix: &str,
        expected: &[&str],
        forbidden_substrings: &[&str],
    ) {
        let pf = parsed.iter().find(|p| p.rel_path.ends_with(suffix)).unwrap();
        for exp in expected {
            assert!(
                pf.imports.iter().any(|e| e.target == ImportTarget::External((*exp).into())),
                "{suffix} missing inline FQN {exp}: {:?}",
                pf.imports
            );
        }
        for bad in forbidden_substrings {
            assert!(
                !pf.imports.iter().any(|e| matches!(&e.target, ImportTarget::External(n) if n.contains(bad))),
                "{suffix} emitted false positive FQN containing {bad}: {:?}",
                pf.imports
            );
        }
    }
}
