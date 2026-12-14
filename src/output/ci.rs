use crate::model::{CheckReport, Diagnostic, Severity};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt::Write;

fn escape_github_data(raw: &str) -> String {
    raw.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_prop(raw: &str) -> String {
    escape_github_data(raw)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

fn format_diag_body(d: &Diagnostic) -> String {
    let mut body = d.message.clone();
    if let Some(ref why) = d.why {
        body.push_str("\nwhy: ");
        body.push_str(why);
    }
    if let Some(ref hint) = d.hint {
        body.push_str("\nhint: ");
        body.push_str(hint);
    }
    body
}

fn encode_sarif_uri(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/');
        if keep {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub(super) fn render_check_github(report: &CheckReport) -> String {
    let mut out = String::new();
    for w in &report.warnings {
        let _ = writeln!(out, "::warning title=tea-guard::{}", escape_github_data(w));
    }
    for d in &report.diagnostics {
        let cmd = match d.severity {
            Severity::Error => "error",
            Severity::Warn => "warning",
            Severity::Info => "notice",
        };
        let mut props = Vec::new();
        if !d.file.is_empty() {
            props.push(format!("file={}", escape_github_prop(&d.file)));
            if d.line > 0 {
                props.push(format!("line={}", d.line));
            }
        }
        props.push(format!("title={}", escape_github_prop(&d.rule_id)));
        let msg = escape_github_data(&format_diag_body(d));
        let _ = writeln!(out, "::{cmd} {}::{msg}", props.join(","));
    }
    out
}

fn sarif_level(sev: Severity) -> &'static str {
    match sev {
        Severity::Error => "error",
        Severity::Warn => "warning",
        Severity::Info => "note",
    }
}

fn build_sarif_result(d: &Diagnostic, rule_index: usize) -> Value {
    let mut result = json!({
        "ruleId": d.rule_id,
        "ruleIndex": rule_index,
        "level": sarif_level(d.severity),
        "message": { "text": format_diag_body(d) }
    });
    if !d.fingerprint.is_empty() {
        result["partialFingerprints"] = json!({ "teaGuard/v1": d.fingerprint });
    }
    if !d.file.is_empty() {
        let mut phys = json!({
            "artifactLocation": {
                "uri": encode_sarif_uri(&d.file),
                "uriBaseId": "%SRCROOT%"
            }
        });
        if d.line > 0 {
            phys["region"] = json!({ "startLine": d.line });
        }
        result["locations"] = json!([{ "physicalLocation": phys }]);
    }
    result
}

pub(super) fn render_check_sarif(report: &CheckReport) -> String {
    let mut rule_levels: BTreeMap<&str, &str> = BTreeMap::new();
    for d in &report.diagnostics {
        rule_levels
            .entry(d.rule_id.as_str())
            .or_insert_with(|| sarif_level(d.severity));
    }

    let mut rule_indices: BTreeMap<&str, usize> = BTreeMap::new();
    let mut rules: Vec<Value> = Vec::with_capacity(rule_levels.len());
    for (idx, (id, level)) in rule_levels.into_iter().enumerate() {
        rule_indices.insert(id, idx);
        rules.push(json!({
            "id": id,
            "shortDescription": { "text": id },
            "defaultConfiguration": { "level": level }
        }));
    }

    let results: Vec<Value> = report
        .diagnostics
        .iter()
        .map(|d| {
            let idx = rule_indices.get(d.rule_id.as_str()).copied().unwrap_or(0);
            build_sarif_result(d, idx)
        })
        .collect();

    let notifications: Vec<Value> = report
        .warnings
        .iter()
        .map(|w| {
            json!({
                "level": "warning",
                "message": { "text": w }
            })
        })
        .collect();

    let mut invocation = json!({ "executionSuccessful": true });
    if !notifications.is_empty() {
        invocation["toolExecutionNotifications"] = Value::Array(notifications);
    }

    let doc = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "tea-guard",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/futuretea/tea-guard",
                    "rules": rules
                }
            },
            "invocations": [invocation],
            "results": results
        }]
    });

    let mut rendered = serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string());
    rendered.push('\n');
    rendered
}
