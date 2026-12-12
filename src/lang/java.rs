use crate::config::JavaLangConfig;
use crate::lang::metrics::{
    count_cyclomatic, extract_comments, find_child_by_kind, has_direct_token, node_text,
    parent_dir, parse_tree,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct JavaResolverConfig {
    /// Source roots (e.g. "src/main/java", "src", ""), sorted longest first.
    source_roots: Vec<String>,
    /// Repository-relative directories containing at least one `.java` file.
    package_dirs: HashSet<String>,
}

impl JavaResolverConfig {
    pub fn build(files: &[FileSnapshot], cfg: &JavaLangConfig) -> Self {
        let mut package_dirs = HashSet::new();
        let mut roots = HashSet::new();

        for f in files {
            let norm = normalize_rel_path(&f.rel_path);
            if Language::from_path(&norm) != Some(Language::Java) {
                continue;
            }
            let dir = parent_dir(&norm).to_string();
            package_dirs.insert(dir.clone());
            if cfg.source_roots.is_empty() {
                if let Some(inferred) = infer_java_source_root(&dir, &f.content) {
                    roots.insert(inferred);
                }
            }
        }

        if cfg.source_roots.is_empty() {
            for fallback in ["src/main/java", "src/test/java", "src", ""] {
                roots.insert(fallback.to_string());
            }
        } else {
            for r in &cfg.source_roots {
                roots.insert(normalize_rel_path(r));
            }
        }

        let mut source_roots: Vec<String> = roots.into_iter().collect();
        source_roots.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Self {
            source_roots,
            package_dirs,
        }
    }

    fn ordered_roots<'a>(&'a self, from_file: &str) -> Vec<&'a str> {
        let norm = normalize_rel_path(from_file);
        let mut preferred = Vec::new();
        let mut rest = Vec::new();
        for root in &self.source_roots {
            let matches_from = root.is_empty() || norm.starts_with(&format!("{root}/"));
            if matches_from {
                preferred.push(root.as_str());
            } else {
                rest.push(root.as_str());
            }
        }
        preferred.extend(rest);
        preferred
    }

    pub fn probe_class(
        &self,
        from_file: &str,
        fqn: &str,
        scanned: &HashSet<String>,
    ) -> Option<String> {
        let segs: Vec<&str> = fqn.split('.').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return None;
        }
        let roots = self.ordered_roots(from_file);
        for len in (1..=segs.len()).rev() {
            let rel_java = format!("{}.java", segs[..len].join("/"));
            for root in &roots {
                let cand = if root.is_empty() {
                    rel_java.clone()
                } else {
                    format!("{root}/{rel_java}")
                };
                if scanned.contains(&cand) {
                    return Some(cand);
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

fn infer_java_source_root(dir: &str, content: &str) -> Option<String> {
    let pkg = scan_package_name(content)?;
    let pkg_path = pkg.replace('.', "/");
    if dir == pkg_path {
        return Some(String::new());
    }
    let suffix = format!("/{pkg_path}");
    dir.strip_suffix(&suffix).map(ToString::to_string)
}

fn scan_package_name(content: &str) -> Option<String> {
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
                    .split(';')
                    .next()
                    .unwrap_or("")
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

pub struct JavaAdapter;

impl LanguageAdapter for JavaAdapter {
    fn tree_sitter_language(&self, lang: Language) -> tree_sitter::Language {
        crate::lang::tree_sitter_language(lang)
    }

    fn parse_file(
        &self,
        file: &FileSnapshot,
        lang: Language,
        ctx: &ResolverContext,
    ) -> ParsedFile {
        let tree = parse_tree(lang, &file.content);
        let root = tree.root_node();
        let (imports, unresolved_imports) = extract_imports(root, file, ctx);
        let functions = extract_functions(root, &file.content);
        let comments = extract_comments(root, &file.content);
        ParsedFile {
            rel_path: file.rel_path.clone(),
            language: lang,
            tree,
            imports,
            unresolved_imports,
            functions,
            comments,
        }
    }
}

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if matches!(
            node.kind(),
            "method_declaration" | "constructor_declaration" | "compact_constructor_declaration"
        ) && node.child_by_field_name("body").is_some()
        {
            let name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, src).to_string())
                .unwrap_or_else(|| "<anonymous>".to_string());
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            out.push(FunctionMetric {
                name,
                start_line,
                end_line,
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_java_branch),
            });
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    out
}

fn is_java_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "for_statement"
        | "enhanced_for_statement"
        | "while_statement"
        | "do_statement"
        | "catch_clause"
        | "ternary_expression" => true,
        "switch_label" => !node_text(node, src).trim_start().starts_with("default"),
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||"))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn has_main_method(root: Node<'_>, src: &str) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "method_declaration"
            && node
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, src).trim() == "main")
            && find_child_by_kind(node, "modifiers")
                .is_some_and(|m| node_text(m, src).contains("static"))
        {
            return true;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    false
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    ctx: &ResolverContext,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let own_dir = parent_dir(&from).to_string();
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "import_declaration" {
            handle_import_decl(node, src, &from, &own_dir, ctx, &mut edges, &mut unresolved);
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    (edges, unresolved)
}

#[allow(clippy::too_many_arguments)]
fn handle_import_decl(
    node: Node<'_>,
    src: &str,
    from: &str,
    own_dir: &str,
    ctx: &ResolverContext,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    let Some(name_node) = find_child_by_kind(node, "scoped_identifier")
        .or_else(|| find_child_by_kind(node, "identifier"))
    else {
        return;
    };
    let name: String = node_text(name_node, src)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if name.is_empty() {
        return;
    }
    let line = node.start_position().row + 1;
    let is_static = has_direct_token(node, "static");
    let is_wildcard = find_child_by_kind(node, "asterisk").is_some();

    if is_wildcard {
        let raw_spec = format!("{name}.*");
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: raw_spec.clone(),
            reason: "java wildcard import".to_string(),
        });
        let internal = if is_static {
            ctx.java
                .probe_class(from, &name, &ctx.scanned_files)
                .filter(|p| p != from)
                .map(ImportTarget::InternalFile)
        } else {
            ctx.java
                .probe_package_dir(from, &name)
                .filter(|dir| dir != own_dir)
                .map(ImportTarget::InternalPackage)
        };
        if let Some(target) = internal {
            edges.push(make_java_edge(from, target, raw_spec, line, Vec::new()));
        }
        return;
    }

    if is_static {
        let Some((owner, member)) = name.rsplit_once('.') else {
            return;
        };
        let symbols = vec![member.to_string()];
        let target = match ctx.java.probe_class(from, owner, &ctx.scanned_files) {
            Some(found) if found == from => return,
            Some(found) => ImportTarget::InternalFile(found),
            None => ImportTarget::External(owner.to_string()),
        };
        edges.push(make_java_edge(from, target, name, line, symbols));
        return;
    }

    let symbols = name
        .rsplit('.')
        .next()
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let target = match ctx.java.probe_class(from, &name, &ctx.scanned_files) {
        Some(found) if found == from => return,
        Some(found) => ImportTarget::InternalFile(found),
        None => ImportTarget::External(name.clone()),
    };
    edges.push(make_java_edge(from, target, name, line, symbols));
}

fn make_java_edge(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::fs::scan_repo;
    use crate::lang::parse_all;

    #[test]
    fn java_resolves_static_inner_class_and_explicit_source_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("custom/com/acme/util")).unwrap();
        std::fs::create_dir_all(root.join("custom/com/acme/app")).unwrap();
        std::fs::write(
            root.join("custom/com/acme/util/MathUtil.java"),
            "package com.acme.util;\npublic class MathUtil { public static class Pair {} public static int add(int a, int b) { return a + b; } }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("custom/com/acme/app/Main.java"),
            concat!(
                "package com.acme.app;\n",
                "import static com.acme.util.MathUtil.add;\n",
                "import com.acme.util.MathUtil.Pair;\n",
                "import static com.acme.util.MathUtil.*;\n",
                "public class Main { public static void main(String[] args) { add(1, 2); } }\n",
            ),
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let mut cfg = LanguagesConfig::default();
        cfg.java.source_roots = vec!["custom".to_string()];
        let ctx = ResolverContext::build(root, &files, &cfg).unwrap();
        let parsed = parse_all(&files, &ctx);
        let main = parsed.iter().find(|p| p.rel_path.ends_with("Main.java")).unwrap();

        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("custom/com/acme/util/MathUtil.java".into())
                && e.symbols.contains(&"add".to_string())
        }));
        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("custom/com/acme/util/MathUtil.java".into())
                && e.symbols.contains(&"Pair".to_string())
        }));
        assert_eq!(main.unresolved_imports.len(), 1);
    }
}
