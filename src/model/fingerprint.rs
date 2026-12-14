use crate::model::Diagnostic;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write;

/// Compute a deterministic, line-number-independent diagnostic fingerprint (`tg1:<24 lowercase hex>`).
///
/// The first occurrence (`occurrence == 0`) hashes `(rule_id, file, anchor)` directly.
/// Duplicate identical findings in the same file receive distinct suffixes (`#<occurrence>`)
/// so suppressing one finding cannot silently suppress an identical sibling.
pub fn compute_fingerprint(
    rule_id: &str,
    file: &str,
    anchor: &str,
    occurrence: usize,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"tg1\0");
    hasher.update(rule_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(file.as_bytes());
    hasher.update(b"\0");
    hasher.update(anchor.as_bytes());
    if occurrence > 0 {
        hasher.update(b"\0#");
        hasher.update(occurrence.to_string().as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(4 + 24);
    out.push_str("tg1:");
    for b in &digest[..12] {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Normalize a source snippet into a stable fingerprint anchor (collapsed ASCII whitespace, capped at 200 chars).
pub fn normalize_snippet_anchor(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_ws = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
        if out.len() >= 200 {
            break;
        }
    }
    out
}

/// Validate `tg1:<24 lowercase hex>` fingerprint format.
pub fn is_valid_fingerprint(fp: &str) -> bool {
    let Some(hex) = fp.strip_prefix("tg1:") else {
        return false;
    };
    hex.len() == 24 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn diag_anchor(d: &Diagnostic) -> String {
    d.fingerprint_key
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&d.message)
        .to_string()
}

/// Populate `Diagnostic.fingerprint` for a deterministically sorted slice of diagnostics.
/// Diagnostics that already carry a pre-computed fingerprint are preserved untouched.
pub fn assign_fingerprints(diags: &mut [Diagnostic]) {
    let mut seen: HashMap<(String, String, String), usize> = HashMap::new();
    for d in diags.iter_mut() {
        if !d.fingerprint.is_empty() {
            continue;
        }
        let anchor = diag_anchor(d);
        let key = (d.rule_id.clone(), d.file.clone(), anchor);
        let occ = {
            let count = seen.entry(key.clone()).or_insert(0);
            let current = *count;
            *count += 1;
            current
        };
        d.fingerprint = compute_fingerprint(&key.0, &key.1, &key.2, occ);
    }
}

/// Assign file-wide fingerprints for a single file's findings while respecting diff boundaries.
///
/// Untouched findings (`in_diff == false`) consume occurrence indices `0..M` first so that newly
/// introduced duplicate siblings (`in_diff == true`) — whether inserted below OR above a legacy
/// baselined finding — receive fresh occurrence indices `>= M` and cannot silently reuse a legacy
/// baseline entry in `--diff` mode. In `--all` mode every entry has `in_diff == true`, matching
/// deterministic top-down line order.
pub fn assign_fingerprints_with_diff_priority(entries: &mut [(Diagnostic, bool)]) {
    entries.sort_by(|(a, a_diff), (b, b_diff)| {
        (a_diff, &a.file, a.line, &a.rule_id, &a.message, a.severity).cmp(&(
            b_diff,
            &b.file,
            b.line,
            &b.rule_id,
            &b.message,
            b.severity,
        ))
    });
    let mut seen: HashMap<(String, String, String), usize> = HashMap::new();
    for (d, _) in entries.iter_mut() {
        let anchor = diag_anchor(d);
        let key = (d.rule_id.clone(), d.file.clone(), anchor);
        let occ = {
            let count = seen.entry(key.clone()).or_insert(0);
            let current = *count;
            *count += 1;
            current
        };
        d.fingerprint = compute_fingerprint(&key.0, &key.1, &key.2, occ);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EngineKind, Severity};

    #[test]
    fn fingerprint_is_stable_across_line_shifts() {
        let mut a = vec![Diagnostic::new(
            "openapi/missing-operation-id",
            EngineKind::OpenApi,
            Severity::Error,
            "api/openapi.json",
            12,
            "GET /users is missing operationId",
        )];
        let mut b = vec![Diagnostic::new(
            "openapi/missing-operation-id",
            EngineKind::OpenApi,
            Severity::Error,
            "api/openapi.json",
            88,
            "GET /users is missing operationId",
        )];
        assign_fingerprints(&mut a);
        assign_fingerprints(&mut b);
        assert!(a[0].fingerprint.starts_with("tg1:"));
        assert_eq!(a[0].fingerprint.len(), 28);
        assert_eq!(a[0].fingerprint, b[0].fingerprint);
    }

    #[test]
    fn fingerprint_key_overrides_volatile_message_counts() {
        let mut a = vec![Diagnostic::new(
            "size/func-lines",
            EngineKind::Size,
            Severity::Error,
            "src/lib.rs",
            10,
            "Function 'run' has 90 lines (limit 80)",
        )
        .with_fingerprint_key("fn:run")];
        let mut b = vec![Diagnostic::new(
            "size/func-lines",
            EngineKind::Size,
            Severity::Error,
            "src/lib.rs",
            25,
            "Function 'run' has 95 lines (limit 80)",
        )
        .with_fingerprint_key("fn:run")];
        assign_fingerprints(&mut a);
        assign_fingerprints(&mut b);
        assert_eq!(a[0].fingerprint, b[0].fingerprint);
    }

    #[test]
    fn duplicate_identical_findings_receive_distinct_fingerprints() {
        let mut diags = vec![
            Diagnostic::new("pattern/no-todo", EngineKind::Pattern, Severity::Error, "src/a.rs", 2, "No TODO")
                .with_fingerprint_key("// TODO"),
            Diagnostic::new("pattern/no-todo", EngineKind::Pattern, Severity::Error, "src/a.rs", 9, "No TODO")
                .with_fingerprint_key("// TODO"),
        ];
        assign_fingerprints(&mut diags);
        assert_ne!(diags[0].fingerprint, diags[1].fingerprint);
    }

    #[test]
    fn normalize_snippet_collapses_whitespace_and_caps_length() {
        assert_eq!(
            normalize_snippet_anchor("  foo(\n\t  bar,   baz )  "),
            "foo( bar, baz )"
        );
        let long = "a".repeat(500);
        assert_eq!(normalize_snippet_anchor(&long).len(), 200);
    }
}
