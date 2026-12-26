use crate::lang::metrics::{
    count_cyclomatic, extract_comments, node_text, parent_dir, parse_tree,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

pub struct RustAdapter;

#[derive(Debug, Default, Clone)]
pub(crate) struct RustResolverConfig {
    /// Crate `src` directories (e.g. "src", "crates/foo/src"), sorted longest first.
    crate_src_dirs: Vec<String>,
}

impl RustResolverConfig {
    pub fn build(scanned_files: &HashSet<String>) -> Self {
        let mut dirs: HashSet<String> = HashSet::new();
        for rel in scanned_files {
            if rel.ends_with("/lib.rs")
                || rel.ends_with("/main.rs")
                || rel == "lib.rs"
                || rel == "main.rs"
            {
                dirs.insert(parent_dir(rel).to_string());
            }
        }
        let mut crate_src_dirs: Vec<String> = dirs.into_iter().collect();
        crate_src_dirs.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Self { crate_src_dirs }
    }

    pub fn crate_src_for(&self, rel_path: &str) -> &str {
        for dir in &self.crate_src_dirs {
            if dir.is_empty()
                || rel_path == dir
                || rel_path.starts_with(&format!("{dir}/"))
            {
                return dir.as_str();
            }
        }
        if rel_path.starts_with("src/") {
            "src"
        } else {
            ""
        }
    }
}

impl LanguageAdapter for RustAdapter {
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
        let imports = extract_imports(root, file, ctx);
        let functions = extract_functions(root, &file.content);
        let comments = extract_comments(root, &file.content);
        ParsedFile {
            rel_path: file.rel_path.clone(),
            language: lang,
            tree,
            imports,
            unresolved_imports: Vec::new(),
            functions,
            comments,
        }
    }
}

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut funcs = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_item" {
            let name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, src).to_string())
                .unwrap_or_else(|| "<anonymous>".to_string());
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            let cyclomatic = count_cyclomatic(node, src, is_rust_branch);
            funcs.push(FunctionMetric {
                name,
                start_line,
                end_line,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic,
            });
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    funcs.sort_by_key(|f| (f.start_line, f.end_line));
    funcs
}

fn is_rust_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_expression" | "match_arm" | "for_expression" | "while_expression"
        | "loop_expression" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "&&" | "||"))
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_imports(root: Node<'_>, file: &FileSnapshot, ctx: &ResolverContext) -> Vec<ImportEdge> {
    let mut edges = Vec::new();
    let mut seen: HashMap<(usize, String), usize> = HashMap::new();
    let src = file.content.as_str();
    let from = normalize_rel_path(&file.rel_path);
    walk_imports(root, src, &from, 0, ctx, &mut seen, &mut edges);
    edges
}

fn walk_imports(
    node: Node<'_>,
    src: &str,
    from: &str,
    mod_depth: usize,
    ctx: &ResolverContext,
    seen: &mut HashMap<(usize, String), usize>,
    edges: &mut Vec<ImportEdge>,
) {
    match node.kind() {
        "use_declaration" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                let mut paths = Vec::new();
                collect_use_paths(arg, src, &[], &mut paths);
                for (segs, sym, line) in paths {
                    push_resolved(from, mod_depth, &segs, sym, line, ctx, seen, edges);
                }
            }
            return;
        }
        "mod_item" => {
            if has_cfg_test_attr(node, src) {
                return;
            }
            for idx in 0..node.child_count() {
                if let Some(child) = node.child(idx) {
                    walk_imports(child, src, from, mod_depth + 1, ctx, seen, edges);
                }
            }
            return;
        }
        "scoped_identifier" => {
            let text = node_text(node, src);
            if text.trim_start().starts_with("crate::") {
                let segs: Vec<String> = text
                    .split("::")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let sym = segs.last().cloned().filter(|s| s != "self");
                let line = node.start_position().row + 1;
                push_resolved(from, mod_depth, &segs, sym, line, ctx, seen, edges);
                return;
            }
        }
        _ => {}
    }
    for idx in 0..node.child_count() {
        if let Some(child) = node.child(idx) {
            walk_imports(child, src, from, mod_depth, ctx, seen, edges);
        }
    }
}

fn collect_use_paths(
    node: Node<'_>,
    src: &str,
    prefix: &[String],
    out: &mut Vec<(Vec<String>, Option<String>, usize)>,
) {
    let line = node.start_position().row + 1;
    match node.kind() {
        "scoped_use_list" => {
            let mut next = prefix.to_vec();
            if let Some(path_node) = node.child_by_field_name("path") {
                extend_path_segments(path_node, src, &mut next);
            }
            if let Some(list) = node.child_by_field_name("list") {
                collect_use_list(list, src, &next, out);
            }
        }
        "use_list" => collect_use_list(node, src, prefix, out),
        "use_as_clause" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                collect_use_paths(path_node, src, prefix, out);
            }
        }
        "use_wildcard" => {
            let mut next = prefix.to_vec();
            if let Some(child) = node.named_child(0) {
                extend_path_segments(child, src, &mut next);
            }
            if !next.is_empty() {
                out.push((next, None, line));
            }
        }
        _ => {
            let mut next = prefix.to_vec();
            extend_path_segments(node, src, &mut next);
            if !next.is_empty() {
                let sym = next.last().cloned().filter(|s| s != "self");
                out.push((next, sym, line));
            }
        }
    }
}

fn collect_use_list(
    list: Node<'_>,
    src: &str,
    prefix: &[String],
    out: &mut Vec<(Vec<String>, Option<String>, usize)>,
) {
    for idx in 0..list.named_child_count() {
        if let Some(child) = list.named_child(idx) {
            collect_use_paths(child, src, prefix, out);
        }
    }
}

fn extend_path_segments(node: Node<'_>, src: &str, out: &mut Vec<String>) {
    let raw = node_text(node, src).trim();
    for seg in raw.split("::") {
        let trimmed = seg.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_resolved(
    from: &str,
    mod_depth: usize,
    segs: &[String],
    sym: Option<String>,
    line: usize,
    ctx: &ResolverContext,
    seen: &mut HashMap<(usize, String), usize>,
    edges: &mut Vec<ImportEdge>,
) {
    if segs.is_empty() {
        return;
    }
    let raw = segs.join("::");
    let symbols = sym.into_iter().collect();
    if let Some(target) = resolve_rust_path(from, mod_depth, segs, ctx) {
        if matches!(&target, ImportTarget::InternalFile(p) if p == from) {
            return;
        }
        record_edge(from, target, raw, symbols, line, seen, edges);
    }
}

fn record_edge(
    from: &str,
    target: ImportTarget,
    raw_specifier: String,
    symbols: Vec<String>,
    line: usize,
    seen: &mut HashMap<(usize, String), usize>,
    edges: &mut Vec<ImportEdge>,
) {
    let key_target = match &target {
        ImportTarget::InternalFile(p)
        | ImportTarget::InternalPackage(p)
        | ImportTarget::External(p) => p.clone(),
    };
    if let Some(&idx) = seen.get(&(line, key_target.clone())) {
        for sym in symbols {
            if !edges[idx].symbols.contains(&sym) {
                edges[idx].symbols.push(sym);
            }
        }
        return;
    }
    seen.insert((line, key_target), edges.len());
    edges.push(ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target,
        raw_specifier,
        line,
        symbols,
        is_type_only: false,
        is_relative_parent: false,
    });
}

fn resolve_rust_path(
    from: &str,
    mod_depth: usize,
    segs: &[String],
    ctx: &ResolverContext,
) -> Option<ImportTarget> {
    let first = segs.first()?.as_str();
    match first {
        "crate" => {
            let base = ctx.rust.crate_src_for(from);
            probe_rust_module(base, &segs[1..], &ctx.scanned_files)
                .map(ImportTarget::InternalFile)
        }
        "self" => {
            let base = module_dir_for_file(from);
            probe_rust_module(&base, &segs[1..], &ctx.scanned_files)
                .map(ImportTarget::InternalFile)
        }
        "super" => {
            let mut idx = 0;
            while segs.get(idx).map(String::as_str) == Some("super") {
                idx += 1;
            }
            let climb = idx.saturating_sub(mod_depth);
            let mut cur = module_dir_for_file(from);
            for _ in 0..climb {
                cur = parent_dir(&cur).to_string();
            }
            if climb == 0 && segs[idx..].is_empty() {
                return None;
            }
            probe_rust_module(&cur, &segs[idx..], &ctx.scanned_files)
                .map(ImportTarget::InternalFile)
        }
        _ => Some(ImportTarget::External(segs.join("::"))),
    }
}

fn module_dir_for_file(rel: &str) -> String {
    let dir = parent_dir(rel);
    let fname = rel.rsplit('/').next().unwrap_or(rel);
    if matches!(fname, "mod.rs" | "lib.rs" | "main.rs") {
        dir.to_string()
    } else {
        let stem = fname.strip_suffix(".rs").unwrap_or(fname);
        if dir.is_empty() {
            stem.to_string()
        } else {
            format!("{dir}/{stem}")
        }
    }
}

fn has_cfg_test_attr(node: Node<'_>, src: &str) -> bool {
    let mut prev = node.prev_named_sibling();
    while let Some(sib) = prev {
        match sib.kind() {
            "line_comment" | "block_comment" => {
                prev = sib.prev_named_sibling();
                continue;
            }
            "attribute_item" => {
                let compact: String = node_text(sib, src)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if compact.contains("cfg(test)") {
                    return true;
                }
                prev = sib.prev_named_sibling();
            }
            _ => break,
        }
    }
    false
}

fn probe_rust_module(base: &str, segs: &[String], scanned: &HashSet<String>) -> Option<String> {
    let filtered: Vec<&str> = segs
        .iter()
        .map(String::as_str)
        .filter(|s| *s != "self")
        .collect();
    for len in (1..=filtered.len()).rev() {
        let joined = filtered[..len].join("/");
        let prefix = if base.is_empty() {
            joined
        } else {
            format!("{base}/{joined}")
        };
        for cand in [format!("{prefix}.rs"), format!("{prefix}/mod.rs")] {
            if scanned.contains(&cand) {
                return Some(cand);
            }
        }
    }
    let fallbacks = if base.is_empty() {
        vec!["lib.rs".to_string(), "main.rs".to_string()]
    } else {
        vec![
            format!("{base}.rs"),
            format!("{base}/mod.rs"),
            format!("{base}/lib.rs"),
            format!("{base}/main.rs"),
        ]
    };
    fallbacks.into_iter().find(|cand| scanned.contains(cand))
}

/// Collect directed `(declarer_file, target_file)` edges from external `mod <ident>;` items
/// (non-`#[cfg(test)]`). Used by reachability gates (`graph.no_unreachable`) and read-only orphan
/// radar without emitting `ImportEdge`s (which would create false cycles with `super::`).
pub fn collect_declared_mod_edges(
    files: &[FileSnapshot],
    parsed_files: &[ParsedFile],
) -> Vec<(String, String)> {
    let scanned: HashSet<String> = files
        .iter()
        .map(|f| normalize_rel_path(&f.rel_path))
        .collect();
    let content_map: HashMap<&str, &str> = files
        .iter()
        .map(|f| (f.rel_path.as_str(), f.content.as_str()))
        .collect();
    let mut edges = Vec::new();
    for pf in parsed_files {
        if pf.language != Language::Rust {
            continue;
        }
        let Some(&src) = content_map.get(pf.rel_path.as_str()) else {
            continue;
        };
        edges.extend(declared_mod_edges(pf, src, &scanned));
    }
    edges
}

pub(crate) fn declared_mod_edges(
    pf: &ParsedFile,
    src: &str,
    scanned: &HashSet<String>,
) -> Vec<(String, String)> {
    let norm = normalize_rel_path(&pf.rel_path);
    let base_dir = rust_mod_base_dir(&norm);
    let mut targets = BTreeSet::new();
    collect_mod_items(pf.tree.root_node(), src, &base_dir, scanned, &mut targets);
    targets.remove(&norm);
    targets.into_iter().map(|target| (norm.clone(), target)).collect()
}

/// Collect Rust source files declared via external `mod <ident>;` items (non-`#[cfg(test)]`).
pub fn collect_declared_mod_files(
    files: &[FileSnapshot],
    parsed_files: &[ParsedFile],
) -> BTreeSet<String> {
    collect_declared_mod_edges(files, parsed_files)
        .into_iter()
        .map(|(_, target)| target)
        .collect()
}

fn rust_mod_base_dir(norm_rel: &str) -> String {
    let fname = norm_rel.rsplit('/').next().unwrap_or(norm_rel);
    if matches!(fname, "lib.rs" | "main.rs" | "mod.rs") {
        return parent_dir(norm_rel).to_string();
    }
    norm_rel
        .strip_suffix(".rs")
        .unwrap_or(norm_rel)
        .to_string()
}

fn collect_mod_items(
    node: Node<'_>,
    src: &str,
    base_dir: &str,
    scanned: &HashSet<String>,
    out: &mut BTreeSet<String>,
) {
    if node.kind() == "mod_item" {
        if has_cfg_test_attr(node, src) {
            return;
        }
        let has_body = (0..node.child_count())
            .filter_map(|i| node.child(i))
            .any(|c| c.kind() == "declaration_list");
        let name = node
            .child_by_field_name("name")
            .map(|n| node_text(n, src).trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(mod_name) = name {
            if !has_body {
                let prefix = if base_dir.is_empty() {
                    mod_name
                } else {
                    format!("{base_dir}/{mod_name}")
                };
                for cand in [format!("{prefix}.rs"), format!("{prefix}/mod.rs")] {
                    if scanned.contains(&cand) {
                        out.insert(cand);
                        break;
                    }
                }
                return;
            }
            let next_base = if base_dir.is_empty() {
                mod_name
            } else {
                format!("{base_dir}/{mod_name}")
            };
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    collect_mod_items(child, src, &next_base, scanned, out);
                }
            }
            return;
        }
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_mod_items(child, src, base_dir, scanned, out);
        }
    }
}
