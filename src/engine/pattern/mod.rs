mod ignore;
mod mask;
mod presets;
mod scoped;
#[cfg(test)]
mod tests;

pub use ignore::{collect_ignores, find_near_miss_hint};
pub(crate) use ignore::file_ignores;

use crate::config::{PatternConfig, PatternRule, PatternScope};
use crate::lang::ParsedFile;
use crate::model::{
    assign_fingerprints_with_diff_priority, normalize_rel_path, normalize_snippet_anchor, AppError,
    Diagnostic, DiffBaseline, EngineKind, FileSnapshot, IgnoreDirective, Language, RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use presets::{run_presets, Presets};
use regex::{Regex, RegexBuilder};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator};

#[derive(Debug, Default)]
pub struct PatternOutput {
    pub diagnostics: Vec<Diagnostic>,
    pub ignores: Vec<IgnoreDirective>,
}

enum CompiledMatcher {
    Regex(Regex),
    Scoped(scoped::ScopedRegexMatcher),
    Query(Vec<(Language, Query)>),
}

struct CompiledRule<'a> {
    rule: &'a PatternRule,
    rule_id: String,
    paths: GlobSet,
    exclude: GlobSet,
    matcher: CompiledMatcher,
}

pub(crate) struct CompiledPatterns<'a> {
    rules: Vec<CompiledRule<'a>>,
    presets: Presets,
}

impl<'a> CompiledPatterns<'a> {
    pub(crate) fn compile(cfg: &'a PatternConfig) -> Result<Self, AppError> {
        Ok(Self {
            rules: cfg.rules.iter().map(compile_rule).collect::<Result<_, _>>()?,
            presets: Presets::from_list(&cfg.presets),
        })
    }

    pub(crate) fn check_file(
        &self,
        file: &FileSnapshot,
        parsed: Option<&ParsedFile>,
        baseline: Option<&DiffBaseline>,
    ) -> Vec<Diagnostic> {
        if baseline.is_some_and(|b| {
            !b.changed_files.contains(&file.rel_path) && !b.added_files.contains(&file.rel_path)
        }) {
            return Vec::new();
        }
        let mut file_entries: Vec<(Diagnostic, bool)> = Vec::new();
        if self.presets.any() {
            if let Some(pf) = parsed {
                run_presets(self.presets, file, pf, baseline, &mut file_entries);
            }
        }
        let mut masked_cache: Option<String> = None;
        for cr in &self.rules {
            if !cr.paths.is_match(&file.rel_path) || cr.exclude.is_match(&file.rel_path) {
                continue;
            }
            match &cr.matcher {
                CompiledMatcher::Regex(re) => {
                    let target_text = masked_or_raw(cr.rule.mask_comments_and_strings, file, parsed, &mut masked_cache);
                    run_regex(cr, re, target_text, file, baseline, &mut file_entries);
                }
                CompiledMatcher::Scoped(sm) => {
                    let target_text = masked_or_raw(cr.rule.mask_comments_and_strings, file, parsed, &mut masked_cache);
                    scoped::run_scoped_regex(cr, sm, target_text, file, parsed, baseline, &mut file_entries);
                }
                CompiledMatcher::Query(qs) => {
                    if let Some(pf) = parsed {
                        run_query(cr, qs, file, pf, baseline, &mut file_entries);
                    }
                }
            }
        }
        assign_fingerprints_with_diff_priority(&mut file_entries);
        file_entries
            .into_iter()
            .filter_map(|(d, in_diff)| in_diff.then_some(d))
            .collect()
    }
}

pub fn run_pattern(
    cfg: &PatternConfig,
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
    baseline: Option<&DiffBaseline>,
) -> Result<PatternOutput, AppError> {
    let compiled = CompiledPatterns::compile(cfg)?;
    let mut diagnostics = Vec::new();
    for file in files {
        let parsed = parsed_map.get(file.rel_path.as_str()).copied();
        diagnostics.extend(compiled.check_file(file, parsed, baseline));
    }
    let (ignores, ignore_errs) = collect_ignores(files, parsed_map);
    diagnostics.extend(ignore_errs);
    Ok(PatternOutput { diagnostics, ignores })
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
                        .filter(|p| {
                            m.is_match(p.as_str())
                                && !exclude.is_match(p.as_str())
                                && (rule.within != PatternScope::Function
                                    || Language::from_path(p.as_str()).is_some())
                        })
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

fn masked_or_raw<'a>(
    should_mask: bool,
    file: &'a FileSnapshot,
    parsed: Option<&ParsedFile>,
    cache: &'a mut Option<String>,
) -> &'a str {
    if should_mask {
        if let Some(pf) = parsed {
            return cache
                .get_or_insert_with(|| mask::mask_comments_and_strings(&file.content, pf))
                .as_str();
        }
    }
    file.content.as_str()
}

fn compile_rule(rule: &PatternRule) -> Result<CompiledRule<'_>, AppError> {
    let paths = build_glob_set(&rule.paths, &rule.id, "paths")?;
    let exclude = build_glob_set(&rule.exclude, &rule.id, "exclude")?;
    let is_scoped = rule.within != PatternScope::File
        || !rule.all_of.is_empty()
        || rule.unless_matching.is_some();
    let matcher = if let Some(ref q) = rule.query {
        if rule.regex.is_some()
            || !rule.all_of.is_empty()
            || rule.within != PatternScope::File
            || rule.unless_matching.is_some()
            || rule.mask_comments_and_strings
            || rule.multiline
        {
            return Err(AppError::Config(format!(
                "rule '{}' cannot combine `query` with regex matcher options (`regex`, `all_of`, `within`, `unless_matching`, `mask_comments_and_strings`, `multiline`)",
                rule.id
            )));
        }
        compile_query_matcher(rule, q)?
    } else if is_scoped {
        CompiledMatcher::Scoped(scoped::compile_scoped_matcher(rule)?)
    } else if let Some(ref pat) = rule.regex {
        RegexBuilder::new(pat)
            .multi_line(rule.multiline)
            .build()
            .map(CompiledMatcher::Regex)
            .map_err(|e| AppError::Config(format!("invalid regex in rule '{}': {e}", rule.id)))?
    } else {
        return Err(AppError::Config(format!(
            "rule '{}' must specify `regex`, `all_of`, or `query`",
            rule.id
        )));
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
        ("kotlin", &[Language::Kotlin]),
        ("scala", &[Language::Scala]),
        ("swift", &[Language::Swift]),
        ("php", &[Language::Php]),
        ("ruby", &[Language::Ruby]),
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

pub(super) fn span_allowed(
    baseline: Option<&DiffBaseline>,
    rel_path: &str,
    start: usize,
    end: usize,
) -> bool {
    baseline.is_none_or(|b| b.overlaps_range(rel_path, start, end))
}

pub(super) fn node_line_span(node: Node<'_>) -> (usize, usize) {
    let start = node.start_position().row + 1;
    let end = (node.end_position().row + 1).max(start);
    (start, end)
}

fn run_regex(
    cr: &CompiledRule<'_>,
    re: &Regex,
    target_text: &str,
    file: &FileSnapshot,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    if !cr.rule.multiline {
        for (idx, text) in target_text.lines().enumerate() {
            let line = idx + 1;
            if re.is_match(text) {
                let raw_line = file.content.lines().nth(idx).unwrap_or(text);
                let in_diff = line_allowed(baseline, &file.rel_path, line);
                out.push((rule_diag(cr, &file.rel_path, line, raw_line), in_diff));
            }
        }
        return;
    }

    let line_starts = compute_line_starts(target_text);
    let mut seen = HashSet::new();
    for m in re.find_iter(target_text) {
        let start_line = byte_offset_to_line(&line_starts, m.start());
        let end_byte = m.end().saturating_sub(1).max(m.start());
        let end_line = byte_offset_to_line(&line_starts, end_byte).max(start_line);
        if seen.insert(start_line) {
            let snippet = file.content.get(m.start()..m.end()).unwrap_or(m.as_str());
            let in_diff = span_allowed(baseline, &file.rel_path, start_line, end_line);
            out.push((rule_diag(cr, &file.rel_path, start_line, snippet), in_diff));
        }
    }
}

pub(super) fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

pub(super) fn byte_offset_to_line(line_starts: &[usize], offset: usize) -> usize {
    match line_starts.binary_search(&offset) {
        Ok(idx) => idx + 1,
        Err(idx) => idx.max(1),
    }
}

fn run_query(
    cr: &CompiledRule<'_>,
    queries: &[(Language, Query)],
    file: &FileSnapshot,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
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
        if seen.insert(diag_line) {
            let snippet = cap
                .node
                .utf8_text(file.content.as_bytes())
                .unwrap_or_default();
            let in_diff = span_allowed(baseline, &file.rel_path, span_start, span_end);
            out.push((rule_diag(cr, &file.rel_path, diag_line, snippet), in_diff));
        }
    }
}

fn rule_diag(
    cr: &CompiledRule<'_>,
    rel_path: &str,
    line: usize,
    snippet: &str,
) -> Diagnostic {
    let mut d = Diagnostic::new(
        &cr.rule_id,
        EngineKind::Pattern,
        cr.rule.severity,
        rel_path,
        line,
        &cr.rule.message,
    );
    let anchor = normalize_snippet_anchor(snippet);
    if !anchor.is_empty() {
        d = d.with_fingerprint_key(anchor);
    }
    if let Some(why) = &cr.rule.why {
        d = d.with_why(why);
    }
    if let Some(hint) = &cr.rule.hint {
        d = d.with_hint(hint);
    }
    d
}
