use super::{
    byte_offset_to_line, compute_line_starts, mask, rule_diag, span_allowed, CompiledRule,
};
use crate::config::{PatternRule, PatternScope};
use crate::lang::ParsedFile;
use crate::model::{
    normalize_snippet_anchor, AppError, Diagnostic, DiffBaseline, FileSnapshot, FunctionMetric,
};
use regex::{Regex, RegexBuilder};
use std::borrow::Cow;
use std::collections::HashSet;

pub(super) struct ScopedRegexMatcher {
    pub(super) scope: PatternScope,
    pub(super) required: Vec<Regex>,
    pub(super) unless: Option<Regex>,
}

pub(super) fn compile_scoped_matcher(rule: &PatternRule) -> Result<ScopedRegexMatcher, AppError> {
    let mut required = Vec::new();
    if let Some(ref pat) = rule.regex {
        required.push(compile_pattern(pat, &rule.id, "regex")?);
    }
    for (j, pat) in rule.all_of.iter().enumerate() {
        required.push(compile_pattern(pat, &rule.id, &format!("all_of[{j}]"))?);
    }
    if required.is_empty() {
        return Err(AppError::Config(format!(
            "rule '{}' must specify at least one regex in `regex` or `all_of`",
            rule.id
        )));
    }
    let unless = rule
        .unless_matching
        .as_deref()
        .map(|p| compile_pattern(p, &rule.id, "unless_matching"))
        .transpose()?;
    Ok(ScopedRegexMatcher {
        scope: rule.within,
        required,
        unless,
    })
}

fn compile_pattern(pat: &str, rule_id: &str, field: &str) -> Result<Regex, AppError> {
    RegexBuilder::new(pat)
        .multi_line(true)
        .build()
        .map_err(|e| AppError::Config(format!("invalid regex in rule '{rule_id}'.{field}: {e}")))
}

pub(super) fn run_scoped_regex(
    cr: &CompiledRule<'_>,
    matcher: &ScopedRegexMatcher,
    target_text: &str,
    file: &FileSnapshot,
    parsed: Option<&ParsedFile>,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    match matcher.scope {
        PatternScope::Function => {
            let Some(pf) = parsed else {
                return;
            };
            run_in_functions(cr, matcher, target_text, file, pf, baseline, out);
        }
        PatternScope::File => {
            run_in_file(cr, matcher, target_text, file, parsed, baseline, out);
        }
    }
}

fn run_in_functions(
    cr: &CompiledRule<'_>,
    matcher: &ScopedRegexMatcher,
    target_text: &str,
    file: &FileSnapshot,
    parsed: &ParsedFile,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    let line_starts = compute_line_starts(target_text);
    let mut spans: Vec<(&FunctionMetric, usize, usize)> = parsed
        .functions
        .iter()
        .filter_map(|f| {
            let (s, e) = func_byte_span(f, &line_starts, target_text.len())?;
            Some((f, s, e))
        })
        .collect();
    // Evaluate innermost functions first for deterministic ordering.
    spans.sort_by_key(|(_, s, e)| (e.saturating_sub(*s), *s));

    let mut seen = HashSet::new();
    for &(fnm, byte_start, byte_end) in &spans {
        let isolated = isolate_function_slice(target_text, byte_start, byte_end, &spans);
        let slice: &str = isolated.as_ref();
        if !matcher.required.iter().all(|re| re.is_match(slice)) {
            continue;
        }
        if matcher.unless.as_ref().is_some_and(|u| u.is_match(slice)) {
            continue;
        }
        let anchor_match = matcher.required[0].find(slice);
        let diag_line = anchor_match
            .map(|m| byte_offset_to_line(&line_starts, byte_start + m.start()))
            .unwrap_or(fnm.start_line);
        if !seen.insert((byte_start, diag_line)) {
            continue;
        }
        let snippet = anchor_match
            .and_then(|m| file.content.get(byte_start + m.start()..byte_start + m.end()))
            .unwrap_or(&fnm.name);
        let in_diff = span_allowed(baseline, &file.rel_path, fnm.start_line, fnm.end_line);
        let mut d = rule_diag(cr, &file.rel_path, diag_line, snippet);
        let anchor = normalize_snippet_anchor(snippet);
        d = d.with_fingerprint_key(format!("scoped-fn:{}:{}:{anchor}", cr.rule_id, fnm.name));
        out.push((d, in_diff));
    }
}

/// Mask out strictly nested child function/closure bodies with ASCII spaces (preserving `\n`/`\r`
/// and byte offsets) so outer functions are evaluated independently of nested closures.
fn isolate_function_slice<'a>(
    target_text: &'a str,
    start: usize,
    end: usize,
    all_spans: &[(&FunctionMetric, usize, usize)],
) -> Cow<'a, str> {
    let raw = &target_text[start..end];
    let mut buf: Option<Vec<u8>> = None;
    for &(_, cs, ce) in all_spans {
        if cs >= start && ce <= end && (cs > start || ce < end) {
            let bytes = buf.get_or_insert_with(|| raw.as_bytes().to_vec());
            let rel_s = cs - start;
            let rel_e = ce - start;
            for b in &mut bytes[rel_s..rel_e] {
                if *b != b'\n' && *b != b'\r' {
                    *b = b' ';
                }
            }
        }
    }
    match buf {
        None => Cow::Borrowed(raw),
        Some(b) => Cow::Owned(
            String::from_utf8(b)
                .expect("masking UTF-8 codepoint-aligned CST function spans preserves valid UTF-8"),
        ),
    }
}

fn func_byte_span(
    fnm: &FunctionMetric,
    line_starts: &[usize],
    text_len: usize,
) -> Option<(usize, usize)> {
    if fnm.end_byte > fnm.start_byte && fnm.end_byte <= text_len {
        return Some((fnm.start_byte, fnm.end_byte));
    }
    line_span_bytes(line_starts, text_len, fnm.start_line, fnm.end_line)
}

fn run_in_file(
    cr: &CompiledRule<'_>,
    matcher: &ScopedRegexMatcher,
    target_text: &str,
    file: &FileSnapshot,
    parsed: Option<&ParsedFile>,
    baseline: Option<&DiffBaseline>,
    out: &mut Vec<(Diagnostic, bool)>,
) {
    if !matcher.required.iter().all(|re| re.is_match(target_text)) {
        return;
    }
    if matcher.unless.as_ref().is_some_and(|u| u.is_match(target_text)) {
        return;
    }
    let line_starts = compute_line_starts(target_text);
    let anchor_match = matcher.required[0].find(target_text);
    let diag_line = anchor_match
        .map(|m| byte_offset_to_line(&line_starts, m.start()))
        .unwrap_or(1);
    let snippet = anchor_match
        .and_then(|m| file.content.get(m.start()..m.end()))
        .unwrap_or("");
    let in_diff = match baseline {
        None => true,
        Some(base) => {
            base.added_files.contains(&file.rel_path)
                || required_matches_overlap_diff(matcher, target_text, &line_starts, file, base)
                || matcher.unless.as_ref().is_some_and(|u| {
                    unless_removed_in_diff(cr, u, file, parsed, base)
                })
        }
    };
    let mut d = rule_diag(cr, &file.rel_path, diag_line, snippet);
    let anchor = normalize_snippet_anchor(snippet);
    d = d.with_fingerprint_key(format!("scoped-file:{}:{anchor}", cr.rule_id));
    out.push((d, in_diff));
}

fn required_matches_overlap_diff(
    matcher: &ScopedRegexMatcher,
    target_text: &str,
    line_starts: &[usize],
    file: &FileSnapshot,
    base: &DiffBaseline,
) -> bool {
    matcher.required.iter().any(|re| {
        re.find_iter(target_text).any(|m| {
            let s = byte_offset_to_line(line_starts, m.start());
            let eb = m.end().saturating_sub(1).max(m.start());
            let e = byte_offset_to_line(line_starts, eb).max(s);
            base.overlaps_range(&file.rel_path, s, e)
        })
    })
}

fn unless_removed_in_diff(
    cr: &CompiledRule<'_>,
    unless: &Regex,
    file: &FileSnapshot,
    parsed: Option<&ParsedFile>,
    base: &DiffBaseline,
) -> bool {
    if !base.changed_files.contains(&file.rel_path) {
        return false;
    }
    if let Some(base_src) = base.base_contents.get(&file.rel_path) {
        if cr.rule.mask_comments_and_strings {
            if let Some(pf) = parsed {
                let masked = mask::mask_source_str(base_src, pf.language);
                return unless.is_match(&masked);
            }
        }
        return unless.is_match(base_src);
    }
    base.deleted_lines
        .get(&file.rel_path)
        .is_some_and(|lines| unless.is_match(&lines.join("\n")))
}

fn line_span_bytes(
    line_starts: &[usize],
    text_len: usize,
    start_line: usize,
    end_line: usize,
) -> Option<(usize, usize)> {
    if start_line == 0 || start_line > line_starts.len() || end_line < start_line {
        return None;
    }
    let start = line_starts[start_line - 1];
    let end = line_starts.get(end_line).copied().unwrap_or(text_len);
    (start <= end && end <= text_len).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::super::{collect_rule_matches, run_pattern};
    use crate::config::{LanguagesConfig, PatternConfig, PatternRule, PatternScope};
    use crate::lang::{parse_all, ParsedFile, ResolverContext};
    use crate::model::{DiffBaseline, FileSnapshot, LineRange, Severity};
    use std::collections::HashMap;
    use tempfile::TempDir;

    #[test]
    fn scoped_function_all_of_and_unless_matching_catches_missing_guard_and_respects_mask_and_diff() {
        let dir = TempDir::new().unwrap();
        let go_src = concat!(
            "package app\n\n",
            "func safeButton() {\n",
            "    btn := NewButton()\n",
            "    btn.SetBezelStyle(1)\n",
            "    btn.SetShowsBorderOnlyWhileMouseInside(true)\n",
            "}\n\n",
            "func badButton() {\n",
            "    btn := NewButton()\n",
            "    btn.SetBezelStyle(1)\n",
            "    // SetShowsBorderOnlyWhileMouseInside(true) in comment must not satisfy unless_matching\n",
            "}\n\n",
            "func unrelated() {\n    btn := NewButton()\n    _ = btn\n}\n",
        );
        let files = vec![FileSnapshot {
            rel_path: "app/toolbar.go".into(),
            content: go_src.into(),
            line_count: go_src.lines().count(),
        }];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> =
            parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

        let cfg = PatternConfig {
            presets: vec![],
            rules: vec![PatternRule {
                id: "btn-hover-guard".into(),
                paths: vec!["**/*.go".into()],
                exclude: vec![],
                regex: None,
                all_of: vec![r"\bNewButton\(".into(), r"SetBezelStyle\(".into()],
                unless_matching: Some(r"SetShowsBorderOnlyWhileMouseInside\(".into()),
                within: PatternScope::Function,
                mask_comments_and_strings: true,
                multiline: false,
                query: None,
                language: None,
                severity: Severity::Error,
                message: "Bezelled buttons must set hover border mode.".into(),
                why: Some("macOS native button rendering bug".into()),
                hint: Some("Call btn.SetShowsBorderOnlyWhileMouseInside(true).".into()),
            }],
        };

        let full = run_pattern(&cfg, &files, &parsed_map, None).unwrap();
        assert_eq!(full.diagnostics.len(), 1, "got: {:?}", full.diagnostics);
        assert_eq!(full.diagnostics[0].rule_id, "pattern/btn-hover-guard");
        assert_eq!(full.diagnostics[0].line, 10);

        let mut base_safe = DiffBaseline::default();
        base_safe.changed_files.insert("app/toolbar.go".into());
        base_safe
            .changed_hunks
            .insert("app/toolbar.go".into(), vec![LineRange { start: 4, end: 6 }]);
        assert!(run_pattern(&cfg, &files, &parsed_map, Some(&base_safe))
            .unwrap()
            .diagnostics
            .is_empty());

        let mut base_bad = DiffBaseline::default();
        base_bad.changed_files.insert("app/toolbar.go".into());
        base_bad.deletion_anchors.insert("app/toolbar.go".into(), vec![12]);
        let diff_bad = run_pattern(&cfg, &files, &parsed_map, Some(&base_bad)).unwrap();
        assert_eq!(diff_bad.diagnostics.len(), 1);
        assert_eq!(diff_bad.diagnostics[0].line, 10);
    }

    #[test]
    fn scoped_file_all_of_and_unless_matching_checks_file_level_invariants() {
        let bad_css = ".sidebar {\n  padding: 8px;\n  border-radius: 12px;\n}\n";
        let ok_css = ".sidebar {\n  padding: 8px;\n  border-radius: var(--radius-concentric);\n}\n";
        let files = vec![
            FileSnapshot { rel_path: "ui/bad.css".into(), content: bad_css.into(), line_count: 4 },
            FileSnapshot { rel_path: "ui/ok.css".into(), content: ok_css.into(), line_count: 4 },
        ];
        let cfg = PatternConfig {
            presets: vec![],
            rules: vec![PatternRule {
                id: "sidebar-concentric".into(),
                paths: vec!["ui/**/*.css".into()],
                exclude: vec![],
                regex: Some(r"\.sidebar\b".into()),
                all_of: vec![r"border-radius:".into()],
                unless_matching: Some(r"--radius-concentric".into()),
                within: PatternScope::File,
                mask_comments_and_strings: false,
                multiline: false,
                query: None,
                language: None,
                severity: Severity::Warn,
                message: "Sidebar radius must use concentric token.".into(),
                why: None,
                hint: None,
            }],
        };

        let full = run_pattern(&cfg, &files, &HashMap::new(), None).unwrap();
        assert_eq!(full.diagnostics.len(), 1, "got: {:?}", full.diagnostics);
        assert_eq!(full.diagnostics[0].file, "ui/bad.css");

        let mut base = DiffBaseline::default();
        base.changed_files.insert("ui/bad.css".into());
        base.changed_hunks
            .insert("ui/bad.css".into(), vec![LineRange { start: 3, end: 3 }]);
        assert_eq!(run_pattern(&cfg, &files, &HashMap::new(), Some(&base)).unwrap().diagnostics.len(), 1);

        // Removing the unless_matching guard on a separate line triggers in diff mode.
        let mut base_del = DiffBaseline::default();
        base_del.changed_files.insert("ui/bad.css".into());
        base_del.base_contents.insert("ui/bad.css".into(), ok_css.into());
        assert_eq!(
            run_pattern(&cfg, &files, &HashMap::new(), Some(&base_del)).unwrap().diagnostics.len(),
            1
        );
    }

    #[test]
    fn scoped_function_isolates_nested_closures_and_filters_unparsed_files_in_rule_matches() {
        let dir = TempDir::new().unwrap();
        let go_src = concat!(
            "package app\n\n",
            "func outerViolatesDespiteInnerGuard() {\n",
            "    btn := NewButton()\n",
            "    btn.SetBezelStyle(1)\n",
            "    _ = func() {\n",
            "        other := NewButton()\n",
            "        other.SetBezelStyle(1)\n",
            "        other.SetShowsBorderOnlyWhileMouseInside(true)\n",
            "    }\n",
            "}\n\n",
            "func outerSafeDoesNotBorrowFromInner() {\n",
            "    btn := NewButton()\n",
            "    _ = func() {\n",
            "        other.SetBezelStyle(1)\n",
            "    }\n",
            "    _ = btn\n",
            "}\n",
        );
        let files = vec![FileSnapshot {
            rel_path: "app/nested.go".into(),
            content: go_src.into(),
            line_count: go_src.lines().count(),
        }];
        let ctx = ResolverContext::build(dir.path(), &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let parsed_map: HashMap<&str, &ParsedFile> =
            parsed.iter().map(|p| (p.rel_path.as_str(), p)).collect();

        let cfg = PatternConfig {
            presets: vec![],
            rules: vec![PatternRule {
                id: "nested-guard".into(),
                paths: vec!["**/*.go".into(), "**/*.yaml".into()],
                exclude: vec![],
                regex: None,
                all_of: vec![r"\bNewButton\(".into(), r"SetBezelStyle\(".into()],
                unless_matching: Some(r"SetShowsBorderOnlyWhileMouseInside\(".into()),
                within: PatternScope::Function,
                mask_comments_and_strings: true,
                multiline: false,
                query: None,
                language: None,
                severity: Severity::Error,
                message: "Bezelled buttons must set hover border mode.".into(),
                why: None,
                hint: None,
            }],
        };

        let out = run_pattern(&cfg, &files, &parsed_map, None).unwrap();
        let lines: Vec<usize> = out.diagnostics.iter().map(|d| d.line).collect();
        assert_eq!(lines, vec![4], "got: {:?}", out.diagnostics);

        let counts = collect_rule_matches(&cfg, &["app/nested.go".into(), "cfg/app.yaml".into()]);
        assert_eq!(counts.iter().find(|c| c.glob == "**/*.go").unwrap().matched_files, 1);
        assert_eq!(counts.iter().find(|c| c.glob == "**/*.yaml").unwrap().matched_files, 0);
    }
}
