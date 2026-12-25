use crate::lang::ParsedFile;
use crate::model::Language;
use tree_sitter::Node;

/// Replace comments and string literals with ASCII spaces while preserving exact byte offsets
/// and newline characters (`\n`, `\r`), and keeping interpolated code expressions visible.
pub(super) fn mask_comments_and_strings(src: &str, parsed: &ParsedFile) -> String {
    let mut buf = src.as_bytes().to_vec();
    mask_node(parsed.language, parsed.tree.root_node(), &mut buf);
    String::from_utf8(buf).expect("masking UTF-8 codepoint-aligned CST spans preserves valid UTF-8")
}

/// Mask comments and string literals in an arbitrary source string (e.g. git base revision).
pub(super) fn mask_source_str(src: &str, lang: Language) -> String {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&crate::lang::tree_sitter_language(lang))
        .is_err()
    {
        return src.to_string();
    }
    let Some(tree) = parser.parse(src, None) else {
        return src.to_string();
    };
    let mut buf = src.as_bytes().to_vec();
    mask_node(lang, tree.root_node(), &mut buf);
    String::from_utf8(buf).unwrap_or_else(|_| src.to_string())
}

fn mask_byte_range(buf: &mut [u8], start: usize, end: usize) {
    let lo = start.min(buf.len());
    let hi = end.min(buf.len());
    if lo >= hi {
        return;
    }
    for b in &mut buf[lo..hi] {
        if *b != b'\n' && *b != b'\r' {
            *b = b' ';
        }
    }
}

fn is_comment_node(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "multiline_comment" | "doc_comment"
    )
}

fn is_string_node(lang: Language, kind: &str) -> bool {
    if matches!(
        kind,
        "string"
            | "string_literal"
            | "template_string"
            | "raw_string_literal"
            | "interpreted_string_literal"
            | "char_literal"
            | "character_literal"
            | "rune_literal"
            | "text_block"
            | "verbatim_string_literal"
            | "multiline_string_literal"
            | "line_string_literal"
            | "multi_line_string_literal"
            | "interpolated_string_expression"
            | "interpolated_string"
            | "encapsed_string"
            | "heredoc"
            | "nowdoc"
            | "heredoc_body"
            | "nowdoc_body"
            | "byte_string_literal"
            | "c_string_literal"
    ) {
        return true;
    }
    matches!(
        (lang, kind),
        (Language::Ruby, "string_array" | "symbol_array" | "chained_string")
            | (Language::Php, "string_content")
            | (Language::Lua, "string_content")
            | (Language::CSharp, "raw_string_literal")
    )
}

fn is_interpolation_code_node(lang: Language, kind: &str) -> bool {
    match lang {
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx => {
            kind == "template_substitution"
        }
        Language::Python | Language::Ruby | Language::CSharp => kind == "interpolation",
        Language::Kotlin => matches!(
            kind,
            "interpolation" | "interpolated_expression" | "interpolated_identifier"
        ),
        Language::Scala => matches!(kind, "interpolation" | "block" | "identifier"),
        Language::Swift => kind == "interpolated_expression",
        Language::Php => matches!(
            kind,
            "variable_name"
                | "dynamic_variable_name"
                | "subscript_expression"
                | "member_access_expression"
                | "nullsafe_member_access_expression"
                | "member_call_expression"
                | "nullsafe_member_call_expression"
                | "function_call_expression"
        ),
        _ => false,
    }
}

fn collect_interpolation_nodes<'a>(lang: Language, node: Node<'a>, out: &mut Vec<Node<'a>>) {
    for idx in 0..node.child_count() {
        let Some(child) = node.child(idx) else {
            continue;
        };
        if is_interpolation_code_node(lang, child.kind()) {
            out.push(child);
        } else {
            collect_interpolation_nodes(lang, child, out);
        }
    }
}

fn mask_node(lang: Language, node: Node<'_>, buf: &mut [u8]) {
    let kind = node.kind();
    if is_comment_node(kind) {
        mask_byte_range(buf, node.start_byte(), node.end_byte());
        return;
    }
    if is_string_node(lang, kind) {
        let mut interps = Vec::new();
        collect_interpolation_nodes(lang, node, &mut interps);
        if interps.is_empty() {
            mask_byte_range(buf, node.start_byte(), node.end_byte());
            return;
        }
        let mut cursor = node.start_byte();
        for interp in interps {
            mask_byte_range(buf, cursor, interp.start_byte());
            mask_node(lang, interp, buf);
            cursor = cursor.max(interp.end_byte());
        }
        mask_byte_range(buf, cursor, node.end_byte());
        return;
    }
    for idx in 0..node.child_count() {
        if let Some(child) = node.child(idx) {
            mask_node(lang, child, buf);
        }
    }
}
