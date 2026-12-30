use crate::cli::OutputFormat;
use crate::model::RulesReport;
use std::fmt::Write;

pub fn render_rules(report: &RulesReport, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Agent => render_rules_agent(report),
        OutputFormat::Human => render_rules_human(report),
    }
}

fn render_rules_agent(report: &RulesReport) -> String {
    let mut out = String::new();
    for r in &report.rules {
        let _ = writeln!(
            out,
            "RULE {} | engine={} status={} severity={} locked={} suppressible={} source={} | {}",
            r.rule_id, r.engine, r.status, r.severity, r.locked, r.suppressible, r.source, r.summary
        );
        if report.explain_query.is_some() {
            for detail in &r.details {
                let _ = writeln!(out, "  detail: {detail}");
            }
        }
    }
    let cfg_label = report.config_path.as_deref().unwrap_or("<defaults>");
    let _ = writeln!(
        out,
        "SUMMARY config={} total={} active={} locked={}",
        cfg_label, report.total, report.active_count, report.locked_count
    );
    out
}

fn render_rules_human(report: &RulesReport) -> String {
    let mut out = String::new();
    let cfg_label = report.config_path.as_deref().unwrap_or("<built-in defaults>");
    let _ = writeln!(
        out,
        "tea-guard rules ({cfg_label}; {} shown, {} active, {} locked):",
        report.total, report.active_count, report.locked_count
    );
    for r in &report.rules {
        let mut badges = vec![r.status.clone(), r.severity.to_string()];
        if r.locked {
            badges.push("locked".to_string());
        }
        if !r.suppressible {
            badges.push("unsuppressible".to_string());
        }
        let _ = writeln!(
            out,
            "  {} [{}] ({}) — {}",
            r.rule_id,
            badges.join(", "),
            r.source,
            r.summary
        );
        if report.explain_query.is_some() {
            for detail in &r.details {
                let _ = writeln!(out, "    - {detail}");
            }
        }
    }
    out
}
