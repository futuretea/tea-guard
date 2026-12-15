mod ci;
mod radar;
mod thermal;

pub use radar::render_radar;
pub use thermal::render_radar_html;

use crate::cli::CheckOutputFormat;
use crate::model::{CheckReport, Severity, UnresolvedImport};
use std::fmt::Write;

pub fn render_check(
    report: &CheckReport,
    format: CheckOutputFormat,
    verbose: bool,
    unresolved: &[UnresolvedImport],
) -> String {
    match format {
        CheckOutputFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        CheckOutputFormat::Agent => render_check_agent(report, verbose, unresolved),
        CheckOutputFormat::Human => render_check_human(report, verbose, unresolved),
        CheckOutputFormat::Github => ci::render_check_github(report),
        CheckOutputFormat::Sarif => ci::render_check_sarif(report),
    }
}

fn render_check_agent(
    report: &CheckReport,
    verbose: bool,
    unresolved: &[UnresolvedImport],
) -> String {
    let mut out = String::new();
    for w in &report.warnings {
        let _ = writeln!(out, "WARN meta/runtime | {w}");
    }
    for d in &report.diagnostics {
        let sev = match d.severity {
            Severity::Error => "ERROR",
            Severity::Warn => "WARN",
            Severity::Info => "INFO",
        };
        let loc = if d.line > 0 {
            format!("{}:{}", d.file, d.line)
        } else {
            d.file.clone()
        };
        let _ = writeln!(out, "{sev} {} {} | {}", d.rule_id, loc, d.message);
        if let Some(ref why) = d.why {
            let _ = writeln!(out, "  why: {why}");
        }
        if let Some(ref hint) = d.hint {
            let _ = writeln!(out, "  hint: {hint}");
        }
        if verbose && !d.fingerprint.is_empty() {
            let _ = writeln!(out, "  fingerprint: {}", d.fingerprint);
        }
    }
    if verbose && !unresolved.is_empty() {
        for u in unresolved {
            let _ = writeln!(
                out,
                "INFO lang/unresolved {}:{} | '{}' ({})",
                u.file, u.line, u.specifier, u.reason
            );
        }
    }
    let errors = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    let warns = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warn)
        .count();
    let scope_suffix = if report.scope.is_empty() {
        String::new()
    } else {
        format!(" scope={}", report.scope.join(","))
    };
    let _ = writeln!(
        out,
        "SUMMARY mode={} scanned={} errors={} warnings={} suppressed={} unresolved={} exit={}{}",
        report.mode,
        report.scanned_files,
        errors,
        warns,
        report.suppressed_count,
        report.unresolved_import_count,
        report.exit_code,
        scope_suffix
    );
    out
}

fn render_check_human(
    report: &CheckReport,
    verbose: bool,
    unresolved: &[UnresolvedImport],
) -> String {
    let mut out = String::new();
    for w in &report.warnings {
        let _ = writeln!(out, "note: {w}");
    }
    if report.diagnostics.is_empty() {
        let _ = writeln!(
            out,
            "tea-guard: OK ({} files scanned, mode: {}, {} suppressed)",
            report.scanned_files, report.mode, report.suppressed_count
        );
    } else {
        for d in &report.diagnostics {
            let loc = if d.line > 0 {
                format!("{}:{}", d.file, d.line)
            } else {
                d.file.clone()
            };
            let _ = writeln!(out, "[{}] {} ({})", d.severity, d.rule_id, loc);
            let _ = writeln!(out, "  {}", d.message);
            if let Some(ref why) = d.why {
                let _ = writeln!(out, "  why:  {why}");
            }
            if let Some(ref hint) = d.hint {
                let _ = writeln!(out, "  hint: {hint}");
            }
            if verbose && !d.fingerprint.is_empty() {
                let _ = writeln!(out, "  fingerprint: {}", d.fingerprint);
            }
        }
        let errors = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        let warns = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warn)
            .count();
        let _ = writeln!(
            out,
            "\ntea-guard: {} error(s), {} warning(s), {} suppressed ({} files scanned, mode: {})",
            errors, warns, report.suppressed_count, report.scanned_files, report.mode
        );
    }
    if verbose && !unresolved.is_empty() {
        let _ = writeln!(out, "\nUnresolved imports (conservative pass-through):");
        for u in unresolved {
            let _ = writeln!(out, "  {}:{} '{}' ({})", u.file, u.line, u.specifier, u.reason);
        }
    }
    out
}
