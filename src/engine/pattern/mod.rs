mod ignore;
#[cfg(test)]
mod tests;

pub use ignore::collect_ignores;

use crate::config::{PatternConfig, PatternRule};
use crate::lang::ParsedFile;
use crate::model::{
    normalize_rel_path, AppError, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    IgnoreDirective, Language, RuleMatchCount, Severity,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator};

#[derive(Debug, Default)]
pub struct PatternOutput {
    pub diagnostics: Vec<Diagnostic>,
    pub ignores: Vec<IgnoreDirective>,
}

#[derive(Debug, Default, Clone, Copy)]
struct Presets {
    bare_to_throw: bool,
    empty_catch: bool,
    only_tests: bool,
}

impl Presets {
    fn from_list(list: &[String]) -> Self {
        let mut p = Self::default();
        for name in list {
            match name.strip_prefix("pattern/").unwrap_or(name.as_str()) {
                "no-bare-to-throw" => p.bare_to_throw = true,
                "no-empty-catch" => p.empty_catch = true,
                "no-only-tests" => p.only_tests = true,
                _ => {}
            }
        }
        p
    }
    fn any(self) -> bool {
        self.bare_to_throw || self.empty_catch || self.only_tests
    }
}

enum CompiledMatcher {
    Regex(Regex),
    Query(Vec<(Language, Query)>),
}

struct CompiledRule<'a> {
    rule: &'a PatternRule,
    rule_id: String,
    paths: GlobSet,
    exclude: GlobSet,
    matcher: CompiledMatcher,
}

pub fn run_pattern(
    cfg: &PatternConfig,
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    baseline: Option<&DiffBaseline>,
) -> Result<PatternOutput, AppError> {
    let compiled: Vec<CompiledRule<'_>> =
        cfg.rules.iter().map(compile_rule).collect::<Result<_, _>>()?;
    let presets = Presets::from_list(&cfg.presets);
    let mut diagnostics = Vec::new();

    for file in files {
        if baseline.is_some_and(|b| {
            !b.changed_files.contains(&file.rel_path) && !b.added_files.contains(&file.rel_path)
        }) {
            continue;
        }
        let parsed = parsed_map.get(file.rel_path.as_str()).copied();
        if presets.any() {
            if let Some(pf) = parsed {
                run_presets(presets, file, pf, baseline, &mut diagnostics);
            }
        }
        for cr in &compiled {
            if !cr.paths.is_match(&file.rel_path) || cr.exclude.is_match(&file.rel_path) {
                continue;
            }
            match &cr.matcher {
                CompiledMatcher::Regex(re) => run_regex(cr, re, file, baseline, &mut diagnostics),
                CompiledMatcher::Query(qs) => {
                    if let Some(pf) = parsed {
                        run_query(cr, qs, file, pf, baseline, &mut diagnostics);
                    }
                }
            }
        }
    }

    let (ignores, ignore_errs) = collect_ignores(files, parsed_map);
    diagnostics.extend(ignore_errs);
    Ok(PatternOutput {
        diagnostics,
        ignores,
    })
}

pub fn collect_rule_matches(cfg: &PatternConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let mut counts = Vec::new();
    for rule in &cfg.rules {
        let rule_id = format_rule_id(&rule.id);
        let exclude =
            build_glob_set(&rule.exclude, &rule.id, "exclude").unwrap_or_else(|_| GlobSet::empty());
        for pat in &rule.paths {
            let matched_files = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map(|g| {
                    let m = g.compile_matcher();
                    norm.iter()
                        .filter(|p| m.is_match(p.as_str()) && !exclude.is_match(p.as_str()))
                        .count()
                })
                .unwrap_or(0);
            counts.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::Pattern,
                glob: pat.clone(),
                matched_files,
            });
        }
    }
    counts
}

fn format_rule_id(id: &str) -> String {
    if id.starts_with("pattern/") {
        id.to_string()
    } else {
        format!("pattern/{id}")
    }
}

fn build_glob_set(patterns: &[String], rule_id: &str, field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| {
                    AppError::Config(format!("invalid glob '{pat}' in rule '{rule_id}'.{field}: {e}"))
                })?,
        );
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile globs in rule '{rule_id}'.{field}: {e}")))
}

fn compile_rule(rule: &PatternRule) -> Result<CompiledRule<'_>, AppError> {
    let paths = build_glob_set(&rule.paths, &rule.id, "paths")?;
    let exclude = build_glob_set(&rule.exclude, &rule.id, "exclude")?;
    let matcher = match (&rule.regex, &rule.query) {
        (Some(pat), None) => Regex::new(pat)
            .map(CompiledMatcher::Regex)
            .map_err(|e| AppError::Config(format!("invalid regex in rule '{}': {e}", rule.id)))?,
        (None, Some(q)) => compile_query_matcher(rule, q)?,
        _ => {
            return Err(AppError::Config(format!(
                "rule '{}' must specify exactly one of `regex` or `query`",
                rule.id
            )))
        }
    };
    Ok(CompiledRule {
        rule,
        rule_id: format_rule_id(&rule.id),
        paths,
        exclude,
        matcher,
    })
}

fn query_target_languages(lang: &str) -> Option<&'static [Language]> {
    const TABLE: &[(&str, &[Language])] = &[
        ("typescript", &[Language::TypeScript, Language::Tsx]),
        ("tsx", &[Language::Tsx]),
        ("javascript", &[Language::JavaScript, Language::Jsx]),
        ("jsx", &[Language::Jsx]),
        ("go", &[Language::Go]),
        ("python", &[Language::Python]),
        ("rust", &[Language::Rust]),
        ("java", &[Language::Java]),
        ("csharp", &[Language::CSharp]),
        ("c#", &[Language::CSharp]),
        ("c", &[Language::C]),
        ("cpp", &[Language::Cpp]),
        ("c++", &[Language::Cpp]),
        ("lua", &[Language::Lua]),
    ];
    let key = lang.trim().to_ascii_lowercase();
    TABLE.iter().find_map(|&(k, langs)| (k == key).then_some(langs))
}

fn compile_query_matcher(rule: &PatternRule, query_str: &str) -> Result<CompiledMatcher, AppError> {
    let lang = rule
        .language
        .as_deref()
        .ok_or_else(|| AppError::Config(format!("query rule '{}' requires `language`", rule.id)))?;
    let targets = query_target_languages(lang).ok_or_else(|| {
        AppError::Config(format!(
            "unsupported language '{}' in rule '{}'",
            lang.trim().to_ascii_lowercase(),
            rule.id
        ))
    })?;
    let primary_q = Query::new(&crate::lang::tree_sitter_language(targets[0]), query_str).map_err(
        |e| AppError::Config(format!("invalid tree-sitter query in rule '{}': {e}", rule.id)),
    )?;
    let mut queries = vec![(targets[0], primary_q)];
    for &extra in &targets[1..] {
        if let Ok(q) = Query::new(&crate::lang::tree_sitter_language(extra), query_str) {
            queries.push((extra, q));
        }
    }
    Ok(CompiledMatcher::Query(queries))
}

fn line_allowed(baseline: Option<&DiffBaseline>, rel_path: &str, line: usize) -> bool {
    baseline.is_none_or(|b| b.is_line_changed(rel_path, line))
}

fn span_allowed(baseline: Option<&DiffBaseline>, rel_path: &str, start: usize, end: usize) -> bool {
    baseline.is_none_or(|b| b.overlaps_range(rel_path, start, end))
}

fn node_line_span(node: Node<'_>) -> (usize, usize) {
    let start = node.start_position().row + 1;
    let end = (node.end_position().row + 1).max(start);
    (start, end)
}

fn run_regex(
    cr: &CompiledRule<'_>,
    re: &Regex,
    file: &FileSnapshot,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<Diagnostic>,
) {
    for (idx, text) in file.content.lines().enumerate() {
        let line = idx + 1;
        if line_allowed(baseline, &file.rel_path, line) && re.is_match(text) {
            out.push(rule_diag(cr, &file.rel_path, line));
        }
    }
}

fn run_query(
    cr: &CompiledRule<'_>,
    queries: &[(Language, Query)],
    file: &FileSnapshot,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<Diagnostic>,
) {
    let Some((_, query)) = queries.iter().find(|(l, _)| *l == parsed.language) else {
        return;
    };
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(10_000);
    let mut matches = cursor.matches(query, parsed.tree.root_node(), file.content.as_bytes());
    let mut seen = HashSet::new();
    while let Some(m) = matches.next() {
        let Some(cap) = m.captures.first() else {
            continue;
        };
        let diag_line = cap.node.start_position().row + 1;
        let (mut span_start, mut span_end) = node_line_span(cap.node);
        for c in m.captures.iter().skip(1) {
            let (s, e) = node_line_span(c.node);
            span_start = span_start.min(s);
            span_end = span_end.max(e);
        }
        if span_allowed(baseline, &file.rel_path, span_start, span_end) && seen.insert(diag_line) {
            out.push(rule_diag(cr, &file.rel_path, diag_line));
        }
    }
}

fn rule_diag(cr: &CompiledRule<'_>, rel_path: &str, line: usize) -> Diagnostic {
    let mut d = Diagnostic::new(
        &cr.rule_id,
        EngineKind::Pattern,
        cr.rule.severity,
        rel_path,
        line,
        &cr.rule.message,
    );
    if let Some(why) = &cr.rule.why {
        d = d.with_why(why);
    }
    if let Some(hint) = &cr.rule.hint {
        d = d.with_hint(hint);
    }
    d
}

fn emit_preset_span(
    out: &mut Vec<Diagnostic>,
    baseline: Option<&DiffBaseline>,
    rel_path: &str,
    diag_line: usize,
    span: (usize, usize),
    spec: (&str, &str, &str),
) {
    let (rule, msg, hint) = spec;
    if span_allowed(baseline, rel_path, span.0, span.1) {
        out.push(
            Diagnostic::new(rule, EngineKind::Pattern, Severity::Error, rel_path, diag_line, msg)
                .with_hint(hint),
        );
    }
}

fn run_presets(
    presets: Presets,
    file: &FileSnapshot,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<Diagnostic>,
) {
    let is_js = matches!(
        parsed.language,
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx
    );
    let has_catch_preset = presets.empty_catch
        && matches!(
            parsed.language,
            Language::Python | Language::Java | Language::CSharp | Language::Cpp
        );
    if !is_js && !has_catch_preset {
        return;
    }
    let mut stack = vec![parsed.tree.root_node()];
    while let Some(node) = stack.pop() {
        if is_js {
            check_js_presets(presets, node, &file.content, &file.rel_path, baseline, out);
        } else {
            check_non_js_catch_preset(parsed.language, node, &file.content, &file.rel_path, baseline, out);
        }
        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push(child);
            }
        }
    }
}

fn check_non_js_catch_preset(
    lang: Language,
    node: Node<'_>,
    src: &str,
    rel_path: &str,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<Diagnostic>,
) {
    let msg = match lang {
        Language::Python if is_empty_py_except(node, src) => {
            "Empty except block silently swallows errors"
        }
        Language::Java | Language::CSharp
            if node.kind() == "catch_clause" && is_empty_brace_catch(node, "block") =>
        {
            "Empty catch block silently swallows errors"
        }
        Language::Cpp
            if node.kind() == "catch_clause"
                && is_empty_brace_catch(node, "compound_statement") =>
        {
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
        ("pattern/no-empty-catch", msg, "Handle, rethrow, or log the caught error"),
    );
}

fn check_js_presets(
    presets: Presets,
    node: Node<'_>,
    src: &str,
    rel_path: &str,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<Diagnostic>,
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

fn is_empty_brace_catch(catch_node: Node<'_>, body_kind: &str) -> bool {
    let Some(body) = catch_node.child_by_field_name("body") else {
        return false;
    };
    body.kind() == body_kind
        && (0..body.named_child_count())
            .filter_map(|i| body.named_child(i))
            .all(|c| matches!(c.kind(), "comment" | "line_comment" | "block_comment"))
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
