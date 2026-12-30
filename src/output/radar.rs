use crate::cli::ReportFormat;
use crate::model::RadarReport;
use std::fmt::Write;

pub fn render_radar(report: &RadarReport, format: ReportFormat, verbose: bool) -> String {
    match format {
        ReportFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        ReportFormat::Agent => render_radar_agent(report, verbose),
        ReportFormat::Human | ReportFormat::Html => render_radar_human(report, verbose),
    }
}

fn render_radar_agent(report: &RadarReport, verbose: bool) -> String {
    let mut out = String::new();
    if !report.scope.is_empty() {
        let _ = writeln!(out, "SCOPE paths={}", report.scope.join(","));
    }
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
    write_radar_topology_and_debt_agent(&mut out, report);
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
    for hc in &report.hidden_co_changes {
        let _ = writeln!(
            out,
            "HIDDEN_CO_CHANGE {} <-> {} | co_commits={} confidence={}%",
            hc.file_a, hc.file_b, hc.co_commits, hc.confidence_pct
        );
    }
    for rv in &report.revert_hotspots {
        let _ = writeln!(
            out,
            "REVERT_HOTSPOT {} | reverts={}",
            rv.directory, rv.revert_count
        );
    }
    write_radar_clones_agent(out, report);
}

fn write_radar_clones_agent(out: &mut String, report: &RadarReport) {
    for cl in &report.clones {
        let locs: Vec<String> = cl
            .occurrences
            .iter()
            .take(5)
            .map(|o| format!("{}:{}-{}", o.file, o.start_line, o.end_line))
            .collect();
        let _ = writeln!(
            out,
            "CLONE {} | lang={} nodes={} lines={} count={} locations={}",
            cl.hash,
            cl.language,
            cl.node_count,
            cl.line_count,
            cl.occurrences.len(),
            locs.join(",")
        );
    }
}

fn write_radar_topology_and_debt_agent(out: &mut String, report: &RadarReport) {
    if let Some(ref st) = report.structure_summary {
        let _ = writeln!(
            out,
            "STRUCT_SUMMARY dirs={} max_depth={} buckets={} mixed_naming={}",
            st.total_dirs,
            st.max_depth,
            st.suspect_bucket_dirs.len(),
            st.mixed_naming_dirs.len()
        );
        for b in &st.suspect_bucket_dirs {
            let _ = writeln!(out, "STRUCT_BUCKET {b}");
        }
        for m in &st.mixed_naming_dirs {
            let _ = writeln!(
                out,
                "STRUCT_NAMING {} | styles={} samples={}",
                m.directory,
                m.styles.join(","),
                m.sample_names.join(",")
            );
        }
    }
    if let Some(ref dep) = report.dependency_summary {
        let _ = writeln!(
            out,
            "DEP_SUMMARY dirs={} cross_dir_edges={} dir_cycles={}",
            dep.total_dirs,
            dep.total_cross_dir_edges,
            dep.dir_cycles.len()
        );
        for d in &dep.top_fan_in {
            let _ = writeln!(
                out,
                "DEP_DIR {} | fan_in={} fan_out={} files={}",
                d.directory, d.fan_in, d.fan_out, d.file_count
            );
        }
        for c in &dep.dir_cycles {
            let _ = writeln!(out, "DEP_CYCLE {}", c.directories.join(" <-> "));
        }
    }
    if let Some(ref td) = report.todo_summary {
        if td.total > 0 {
            let _ = writeln!(
                out,
                "TODO_SUMMARY total={} bare={} linked={}",
                td.total, td.bare_count, td.linked_count
            );
            for d in &td.by_directory {
                let _ = writeln!(
                    out,
                    "TODO_DIR {} | total={} bare={} linked={}",
                    d.directory, d.total, d.bare, d.linked
                );
            }
        }
    }
    if let Some(ref bl) = report.baseline_summary {
        let by_rule = bl
            .by_rule
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(",");
        let _ = writeln!(
            out,
            "BASELINE path={} total={} by_rule={by_rule}",
            bl.path, bl.total
        );
    }
}

fn render_radar_human(report: &RadarReport, verbose: bool) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== tea-guard entropy radar (read-only) ===");
    if !report.scope.is_empty() {
        let _ = writeln!(out, "scope: {}", report.scope.join(", "));
    }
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
    write_radar_topology_and_debt_human(&mut out, report);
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
    if !report.hidden_co_changes.is_empty() {
        let _ = writeln!(
            out,
            "\nHidden co-change pairs (frequent co-commits without co_change/sync rules):"
        );
        for hc in &report.hidden_co_changes {
            let _ = writeln!(
                out,
                "  {} <-> {} — {} co-commits ({}% confidence; {} / {} commits)",
                hc.file_a, hc.file_b, hc.co_commits, hc.confidence_pct, hc.commits_a, hc.commits_b
            );
        }
    }
    if !report.revert_hotspots.is_empty() {
        let _ = writeln!(out, "\nRevert hotspots:");
        for rv in &report.revert_hotspots {
            let _ = writeln!(
                out,
                "  {} — {} revert commit(s) ({})",
                rv.directory,
                rv.revert_count,
                rv.recent_reverts.join("; ")
            );
        }
    }
    write_radar_clones_human(out, report);
}

fn write_radar_clones_human(out: &mut String, report: &RadarReport) {
    if report.clones.is_empty() {
        return;
    }
    let _ = writeln!(out, "\nStructural AST clones (candidate shared helpers):");
    for cl in &report.clones {
        let locs: Vec<String> = cl
            .occurrences
            .iter()
            .take(4)
            .map(|o| format!("{}:{}-{} ({})", o.file, o.start_line, o.end_line, o.label))
            .collect();
        let _ = writeln!(
            out,
            "  [{}] {} ({} lines, {} AST nodes, {} sites): {}",
            cl.hash,
            cl.language,
            cl.line_count,
            cl.node_count,
            cl.occurrences.len(),
            locs.join(", ")
        );
    }
}

fn write_radar_topology_and_debt_human(out: &mut String, report: &RadarReport) {
    if let Some(ref st) = report.structure_summary {
        let _ = writeln!(
            out,
            "\nDirectory structure ({} dirs, max depth {}):",
            st.total_dirs, st.max_depth
        );
        if !st.suspect_bucket_dirs.is_empty() {
            let _ = writeln!(out, "  Suspect generic dirs: {}", st.suspect_bucket_dirs.join(", "));
        }
        for m in &st.mixed_naming_dirs {
            let _ = writeln!(
                out,
                "  Mixed naming in {}: {} ({})",
                m.directory,
                m.styles.join(" + "),
                m.sample_names.join(", ")
            );
        }
    }
    if let Some(ref dep) = report.dependency_summary {
        if !dep.dir_cycles.is_empty() || !dep.top_fan_in.is_empty() {
            let _ = writeln!(
                out,
                "\nDirectory dependencies ({} dirs, {} cross-dir edges, {} cycle clusters):",
                dep.total_dirs,
                dep.total_cross_dir_edges,
                dep.dir_cycles.len()
            );
            for d in &dep.top_fan_in {
                let _ = writeln!(
                    out,
                    "  [fan-in] {} (in={}, out={}, files={})",
                    d.directory, d.fan_in, d.fan_out, d.file_count
                );
            }
            for c in &dep.dir_cycles {
                let _ = writeln!(out, "  [cycle] {}", c.directories.join(" <-> "));
            }
        }
    }
    if let Some(ref td) = report.todo_summary {
        if td.total > 0 {
            let _ = writeln!(
                out,
                "\nDebt markers (TODO/FIXME/HACK/XXX): {} total ({} bare, {} linked)",
                td.total, td.bare_count, td.linked_count
            );
            for d in &td.by_directory {
                let _ = writeln!(
                    out,
                    "  {} — {} total ({} bare, {} linked)",
                    d.directory, d.total, d.bare, d.linked
                );
            }
        }
    }
    if let Some(ref bl) = report.baseline_summary {
        let _ = writeln!(out, "\nBaseline debt ({}, {} entries):", bl.path, bl.total);
        for (rule, count) in &bl.by_rule {
            let _ = writeln!(out, "  {rule}: {count}");
        }
    }
}
