use crate::config::PythonLangConfig;
use crate::lang::metrics::{
    count_cyclomatic, extract_comments, find_child_by_kind, join_rel_path, node_text, parent_dir,
    parse_tree,
};
use crate::lang::{LanguageAdapter, ParsedFile, ResolverContext};
use crate::model::{
    normalize_rel_path, FileSnapshot, FunctionMetric, ImportEdge, ImportTarget, Language,
    UnresolvedImport,
};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Debug, Default, Clone)]
pub(crate) struct PyResolverConfig {
    source_roots: Vec<String>,
}

impl PyResolverConfig {
    pub fn load(cfg: &PythonLangConfig) -> Self {
        let mut roots = Vec::new();
        if cfg.source_roots.is_empty() {
            roots.extend([String::new(), "src".to_string()]);
        } else {
            for r in &cfg.source_roots {
                let norm = normalize_rel_path(r);
                if !roots.contains(&norm) {
                    roots.push(norm);
                }
            }
        }
        Self { source_roots: roots }
    }

    pub fn probe_absolute(&self, mod_name: &str, scanned: &HashSet<String>) -> Option<String> {
        let rel = mod_name.replace('.', "/");
        self.source_roots.iter().find_map(|root| {
            let base = if root.is_empty() { rel.clone() } else { format!("{root}/{rel}") };
            probe_py_file(&base, scanned)
        })
    }
}

fn probe_py_file(base: &str, scanned: &HashSet<String>) -> Option<String> {
    if base.is_empty() {
        return scanned.contains("__init__.py").then(|| "__init__.py".to_string());
    }
    [format!("{base}.py"), format!("{base}/__init__.py"), format!("{base}.pyi")]
        .into_iter()
        .find(|c| scanned.contains(c))
}

pub struct PythonAdapter;

impl LanguageAdapter for PythonAdapter {
    fn tree_sitter_language(&self, lang: Language) -> tree_sitter::Language {
        crate::lang::tree_sitter_language(lang)
    }

    fn parse_file(&self, file: &FileSnapshot, lang: Language, ctx: &ResolverContext) -> ParsedFile {
        let tree = parse_tree(lang, &file.content);
        let root = tree.root_node();
        let (imports, unresolved_imports) = extract_imports(root, file, ctx);
        ParsedFile {
            rel_path: file.rel_path.clone(),
            language: lang,
            functions: extract_functions(root, &file.content),
            comments: extract_comments(root, &file.content),
            tree,
            imports,
            unresolved_imports,
        }
    }
}

pub(crate) fn extract_functions(root: Node<'_>, src: &str) -> Vec<FunctionMetric> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_definition" {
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
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                line_count: end_line.saturating_sub(start_line) + 1,
                cyclomatic: count_cyclomatic(node, src, is_py_branch),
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

fn is_py_branch(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "if_statement" | "elif_clause" | "for_statement" | "while_statement" | "except_clause"
        | "conditional_expression" => true,
        "boolean_operator" => node
            .child_by_field_name("operator")
            .map(|op| matches!(node_text(op, src), "and" | "or"))
            .unwrap_or(true),
        _ => false,
    }
}

struct PyImportSink<'a> {
    file: &'a FileSnapshot,
    ctx: &'a ResolverContext,
    edges: Vec<ImportEdge>,
    unresolved: Vec<UnresolvedImport>,
}

impl<'a> PyImportSink<'a> {
    fn push_edge(
        &mut self,
        target: ImportTarget,
        raw_specifier: String,
        line: usize,
        symbols: Vec<String>,
        is_relative_parent: bool,
    ) {
        self.edges.push(ImportEdge {
            from_file: self.file.rel_path.clone(),
            from_pkg: None,
            is_external_test_pkg: false,
            target,
            raw_specifier,
            line,
            symbols,
            is_type_only: false,
            is_relative_parent,
        });
    }

    fn push_unresolved(&mut self, line: usize, specifier: String, reason: &str) {
        self.unresolved.push(UnresolvedImport {
            file: self.file.rel_path.clone(),
            line,
            specifier,
            reason: reason.to_string(),
        });
    }

    fn emit_submodules(&mut self, base: &str, raw: &str, line: usize, syms: &[String], parent: bool) -> bool {
        let mut matched = false;
        for sym in syms {
            if let Some(found) =
                join_rel_path(base, sym).and_then(|c| probe_py_file(&c, &self.ctx.scanned_files))
            {
                self.push_edge(ImportTarget::InternalFile(found), raw.into(), line, vec![sym.clone()], parent);
                matched = true;
            }
        }
        matched
    }
}

fn extract_imports(
    root: Node<'_>,
    file: &FileSnapshot,
    ctx: &ResolverContext,
) -> (Vec<ImportEdge>, Vec<UnresolvedImport>) {
    let mut sink = PyImportSink { file, ctx, edges: Vec::new(), unresolved: Vec::new() };
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_statement" => handle_import_stmt(node, &mut sink),
            "import_from_statement" => handle_import_from(node, &mut sink),
            "call" => handle_dynamic_call(node, &mut sink),
            _ => {}
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    (sink.edges, sink.unresolved)
}

fn handle_import_stmt(node: Node<'_>, sink: &mut PyImportSink<'_>) {
    let src = &sink.file.content;
    let line = node.start_position().row + 1;
    for i in 0..node.named_child_count() {
        let Some(child) = node.named_child(i) else { continue };
        let mod_name = match child.kind() {
            "dotted_name" => node_text(child, src).to_string(),
            "aliased_import" => match child.child_by_field_name("name") {
                Some(n) => node_text(n, src).to_string(),
                None => continue,
            },
            _ => continue,
        };
        let target = sink
            .ctx
            .py
            .probe_absolute(&mod_name, &sink.ctx.scanned_files)
            .map(ImportTarget::InternalFile)
            .unwrap_or_else(|| ImportTarget::External(mod_name.clone()));
        sink.push_edge(target, mod_name, line, Vec::new(), false);
    }
}

fn handle_import_from(node: Node<'_>, sink: &mut PyImportSink<'_>) {
    let src = &sink.file.content;
    let line = node.start_position().row + 1;
    let Some(mod_node) = node.child_by_field_name("module_name") else { return };
    let (dots, sub_mod) = parse_from_module(mod_node, src);
    let raw_spec = format!("{}{}", ".".repeat(dots), sub_mod);

    if find_child_by_kind(node, "wildcard_import").is_some() {
        sink.push_unresolved(line, format!("{raw_spec}.*"), "python wildcard import");
        return;
    }

    let symbols = extract_from_symbols(node, src);
    if dots > 0 {
        resolve_relative_from(sink, dots, &sub_mod, &raw_spec, line, symbols);
    } else {
        resolve_absolute_from(sink, &sub_mod, line, symbols);
    }
}

fn resolve_relative_from(
    sink: &mut PyImportSink<'_>,
    dots: usize,
    sub_mod: &str,
    raw_spec: &str,
    line: usize,
    symbols: Vec<String>,
) {
    let is_parent = dots >= 2;
    let Some(base_dir) = pop_parent_dirs(parent_dir(&sink.file.rel_path), dots - 1) else {
        sink.push_unresolved(line, raw_spec.into(), "python relative import escapes root");
        return;
    };
    let target_dir = if sub_mod.is_empty() {
        Some(base_dir)
    } else {
        join_rel_path(&base_dir, &sub_mod.replace('.', "/"))
    };
    if let Some(cand) = target_dir {
        if !sub_mod.is_empty() {
            if let Some(found) = probe_py_file(&cand, &sink.ctx.scanned_files) {
                sink.push_edge(ImportTarget::InternalFile(found), raw_spec.into(), line, symbols, is_parent);
                return;
            }
        }
        if sink.emit_submodules(&cand, raw_spec, line, &symbols, is_parent) {
            return;
        }
        if sub_mod.is_empty() {
            if let Some(found) = probe_py_file(&cand, &sink.ctx.scanned_files) {
                sink.push_edge(ImportTarget::InternalFile(found), raw_spec.into(), line, symbols, is_parent);
                return;
            }
        }
    }
    sink.push_unresolved(line, raw_spec.into(), "unresolved python relative import");
}

fn resolve_absolute_from(
    sink: &mut PyImportSink<'_>,
    sub_mod: &str,
    line: usize,
    symbols: Vec<String>,
) {
    if let Some(found) = sink.ctx.py.probe_absolute(sub_mod, &sink.ctx.scanned_files) {
        sink.push_edge(ImportTarget::InternalFile(found), sub_mod.into(), line, symbols, false);
        return;
    }
    let mut resolved_sub = false;
    for sym in &symbols {
        let combined = format!("{sub_mod}.{sym}");
        if let Some(found) = sink.ctx.py.probe_absolute(&combined, &sink.ctx.scanned_files) {
            sink.push_edge(ImportTarget::InternalFile(found), combined, line, vec![sym.clone()], false);
            resolved_sub = true;
        }
    }
    if !resolved_sub {
        sink.push_edge(ImportTarget::External(sub_mod.into()), sub_mod.into(), line, symbols, false);
    }
}

fn handle_dynamic_call(node: Node<'_>, sink: &mut PyImportSink<'_>) {
    let src = &sink.file.content;
    let Some(func) = node.child_by_field_name("function") else { return };
    let is_dunder = func.kind() == "identifier" && node_text(func, src) == "__import__";
    let is_importlib = func.kind() == "attribute"
        && func.child_by_field_name("attribute").map(|a| node_text(a, src) == "import_module").unwrap_or(false)
        && func.child_by_field_name("object").map(|o| node_text(o, src).ends_with("importlib")).unwrap_or(false);
    if !is_dunder && !is_importlib {
        return;
    }
    let line = node.start_position().row + 1;
    let first_arg = node.child_by_field_name("arguments").and_then(|args| {
        (0..args.named_child_count())
            .filter_map(|i| args.named_child(i))
            .find(|n| n.kind() != "comment")
    });
    match first_arg.and_then(|a| static_py_string(a, src)) {
        Some(mod_name) => {
            let target = sink
                .ctx
                .py
                .probe_absolute(&mod_name, &sink.ctx.scanned_files)
                .map(ImportTarget::InternalFile)
                .unwrap_or_else(|| ImportTarget::External(mod_name.clone()));
            sink.push_edge(target, mod_name, line, Vec::new(), false);
        }
        None => sink.push_unresolved(
            line,
            node_text(first_arg.unwrap_or(node), src).to_string(),
            "python dynamic import",
        ),
    }
}

fn static_py_string(node: Node<'_>, src: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let has_interp = (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .any(|c| c.kind() == "interpolation");
    if has_interp {
        return None;
    }
    let stripped = node_text(node, src)
        .trim()
        .trim_start_matches(['r', 'R', 'u', 'U', 'b', 'B', 'f', 'F']);
    ["\"\"\"", "'''", "\"", "'"].into_iter().find_map(|d| {
        (stripped.len() >= d.len() * 2 && stripped.starts_with(d) && stripped.ends_with(d))
            .then(|| stripped[d.len()..stripped.len() - d.len()].to_string())
    })
}

fn parse_from_module(mod_node: Node<'_>, src: &str) -> (usize, String) {
    if mod_node.kind() == "relative_import" {
        let dots = find_child_by_kind(mod_node, "import_prefix")
            .map(|p| node_text(p, src).chars().filter(|&c| c == '.').count())
            .unwrap_or(1);
        let sub = find_child_by_kind(mod_node, "dotted_name")
            .map(|d| node_text(d, src).to_string())
            .unwrap_or_default();
        (dots, sub)
    } else {
        (0, node_text(mod_node, src).to_string())
    }
}

fn extract_from_symbols(node: Node<'_>, src: &str) -> Vec<String> {
    let mut symbols = Vec::new();
    for i in 0..node.child_count() {
        if node.field_name_for_child(i as u32) != Some("name") {
            continue;
        }
        let Some(child) = node.child(i) else { continue };
        match child.kind() {
            "dotted_name" | "identifier" => symbols.push(node_text(child, src).to_string()),
            "aliased_import" => {
                if let Some(n) = child.child_by_field_name("name") {
                    symbols.push(node_text(n, src).to_string());
                }
            }
            _ => {}
        }
    }
    symbols
}

fn pop_parent_dirs(base_dir: &str, levels: usize) -> Option<String> {
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    for _ in 0..levels {
        parts.pop()?;
    }
    Some(parts.join("/"))
}
