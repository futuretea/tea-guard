mod clones;
mod tsconfig;
mod workspace;

pub use clones::extract_clone_fragments;
pub(crate) use tsconfig::TsResolverConfig;

use crate::model::{CommentLine, FunctionMetric, ImportEdge, Language, UnresolvedImport};
use tree_sitter::{Node, Parser, Tree};

pub struct ParsedFile {
    pub rel_path: String,
    pub language: Language,
    pub tree: tree_sitter::Tree,
    pub imports: Vec<ImportEdge>,
    pub unresolved_imports: Vec<UnresolvedImport>,
    pub functions: Vec<FunctionMetric>,
    pub comments: Vec<CommentLine>,
}

type GrammarLoader = fn() -> tree_sitter::Language;

const GRAMMAR_TABLE: &[(Language, GrammarLoader)] = &[
    (Language::TypeScript, || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
    (Language::Tsx, || tree_sitter_typescript::LANGUAGE_TSX.into()),
    (Language::JavaScript, || tree_sitter_javascript::LANGUAGE.into()),
    (Language::Jsx, || tree_sitter_javascript::LANGUAGE.into()),
    (Language::Go, || tree_sitter_go::LANGUAGE.into()),
    (Language::Python, || tree_sitter_python::LANGUAGE.into()),
    (Language::Rust, || tree_sitter_rust::LANGUAGE.into()),
    (Language::Java, || tree_sitter_java::LANGUAGE.into()),
    (Language::Kotlin, || tree_sitter_kotlin_ng::LANGUAGE.into()),
    (Language::Scala, || tree_sitter_scala::LANGUAGE.into()),
    (Language::Swift, || tree_sitter_swift::LANGUAGE.into()),
    (Language::Php, || tree_sitter_php::LANGUAGE_PHP.into()),
    (Language::Ruby, || tree_sitter_ruby::LANGUAGE.into()),
    (Language::CSharp, || tree_sitter_c_sharp::LANGUAGE.into()),
    (Language::C, || tree_sitter_c::LANGUAGE.into()),
    (Language::Cpp, || tree_sitter_cpp::LANGUAGE.into()),
    (Language::Lua, || tree_sitter_lua::LANGUAGE.into()),
];

pub fn tree_sitter_language(lang: Language) -> tree_sitter::Language {
    GRAMMAR_TABLE
        .iter()
        .find_map(|&(l, loader)| (l == lang).then(loader))
        .expect("all Language variants must have a registered grammar")
}

/// Parse source text once using the bundled Tree-sitter grammar for `lang`.
pub fn parse_tree(lang: Language, content: &str) -> Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_language(lang))
        .expect("bundled tree-sitter grammar should load");
    parser
        .parse(content, None)
        .expect("tree-sitter parse should produce a syntax tree")
}

/// Safely extract UTF-8 slice for a syntax node.
pub fn node_text<'a>(node: Node<'_>, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or("")
}

pub fn has_direct_token(node: Node<'_>, token: &str) -> bool {
    (0..node.child_count())
        .filter_map(|i| node.child(i))
        .any(|c| c.kind() == token)
}

pub fn find_child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    (0..node.child_count())
        .filter_map(|i| node.child(i))
        .find(|c| c.kind() == kind)
}

/// Return repository-relative parent directory (empty string if at repo root).
pub fn parent_dir(rel_path: &str) -> &str {
    match rel_path.rfind('/') {
        Some(idx) => &rel_path[..idx],
        None => "",
    }
}

/// Join a repo-relative directory with a relative path, normalizing `.` and `..`.
/// Returns `None` if `..` escapes above repository root.
pub fn join_rel_path(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base_dir
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let normalized = rel.replace('\\', "/");
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop()?;
        } else {
            parts.push(seg);
        }
    }
    Some(parts.join("/"))
}

/// Strip matching surrounding quotes (`"`, `'`, `` ` ``) from a string literal.
pub fn unquote_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'"' && last == b'"')
            || (first == b'\'' && last == b'\'')
            || (first == b'`' && last == b'`')
        {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    trimmed.to_string()
}

/// Extract all comment lines from a Tree-sitter CST with inline detection.
pub fn extract_comments(root: Node<'_>, src: &str) -> Vec<CommentLine> {
    let mut comments = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if matches!(
            node.kind(),
            "comment" | "line_comment" | "block_comment" | "multiline_comment" | "doc_comment"
        ) {
            let start_row = node.start_position().row;
            let first_inline = has_code_before_on_line(src, node.start_byte());
            for (offset, line_text) in node_text(node, src).lines().enumerate() {
                comments.push(CommentLine {
                    line: start_row + 1 + offset,
                    text: line_text.to_string(),
                    is_inline: offset == 0 && first_inline,
                });
            }
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    comments
}

fn has_code_before_on_line(src: &str, byte_idx: usize) -> bool {
    let prefix = &src[..byte_idx.min(src.len())];
    let line_start = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
    prefix[line_start..].chars().any(|c| !c.is_whitespace())
}

/// Count cyclomatic complexity (`1 + branch_nodes`) inside a function node.
pub fn count_cyclomatic<F>(fn_node: Node<'_>, src: &str, is_branch: F) -> usize
where
    F: Fn(Node<'_>, &str) -> bool,
{
    let mut complexity = 1usize;
    let mut stack = vec![fn_node];
    while let Some(node) = stack.pop() {
        if node.id() != fn_node.id() && is_branch(node, src) {
            complexity += 1;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
    complexity
}
