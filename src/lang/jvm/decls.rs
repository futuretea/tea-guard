use std::collections::BTreeMap;

const JVM_DECL_MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "open",
    "final",
    "abstract",
    "sealed",
    "non-sealed",
    "static",
    "strictfp",
    "data",
    "value",
    "inline",
    "case",
    "implicit",
    "lazy",
    "override",
    "expect",
    "actual",
    "suspend",
    "tailrec",
    "operator",
    "infix",
];

const JVM_DECL_KEYWORDS: &[&str] = &[
    "class",
    "interface",
    "@interface",
    "record",
    "object",
    "trait",
    "enum",
    "fun",
    "def",
];

pub(super) fn index_jvm_declarations(
    rel_path: &str,
    pkg: Option<&str>,
    content: &str,
    out: &mut BTreeMap<String, String>,
    same_pkg: &mut BTreeMap<String, BTreeMap<String, Vec<String>>>,
) {
    let mut brace_depth = 0usize;
    let mut in_block_comment = false;
    let mut in_text_block = false;

    for raw_line in content.lines() {
        let cleaned = strip_comments_and_text_blocks(
            raw_line,
            &mut in_block_comment,
            &mut in_text_block,
        );
        let trimmed = cleaned.trim();
        if brace_depth == 0 && !trimmed.is_empty() {
            if let Some((kind, name)) = parse_jvm_decl_name(trimmed) {
                register_jvm_decl(rel_path, pkg, kind, name, out, same_pkg);
            }
        }
        update_brace_depth(&cleaned, &mut brace_depth);
    }
}

fn register_jvm_decl(
    rel_path: &str,
    pkg: Option<&str>,
    kind: &str,
    name: String,
    out: &mut BTreeMap<String, String>,
    same_pkg: &mut BTreeMap<String, BTreeMap<String, Vec<String>>>,
) {
    let fqn = match pkg {
        Some(p) => format!("{p}.{name}"),
        None => name.clone(),
    };
    out.entry(fqn).or_insert_with(|| rel_path.to_string());
    if let Some(p) = pkg {
        if !matches!(kind, "fun" | "def") {
            let list = same_pkg
                .entry(p.to_string())
                .or_default()
                .entry(name)
                .or_default();
            if !list.iter().any(|existing| existing == rel_path) {
                list.push(rel_path.to_string());
            }
        }
    }
}

fn strip_comments_and_text_blocks(
    line: &str,
    in_block_comment: &mut bool,
    in_text_block: &mut bool,
) -> String {
    let bytes = line.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut in_str = false;
    let mut in_char = false;
    let mut i = 0;
    while i < bytes.len() {
        if *in_text_block {
            i = advance_in_delimited(bytes, i, b"\"\"\"", in_text_block);
        } else if *in_block_comment {
            i = advance_in_delimited(bytes, i, b"*/", in_block_comment);
        } else if in_str || in_char {
            i = copy_quoted_byte(bytes, i, &mut in_str, &mut in_char, &mut out);
        } else if bytes[i..].starts_with(b"\"\"\"") {
            *in_text_block = true;
            i += 3;
        } else if bytes[i..].starts_with(b"//") {
            break;
        } else if bytes[i..].starts_with(b"/*") {
            *in_block_comment = true;
            i += 2;
        } else {
            if bytes[i] == b'"' {
                in_str = true;
            } else if bytes[i] == b'\'' {
                in_char = true;
            }
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn copy_quoted_byte(
    bytes: &[u8],
    i: usize,
    in_str: &mut bool,
    in_char: &mut bool,
    out: &mut Vec<u8>,
) -> usize {
    let b = bytes[i];
    out.push(b);
    if b == b'\\' && i + 1 < bytes.len() {
        out.push(bytes[i + 1]);
        return i + 2;
    }
    if *in_str && b == b'"' {
        *in_str = false;
    } else if *in_char && b == b'\'' {
        *in_char = false;
    }
    i + 1
}

fn advance_in_delimited(bytes: &[u8], i: usize, close: &[u8], state: &mut bool) -> usize {
    if bytes[i..].starts_with(close) {
        *state = false;
        i + close.len()
    } else {
        i + 1
    }
}

fn update_brace_depth(line: &str, depth: &mut usize) {
    let mut in_str = false;
    let mut in_char = false;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_str {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        if in_char {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                in_char = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '\'' => in_char = true,
            '{' => *depth += 1,
            '}' => *depth = depth.saturating_sub(1),
            _ => {}
        }
    }
}

fn skip_leading_annotations(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if !s.starts_with('@') || s.starts_with("@interface") {
            return s;
        }
        let rest = &s[1..];
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$')))
            .unwrap_or(rest.len());
        s = rest[name_len..].trim_start();
        if s.starts_with('(') {
            s = skip_balanced_parens(s);
        }
    }
}

fn skip_balanced_parens(s: &str) -> &str {
    let mut paren = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => paren += 1,
            ')' => {
                paren = paren.saturating_sub(1);
                if paren == 0 {
                    return &s[idx + 1..];
                }
            }
            _ => {}
        }
    }
    ""
}

fn parse_jvm_decl_name(trimmed: &str) -> Option<(&'static str, String)> {
    let cleaned = skip_leading_annotations(trimmed);
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        if let Some(&k) = JVM_DECL_KEYWORDS.iter().find(|&&kw| kw == tok) {
            let mut next = idx + 1;
            if k == "enum" && tokens.get(next) == Some(&"class") {
                next += 1;
            }
            let raw = tokens.get(next)?;
            let name: String = raw
                .trim_start_matches('<')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            return (!name.is_empty()).then_some((k, name));
        }
        if !JVM_DECL_MODIFIERS.contains(&tok) {
            return None;
        }
    }
    None
}
