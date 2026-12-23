use crate::model::AppError;
use regex::Regex;
use std::collections::HashMap;

pub(super) fn match_first_when(regexes: &[Regex], path: &str) -> Option<HashMap<String, String>> {
    for re in regexes {
        if let Some(caps) = re.captures(path) {
            let mut map = HashMap::new();
            for name in re.capture_names().flatten() {
                map.insert(
                    name.to_string(),
                    caps.name(name).map_or("", |m| m.as_str()).to_string(),
                );
            }
            return Some(map);
        }
    }
    None
}

pub(super) fn compile_when_template(pat: &str, rule_id: &str) -> Result<Regex, AppError> {
    let body = compile_glob_fragment(pat, true);
    Regex::new(&format!("^{body}$")).map_err(|e| {
        AppError::Config(format!(
            "failed to compile template '{pat}' in co_change '{rule_id}': {e}"
        ))
    })
}

fn compile_glob_fragment(pat: &str, allow_captures: bool) -> String {
    let mut re = String::with_capacity(pat.len() * 2);
    let bytes = pat.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((seg_re, next_i)) = parse_when_token(pat, i, allow_captures) {
            re.push_str(&seg_re);
            i = next_i;
            continue;
        }
        let ch = pat[i..].chars().next().unwrap();
        re.push_str(&regex::escape(&ch.to_string()));
        i += ch.len_utf8();
    }
    re
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn parse_when_token(pat: &str, i: usize, allow_captures: bool) -> Option<(String, usize)> {
    let rest = &pat[i..];
    if let Some(after) = rest.strip_prefix('\\') {
        if let Some(ch) = after.chars().next() {
            return Some((regex::escape(&ch.to_string()), i + 1 + ch.len_utf8()));
        }
    }
    if allow_captures {
        if let Some(hit) = parse_placeholder_token(rest, i) {
            return Some(hit);
        }
    }
    if let Some(after) = rest.strip_prefix('{') {
        if let Some(end) = find_matching_brace(after) {
            let inner = &after[..end];
            if inner.contains(',') {
                let alts: Vec<String> = split_top_level_commas(inner)
                    .into_iter()
                    .map(|alt| compile_glob_fragment(alt, false))
                    .collect();
                return Some((format!("(?:{})", alts.join("|")), i + end + 2));
            }
        }
    }
    if rest.starts_with('[') {
        if let Some((cls_re, len)) = parse_glob_char_class(rest) {
            return Some((cls_re, i + len));
        }
    }
    if rest.starts_with("/**/") {
        return Some(("(?:/.*)?/".into(), i + 4));
    }
    if rest.starts_with("**/") {
        return Some(("(?:.*/)?".into(), i + 3));
    }
    if rest.starts_with("**") {
        return Some((".*".into(), i + 2));
    }
    if rest.starts_with('*') {
        return Some(("[^/]*".into(), i + 1));
    }
    if rest.starts_with('?') {
        return Some(("[^/]".into(), i + 1));
    }
    None
}

fn parse_placeholder_token(rest: &str, i: usize) -> Option<(String, usize)> {
    if let Some(after) = rest.strip_prefix("/{**") {
        if let Some(end) = after.find('}') {
            let name = &after[..end];
            if !name.contains(',') && is_valid_ident(name) {
                if after[end + 1..].starts_with('/') {
                    return Some((format!("(?:/(?P<{name}>.*?))?/"), i + 4 + end + 2));
                }
                return Some((format!("(?:/(?P<{name}>.*))?"), i + 4 + end + 1));
            }
        }
    }
    if let Some(after) = rest.strip_prefix("{**") {
        if let Some(end) = after.find('}') {
            let name = &after[..end];
            if !name.contains(',') && is_valid_ident(name) {
                if after[end + 1..].starts_with('/') {
                    return Some((format!("(?:(?P<{name}>.*?)/)?"), i + 3 + end + 2));
                }
                return Some((format!("(?P<{name}>.*)"), i + 3 + end + 1));
            }
        }
    }
    if let Some(after) = rest.strip_prefix('{') {
        if let Some(end) = after.find('}') {
            let inner = &after[..end];
            if !inner.contains(',') && is_valid_ident(inner) {
                return Some((format!("(?P<{inner}>[^/]+)"), i + end + 2));
            }
        }
    }
    None
}

fn find_matching_brace(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(idx),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth) = (0usize, 0usize);
    for (idx, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn parse_glob_char_class(rest: &str) -> Option<(String, usize)> {
    let bytes = rest.as_bytes();
    let mut i = 1;
    let negated = bytes.get(i).is_some_and(|&b| b == b'!' || b == b'^');
    if negated {
        i += 1;
    }
    let body_start = i;
    if bytes.get(i) == Some(&b']') {
        i += 1;
    }
    while i < bytes.len() && bytes[i] != b']' {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let body = &rest[body_start..i];
    let mut escaped = String::with_capacity(body.len());
    for ch in body.chars() {
        if matches!(ch, '\\' | '[' | ']') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    let prefix = if negated { "[^/" } else { "[" };
    Some((format!("{prefix}{escaped}]"), i + 1))
}

pub(super) fn expand_require_template(
    pat: &str,
    captures: &HashMap<String, String>,
) -> (String, String) {
    let raw_display = replace_template_vars(pat, captures, false);
    let raw_glob = replace_template_vars(pat, captures, true);
    (clean_expanded_path(raw_display), clean_expanded_path(raw_glob))
}

fn replace_template_vars(
    pat: &str,
    captures: &HashMap<String, String>,
    escape_glob: bool,
) -> String {
    let bytes = pat.as_bytes();
    let mut out = String::with_capacity(pat.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel_end) = pat[i + 1..].find('}') {
                let inner = &pat[i + 1..i + 1 + rel_end];
                let key = inner.strip_prefix("**").unwrap_or(inner);
                if !inner.contains(',') && is_valid_ident(key) {
                    if let Some(val) = captures.get(key) {
                        if escape_glob {
                            out.push_str(&escape_glob_literal(val));
                        } else {
                            out.push_str(val);
                        }
                        i += rel_end + 2;
                        continue;
                    }
                }
            }
        }
        let ch = pat[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn clean_expanded_path(mut path: String) -> String {
    while path.contains("//") {
        path = path.replace("//", "/");
    }
    path.trim_matches('/').to_string()
}

fn escape_glob_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '*' | '?' | '[' | ']' | '{' | '}' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
