use crate::model::{Diagnostic, EngineKind, Severity};

struct StarRun {
    start: usize,
    end: usize,
    prev: Option<char>,
    next: Option<char>,
}

/// Check a non-fenced, non-frontmatter Markdown line for closing `**` / `***` bold delimiters
/// that fail CommonMark §6.2 right-flanking rules (preceded by non-opening punctuation/symbol
/// and immediately followed by non-whitespace, non-punctuation text such as a CJK character
/// or Hangul particle), causing literal `**` asterisks to render in docs.
pub(super) fn check_unrendered_bold(
    rel_doc: &str,
    line: &str,
    line_no: usize,
    diags: &mut Vec<Diagnostic>,
) {
    if !line.contains("**") {
        return;
    }
    let masked = mask_inline_code_interior(line);
    if !masked.contains("**") {
        return;
    }
    let chars: Vec<(usize, char)> = masked.char_indices().collect();
    let runs = collect_star_runs(&chars);
    let mut open_idx: Option<usize> = None;

    for (idx, run) in runs.iter().enumerate() {
        let next_run = runs.get(idx + 1);
        process_bold_run(rel_doc, line, line_no, &masked, &chars, run, next_run, &mut open_idx, diags);
    }
}

fn collect_star_runs(chars: &[(usize, char)]) -> Vec<StarRun> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].1 != '*' {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].1 == '*' {
            i += 1;
        }
        let len = i - start;
        if (len != 2 && len != 3) || is_escaped_backslash(chars, start) {
            continue;
        }
        let prev = start.checked_sub(1).map(|k| chars[k].1);
        let next = chars.get(i).map(|&(_, c)| c);
        if is_non_bold_operator(prev, next) {
            continue;
        }
        runs.push(StarRun { start, end: i, prev, next });
    }
    runs
}

fn is_non_bold_operator(prev: Option<char>, next: Option<char>) -> bool {
    (prev == Some('/') && next == Some('/'))
        || (prev.is_some_and(|c| c.is_ascii_digit()) && next.is_some_and(|c| c.is_ascii_digit()))
}

#[allow(clippy::too_many_arguments)]
fn process_bold_run(
    rel_doc: &str,
    line: &str,
    line_no: usize,
    masked: &str,
    chars: &[(usize, char)],
    run: &StarRun,
    next_run: Option<&StarRun>,
    open_idx: &mut Option<usize>,
    diags: &mut Vec<Diagnostic>,
) {
    let can_open = is_left_flanking(run.prev, run.next)
        || (run.next == Some('`') && !run.prev.is_none_or(char::is_whitespace));
    if open_idx.is_none() {
        if can_open {
            *open_idx = Some(run.start);
        }
        return;
    }
    if is_right_flanking(run.prev, run.next) {
        *open_idx = None;
        return;
    }
    if run.prev.is_none_or(|p| p.is_whitespace() || is_opening_delimiter(p)) {
        if can_open {
            *open_idx = Some(run.start);
        }
        return;
    }
    if is_closing_punct_before_text(run.prev, run.next) {
        let opens_valid_span = is_left_flanking(run.prev, run.next)
            && next_run.is_some_and(|nr| is_right_flanking(nr.prev, nr.next));
        if opens_valid_span {
            *open_idx = Some(run.start);
            return;
        }
        let start_byte = chars[open_idx.unwrap()].0;
        let end_byte = chars.get(run.end).map_or(masked.len(), |&(b, _)| b);
        let snippet = line.get(start_byte..end_byte).unwrap_or("**");
        emit_bold_diag(rel_doc, line_no, snippet, diags);
        *open_idx = None;
    }
}

fn emit_bold_diag(rel_doc: &str, line_no: usize, snippet: &str, diags: &mut Vec<Diagnostic>) {
    diags.push(
        Diagnostic::new(
            "docs/unrendered-bold",
            EngineKind::Docs,
            Severity::Error,
            rel_doc,
            line_no,
            format!(
                "Unrendered CommonMark bold closing delimiter in '{snippet}': closing `**` after punctuation cannot run directly into text"
            ),
        )
        .with_why(
            "CommonMark requires a closing `**` after punctuation to be followed by whitespace or punctuation; otherwise `**` renders literally.",
        )
        .with_hint(
            "Move the punctuation outside `**...**` or insert a space after the closing `**`.",
        ),
    );
}

/// Replace only the interior bytes of inline code spans (preserving the outer backticks and
/// byte length) so `*` inside code is ignored while `` **`code`**text `` still sees backtick
/// punctuation immediately adjacent to `**`.
fn mask_inline_code_interior(line: &str) -> String {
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
        let body_start = i + tick_len;
        let mut j = body_start;
        let mut closed = None;
        while j < bytes.len() {
            if bytes[j] != b'`' {
                j += 1;
                continue;
            }
            let mut run = 0;
            while j + run < bytes.len() && bytes[j + run] == b'`' {
                run += 1;
            }
            if run == tick_len {
                closed = Some(j);
                break;
            }
            j += run;
        }
        if let Some(body_end) = closed {
            out[body_start..body_end].fill(b'x');
            i = body_end + tick_len;
        } else {
            i = body_start;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| line.to_string())
}

fn is_escaped_backslash(chars: &[(usize, char)], pos: usize) -> bool {
    let mut count = 0usize;
    let mut k = pos;
    while k > 0 && chars[k - 1].1 == '\\' {
        count += 1;
        k -= 1;
    }
    count % 2 == 1
}

fn is_left_flanking(prev: Option<char>, next: Option<char>) -> bool {
    let Some(n) = next else { return false };
    if n.is_whitespace() {
        return false;
    }
    !is_cm_punct_or_symbol(n) || prev.is_none_or(|p| p.is_whitespace() || is_cm_punct_or_symbol(p))
}

fn is_right_flanking(prev: Option<char>, next: Option<char>) -> bool {
    let Some(p) = prev else { return false };
    if p.is_whitespace() {
        return false;
    }
    !is_cm_punct_or_symbol(p) || next.is_none_or(|n| n.is_whitespace() || is_cm_punct_or_symbol(n))
}

fn is_opening_delimiter(c: char) -> bool {
    matches!(
        c,
        '(' | '[' | '{' | '<' | '/' | '\\' | '|' | '（' | '【' | '「' | '『' | '《' | '〈' | '“' | '‘'
    )
}

fn is_closing_punct_before_text(prev: Option<char>, next: Option<char>) -> bool {
    prev.is_some_and(|p| is_cm_punct_or_symbol(p) && !is_opening_delimiter(p))
        && next.is_some_and(|n| !n.is_whitespace() && !is_cm_punct_or_symbol(n))
}

fn is_cm_punct_or_symbol(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    let u = c as u32;
    matches!(
        u,
        0x00A1..=0x00BF
            | 0x2010..=0x2027
            | 0x2030..=0x205E
            | 0x20A0..=0x20CF
            | 0x2190..=0x27BF
            | 0x3001..=0x303F
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6B
            | 0xFF01..=0xFF0F
            | 0xFF1A..=0xFF20
            | 0xFF3B..=0xFF40
            | 0xFF5B..=0xFF65
    )
}
