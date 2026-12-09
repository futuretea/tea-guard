use crate::config::{PatternConfig, PatternRule};
use crate::lang::ParsedFile;
use crate::model::{
    normalize_rel_path, AppError, CommentLine, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    IgnoreDirective, Language, RuleMatchCount, Severity,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator};

const IGNORE_MARKER: &str = "tea-guard:ignore";
const INVALID_IGNORE_MSG: &str =
    "Malformed tea-guard:ignore directive: expected `tea-guard:ignore <rule_id> -- <reason>`";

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
    fn any(self) -> bool { self.bare_to_throw || self.empty_catch || self.only_tests }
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
    let compiled: Vec<CompiledRule<'_>> = cfg.rules.iter().map(compile_rule).collect::<Result<_, _>>()?;
    let presets = Presets::from_list(&cfg.presets);
    let mut diagnostics = Vec::new();

    for file in files {
        if baseline.is_some_and(|b| !b.changed_files.contains(&file.rel_path) && !b.added_files.contains(&file.rel_path)) {
            continue;
        }
        let parsed = parsed_map.get(file.rel_path.as_str()).copied();
        if presets.any() {
            if let Some(pf) = parsed { run_presets(presets, file, pf, baseline, &mut diagnostics); }
        }
        for cr in &compiled {
            if !cr.paths.is_match(&file.rel_path) || cr.exclude.is_match(&file.rel_path) { continue; }
            match &cr.matcher {
                CompiledMatcher::Regex(re) => run_regex(cr, re, file, baseline, &mut diagnostics),
                CompiledMatcher::Query(qs) => if let Some(pf) = parsed {
                    run_query(cr, qs, file, pf, baseline, &mut diagnostics);
                },
            }
        }
    }

    let (ignores, ignore_errs) = collect_ignores(files, parsed_map);
    diagnostics.extend(ignore_errs);
    Ok(PatternOutput { diagnostics, ignores })
}

pub fn collect_ignores(
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
) -> (Vec<IgnoreDirective>, Vec<Diagnostic>) {
    let (mut ignores, mut errors) = (Vec::new(), Vec::new());
    for file in files {
        let fallback;
        let comments: &[CommentLine] = match parsed_map.get(file.rel_path.as_str()) {
            Some(p) => &p.comments,
            None => {
                if is_prose_file(&file.rel_path) { continue; }
                fallback = extract_plain_comments(&file.content);
                &fallback
            }
        };
        let first_code = first_code_line(&file.content, comments);
        let norm_file = normalize_rel_path(&file.rel_path);
        for c in comments {
            let Some(pos) = c.text.find(IGNORE_MARKER) else { continue };
            match parse_ignore_payload(&c.text[pos + IGNORE_MARKER.len()..]) {
                Some((rule_id, reason)) => ignores.push(IgnoreDirective {
                    file: norm_file.clone(),
                    comment_line: c.line,
                    target_line: if c.is_inline { Some(c.line) } else if c.line < first_code { None } else { Some(c.line + 1) },
                    rule_id,
                    reason,
                }),
                None => errors.push(
                    Diagnostic::new("meta/invalid-ignore", EngineKind::Meta, Severity::Error, &norm_file, c.line, INVALID_IGNORE_MSG)
                        .unsuppressible(),
                ),
            }
        }
    }
    (ignores, errors)
}

pub fn collect_rule_matches(cfg: &PatternConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let mut counts = Vec::new();
    for rule in &cfg.rules {
        let rule_id = format_rule_id(&rule.id);
        let exclude = build_glob_set(&rule.exclude, &rule.id, "exclude").unwrap_or_else(|_| GlobSet::empty());
        for pat in &rule.paths {
            let matched_files = GlobBuilder::new(pat).literal_separator(true).build().map(|g| {
                let m = g.compile_matcher();
                norm.iter().filter(|p| m.is_match(p.as_str()) && !exclude.is_match(p.as_str())).count()
            }).unwrap_or(0);
            counts.push(RuleMatchCount { rule_id: rule_id.clone(), engine: EngineKind::Pattern, glob: pat.clone(), matched_files });
        }
    }
    counts
}

fn format_rule_id(id: &str) -> String {
    if id.starts_with("pattern/") { id.to_string() } else { format!("pattern/{id}") }
}

fn build_glob_set(patterns: &[String], rule_id: &str, field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        b.add(GlobBuilder::new(pat).literal_separator(true).build().map_err(|e| AppError::Config(format!("invalid glob '{pat}' in rule '{rule_id}'.{field}: {e}")))?);
    }
    b.build().map_err(|e| AppError::Config(format!("failed to compile globs in rule '{rule_id}'.{field}: {e}")))
}

fn compile_rule(rule: &PatternRule) -> Result<CompiledRule<'_>, AppError> {
    let paths = build_glob_set(&rule.paths, &rule.id, "paths")?;
    let exclude = build_glob_set(&rule.exclude, &rule.id, "exclude")?;
    let matcher = match (&rule.regex, &rule.query) {
        (Some(pat), None) => Regex::new(pat)
            .map(CompiledMatcher::Regex)
            .map_err(|e| AppError::Config(format!("invalid regex in rule '{}': {e}", rule.id)))?,
        (None, Some(q)) => compile_query_matcher(rule, q)?,
        _ => return Err(AppError::Config(format!("rule '{}' must specify exactly one of `regex` or `query`", rule.id))),
    };
    Ok(CompiledRule { rule, rule_id: format_rule_id(&rule.id), paths, exclude, matcher })
}

fn compile_query_matcher(rule: &PatternRule, query_str: &str) -> Result<CompiledMatcher, AppError> {
    let lang = rule.language.as_deref()
        .ok_or_else(|| AppError::Config(format!("query rule '{}' requires `language`", rule.id)))?;
    let targets: &[Language] = match lang.trim().to_ascii_lowercase().as_str() {
        "typescript" => &[Language::TypeScript, Language::Tsx],
        "tsx" => &[Language::Tsx],
        "javascript" => &[Language::JavaScript, Language::Jsx],
        "jsx" => &[Language::Jsx],
        "go" => &[Language::Go],
        "python" => &[Language::Python],
        "rust" => &[Language::Rust],
        other => return Err(AppError::Config(format!("unsupported language '{other}' in rule '{}'", rule.id))),
    };
    let primary_q = Query::new(&crate::lang::tree_sitter_language(targets[0]), query_str)
        .map_err(|e| AppError::Config(format!("invalid tree-sitter query in rule '{}': {e}", rule.id)))?;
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

fn run_regex(cr: &CompiledRule<'_>, re: &Regex, file: &FileSnapshot, baseline: Option<&DiffBaseline>, out: &mut Vec<Diagnostic>) {
    for (idx, text) in file.content.lines().enumerate() {
        let line = idx + 1;
        if line_allowed(baseline, &file.rel_path, line) && re.is_match(text) {
            out.push(rule_diag(cr, &file.rel_path, line));
        }
    }
}

fn run_query(
    cr: &CompiledRule<'_>, queries: &[(Language, Query)], file: &FileSnapshot,
    parsed: &ParsedFile, baseline: Option<&DiffBaseline>, out: &mut Vec<Diagnostic>,
) {
    let Some((_, query)) = queries.iter().find(|(l, _)| *l == parsed.language) else { return };
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(10_000);
    let mut matches = cursor.matches(query, parsed.tree.root_node(), file.content.as_bytes());
    let mut seen = HashSet::new();
    while let Some(m) = matches.next() {
        let Some(cap) = m.captures.first() else { continue };
        let line = cap.node.start_position().row + 1;
        if seen.insert(line) && line_allowed(baseline, &file.rel_path, line) {
            out.push(rule_diag(cr, &file.rel_path, line));
        }
    }
}

fn rule_diag(cr: &CompiledRule<'_>, rel_path: &str, line: usize) -> Diagnostic {
    let mut d = Diagnostic::new(&cr.rule_id, EngineKind::Pattern, cr.rule.severity, rel_path, line, &cr.rule.message);
    if let Some(why) = &cr.rule.why { d = d.with_why(why); }
    if let Some(hint) = &cr.rule.hint { d = d.with_hint(hint); }
    d
}

fn emit_preset(
    out: &mut Vec<Diagnostic>, baseline: Option<&DiffBaseline>, rel_path: &str,
    line: usize, rule: &str, msg: &str, hint: &str,
) {
    if line_allowed(baseline, rel_path, line) {
        out.push(Diagnostic::new(rule, EngineKind::Pattern, Severity::Error, rel_path, line, msg).with_hint(hint));
    }
}

fn run_presets(presets: Presets, file: &FileSnapshot, parsed: &ParsedFile, baseline: Option<&DiffBaseline>, out: &mut Vec<Diagnostic>) {
    let is_js = matches!(parsed.language, Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx);
    let is_py = parsed.language == Language::Python;
    if !(is_js || is_py && presets.empty_catch) { return; }
    let mut stack = vec![parsed.tree.root_node()];
    while let Some(node) = stack.pop() {
        if is_js {
            check_js_presets(presets, node, &file.content, &file.rel_path, baseline, out);
        } else if is_py && presets.empty_catch && is_empty_py_except(node, &file.content) {
            emit_preset(out, baseline, &file.rel_path, node.start_position().row + 1, "pattern/no-empty-catch",
                "Empty except block silently swallows errors", "Handle, rethrow, or log the caught error");
        }
        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) { stack.push(child); }
        }
    }
}

fn check_js_presets(
    presets: Presets, node: Node<'_>, src: &str, rel_path: &str,
    baseline: Option<&DiffBaseline>, out: &mut Vec<Diagnostic>,
) {
    match node.kind() {
        "call_expression" => {
            if presets.bare_to_throw {
                if let Some(line) = bare_to_throw_line(node, src) {
                    emit_preset(out, baseline, rel_path, line, "pattern/no-bare-to-throw",
                        "Bare .toThrow() without expected error matcher", "Pass an error class, message string, or regex to .toThrow(...)");
                }
            }
            if presets.only_tests && is_only_test_call(node, src) {
                emit_preset(out, baseline, rel_path, node.start_position().row + 1, "pattern/no-only-tests",
                    "Focused test (.only) must not be committed", "Remove `.only` so the full test suite executes");
            }
        }
        "catch_clause" if presets.empty_catch && is_empty_js_catch(node) => emit_preset(
            out, baseline, rel_path, node.start_position().row + 1, "pattern/no-empty-catch",
            "Empty catch block silently swallows errors", "Handle, rethrow, or log the caught error",
        ),
        _ => {}
    }
}

fn node_str<'a>(node: Node<'_>, src: &'a str) -> &'a str { node.utf8_text(src.as_bytes()).unwrap_or("") }

fn bare_to_throw_line(call: Node<'_>, src: &str) -> Option<usize> {
    let func = call.child_by_field_name("function")?;
    let prop = (func.kind() == "member_expression").then(|| func.child_by_field_name("property"))??;
    if node_str(prop, src) != "toThrow" { return None; }
    if let Some(obj) = func.child_by_field_name("object") {
        if obj.kind() == "member_expression" && obj.child_by_field_name("property").map(|p| node_str(p, src)) == Some("not") {
            return None;
        }
    }
    let args = call.child_by_field_name("arguments")?;
    let empty = (0..args.named_child_count()).filter_map(|i| args.named_child(i)).all(|c| c.kind() == "comment");
    empty.then(|| prop.start_position().row + 1)
}

fn is_only_test_call(call: Node<'_>, src: &str) -> bool {
    let Some(func) = call.child_by_field_name("function") else { return false };
    let (Some(obj), Some(prop)) = (func.child_by_field_name("object"), func.child_by_field_name("property")) else { return false };
    func.kind() == "member_expression"
        && obj.kind() == "identifier"
        && matches!(node_str(obj, src), "describe" | "it" | "test")
        && node_str(prop, src) == "only"
}

fn is_empty_js_catch(catch_node: Node<'_>) -> bool {
    let Some(body) = catch_node.child_by_field_name("body") else { return false };
    body.kind() == "statement_block"
        && (0..body.named_child_count()).filter_map(|i| body.named_child(i)).all(|c| c.kind() == "comment")
}

fn is_empty_py_except(node: Node<'_>, src: &str) -> bool {
    if !matches!(node.kind(), "except_clause" | "except_group_clause") { return false; }
    let Some(block) = (0..node.named_child_count()).filter_map(|i| node.named_child(i)).find(|c| c.kind() == "block") else { return false };
    (0..block.named_child_count())
        .filter_map(|i| block.named_child(i))
        .filter(|c| c.kind() != "comment")
        .all(|s| matches!(s.kind(), "pass_statement" | "ellipsis") || (s.kind() == "expression_statement" && node_str(s, src).trim() == "..."))
}

fn is_prose_file(rel_path: &str) -> bool {
    let ext = rel_path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "md" | "markdown" | "txt" | "rst" | "adoc")
}

fn find_unquoted_comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' { i += 2; continue; }
            if b == q { in_quote = None; }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' { in_quote = Some(b); i += 1; continue; }
        if b == b'#' || (i + 1 < bytes.len() && ((b == b'/' && bytes[i + 1] == b'/') || (b == b'-' && bytes[i + 1] == b'-'))) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn extract_plain_comments(content: &str) -> Vec<CommentLine> {
    content.lines().enumerate().filter_map(|(idx, line)| {
        let pos = find_unquoted_comment_start(line)?;
        Some(CommentLine { line: idx + 1, text: line[pos..].to_string(), is_inline: line[..pos].chars().any(|c| !c.is_whitespace()) })
    }).collect()
}

fn first_code_line(content: &str, comments: &[CommentLine]) -> usize {
    let standalone: HashSet<usize> = comments.iter().filter(|c| !c.is_inline).map(|c| c.line).collect();
    content.lines().enumerate().find_map(|(idx, line)| {
        let ln = idx + 1;
        (!line.trim().is_empty() && !standalone.contains(&ln)).then_some(ln)
    }).unwrap_or(usize::MAX)
}

fn parse_ignore_payload(raw: &str) -> Option<(String, String)> {
    let (left, right) = raw.trim().trim_end_matches("*/").trim().split_once("--")?;
    let (rule_id, reason) = (left.trim(), right.trim());
    (!rule_id.is_empty() && !rule_id.chars().any(char::is_whitespace) && !reason.is_empty())
        .then(|| (rule_id.to_string(), reason.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LanguagesConfig, PatternRule};
    use crate::lang::{parse_all, ResolverContext};
    use crate::model::{LineRange, Severity};
    use tempfile::TempDir;

    #[test]
    fn invalid_custom_tree_sitter_query_returns_config_error() {
        let cfg = PatternConfig {
            presets: vec![],
            rules: vec![PatternRule {
                id: "bad-query".into(),
                paths: vec!["**/*.ts".into()],
                exclude: vec![],
                regex: None,
                query: Some("(not_a_real_node_kind_xyz @hit".into()),
                language: Some("typescript".into()),
                severity: Severity::Error,
                message: "bad".into(),
                why: None,
                hint: None,
            }],
        };
        let err = run_pattern(&cfg, &[], &HashMap::new(), None);
        assert!(matches!(err, Err(AppError::Config(_))));
    }

    #[test]
    fn presets_and_regex_detect_violations_and_respect_diff_hunks() {
        let dir = TempDir::new().unwrap();
        let src = r#"describe.only("suite", () => {
  it("checks error", () => {
    try {
      expect(() => run()).toThrow();
    } catch (e) {}
  });
});
// legacy untouched line below
expect(() => oldRun()).toThrow();
"#;
        let files = vec![FileSnapshot {
            rel_path: "src/app.test.ts".into(),
            line_count: src.lines().count(),
            content: src.to_string(),
        }];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> = parsed
            .iter()
            .map(|p| (p.rel_path.as_str(), p))
            .collect();

        let cfg = PatternConfig {
            presets: vec![
                "no-bare-to-throw".into(),
                "no-empty-catch".into(),
                "no-only-tests".into(),
            ],
            rules: vec![PatternRule {
                id: "no-todo".into(),
                paths: vec!["**/*.ts".into()],
                exclude: vec![],
                regex: Some("FIXME".into()),
                query: None,
                language: None,
                severity: Severity::Warn,
                message: "no FIXME".into(),
                why: None,
                hint: None,
            }],
        };

        // In diff mode with hunk lines 1..=6, line 9 legacy toThrow() must NOT be reported
        let mut baseline = DiffBaseline::default();
        baseline.changed_files.insert("src/app.test.ts".into());
        baseline.changed_hunks.insert(
            "src/app.test.ts".into(),
            vec![LineRange { start: 1, end: 6 }],
        );

        let out = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
        let rule_ids: Vec<&str> = out.diagnostics.iter().map(|d| d.rule_id.as_str()).collect();
        assert!(rule_ids.contains(&"pattern/no-only-tests"), "got {:?}", out.diagnostics);
        assert!(rule_ids.contains(&"pattern/no-bare-to-throw"), "got {:?}", out.diagnostics);
        assert!(rule_ids.contains(&"pattern/no-empty-catch"), "got {:?}", out.diagnostics);
        assert!(
            !out.diagnostics.iter().any(|d| d.line == 9),
            "untouched legacy line 9 must not be flagged in diff mode"
        );
    }

    #[test]
    fn repo_wide_ignore_directives_and_invalid_ignore_error() {
        let dir = TempDir::new().unwrap();
        let ts_src = concat!(
            "// tea-guard:ignore size/file-lines -- legacy generated header\n",
            "import { a } from \"./a\";\n",
            "// tea-guard:ignore graph/layer-stack -- intentional bridge\n",
            "import { b } from \"./b\";\n",
            "const x = 1; // tea-guard:ignore pattern/custom -- inline allow\n",
            "// tea-guard:ignore pattern/no-reason\n",
        );
        let rs_src = "// tea-guard:ignore size/file-lines -- rust file header\nfn main() {}\n";
        let files = vec![
            FileSnapshot {
                rel_path: "src/a.ts".into(),
                line_count: ts_src.lines().count(),
                content: ts_src.to_string(),
            },
            FileSnapshot {
                rel_path: "src/main.rs".into(),
                line_count: rs_src.lines().count(),
                content: rs_src.to_string(),
            },
        ];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> = parsed
            .iter()
            .map(|p| (p.rel_path.as_str(), p))
            .collect();

        let (ignores, errs) = collect_ignores(&files, &parsed_map);
        // Header ignore in ts_src -> target_line: None
        assert!(ignores
            .iter()
            .any(|i| i.file == "src/a.ts" && i.rule_id == "size/file-lines" && i.target_line.is_none()));
        // Preceding comment on line 3 -> binds to line 4
        assert!(ignores
            .iter()
            .any(|i| i.file == "src/a.ts" && i.rule_id == "graph/layer-stack" && i.target_line == Some(4)));
        // Inline trailing comment on line 5 -> binds to line 5
        assert!(ignores
            .iter()
            .any(|i| i.file == "src/a.ts" && i.rule_id == "pattern/custom" && i.target_line == Some(5)));
        // Plain text .rs header ignore -> target_line: None
        assert!(ignores
            .iter()
            .any(|i| i.file == "src/main.rs" && i.rule_id == "size/file-lines" && i.target_line.is_none()));
        // Missing reason -> unsuppressible meta/invalid-ignore
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].rule_id, "meta/invalid-ignore");
        assert!(!errs[0].suppressible);
    }

    #[test]
    fn custom_query_tsx_dedup_python_empty_except_and_rule_matches() {
        let dir = TempDir::new().unwrap();
        let tsx = "const a = eval('1'); eval('2');\nexpect(fn).not.toThrow();\nexpect(fn).toThrow('boom');\n";
        let py = "try:\n    work()\nexcept ValueError:\n    pass\ntry:\n    work()\nexcept KeyError:\n    ...\ntry:\n    work()\nexcept RuntimeError:\n    log()\n";
        let untouched = "// tea-guard:ignore graph/layer-stack -- untouched file keep\nconst z = 1;\n// tea-guard:ignore bad\n";
        let files = vec![
            FileSnapshot { rel_path: "src/view.tsx".into(), line_count: tsx.lines().count(), content: tsx.into() },
            FileSnapshot { rel_path: "src/job.py".into(), line_count: py.lines().count(), content: py.into() },
            FileSnapshot { rel_path: "src/old.ts".into(), line_count: untouched.lines().count(), content: untouched.into() },
        ];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> = parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

        let cfg = PatternConfig {
            presets: vec!["no-bare-to-throw".into(), "no-empty-catch".into()],
            rules: vec![
                PatternRule {
                    id: "no-eval".into(), paths: vec!["src/**/*.tsx".into(), "legacy/**".into()], exclude: vec![],
                    regex: None, query: Some("(call_expression function: (identifier) @fn (#eq? @fn \"eval\"))".into()),
                    language: Some("typescript".into()), severity: Severity::Error, message: "no eval".into(),
                    why: Some("security".into()), hint: None,
                },
                PatternRule {
                    id: "no-z".into(), paths: vec!["**/*.ts".into()], exclude: vec!["src/old.ts".into()],
                    regex: Some("const z".into()), query: None, language: None,
                    severity: Severity::Warn, message: "no z".into(), why: None, hint: None,
                },
            ],
        };

        let mut baseline = DiffBaseline::default();
        baseline.added_files.insert("src/view.tsx".into());
        baseline.changed_files.insert("src/view.tsx".into());
        baseline.added_files.insert("src/job.py".into());
        baseline.changed_files.insert("src/job.py".into());

        let out = run_pattern(&cfg, &files, &parsed_map, Some(&baseline)).unwrap();
        // Two eval() on line 1 deduplicated to 1 diagnostic; .not.toThrow() & .toThrow('boom') not flagged
        assert_eq!(out.diagnostics.iter().filter(|d| d.rule_id == "pattern/no-eval" && d.line == 1).count(), 1);
        assert!(!out.diagnostics.iter().any(|d| d.rule_id == "pattern/no-bare-to-throw"));
        // Python empty except catches `pass` (line 3) and `...` (line 7), skips non-empty (line 11)
        let py_lines: Vec<usize> = out.diagnostics.iter()
            .filter(|d| d.file == "src/job.py" && d.rule_id == "pattern/no-empty-catch")
            .map(|d| d.line).collect();
        assert_eq!(py_lines, vec![3, 7]);
        // Repo-wide ignores & invalid-ignore still collected from untouched src/old.ts in diff mode
        assert!(out.ignores.iter().any(|i| i.file == "src/old.ts" && i.rule_id == "graph/layer-stack" && i.target_line.is_none()));
        assert!(out.diagnostics.iter().any(|d| d.file == "src/old.ts" && d.rule_id == "meta/invalid-ignore" && !d.suppressible));

        let paths: Vec<String> = files.iter().map(|f| f.rel_path.clone()).collect();
        let counts = collect_rule_matches(&cfg, &paths);
        assert_eq!(counts.iter().find(|c| c.glob == "src/**/*.tsx").unwrap().matched_files, 1);
        assert_eq!(counts.iter().find(|c| c.glob == "legacy/**").unwrap().matched_files, 0);
        assert_eq!(counts.iter().find(|c| c.glob == "**/*.ts").unwrap().matched_files, 0);
    }
}
