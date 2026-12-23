/// Extension-aware source comment masker preserving byte offsets and `\n` line boundaries
/// so regex extraction over source files ignores commented-out symbols without shifting lines.
pub(super) fn mask_source_comments(rel: &str, src: &str) -> String {
    let style = comment_style_for(rel);
    if matches!(style, CommentStyle::None) {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = try_skip_string(bytes, i, style) {
            i = next;
            continue;
        }
        if let Some(next) = try_mask_comment(bytes, &mut out, i, style) {
            i = next;
            continue;
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| src.to_string())
}

#[derive(Clone, Copy)]
enum CommentStyle {
    Rust,
    Js,
    Go,
    Cpp,
    CStyle,
    Python,
    Hash,
    Sql,
    Lua,
    None,
}

fn comment_style_for(rel: &str) -> CommentStyle {
    let fname = rel.rsplit('/').next().unwrap_or(rel);
    if matches!(fname, "Makefile" | "Dockerfile") || fname.starts_with(".env") {
        return CommentStyle::Hash;
    }
    let ext = fname
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rs" => CommentStyle::Rust,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => CommentStyle::Js,
        "go" => CommentStyle::Go,
        "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" => CommentStyle::Cpp,
        "java" | "kt" | "kts" | "scala" | "swift" | "cs" | "php" | "css" | "scss" | "less" => {
            CommentStyle::CStyle
        }
        "py" => CommentStyle::Python,
        "rb" | "sh" | "bash" | "zsh" | "yml" | "yaml" | "toml" | "env" => CommentStyle::Hash,
        "sql" => CommentStyle::Sql,
        "lua" => CommentStyle::Lua,
        _ => CommentStyle::None,
    }
}

fn try_skip_string(bytes: &[u8], i: usize, style: CommentStyle) -> Option<usize> {
    match style {
        CommentStyle::Rust => skip_rust_string(bytes, i),
        CommentStyle::Js => skip_backtick_lang_string(bytes, i, true),
        CommentStyle::Go => skip_backtick_lang_string(bytes, i, false),
        CommentStyle::Cpp => skip_cpp_string(bytes, i),
        CommentStyle::CStyle => skip_cstyle_string(bytes, i),
        CommentStyle::Python => skip_python_string(bytes, i),
        CommentStyle::Hash => skip_hash_lang_string(bytes, i),
        CommentStyle::Sql | CommentStyle::Lua => skip_simple_quoted(bytes, i),
        CommentStyle::None => None,
    }
}

fn skip_rust_string(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes[i] {
        b'r' | b'b' | b'c' => try_skip_rust_raw_string(bytes, i),
        b'"' => Some(skip_quoted(bytes, i, b'"', true, true)),
        b'\'' => try_skip_char_literal(bytes, i),
        _ => None,
    }
}

fn skip_backtick_lang_string(bytes: &[u8], i: usize, backtick_escapes: bool) -> Option<usize> {
    match bytes[i] {
        b'"' | b'\'' => Some(skip_quoted(bytes, i, bytes[i], true, false)),
        b'`' => Some(skip_quoted(bytes, i, b'`', backtick_escapes, true)),
        _ => None,
    }
}

fn skip_cpp_string(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes[i] {
        b'"' => Some(skip_quoted(bytes, i, b'"', true, false)),
        b'\'' if is_cpp_digit_sep(bytes, i) => Some(i + 1),
        b'\'' => try_skip_char_literal(bytes, i),
        _ => None,
    }
}

fn skip_cstyle_string(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes[i] {
        b'"' => Some(skip_quoted(bytes, i, b'"', true, false)),
        b'\'' => try_skip_char_literal(bytes, i),
        _ => None,
    }
}

fn skip_python_string(bytes: &[u8], i: usize) -> Option<usize> {
    let b = bytes[i];
    if matches!(bytes.get(i..i + 3), Some(b"\"\"\"" | b"'''")) {
        return Some(skip_triple_quote(bytes, i, b));
    }
    (b == b'"' || b == b'\'').then(|| skip_quoted(bytes, i, b, true, false))
}

fn skip_hash_lang_string(bytes: &[u8], i: usize) -> Option<usize> {
    let b = bytes[i];
    ((b == b'"' || b == b'\'') && is_token_start(bytes, i))
        .then(|| skip_quoted(bytes, i, b, b == b'"', false))
}

fn skip_simple_quoted(bytes: &[u8], i: usize) -> Option<usize> {
    let b = bytes[i];
    (b == b'"' || b == b'\'').then(|| skip_quoted(bytes, i, b, true, false))
}

fn is_token_start(bytes: &[u8], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    matches!(
        bytes[i - 1],
        b' ' | b'\t' | b'\n' | b'\r' | b':' | b'=' | b',' | b'[' | b'(' | b'{'
    )
}

fn is_cpp_digit_sep(bytes: &[u8], i: usize) -> bool {
    i > 0
        && i + 1 < bytes.len()
        && bytes[i - 1].is_ascii_hexdigit()
        && bytes[i + 1].is_ascii_hexdigit()
}

fn try_skip_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        return None;
    }
    let r_pos = match bytes[start] {
        b'r' => start,
        b'b' | b'c' if bytes.get(start + 1) == Some(&b'r') => start + 1,
        _ => return None,
    };
    let mut j = r_pos + 1;
    let mut hashes = 0usize;
    while j < bytes.len() && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut k = 0;
            while k < hashes && bytes.get(j + 1 + k) == Some(&b'#') {
                k += 1;
            }
            if k == hashes {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    Some(bytes.len())
}

/// Match only valid single-character or escaped character literals (`'x'`, `'\n'`, `'\x7f'`,
/// `'\u{1F600}'`) so Rust lifetimes (`'a`) near apostrophes or quotes never consume comments.
fn try_skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let next = *bytes.get(start + 1)?;
    if next == b'\n' || next == b'\r' || next == b'\'' {
        return None;
    }
    if next == b'\\' {
        let esc = *bytes.get(start + 2)?;
        if esc == b'u' && bytes.get(start + 3) == Some(&b'{') {
            let mut j = start + 4;
            let limit = (start + 12).min(bytes.len());
            while j < limit && (bytes[j].is_ascii_hexdigit() || bytes[j] == b'_') {
                j += 1;
            }
            return (bytes.get(j) == Some(&b'}') && bytes.get(j + 1) == Some(&b'\''))
                .then_some(j + 2);
        }
        if esc == b'x' {
            return (bytes.get(start + 3).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(start + 4).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(start + 5) == Some(&b'\''))
            .then_some(start + 6);
        }
        return (bytes.get(start + 3) == Some(&b'\'')).then_some(start + 4);
    }
    let ch = std::str::from_utf8(&bytes[start + 1..]).ok()?.chars().next()?;
    let close = start + 1 + ch.len_utf8();
    (bytes.get(close) == Some(&b'\'')).then_some(close + 1)
}

fn skip_quoted(bytes: &[u8], start: usize, quote: u8, escape_bs: bool, allow_nl: bool) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if !allow_nl && bytes[i] == b'\n' {
            return i;
        }
        if escape_bs && bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_triple_quote(bytes: &[u8], start: usize, quote: u8) -> usize {
    let needle = [quote, quote, quote];
    let mut i = start + 3;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes.get(i..i + 3) == Some(&needle) {
            return i + 3;
        }
        i += 1;
    }
    bytes.len()
}

fn try_mask_comment(bytes: &[u8], out: &mut [u8], i: usize, style: CommentStyle) -> Option<usize> {
    if matches!(style, CommentStyle::Lua) && bytes.get(i..i + 3) == Some(b"--[") {
        if let Some(end) = mask_lua_block_comment(bytes, out, i) {
            return Some(end);
        }
    }
    let is_line = match style {
        CommentStyle::Rust | CommentStyle::Js | CommentStyle::Go | CommentStyle::Cpp | CommentStyle::CStyle => {
            bytes.get(i..i + 2) == Some(b"//")
        }
        CommentStyle::Python | CommentStyle::Hash => bytes[i] == b'#',
        CommentStyle::Sql | CommentStyle::Lua => bytes.get(i..i + 2) == Some(b"--"),
        CommentStyle::None => false,
    };
    if is_line {
        let mut j = i;
        while j < bytes.len() && bytes[j] != b'\n' {
            out[j] = b' ';
            j += 1;
        }
        return Some(j);
    }
    let is_block = matches!(
        style,
        CommentStyle::Rust | CommentStyle::Js | CommentStyle::Go | CommentStyle::Cpp | CommentStyle::CStyle | CommentStyle::Sql
    ) && bytes.get(i..i + 2) == Some(b"/*");
    if is_block {
        return Some(mask_c_block_comment(
            bytes,
            out,
            i,
            matches!(style, CommentStyle::Rust),
        ));
    }
    None
}

fn mask_c_block_comment(bytes: &[u8], out: &mut [u8], start: usize, nested: bool) -> usize {
    let mut j = start + 2;
    out[start] = b' ';
    out[start + 1] = b' ';
    let mut depth = 1usize;
    while j < bytes.len() {
        if nested && bytes.get(j..j + 2) == Some(b"/*") {
            out[j] = b' ';
            out[j + 1] = b' ';
            depth += 1;
            j += 2;
            continue;
        }
        if bytes.get(j..j + 2) == Some(b"*/") {
            out[j] = b' ';
            out[j + 1] = b' ';
            j += 2;
            depth -= 1;
            if depth == 0 {
                return j;
            }
            continue;
        }
        if bytes[j] != b'\n' {
            out[j] = b' ';
        }
        j += 1;
    }
    bytes.len()
}

fn mask_lua_block_comment(bytes: &[u8], out: &mut [u8], start: usize) -> Option<usize> {
    let mut j = start + 3;
    let mut eqs = 0usize;
    while j < bytes.len() && bytes[j] == b'=' {
        eqs += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'[') {
        return None;
    }
    j += 1;
    for slot in &mut out[start..j] {
        *slot = b' ';
    }
    while j < bytes.len() {
        if bytes[j] == b']' {
            let mut k = 0;
            while k < eqs && bytes.get(j + 1 + k) == Some(&b'=') {
                k += 1;
            }
            if k == eqs && bytes.get(j + 1 + eqs) == Some(&b']') {
                let end = j + 2 + eqs;
                for slot in &mut out[j..end] {
                    *slot = b' ';
                }
                return Some(end);
            }
        }
        if bytes[j] != b'\n' {
            out[j] = b' ';
        }
        j += 1;
    }
    Some(bytes.len())
}
