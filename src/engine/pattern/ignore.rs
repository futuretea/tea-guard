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
    for c in comments {
        let Some(pos) = c.text.find(IGNORE_MARKER) else {
            continue;
        };
        match parse_ignore_payload(&c.text[pos + IGNORE_MARKER.len()..]) {
            Some((rule_id, reason)) => ignores.push(IgnoreDirective {
                file: norm_file.clone(),
                comment_line: c.line,
                target_line: if c.is_inline {
                    Some(c.line)
                } else if c.line < first_code {
                    None
                } else {
                    Some(c.line + 1)
                },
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
