/// Extract all `Lcom/acme/Foo;` object type FQNs from JVMS §4.3 descriptors and §4.7.9.1 generic
/// signatures without being fooled by `'L'` inside type-parameter declarations (`<VALUE:...>`) or
/// type-variable usages (`TVALUE;`).
pub(crate) fn extract_descriptor_types(desc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = desc.as_bytes();
    let mut i = 0;

    if bytes.first() == Some(&b'<') {
        i = scan_formal_type_params(desc, bytes, 1, &mut out);
    }
    scan_type_tokens(desc, bytes, i, bytes.len(), &mut out);
    out
}

fn scan_formal_type_params(desc: &str, bytes: &[u8], mut i: usize, out: &mut Vec<String>) -> usize {
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'>' => {
                depth -= 1;
                i += 1;
            }
            b':' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b':' {
                    i += 1;
                }
                if i < bytes.len() && !matches!(bytes[i], b':' | b'>') {
                    i = parse_single_ref_type(desc, bytes, i, out);
                }
            }
            _ => {
                while i < bytes.len() && !matches!(bytes[i], b':' | b'>') {
                    i += 1;
                }
            }
        }
    }
    i
}

fn scan_type_tokens(desc: &str, bytes: &[u8], mut i: usize, end: usize, out: &mut Vec<String>) {
    while i < end {
        match bytes[i] {
            b'L' => i = parse_class_type_sig(desc, bytes, i, out),
            b'T' => {
                i += 1;
                while i < end && bytes[i] != b';' {
                    i += 1;
                }
                i = (i + 1).min(end);
            }
            _ => i += 1,
        }
    }
}

fn parse_single_ref_type(desc: &str, bytes: &[u8], mut i: usize, out: &mut Vec<String>) -> usize {
    while i < bytes.len() && bytes[i] == b'[' {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'L') => parse_class_type_sig(desc, bytes, i, out),
        Some(b'T') => {
            i += 1;
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
            (i + 1).min(bytes.len())
        }
        _ => (i + 1).min(bytes.len()),
    }
}

fn parse_class_type_sig(desc: &str, bytes: &[u8], mut i: usize, out: &mut Vec<String>) -> usize {
    let start = i + 1;
    i = start;
    while i < bytes.len() && !matches!(bytes[i], b';' | b'<') {
        i += 1;
    }
    if i > start {
        let raw = &desc[start..i];
        if raw.contains('/') || raw.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            out.push(raw.replace('/', "."));
        }
    }
    while i < bytes.len() {
        match bytes[i] {
            b';' => return i + 1,
            b'<' => i = scan_type_arguments(desc, bytes, i + 1, out),
            b'.' => i = skip_inner_segment(bytes, i + 1),
            _ => i += 1,
        }
    }
    i
}

fn scan_type_arguments(desc: &str, bytes: &[u8], start: usize, out: &mut Vec<String>) -> usize {
    let mut i = start;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'<' => depth += 1,
            b'>' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    scan_type_tokens(desc, bytes, start, i.saturating_sub(1), out);
    i
}

fn skip_inner_segment(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && !matches!(bytes[i], b';' | b'<' | b'.') {
        i += 1;
    }
    i
}
