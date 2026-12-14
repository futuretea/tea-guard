mod ci;

use crate::cli::{CheckOutputFormat, OutputFormat};
use crate::model::{CheckReport, RadarReport, Severity, UnresolvedImport};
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
    let _ = writeln!(
        out,
        "SUMMARY mode={} scanned={} errors={} warnings={} suppressed={} unresolved={} exit={}",
        report.mode,
        report.scanned_files,
        errors,
        warns,
        report.suppressed_count,
        report.unresolved_import_count,
        report.exit_code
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

pub fn render_radar(report: &RadarReport, format: OutputFormat, verbose: bool) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Agent => render_radar_agent(report, verbose),
        OutputFormat::Human => render_radar_human(report, verbose),
    }
}

fn render_radar_agent(report: &RadarReport, verbose: bool) -> String {
    let mut out = String::new();
    for w in &report.warnings {
        let _ = writeln!(out, "WARN radar/git | {w}");
    }
    for alert in &report.fix_streak_alerts {
        let _ = writeln!(
            out,
            "ALERT radar/fix-streak {} | {} consecutive fix commits",
            alert.directory, alert.consecutive_fixes
        );
    }
    for h in &report.hotspots {
        let _ = writeln!(
            out,
            "HOTSPOT {} | touches={} loc={} score={}",
            h.file, h.touches, h.loc, h.score
        );
    }
    for g in &report.large_file_growth {
        let _ = writeln!(
            out,
            "GROWTH {} | net=+{} loc={}",
            g.file, g.net_lines_added, g.current_loc
        );
    }
    write_radar_hygiene_agent(&mut out, report);
    let _ = writeln!(
        out,
        "IGNORES total={} by_rule={}",
        report.ignore_count,
        report
            .ignores_by_rule
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let _ = writeln!(out, "UNRESOLVED total={}", report.unresolved_import_count);
    if verbose {
        for u in &report.unresolved_imports {
            let _ = writeln!(
                out,
                "UNRESOLVED_ITEM {}:{} | '{}' ({})",
                u.file, u.line, u.specifier, u.reason
            );
        }
    }
    out
}

fn write_radar_hygiene_agent(out: &mut String, report: &RadarReport) {
    for z in &report.zombie_rules {
        let _ = writeln!(out, "ZOMBIE {} | engine={} glob={}", z.rule_id, z.engine, z.glob);
    }
    for o in &report.orphan_files {
        let _ = writeln!(out, "ORPHAN {} | lang={} loc={}", o.file, o.language, o.loc);
    }
    if report.orphan_count > report.orphan_files.len() {
        let _ = writeln!(
            out,
            "ORPHAN_SUMMARY total={} shown={}",
            report.orphan_count,
            report.orphan_files.len()
        );
    }
    for si in &report.stale_ignores {
        let _ = writeln!(
            out,
            "STALE_IGNORE {}:{} | rule={} reason={}",
            si.file, si.line, si.rule_id, si.reason
        );
    }
    for so in &report.stale_overrides {
        let _ = writeln!(
            out,
            "STALE_OVERRIDE {} | engine={} target={} reason={}",
            so.rule_id, so.engine, so.target, so.reason
        );
    }
    for cf in &report.cross_domain_fixes {
        let _ = writeln!(
            out,
            "CROSS_DOMAIN_FIX {} | domains={} files={} list={} commit={}",
            cf.isolate_rule,
            cf.domain_count,
            cf.file_count,
            cf.domains.join(","),
            cf.commit
        );
    }
    if report.cross_domain_fix_count > report.cross_domain_fixes.len() {
        let _ = writeln!(
            out,
            "CROSS_DOMAIN_FIX_SUMMARY total={} shown={}",
            report.cross_domain_fix_count,
            report.cross_domain_fixes.len()
        );
    }
    for bp in &report.primitive_bypasses {
        let _ = writeln!(
            out,
            "BYPASS {} | stack={} wrapper={} callers={} bypassed_by={} sample={}",
            bp.external,
            bp.stack,
            bp.wrapper,
            bp.wrapper_callers,
            bp.bypass_count,
            bp.sample_files.join(",")
        );
    }
}

fn render_radar_human(report: &RadarReport, verbose: bool) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== tea-guard entropy radar (read-only) ===");
    for w in &report.warnings {
        let _ = writeln!(out, "note: {w}");
    }
    if !report.fix_streak_alerts.is_empty() {
        let _ = writeln!(out, "\nFix-streak circuit breaker alerts:");
        for a in &report.fix_streak_alerts {
            let _ = writeln!(
                out,
                "  [!] {} ({} consecutive fix commits)",
                a.directory, a.consecutive_fixes
            );
        }
    }
    if !report.hotspots.is_empty() {
        let _ = writeln!(out, "\nHotspots (touches x LOC):");
        for h in &report.hotspots {
            let _ = writeln!(
                out,
                "  {} — {} touches x {} LOC = {}",
                h.file, h.touches, h.loc, h.score
            );
        }
    }
    if !report.large_file_growth.is_empty() {
        let _ = writeln!(out, "\nLargest net file growth:");
        for g in &report.large_file_growth {
            let _ = writeln!(
                out,
                "  {} (+{} lines, now {} LOC)",
                g.file, g.net_lines_added, g.current_loc
            );
        }
    }
    write_radar_bloat_human(&mut out, report);
    write_radar_primitives_human(&mut out, report);
    let _ = writeln!(
        out,
        "\nSuppressions (tea-guard:ignore): {}",
        report.ignore_count
    );
    for (rule, count) in &report.ignores_by_rule {
        let _ = writeln!(out, "  {rule}: {count}");
    }
    let _ = writeln!(
        out,
        "Unresolved imports (blind spots): {}",
        report.unresolved_import_count
    );
    if verbose {
        for u in &report.unresolved_imports {
            let _ = writeln!(out, "  {}:{} '{}' ({})", u.file, u.line, u.specifier, u.reason);
        }
    }
    out
}

fn write_radar_bloat_human(out: &mut String, report: &RadarReport) {
    if !report.zombie_rules.is_empty() {
        let _ = writeln!(out, "\nZombie rules (0 matched files):");
        for z in &report.zombie_rules {
            let _ = writeln!(out, "  {} [{}] glob: {}", z.rule_id, z.engine, z.glob);
        }
    }
    if !report.orphan_files.is_empty() {
        let _ = writeln!(
            out,
            "\nOrphan modules (zero incoming imports, showing {}/{}):",
            report.orphan_files.len(),
            report.orphan_count
        );
        for o in &report.orphan_files {
            let _ = writeln!(out, "  {} ({}, {} LOC)", o.file, o.language, o.loc);
        }
    }
    if !report.stale_ignores.is_empty() {
        let _ = writeln!(
            out,
            "\nStale suppressions ({} unused tea-guard:ignore):",
            report.stale_ignores.len()
        );
        for si in &report.stale_ignores {
            let _ = writeln!(out, "  {}:{} [{}] ({})", si.file, si.line, si.rule_id, si.reason);
        }
    }
    if !report.stale_overrides.is_empty() {
        let _ = writeln!(
            out,
            "\nStale overrides ({} redundant config overrides):",
            report.stale_overrides.len()
        );
        for so in &report.stale_overrides {
            let _ = writeln!(out, "  {} [{}] {} ({})", so.rule_id, so.engine, so.target, so.reason);
        }
    }
}

fn write_radar_primitives_human(out: &mut String, report: &RadarReport) {
    if !report.cross_domain_fixes.is_empty() {
        let _ = writeln!(
            out,
            "\nCross-domain fix clusters (possible missing shared primitives, showing {}/{}):",
            report.cross_domain_fixes.len(),
            report.cross_domain_fix_count
        );
        for cf in &report.cross_domain_fixes {
            let _ = writeln!(
                out,
                "  [{}] {} domains, {} files — {} ({})",
                cf.isolate_rule,
                cf.domain_count,
                cf.file_count,
                cf.commit,
                cf.domains.join(", ")
            );
        }
    }
    if !report.primitive_bypasses.is_empty() {
        let _ = writeln!(
            out,
            "\nPotential primitive bypasses (external deps wrapped in lower layer):"
        );
        for bp in &report.primitive_bypasses {
            let _ = writeln!(
                out,
                "  {} [{}] wrapped by {} ({} callers), bypassed by {} ({})",
                bp.external,
                bp.stack,
                bp.wrapper,
                bp.wrapper_callers,
                bp.bypass_count,
                bp.sample_files.join(", ")
            );
        }
    }
}
