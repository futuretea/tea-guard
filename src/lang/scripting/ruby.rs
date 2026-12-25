use crate::config::SourceRootsLangConfig;
use crate::lang::syntax::{
    count_cyclomatic, extract_comments, find_child_by_kind, join_rel_path, node_text, parent_dir,
    parse_tree, ParsedFile,
};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct RubyResolverConfig {
    source_roots: Vec<String>,
}

impl RubyResolverConfig {
    pub fn load(cfg: &SourceRootsLangConfig) -> Self {
        let mut roots = Vec::new();
        if cfg.source_roots.is_empty() {
            for r in ["", "lib", "app", "app/models", "app/services", "app/controllers", "src"] {
                roots.push(r.to_string());
            }
        } else {
            for r in &cfg.source_roots {
                let norm = normalize_rel_path(r);
                if !roots.contains(&norm) {
                    roots.push(norm);
                }
            }
        }
        Self {
            source_roots: roots,
        }
    }

    fn probe_require(&self, raw: &str, scanned: &HashSet<String>) -> Option<String> {
        let rel = normalize_rel_path(raw);
        if rel.is_empty() {
            return None;
        }
        self.source_roots.iter().find_map(|root| {
            let base = if root.is_empty() { rel.clone() } else { format!("{root}/{rel}") };
            probe_rb_file(&base, scanned)
        })
    }
}

fn probe_rb_file(base: &str, scanned: &HashSet<String>) -> Option<String> {
    if scanned.contains(base) {
        return Some(base.to_string());
    }
    let with_rb = format!("{base}.rb");
    scanned.contains(&with_rb).then_some(with_rb)
}

pub(crate) fn parse_file(
    file: &FileSnapshot,
    lang: Language,
    ruby: &RubyResolverConfig,
    scanned: &HashSet<String>,
) -> ParsedFile {
    let tree = parse_tree(lang, &file.content);
    let root = tree.root_node();
    let (imports, unresolved_imports) = extract_imports(root, file, ruby, scanned);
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

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let name = match node.kind() {
            "method" => Some(
                node.child_by_field_name("name")
                    .map(|n| node_text(n, src).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "<anonymous>".to_string()),
            ),
            "singleton_method" => {
                let m = node
                    .child_by_field_name("name")
                    .map(|n| node_text(n, src).trim())
                    .unwrap_or("<anonymous>");
                let obj = node
                    .child_by_field_name("object")
                    .map(|o| node_text(o, src).trim())
                    .filter(|s| !s.is_empty());
                Some(match obj {
                    Some(o) => format!("{o}.{m}"),
                    None => m.to_string(),
                })
            }
            _ => None,
        };
        if let Some(name) = name {
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            out.push(FunctionMetric {
                name,
                start_line,
                end_line,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_ruby_branch),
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

fn is_ruby_branch(node: Node<'_>, src: &str) -> bool {
    if !node.is_named() {
        return false;
    }
    match node.kind() {
        "if"
        | "if_modifier"
        | "unless"
        | "unless_modifier"
        | "elsif"
        | "for"
        | "while"
        | "while_modifier"
        | "until"
        | "until_modifier"
        | "when"
        | "in_clause"
        | "rescue"
        | "rescue_modifier"
        | "conditional" => true,
        "binary" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src).trim(), "&&" | "||" | "and" | "or"))
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    ruby: &RubyResolverConfig,
    scanned: &HashSet<String>,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "call" {
            handle_ruby_call(node, src, &from, ruby, scanned, &mut edges, &mut unresolved);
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
fn handle_ruby_call(
    node: Node<'_>,
    src: &str,
    from: &str,
    ruby: &RubyResolverConfig,
    scanned: &HashSet<String>,
    edges: &mut Vec<ImportEdge>,
    unresolved: &mut Vec<UnresolvedImport>,
) {
    if let Some(recv) = node.child_by_field_name("receiver") {
        if node_text(recv, src).trim() != "Kernel" {
            return;
        }
    }
    let Some(method_node) = node.child_by_field_name("method") else {
        return;
    };
    let method_name = node_text(method_node, src).trim();
    if !matches!(method_name, "require" | "require_relative" | "load") {
        return;
    }
    let first_arg = node.child_by_field_name("arguments").and_then(|args| {
        (0..args.named_child_count())
            .filter_map(|i| args.named_child(i))
            .find(|c| c.kind() != "comment")
    });
    let line = node.start_position().row + 1;
    let Some(spec) = first_arg.and_then(|a| extract_ruby_string(a, src)) else {
        unresolved.push(UnresolvedImport {
            file: from.to_string(),
            line,
            specifier: node_text(first_arg.unwrap_or(node), src).trim().to_string(),
            reason: "ruby dynamic require".to_string(),
        });
        return;
    };
    if spec.is_empty() {
        return;
    }

    let is_parent = spec.starts_with("../") || spec == "..";
    if method_name == "require_relative" {
        let resolved = join_rel_path(parent_dir(from), &spec)
            .and_then(|base| probe_rb_file(&base, scanned));
        match resolved {
            Some(found) if found == from => {}
            Some(found) => {
                edges.push(make_ruby_edge(from, ImportTarget::InternalFile(found), spec, line, is_parent));
            }
            None => unresolved.push(UnresolvedImport {
                file: from.to_string(),
                line,
                specifier: spec,
                reason: "unresolved ruby require_relative".to_string(),
            }),
        }
        return;
    }

    let target = match ruby.probe_require(&spec, scanned) {
        Some(found) if found == from => return,
        Some(found) => ImportTarget::InternalFile(found),
        None => ImportTarget::External(spec.clone()),
    };
    edges.push(make_ruby_edge(from, target, spec, line, is_parent));
}

fn extract_ruby_string(node: Node<'_>, src: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let has_interp = (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .any(|c| c.kind() == "interpolation");
    if has_interp {
        return None;
    }
    if let Some(content) = find_child_by_kind(node, "string_content") {
        return Some(node_text(content, src).to_string());
    }
    Some(String::new())
}

fn make_ruby_edge(
    from: &str,
    target: ImportTarget,
    raw_specifier: String,
    line: usize,
    is_relative_parent: bool,
) -> ImportEdge {
    ImportEdge {
        from_file: from.to_string(),
        from_pkg: None,
        is_external_test_pkg: false,
        target,
        raw_specifier,
        line,
        symbols: Vec::new(),
        is_type_only: false,
        is_relative_parent,
    }
}
