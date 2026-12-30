use crate::lang::ParsedFile;
use crate::model::{
    normalize_rel_path, CommentLine, Diagnostic, EngineKind, FileSnapshot, IgnoreDirective, Severity,
};
use std::collections::{HashMap, HashSet};

const IGNORE_MARKER: &str = "tea-guard:ignore";
const INVALID_IGNORE_MSG: &str =
    "Malformed tea-guard:ignore directive: expected `tea-guard:ignore <rule_id> -- <reason>`";

pub fn collect_ignores(
    files: &[FileSnapshot],
    parsed_map: &HashMap<&str, &ParsedFile>,
) -> (Vec<IgnoreDirective>, Vec<Diagnostic>) {
    let (mut ignores, mut errors) = (Vec::new(), Vec::new());
    for file in files {
        let parsed = parsed_map.get(file.rel_path.as_str()).copied();
        let (directives, invalid) = file_ignores(file, parsed);
        ignores.extend(directives);
        errors.extend(invalid);
    }
    (ignores, errors)
}

pub(crate) fn file_ignores(
    file: &FileSnapshot,
    parsed: Option<&ParsedFile>,
) -> (Vec<IgnoreDirective>, Vec<Diagnostic>) {
    let (mut ignores, mut errors) = (Vec::new(), Vec::new());
    let fallback;
    let comments: &[CommentLine] = match parsed {
        Some(p) => &p.comments,
        None => {
            if is_prose_file(&file.rel_path) {
                return (ignores, errors);
            }
            fallback = extract_plain_comments(&file.content);
            &fallback
        }
    };
    let first_code = first_code_line(&file.content, comments);
    let norm_file = normalize_rel_path(&file.rel_path);
    let standalone_ignore_lines: HashSet<usize> = comments
        .iter()
        .filter(|c| !c.is_inline && c.text.contains(IGNORE_MARKER))
        .map(|c| c.line)
        .collect();
    for c in comments {
        let Some(pos) = c.text.find(IGNORE_MARKER) else {
            continue;
        };
        let (target_line, header_target_line) = resolve_ignore_target(
            c,
            first_code,
            &standalone_ignore_lines,
        );
        match parse_ignore_payload(&c.text[pos + IGNORE_MARKER.len()..]) {
            Some((rule_id, reason)) => ignores.push(IgnoreDirective {
                file: norm_file.clone(),
                comment_line: c.line,
                target_line,
                header_target_line,
                rule_id,
                reason,
            }),
            None => errors.push(
                Diagnostic::new(
                    "meta/invalid-ignore",
                    EngineKind::Meta,
                    Severity::Error,
                    &norm_file,
                    c.line,
                    INVALID_IGNORE_MSG,
                )
                .unsuppressible(),
            ),
        }
    }
    (ignores, errors)
}

fn resolve_ignore_target(
    c: &CommentLine,
    first_code: usize,
    standalone_ignore_lines: &HashSet<usize>,
) -> (Option<usize>, Option<usize>) {
    if c.is_inline {
        return (Some(c.line), None);
    }
    let mut next_target = c.line + 1;
    while standalone_ignore_lines.contains(&next_target) {
        next_target += 1;
    }
    if c.line < first_code {
        let header_target = (next_target == first_code).then_some(first_code);
        (None, header_target)
    } else {
        (Some(next_target), None)
    }
}

/// Produce an actionable hint when a diagnostic was NOT suppressed, yet an inline
/// ignore directive sits on the same target line with a different rule ID
/// or matches the rule ID within 1..=3 lines of the finding.
pub fn find_near_miss_hint(diag: &Diagnostic, ignores: &[IgnoreDirective]) -> Option<String> {
    if !diag.suppressible || diag.line == 0 {
        return None;
    }
    let mut same_line_other: Option<&IgnoreDirective> = None;
    let mut nearby_same_rule: Option<(&IgnoreDirective, usize, usize)> = None;

    for ig in ignores {
        if ig.file != diag.file {
            continue;
        }
        let effective_target = ig
            .target_line
            .or(ig.header_target_line)
            .or(Some(ig.comment_line + 1));
        let rule_match = ig.rule_id == diag.rule_id || ig.rule_id == "*";
        if !rule_match && effective_target == Some(diag.line) {
            same_line_other.get_or_insert(ig);
        } else if rule_match {
            if let Some(tl) = effective_target {
                if tl < diag.line {
                    let dist = diag.line - tl;
                    if (1..=3).contains(&dist)
                        && nearby_same_rule.is_none_or(|(_, _, best)| dist < best)
                    {
                        nearby_same_rule = Some((ig, tl, dist));
                    }
                }
            }
        }
    }

    if let Some(ig) = same_line_other {
        return Some(format!(
            "Nearby tea-guard:ignore at line {} targets '{}', not '{}' (stack another ignore comment above to suppress both).",
            ig.comment_line, ig.rule_id, diag.rule_id
        ));
    }
    nearby_same_rule.map(|(ig, tl, dist)| {
        format!(
            "Nearby tea-guard:ignore for '{}' at line {} binds to line {} ({dist} line(s) away from line {}).",
            ig.rule_id, ig.comment_line, tl, diag.line
        )
    })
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
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'#'
            || (i + 1 < bytes.len()
                && ((b == b'/' && bytes[i + 1] == b'/') || (b == b'-' && bytes[i + 1] == b'-')))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn extract_plain_comments(content: &str) -> Vec<CommentLine> {
    content
        .lines()
        .enumerate()
        .filter_map(|(idx, line)| {
            let pos = find_unquoted_comment_start(line)?;
            Some(CommentLine {
                line: idx + 1,
                text: line[pos..].to_string(),
                is_inline: line[..pos].chars().any(|c| !c.is_whitespace()),
            })
        })
        .collect()
}

fn first_code_line(content: &str, comments: &[CommentLine]) -> usize {
    let standalone: HashSet<usize> = comments
        .iter()
        .filter(|c| !c.is_inline)
        .map(|c| c.line)
        .collect();
    content
        .lines()
        .enumerate()
        .find_map(|(idx, line)| {
            let ln = idx + 1;
            (!line.trim().is_empty() && !standalone.contains(&ln)).then_some(ln)
        })
        .unwrap_or(usize::MAX)
}

fn parse_ignore_payload(raw: &str) -> Option<(String, String)> {
    let (left, right) = raw
        .trim()
        .trim_end_matches("*/")
        .trim_end_matches("]]")
        .trim()
        .split_once("--")?;
    let (rule_id, reason) = (left.trim(), right.trim());
    (!rule_id.is_empty() && !rule_id.chars().any(char::is_whitespace) && !reason.is_empty())
        .then(|| (rule_id.to_string(), reason.to_string()))
}
