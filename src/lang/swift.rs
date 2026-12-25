use crate::config::SwiftLangConfig;
use crate::lang::syntax::{
    count_cyclomatic, extract_comments, find_child_by_kind, node_text, parse_tree, ParsedFile,
};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct SwiftResolverConfig {
    /// Swift module name -> sorted unique repository-relative module root directories.
    module_to_dirs: BTreeMap<String, Vec<String>>,
}

impl SwiftResolverConfig {
    pub fn build(scanned_files: &HashSet<String>, cfg: &SwiftLangConfig) -> Self {
        let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let explicit_roots: Vec<String> = cfg
            .module_roots
            .iter()
            .map(|r| normalize_rel_path(r))
            .collect();

        for rel in scanned_files {
            if Language::from_path(rel) != Some(Language::Swift) {
                continue;
            }
            if !explicit_roots.is_empty() {
                register_explicit_module(rel, &explicit_roots, &mut map);
                continue;
            }
            register_discovered_module(rel, &mut map);
        }

        let module_to_dirs = map
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        Self { module_to_dirs }
    }
}

fn register_explicit_module(
    rel: &str,
    roots: &[String],
    out: &mut BTreeMap<String, BTreeSet<String>>,
) {
    for root in roots {
        let rest = if root.is_empty() {
            Some(rel)
        } else {
            rel.strip_prefix(&format!("{root}/"))
        };
        if let Some(sub) = rest {
            if let Some((module, _)) = sub.split_once('/') {
                let dir = if root.is_empty() {
                    module.to_string()
                } else {
                    format!("{root}/{module}")
                };
                out.entry(module.to_string()).or_default().insert(dir);
            }
        }
    }
}

fn register_discovered_module(rel: &str, out: &mut BTreeMap<String, BTreeSet<String>>) {
    let segs: Vec<&str> = rel.split('/').collect();
    for (idx, &seg) in segs.iter().enumerate() {
        if matches!(seg, "Sources" | "Modules") && idx + 2 < segs.len() {
            let module = segs[idx + 1];
            let dir = segs[..=idx + 1].join("/");
            out.entry(module.to_string()).or_default().insert(dir);
            return;
        }
    }
    if segs.len() >= 2 && !matches!(segs[0], "Tests" | "tests" | "src") {
        out.entry(segs[0].to_string())
            .or_default()
            .insert(segs[0].to_string());
    }
}

pub(crate) fn parse_file(
    file: &FileSnapshot,
    lang: Language,
    swift: &SwiftResolverConfig,
) -> ParsedFile {
    let tree = parse_tree(lang, &file.content);
    let root = tree.root_node();
    let imports = extract_imports(root, file, swift);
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

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let name = match node.kind() {
            "function_declaration" if node.child_by_field_name("body").is_some() => Some(
                node.child_by_field_name("name")
                    .map(|n| node_text(n, src).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "<anonymous>".to_string()),
            ),
            "init_declaration" if node.child_by_field_name("body").is_some() => {
                Some("init".to_string())
            }
            "deinit_declaration" => Some("deinit".to_string()),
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
                cyclomatic: count_cyclomatic(node, src, is_swift_branch),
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

fn is_swift_branch(node: Node<'_>, _src: &str) -> bool {
    match node.kind() {
        "if_statement"
        | "guard_statement"
        | "for_statement"
        | "while_statement"
        | "repeat_while_statement"
        | "catch_block"
        | "ternary_expression"
        | "nil_coalescing_expression"
        | "conjunction_expression"
        | "disjunction_expression" => true,
        "switch_entry" => find_child_by_kind(node, "default_keyword").is_none(),
        _ => false,
    }
}

pub fn has_main_attribute(src: &str) -> bool {
    src.lines().any(|line| {
        let t = line.trim();
        t == "@main"
            || t.starts_with("@main ")
            || t == "@UIApplicationMain"
            || t == "@NSApplicationMain"
    })
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    swift: &SwiftResolverConfig,
) -> Vec<ImportEdge> {
    let src = &file.content;
    let from = normalize_rel_path(&file.rel_path);
    let mut edges = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.kind() == "import_declaration" {
            handle_swift_import(node, src, &from, swift, &mut edges);
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    edges
}

fn handle_swift_import(
    node: Node<'_>,
    src: &str,
    from: &str,
    swift: &SwiftResolverConfig,
    edges: &mut Vec<ImportEdge>,
) {
    let Some(ident) = find_child_by_kind(node, "identifier") else {
        return;
    };
    let full: String = node_text(ident, src)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if full.is_empty() {
        return;
    }
    let line = node.start_position().row + 1;
    let (module_name, symbols) = match full.split_once('.') {
        Some((m, rest)) => (
            m,
            rest.rsplit('.')
                .next()
                .map(|s| vec![s.to_string()])
                .unwrap_or_default(),
        ),
        None => (full.as_str(), Vec::new()),
    };

    if let Some(dirs) = swift.module_to_dirs.get(module_name) {
        for dir in dirs {
            let in_same_module = from == *dir || from.starts_with(&format!("{dir}/"));
            if !in_same_module {
                edges.push(ImportEdge {
                    from_file: from.to_string(),
                    from_pkg: own_swift_module_dir(from, swift),
                    is_external_test_pkg: false,
                    target: ImportTarget::InternalPackage(dir.clone()),
                    raw_specifier: full.clone(),
                    line,
                    symbols: symbols.clone(),
                    is_type_only: false,
                    is_relative_parent: false,
                });
            }
        }
        return;
    }

    edges.push(ImportEdge {
        from_file: from.to_string(),
        from_pkg: own_swift_module_dir(from, swift),
        is_external_test_pkg: false,
        target: ImportTarget::External(full.clone()),
        raw_specifier: full,
        line,
        symbols,
        is_type_only: false,
        is_relative_parent: false,
    });
}

fn own_swift_module_dir(from: &str, swift: &SwiftResolverConfig) -> Option<String> {
    swift
        .module_to_dirs
        .values()
        .flatten()
        .find(|dir| from == **dir || from.starts_with(&format!("{dir}/")))
        .cloned()
}
