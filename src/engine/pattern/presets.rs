use super::{node_line_span, span_allowed};
use crate::lang::ParsedFile;
use crate::model::{
    extract_todo_marker, has_tracking_link, normalize_snippet_anchor, Diagnostic, DiffBaseline,
    EngineKind, FileSnapshot, Language, Severity,
};
use tree_sitter::Node;

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Presets {
    bare_to_throw: bool,
    empty_catch: bool,
    only_tests: bool,
    bare_todo: bool,
}

impl Presets {
    pub(super) fn from_list(list: &[String]) -> Self {
        let mut p = Self::default();
        for name in list {
            match name.strip_prefix("pattern/").unwrap_or(name.as_str()) {
                "no-bare-to-throw" => p.bare_to_throw = true,
                "no-empty-catch" => p.empty_catch = true,
                "no-only-tests" => p.only_tests = true,
                "no-bare-todo" => p.bare_todo = true,
                _ => {}
            }
        }
        p
    }

    pub(super) fn any(self) -> bool {
        self.bare_to_throw || self.empty_catch || self.only_tests || self.bare_todo
    }
}

fn emit_preset_span(
    out: &mut Vec<(Diagnostic, bool)>,
    baseline: Option<&DiffBaseline>,
    rel_path: &str,
    diag_line: usize,
    span: (usize, usize),
    snippet: &str,
    spec: (&str, &str, &str),
) {
    let (rule, msg, hint) = spec;
    let in_diff = span_allowed(baseline, rel_path, span.0, span.1);
    let mut diag = Diagnostic::new(rule, EngineKind::Pattern, Severity::Error, rel_path, diag_line, msg)
        .with_hint(hint);
    let anchor = normalize_snippet_anchor(snippet);
    if !anchor.is_empty() {
        diag = diag.with_fingerprint_key(anchor);
    }
    out.push((diag, in_diff));
}

pub(super) fn run_presets(
    presets: Presets,
    file: &FileSnapshot,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    if presets.bare_todo {
        check_bare_todo_comments(file, parsed, baseline, out);
    }
    let is_js = matches!(
        parsed.language,
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx
    );
    let has_catch_preset = presets.empty_catch
        && matches!(
            parsed.language,
            Language::Python
                | Language::Java
                | Language::Kotlin
                | Language::Scala
                | Language::Swift
                | Language::Php
                | Language::Ruby
                | Language::CSharp
                | Language::Cpp
        );
    if !is_js && !has_catch_preset {
        return;
    }
    let mut stack = vec![parsed.tree.root_node()];
    while let Some(node) = stack.pop() {
        if is_js {
            check_js_presets(presets, node, &file.content, &file.rel_path, baseline, out);
        } else {
            check_non_js_catch_preset(
                parsed.language,
                node,
                &file.content,
                &file.rel_path,
                baseline,
                out,
            );
        }
        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push(child);
            }
        }
    }
}

fn check_bare_todo_comments(
    file: &FileSnapshot,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    for c in &parsed.comments {
        let Some(marker) = extract_todo_marker(&c.text) else {
            continue;
        };
        if has_tracking_link(&c.text) {
            continue;
        }
        let msg = format!("Bare {marker} comment without an issue or tracking link");
        emit_preset_span(
            out,
            baseline,
            &file.rel_path,
            c.line,
            (c.line, c.line),
            c.text.trim(),
            (
                "pattern/no-bare-todo",
                &msg,
                "Link this comment to an issue (e.g. #123, JIRA-45, or URL) or resolve it now.",
            ),
        );
    }
}

fn check_non_js_catch_preset(
    lang: Language,
    node: Node<'_>,
    src: &str,
    rel_path: &str,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    let msg = match lang {
        Language::Python if is_empty_py_except(node, src) => {
            "Empty except block silently swallows errors"
        }
        Language::Ruby if is_empty_ruby_rescue(node) => {
            "Empty rescue block silently swallows errors"
        }
        Language::Java | Language::CSharp
            if node.kind() == "catch_clause" && is_empty_brace_catch(node, "block") =>
        {
            "Empty catch block silently swallows errors"
        }
        Language::Cpp | Language::Php
            if node.kind() == "catch_clause"
                && is_empty_brace_catch(node, "compound_statement") =>
        {
            "Empty catch block silently swallows errors"
        }
        Language::Kotlin if is_empty_kotlin_catch(node) => {
            "Empty catch block silently swallows errors"
        }
        Language::Swift if is_empty_swift_catch(node) => {
            "Empty catch block silently swallows errors"
        }
        Language::Scala if is_empty_scala_catch(node) => {
            "Empty catch block silently swallows errors"
        }
        _ => return,
    };
    let span = node_line_span(node);
    emit_preset_span(
        out,
        baseline,
        rel_path,
        span.0,
        span,
        node_str(node, src),
        ("pattern/no-empty-catch", msg, "Handle, rethrow, or log the caught error"),
    );
}

fn check_js_presets(
    presets: Presets,
    node: Node<'_>,
    src: &str,
    rel_path: &str,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    match node.kind() {
        "call_expression" => {
            let span = node_line_span(node);
            if presets.bare_to_throw {
                if let Some(line) = bare_to_throw_line(node, src) {
                    emit_preset_span(
                        out,
                        baseline,
                        rel_path,
                        line,
                        span,
                        node_str(node, src),
                        (
                            "pattern/no-bare-to-throw",
                            "Bare .toThrow() without expected error matcher",
                            "Pass an error class, message string, or regex to .toThrow(...)",
                        ),
                    );
                }
            }
            if presets.only_tests && is_only_test_call(node, src) {
                emit_preset_span(
                    out,
                    baseline,
                    rel_path,
                    span.0,
                    span,
                    node_str(node, src),
                    (
                        "pattern/no-only-tests",
                        "Focused test (.only) must not be committed",
                        "Remove `.only` so the full test suite executes",
                    ),
                );
            }
        }
        "catch_clause" if presets.empty_catch && is_empty_brace_catch(node, "statement_block") => {
            let span = node_line_span(node);
            emit_preset_span(
                out,
                baseline,
                rel_path,
                span.0,
                span,
                node_str(node, src),
                (
                    "pattern/no-empty-catch",
                    "Empty catch block silently swallows errors",
                    "Handle, rethrow, or log the caught error",
                ),
            );
        }
        _ => {}
    }
}

fn node_str<'a>(node: Node<'_>, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or("")
}

fn bare_to_throw_line(call: Node<'_>, src: &str) -> Option<usize> {
    let func = call.child_by_field_name("function")?;
    let prop = (func.kind() == "member_expression")
        .then(|| func.child_by_field_name("property"))??;
    if node_str(prop, src) != "toThrow" {
        return None;
    }
    if let Some(obj) = func.child_by_field_name("object") {
        if obj.kind() == "member_expression"
            && obj.child_by_field_name("property").map(|p| node_str(p, src)) == Some("not")
        {
            return None;
        }
    }
    let args = call.child_by_field_name("arguments")?;
    let empty = (0..args.named_child_count())
        .filter_map(|i| args.named_child(i))
        .all(|c| c.kind() == "comment");
    empty.then(|| prop.start_position().row + 1)
}

fn is_only_test_call(call: Node<'_>, src: &str) -> bool {
    let Some(func) = call.child_by_field_name("function") else {
        return false;
    };
    let (Some(obj), Some(prop)) = (
        func.child_by_field_name("object"),
        func.child_by_field_name("property"),
    ) else {
        return false;
    };
    func.kind() == "member_expression"
        && obj.kind() == "identifier"
        && matches!(node_str(obj, src), "describe" | "it" | "test")
        && node_str(prop, src) == "only"
}

fn is_comment_kind(kind: &str) -> bool {
    matches!(kind, "comment" | "line_comment" | "block_comment" | "multiline_comment")
}

fn has_only_comments(node: Node<'_>) -> bool {
    (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .all(|c| is_comment_kind(c.kind()))
}

fn is_empty_brace_catch(catch_node: Node<'_>, body_kind: &str) -> bool {
    catch_node
        .child_by_field_name("body")
        .is_some_and(|body| body.kind() == body_kind && has_only_comments(body))
}

fn is_empty_kotlin_catch(node: Node<'_>) -> bool {
    if node.kind() != "catch_block" {
        return false;
    }
    (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .find(|c| c.kind() == "block")
        .is_some_and(has_only_comments)
}

fn is_empty_swift_catch(node: Node<'_>) -> bool {
    if node.kind() != "catch_block" {
        return false;
    }
    match (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .find(|c| c.kind() == "statements")
    {
        None => true,
        Some(stmts) => has_only_comments(stmts),
    }
}

fn is_empty_ruby_rescue(node: Node<'_>) -> bool {
    if !node.is_named() || node.kind() != "rescue" {
        return false;
    }
    match node.child_by_field_name("body") {
        None => true,
        Some(body) => has_only_comments(body),
    }
}

fn is_empty_scala_case(case_node: Node<'_>) -> bool {
    match case_node.child_by_field_name("body") {
        None => true,
        Some(b) => b.kind() == "unit" || (b.kind() == "block" && has_only_comments(b)),
    }
}

fn is_empty_scala_catch(node: Node<'_>) -> bool {
    if !node.is_named() || node.kind() != "catch_clause" {
        return false;
    }
    let body = node.child_by_field_name("body").or_else(|| {
        (0..node.named_child_count())
            .filter_map(|i| node.named_child(i))
            .find(|c| matches!(c.kind(), "case_block" | "indented_cases" | "block" | "unit"))
    });
    let Some(body) = body else {
        return false;
    };
    if matches!(body.kind(), "case_block" | "indented_cases") {
        let cases: Vec<Node<'_>> = (0..body.named_child_count())
            .filter_map(|i| body.named_child(i))
            .filter(|c| c.kind() == "case_clause")
            .collect();
        return cases.is_empty() || cases.into_iter().any(is_empty_scala_case);
    }
    body.kind() == "unit" || (body.kind() == "block" && has_only_comments(body))
}

fn is_empty_py_except(node: Node<'_>, src: &str) -> bool {
    if !matches!(node.kind(), "except_clause" | "except_group_clause") {
        return false;
    }
    let Some(block) = (0..node.named_child_count())
        .filter_map(|i| node.named_child(i))
        .find(|c| c.kind() == "block")
    else {
        return false;
    };
    (0..block.named_child_count())
        .filter_map(|i| block.named_child(i))
        .filter(|c| c.kind() != "comment")
        .all(|s| {
            matches!(s.kind(), "pass_statement" | "ellipsis")
                || (s.kind() == "expression_statement" && node_str(s, src).trim() == "...")
        })
}
