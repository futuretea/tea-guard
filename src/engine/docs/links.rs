use super::path_exists;
use crate::model::{Diagnostic, EngineKind, Severity};
use globset::GlobSet;
use std::collections::HashSet;
use std::path::Path;

const LOCAL_UNIX_PREFIXES: &[&str] = &[
    "/Users/",
    "/home/",
    "/root/",
    "/tmp/",
    "/var/",
    "/private/",
    "/Volumes/",
    "/mnt/",
    "/opt/",
];

#[allow(clippy::too_many_arguments)]
pub(super) fn check_markdown_links(
    repo_root: &Path,
    canon_root: Option<&Path>,
    rel_doc: &str,
    line: &str,
    line_no: usize,
    ignore_patterns: &GlobSet,
    known_files: &HashSet<String>,
    known_dirs: &HashSet<String>,
    seen_on_line: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let masked = mask_inline_code_spans(line);
    let doc_dir = rel_doc.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for raw_dest in extract_markdown_destinations(&masked) {
        validate_destination(
            repo_root,
            canon_root,
            rel_doc,
            doc_dir,
            line_no,
            &raw_dest,
            ignore_patterns,
            known_files,
            known_dirs,
            seen_on_line,
            diags,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_destination(
    repo_root: &Path,
    canon_root: Option<&Path>,
    rel_doc: &str,
    doc_dir: &str,
    line_no: usize,
    raw_dest: &str,
    ignore_patterns: &GlobSet,
    known_files: &HashSet<String>,
    known_dirs: &HashSet<String>,
    seen_on_line: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let dest = raw_dest.trim();
    if dest.is_empty() || ignore_patterns.is_match(dest) {
        return;
    }
    if let Some(reason) = classify_local_path(dest) {
        emit_local_path_diag(rel_doc, line_no, dest, reason, seen_on_line, diags);
        return;
    }
    let Some(decoded) = extract_relative_doc_target(dest) else {
        return;
    };
    if ignore_patterns.is_match(&decoded) {
        return;
    }
    validate_relative_target(
        repo_root,
        canon_root,
        rel_doc,
        doc_dir,
        line_no,
        dest,
        &decoded,
        ignore_patterns,
        known_files,
        known_dirs,
        seen_on_line,
        diags,
    );
}

fn emit_local_path_diag(
    rel_doc: &str,
    line_no: usize,
    dest: &str,
    reason: &str,
    seen_on_line: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    if !seen_on_line.insert(format!("local:{dest}")) {
        return;
    }
    diags.push(
        Diagnostic::new(
            "docs/local-path-link",
            EngineKind::Docs,
            Severity::Error,
            rel_doc,
            line_no,
            format!("Markdown link '{dest}' points to a machine-local path ({reason})"),
        )
        .with_why("Machine-local links break for other readers and leak local filesystem paths.")
        .with_hint("Replace with a repository-relative path or a public URL."),
    );
}

fn extract_relative_doc_target(dest: &str) -> Option<String> {
    if dest.starts_with('#') || dest.starts_with('?') || dest.starts_with('/') || has_url_scheme(dest) {
        return None;
    }
    let before_hash = dest.split_once('#').map_or(dest, |(p, _)| p);
    let path_part = before_hash.split_once('?').map_or(before_hash, |(p, _)| p).trim();
    if path_part.is_empty() || contains_template_chars(path_part) {
        return None;
    }
    Some(percent_decode(path_part))
}

#[allow(clippy::too_many_arguments)]
fn validate_relative_target(
    repo_root: &Path,
    canon_root: Option<&Path>,
    rel_doc: &str,
    doc_dir: &str,
    line_no: usize,
    dest: &str,
    decoded: &str,
    ignore_patterns: &GlobSet,
    known_files: &HashSet<String>,
    known_dirs: &HashSet<String>,
    seen_on_line: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(resolved) = join_doc_rel_path(doc_dir, decoded) else {
        if seen_on_line.insert(format!("escape:{dest}")) {
            diags.push(
                Diagnostic::new(
                    "docs/broken-path",
                    EngineKind::Docs,
                    Severity::Error,
                    rel_doc,
                    line_no,
                    format!("Broken Markdown link '{dest}' (escapes repository root)"),
                )
                .with_why("Relative documentation links must resolve within the repository.")
                .with_hint("Fix the relative path or remove the broken link."),
            );
        }
        return;
    };
    if resolved.is_empty() || ignore_patterns.is_match(&resolved) || !seen_on_line.insert(resolved.clone()) {
        return;
    }
    if !path_exists(repo_root, canon_root, &resolved, known_files, known_dirs) {
        diags.push(
            Diagnostic::new(
                "docs/broken-path",
                EngineKind::Docs,
                Severity::Error,
                rel_doc,
                line_no,
                format!("Broken Markdown link '{dest}' (resolved '{resolved}')"),
            )
            .with_why("Broken links in docs, AGENTS.md, or skills mislead developers and agents.")
            .with_hint("Update or remove the broken link, or exclude archived docs under `docs.exclude`."),
        );
    }
}

fn classify_local_path(dest: &str) -> Option<&'static str> {
    if dest.len() >= 7 && dest[..7].eq_ignore_ascii_case("file://") {
        return Some("file:// URL");
    }
    let bytes = dest.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
    {
        return Some("Windows drive-absolute path");
    }
    if dest == "~" || dest.starts_with("~/") {
        return Some("home-relative ~ path");
    }
    if LOCAL_UNIX_PREFIXES.iter().any(|p| dest.starts_with(p)) {
        return Some("absolute local filesystem path");
    }
    None
}

fn has_url_scheme(dest: &str) -> bool {
    let Some((scheme, _)) = dest.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn contains_template_chars(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '*' | '?' | '<' | '>' | '{' | '}' | '$' | '|'))
}

fn mask_inline_code_spans(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let mut tick_len = 0;
        while i + tick_len < bytes.len() && bytes[i + tick_len] == b'`' {
            tick_len += 1;
        }
        let start = i + tick_len;
        let mut j = start;
        let mut close_end = None;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let mut close_len = 0;
                while j + close_len < bytes.len() && bytes[j + close_len] == b'`' {
                    close_len += 1;
                }
                if close_len == tick_len {
                    close_end = Some(j + close_len);
                    break;
                }
                j += close_len;
            } else {
                j += 1;
            }
        }
        if let Some(end) = close_end {
            out[i..end].fill(b' ');
            i = end;
        } else {
            i = start;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| line.to_string())
}

struct InlineDest {
    dest: String,
    next_pos: usize,
    angle_span: Option<(usize, usize)>,
}

fn extract_markdown_destinations(line: &str) -> Vec<String> {
    let mut dests = Vec::new();
    if let Some(ref_dest) = extract_reference_def_dest(line) {
        dests.push(ref_dest);
        return dests;
    }
    let bytes = line.as_bytes();
    let mut consumed_angles: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']'
            && bytes[i + 1] == b'('
            && !is_escaped(bytes, i)
            && has_matching_open_bracket(bytes, i)
        {
            if let Some(parsed) = parse_inline_dest(line, i + 2) {
                dests.push(parsed.dest);
                if let Some(span) = parsed.angle_span {
                    consumed_angles.push(span);
                }
                i = parsed.next_pos;
                continue;
            }
        }
        i += 1;
    }
    extract_local_autolinks(line, &consumed_angles, &mut dests);
    dests
}

fn is_escaped(bytes: &[u8], pos: usize) -> bool {
    let mut backslashes = 0usize;
    let mut k = pos;
    while k > 0 && bytes[k - 1] == b'\\' {
        backslashes += 1;
        k -= 1;
    }
    backslashes % 2 == 1
}

fn has_matching_open_bracket(bytes: &[u8], close_pos: usize) -> bool {
    let mut depth = 0usize;
    for k in (0..close_pos).rev() {
        if is_escaped(bytes, k) {
            continue;
        }
        match bytes[k] {
            b']' => depth += 1,
            b'[' if depth == 0 => return true,
            b'[' => depth -= 1,
            _ => {}
        }
    }
    false
}

fn extract_reference_def_dest(line: &str) -> Option<String> {
    let lead = line.bytes().take(4).take_while(|&b| b == b' ').count();
    if lead > 3 {
        return None;
    }
    let trimmed = &line[lead..];
    if !trimmed.starts_with('[') {
        return None;
    }
    let close = trimmed.find("]:")?;
    let label = &trimmed[1..close];
    if label.trim().is_empty() || label.starts_with('^') || label.contains('[') {
        return None;
    }
    let rest = trimmed[close + 2..].trim_start();
    if rest.is_empty() {
        return None;
    }
    let (dest, after) = if let Some(after_lt) = rest.strip_prefix('<') {
        let end = after_lt.find('>')?;
        (&after_lt[..end], &after_lt[end + 1..])
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        (&rest[..end], &rest[end..])
    };
    if !is_valid_optional_title_tail(after) {
        return None;
    }
    Some(dest.to_string())
}

fn is_valid_optional_title_tail(tail: &str) -> bool {
    let t = tail.trim();
    if t.is_empty() {
        return true;
    }
    let bytes = t.as_bytes();
    let close = match bytes[0] {
        b'"' => b'"',
        b'\'' => b'\'',
        b'(' => b')',
        _ => return false,
    };
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == close {
            return i + 1 == bytes.len();
        }
        i += 1;
    }
    false
}

fn parse_inline_dest(line: &str, start: usize) -> Option<InlineDest> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'<' {
        return parse_angle_inline_dest(line, i);
    }
    parse_bare_inline_dest(line, i)
}

fn parse_angle_inline_dest(line: &str, lt_pos: usize) -> Option<InlineDest> {
    let bytes = line.as_bytes();
    let mut j = lt_pos + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += 2;
            continue;
        }
        if bytes[j] == b'>' {
            let close = find_closing_paren(bytes, j + 1)?;
            return Some(InlineDest {
                dest: line[lt_pos + 1..j].to_string(),
                next_pos: close + 1,
                angle_span: Some((lt_pos, j + 1)),
            });
        }
        j += 1;
    }
    None
}

fn parse_bare_inline_dest(line: &str, dest_start: usize) -> Option<InlineDest> {
    let bytes = line.as_bytes();
    let mut i = dest_start;
    let mut depth = 0usize;
    let mut dest_end = None;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' if depth == 0 => {
                return Some(InlineDest {
                    dest: line[dest_start..i].to_string(),
                    next_pos: i + 1,
                    angle_span: None,
                });
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            b' ' | b'\t' if depth == 0 => {
                dest_end = Some(i);
                break;
            }
            _ => i += 1,
        }
    }
    let end = dest_end?;
    let close = find_closing_paren(bytes, end)?;
    if !is_valid_optional_title_tail(&line[end..close]) {
        return None;
    }
    Some(InlineDest {
        dest: line[dest_start..end].to_string(),
        next_pos: close + 1,
        angle_span: None,
    })
}

fn find_closing_paren(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' => quote = Some(bytes[i]),
            b')' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn extract_local_autolinks(line: &str, consumed: &[(usize, usize)], out: &mut Vec<String>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' || is_escaped(bytes, i) {
            i += 1;
            continue;
        }
        let Some(rel_end) = line[i + 1..].find('>') else {
            break;
        };
        let end = i + 1 + rel_end;
        let inner = &line[i + 1..end];
        if inner.contains('<') || inner.chars().any(char::is_whitespace) {
            i += 1;
            continue;
        }
        let already = consumed.iter().any(|&(s, e)| i >= s && end < e);
        if !already && classify_local_path(inner).is_some() {
            out.push(inner.to_string());
        }
        i = end + 1;
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn join_doc_rel_path(doc_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = doc_dir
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
