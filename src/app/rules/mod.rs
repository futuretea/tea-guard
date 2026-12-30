mod contracts;

use crate::cli::RulesArgs;
use crate::config::{self, EffectiveConfig, EmptyRuleAction};
use crate::model::{AppError, EngineKind, RuleInventoryEntry, RulesReport, Severity};
use crate::output;
use std::collections::HashSet;
use std::path::Path;

pub(super) fn cmd_rules(
    repo_root: &Path,
    explicit_config: Option<&Path>,
    args: &RulesArgs,
) -> Result<(String, i32), AppError> {
    let cfg = config::load_config(repo_root, explicit_config)?;
    let mut entries = build_rule_inventory(&cfg);
    entries.sort_by(|a, b| (a.engine, &a.rule_id).cmp(&(b.engine, &b.rule_id)));
    filter_rule_entries(&mut entries, args)?;

    let active_count = entries.iter().filter(|e| e.status == "active").count();
    let locked_count = entries.iter().filter(|e| e.locked).count();
    let report = RulesReport {
        schema_version: 1,
        config_path: cfg.config_path.clone(),
        used_defaults: cfg.used_defaults,
        extends_defaults: cfg.extends_defaults,
        config_digest: cfg.config_digest.clone(),
        explain_query: args.explain.clone(),
        total: entries.len(),
        active_count,
        locked_count,
        rules: entries,
    };
    Ok((output::render_rules(&report, args.format), 0))
}

fn filter_rule_entries(
    entries: &mut Vec<RuleInventoryEntry>,
    args: &RulesArgs,
) -> Result<(), AppError> {
    if let Some(ref eng) = args.engine {
        let want = eng.trim().to_ascii_lowercase();
        entries.retain(|e| e.engine.to_string() == want);
    }
    if args.locked_only {
        entries.retain(|e| e.locked);
    }
    if !args.include_disabled && args.explain.is_none() {
        entries.retain(|e| e.status == "active");
    }
    if let Some(ref q) = args.explain {
        let query = q.trim();
        let exact: Vec<RuleInventoryEntry> = entries
            .iter()
            .filter(|e| e.rule_id == query)
            .cloned()
            .collect();
        *entries = if !exact.is_empty() {
            exact
        } else {
            entries
                .drain(..)
                .filter(|e| e.rule_id.starts_with(query) || e.rule_id.contains(query))
                .collect()
        };
        if entries.is_empty() {
            return Err(AppError::Config(format!(
                "no configured or active rule matched `--explain {query}`"
            )));
        }
    }
    Ok(())
}

pub(super) struct InventoryBuilder<'a> {
    cfg: &'a EffectiveConfig,
    entries: Vec<RuleInventoryEntry>,
}

impl<'a> InventoryBuilder<'a> {
    fn new(cfg: &'a EffectiveConfig) -> Self {
        Self {
            cfg,
            entries: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push(
        &mut self,
        rule_id: impl Into<String>,
        engine: EngineKind,
        severity: Severity,
        suppressible: bool,
        source: &str,
        summary: impl Into<String>,
        details: Vec<String>,
    ) {
        self.push_with_lock_alias(rule_id, None, engine, severity, suppressible, source, summary, details);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_with_lock_alias(
        &mut self,
        rule_id: impl Into<String>,
        lock_alias: Option<&str>,
        engine: EngineKind,
        severity: Severity,
        suppressible: bool,
        source: &str,
        summary: impl Into<String>,
        details: Vec<String>,
    ) {
        let rid = rule_id.into();
        let disabled = suppressible
            && (self.cfg.disabled.contains(&rid)
                || (engine == EngineKind::Size && self.cfg.disabled.contains("size")));
        let locked = config::is_rule_locked(&self.cfg.locked, &rid)
            || lock_alias.is_some_and(|alt| config::is_rule_locked(&self.cfg.locked, alt));
        self.entries.push(RuleInventoryEntry {
            rule_id: rid,
            engine,
            status: if disabled { "disabled" } else { "active" }.to_string(),
            severity,
            locked,
            suppressible: suppressible && !(locked && self.cfg.locked.forbid_inline_ignore),
            source: source.to_string(),
            summary: summary.into(),
            details,
        });
    }
}

fn build_rule_inventory(cfg: &EffectiveConfig) -> Vec<RuleInventoryEntry> {
    let mut b = InventoryBuilder::new(cfg);
    collect_graph_rules(cfg, &mut b);
    collect_size_and_clone_rules(cfg, &mut b);
    collect_pattern_rules(cfg, &mut b);
    collect_structure_rules(cfg, &mut b);
    collect_structure_deps_rules(cfg, &mut b);
    collect_docs_rules(cfg, &mut b);
    contracts::collect_contract_rules(cfg, &mut b);
    collect_meta_rules(cfg, &mut b);
    append_explicitly_disabled_entries(cfg, &mut b);
    b.entries
}

fn is_unsuppressible_rule_id(rid: &str, cfg: &EffectiveConfig) -> bool {
    matches!(
        rid,
        "plugin/untrusted"
            | "meta/invalid-ignore"
            | "meta/locked-ignore"
            | "meta/locked-baseline"
            | "meta/baseline-duplicate"
            | "meta/baseline-metadata"
    ) || (rid == "meta/baseline-stale" && cfg.baseline.fail_on_stale)
        || (rid == "meta/empty-rule-match" && cfg.governance.on_empty_rule == EmptyRuleAction::Error)
        || (rid == "meta/stale-ignore" && cfg.governance.on_stale_ignore == EmptyRuleAction::Error)
        || (rid == "meta/stale-override" && cfg.governance.on_stale_override == EmptyRuleAction::Error)
        || (matches!(
            rid,
            "class/missing-bytecode" | "class/stale-bytecode" | "class/invalid-classfile"
        ) && (cfg.class.require_bytecode
            || cfg.governance.on_empty_rule == EmptyRuleAction::Error))
}

fn append_explicitly_disabled_entries(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    let mut seen: HashSet<String> = b.entries.iter().map(|e| e.rule_id.clone()).collect();
    for raw in &cfg.disabled {
        let rid = if raw == "no-cycles" {
            "graph/no-cycles".to_string()
        } else if config::is_known_preset(raw.as_str()) {
            format!("pattern/{raw}")
        } else {
            raw.clone()
        };
        if is_unsuppressible_rule_id(&rid, cfg) || !seen.insert(rid.clone()) {
            continue;
        }
        let engine = infer_engine_from_rule_id(&rid);
        b.entries.push(RuleInventoryEntry {
            rule_id: rid,
            engine,
            status: "disabled".to_string(),
            severity: Severity::Error,
            locked: false,
            suppressible: true,
            source: "disable".to_string(),
            summary: "Disabled via top-level `disable`".to_string(),
            details: Vec::new(),
        });
    }
}

fn infer_engine_from_rule_id(rid: &str) -> EngineKind {
    match rid.split('/').next().unwrap_or("") {
        "graph" => EngineKind::Graph,
        "size" => EngineKind::Size,
        "clones" => EngineKind::Clones,
        "pattern" => EngineKind::Pattern,
        "structure" => EngineKind::Structure,
        "docs" => EngineKind::Docs,
        "co-change" => EngineKind::CoChange,
        "sync" => EngineKind::Sync,
        "openapi" => EngineKind::OpenApi,
        "sql" => EngineKind::Sql,
        "class" => EngineKind::Class,
        "plugin" => EngineKind::Plugin,
        _ => EngineKind::Meta,
    }
}

fn collect_graph_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    for (i, r) in cfg.graph.no_relative_parent.iter().enumerate() {
        b.push(
            "graph/no-relative-parent",
            EngineKind::Graph,
            r.severity,
            true,
            "configured",
            format!("Forbid `../` imports in {}", r.paths.join(", ")),
            vec![format!("rule_index={i}"), format!("paths={:?}", r.paths)],
        );
    }
    for s in &cfg.graph.layer_stacks {
        let names: Vec<&str> = s.layers.iter().map(|l| l.name.as_str()).collect();
        b.push(
            format!("graph/layer/{}", s.name),
            EngineKind::Graph,
            Severity::Error,
            true,
            "configured",
            format!("Layer stack [{}]", names.join(" -> ")),
            vec![
                format!("scope={}", s.scope.as_deref().unwrap_or("**/*")),
                format!("allow_same_layer={}", s.allow_same_layer),
            ],
        );
    }
    for r in &cfg.graph.isolate {
        b.push(
            format!("graph/isolate/{}", r.name),
            EngineKind::Graph,
            Severity::Error,
            true,
            "configured",
            format!("Sibling isolation on `{}`", r.pattern),
            vec![format!("allow_shared={:?}", r.allow_shared)],
        );
    }
    collect_graph_cycles_and_forbid(cfg, b);
}

fn collect_graph_cycles_and_forbid(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    for c in &cfg.graph.no_cycles {
        let src = if c.from_default { "default" } else { "configured" };
        let lock_alias = format!("graph/no-cycles/{}", c.name);
        b.push_with_lock_alias(
            "graph/no-cycles",
            Some(&lock_alias),
            EngineKind::Graph,
            Severity::Error,
            true,
            src,
            format!(
                "Acyclic {:?} graph '{}' (ignore_type_only={})",
                c.granularity, c.name, c.ignore_type_only
            ),
            vec![format!("paths={:?}", c.paths), format!("exclude={:?}", c.exclude)],
        );
    }
    for f in &cfg.graph.forbid_imports {
        let src = if cfg.primitives.iter().any(|p| p.name == f.name) {
            "primitive"
        } else {
            "configured"
        };
        b.push(
            format!("graph/forbid/{}", f.name),
            EngineKind::Graph,
            f.severity,
            true,
            src,
            format!("Forbid imports to {}", f.to.join(", ")),
            vec![
                format!("from={:?}", f.from),
                format!("transitive={} ignore_type_only={}", f.transitive, f.ignore_type_only),
            ],
        );
    }
    for u in &cfg.graph.no_unreachable {
        b.push(
            format!("graph/no-unreachable/{}", u.name),
            EngineKind::Graph,
            u.severity,
            true,
            "configured",
            format!("Require reachability inside {}", u.scope.join(", ")),
            vec![
                format!("entrypoints={:?}", u.entrypoints),
                format!("ignore_test_importers={}", u.ignore_test_importers),
            ],
        );
    }
}

fn collect_size_and_clone_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    if cfg.size.enabled {
        let src = if cfg.used_defaults { "default" } else { "configured" };
        b.push(
            "size/file-lines",
            EngineKind::Size,
            Severity::Error,
            true,
            src,
            format!("max={} lines (+{} legacy growth)", cfg.size.max_file_lines, cfg.size.legacy_growth_limit),
            vec![format!("warn={:?} exclude_tests={}", cfg.size.warn_file_lines, cfg.size.exclude_tests)],
        );
        b.push(
            "size/func-lines",
            EngineKind::Size,
            Severity::Error,
            true,
            src,
            format!("max={} lines (+{} legacy growth)", cfg.size.max_func_lines, cfg.size.legacy_func_growth_limit),
            vec![format!("warn={:?}", cfg.size.warn_func_lines)],
        );
        b.push(
            "size/func-cyclomatic",
            EngineKind::Size,
            Severity::Error,
            true,
            src,
            format!("max cyclomatic complexity {}", cfg.size.max_cyclomatic),
            vec![format!("warn={:?}", cfg.size.warn_cyclomatic)],
        );
        for ab in &cfg.size.asset_budgets {
            b.push(
                format!("size/asset-budget/{}", ab.name),
                EngineKind::Size,
                ab.severity,
                true,
                "configured",
                format!("max {} bytes on {}", ab.max_bytes, ab.paths.join(", ")),
                vec![format!("warn_bytes={:?}", ab.warn_bytes)],
            );
        }
    }
    if cfg.clones.enabled {
        b.push(
            "clones/duplicate-structure",
            EngineKind::Clones,
            cfg.clones.severity,
            true,
            "configured",
            format!(
                "min_nodes={} min_lines={} min_occurrences={} diff_new_only={}",
                cfg.clones.min_nodes, cfg.clones.min_lines, cfg.clones.min_occurrences, cfg.clones.diff_new_only
            ),
            vec![
                format!("paths={:?}", cfg.clones.paths),
                format!("exclude_tests={}", cfg.clones.exclude_tests),
            ],
        );
    }
}

fn collect_pattern_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    for preset in &cfg.pattern.presets {
        b.push(
            format!("pattern/{preset}"),
            EngineKind::Pattern,
            Severity::Error,
            true,
            "preset",
            format!("Built-in AST preset '{preset}'"),
            vec!["Zero-config AST smell check".to_string()],
        );
    }
    for rule in &cfg.pattern.rules {
        let rid = if rule.id.starts_with("pattern/") {
            rule.id.clone()
        } else {
            format!("pattern/{}", rule.id)
        };
        let src = if cfg.primitives.iter().any(|p| p.name == rule.id) {
            "primitive"
        } else {
            "configured"
        };
        let kind = if rule.query.is_some() { "tree-sitter query" } else { "regex" };
        b.push(
            rid,
            EngineKind::Pattern,
            rule.severity,
            true,
            src,
            rule.message.clone(),
            vec![
                format!("matcher={kind} within={:?}", rule.within),
                format!("paths={:?}", rule.paths),
            ],
        );
    }
}

fn collect_structure_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    let st = &cfg.structure;
    if !st.forbid_dir_names.is_empty() {
        b.push(
            "structure/forbid-dir-name",
            EngineKind::Structure,
            Severity::Error,
            true,
            "configured",
            format!("Forbid dir names: {}", st.forbid_dir_names.join(", ")),
            vec![format!("paths={:?}", st.paths)],
        );
    }
    if !st.forbid_paths.is_empty() {
        b.push(
            "structure/forbid-path",
            EngineKind::Structure,
            Severity::Error,
            true,
            "configured",
            format!("Forbid {} retired path pattern(s)", st.forbid_paths.len()),
            vec![format!("forbid_paths={:?}", st.forbid_paths)],
        );
    }
    if let Some(lim) = st.max_files_per_dir {
        b.push("structure/max-files-per-dir", EngineKind::Structure, Severity::Error, true, "configured", format!("Max {lim} files per directory"), vec![]);
    }
    if let Some(lim) = st.max_subdirs_per_dir {
        b.push("structure/max-subdirs", EngineKind::Structure, Severity::Error, true, "configured", format!("Max {lim} subdirectories per directory"), vec![]);
    }
    if let Some(lim) = st.max_depth {
        b.push("structure/max-depth", EngineKind::Structure, Severity::Error, true, "configured", format!("Max directory depth {lim}"), vec![]);
    }
    for fp in &st.frozen_paths {
        b.push(
            format!("structure/frozen-path/{}", fp.name),
            EngineKind::Structure,
            fp.severity,
            true,
            "configured",
            format!("Read-only freeze on {} (allow_delete={})", fp.paths.join(", "), fp.allow_delete),
            vec![],
        );
    }
}

fn collect_structure_deps_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    let wd = &cfg.structure.workspace_deps;
    if wd.enabled {
        if wd.check_version_drift {
            b.push("structure/workspace-dep-drift", EngineKind::Structure, wd.severity, true, "configured", "Monorepo workspace dependency version alignment", vec![]);
        }
        if wd.require_catalog {
            b.push("structure/workspace-dep-catalog", EngineKind::Structure, wd.severity, true, "configured", "Enforce pnpm catalog / Cargo workspace inheritance", vec![]);
        }
    }
    let ph = &cfg.structure.package_hardening;
    if ph.enabled {
        if ph.pnpm_min_release_age_minutes > 0 {
            b.push("structure/pnpm-minimum-release-age", EngineKind::Structure, ph.severity, true, "configured", format!("Require pnpm minimumReleaseAge >= {} min", ph.pnpm_min_release_age_minutes), vec![]);
        }
        if ph.require_pnpm_block_exotic_subdeps {
            b.push("structure/pnpm-exotic-subdeps", EngineKind::Structure, ph.severity, true, "configured", "Forbid pnpm blockExoticSubdeps: false", vec![]);
        }
        if ph.require_pnpm_trust_policy {
            b.push("structure/pnpm-trust-policy", EngineKind::Structure, ph.severity, true, "configured", "Require pnpm trustPolicy: no-downgrade", vec![]);
        }
        if ph.forbid_exotic_deps {
            b.push("structure/exotic-dependency", EngineKind::Structure, ph.severity, true, "configured", "Forbid unpinned/exotic git, URL, or wildcard dependencies", vec![]);
        }
        if !ph.allowlist.is_empty() {
            b.push("structure/package-hardening-stale-allowlist", EngineKind::Structure, ph.severity, true, "configured", "Fail on unused package_hardening.allowlist entries", vec![]);
        }
    }
}

fn collect_docs_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    if !cfg.docs.paths.is_empty() {
        b.push("docs/broken-path", EngineKind::Docs, Severity::Error, true, "configured", format!("Validate repo paths & links in {}", cfg.docs.paths.join(", ")), vec![]);
        b.push("docs/local-path-link", EngineKind::Docs, Severity::Error, true, "configured", "Forbid machine-local file:// or home paths in docs", vec![]);
        if cfg.docs.check_unrendered_bold {
            b.push("docs/unrendered-bold", EngineKind::Docs, Severity::Error, true, "configured", "Check CommonMark unrendered CJK bold delimiters", vec![]);
        }
    }
    for cov in &cfg.docs.coverage {
        b.push(
            format!("docs/coverage/{}", cov.name),
            EngineKind::Docs,
            cov.severity,
            true,
            "configured",
            format!("Cross-artifact symbol coverage from {}", cov.from.join(", ")),
            vec![format!("diff_new_only={} forbid_dangling_targets={}", cov.diff_new_only, cov.forbid_dangling_targets)],
        );
    }
}

fn collect_meta_rules(cfg: &EffectiveConfig, b: &mut InventoryBuilder<'_>) {
    for prim in &cfg.primitives {
        b.push(format!("meta/missing-primitive-entry/{}", prim.name), EngineKind::Meta, Severity::Error, true, "primitive", format!("Verify primitive entry '{}' exists", prim.entry), vec![]);
    }
    let meta_gates = [
        ("meta/empty-rule-match", cfg.governance.on_empty_rule, "Fail/warn when rule globs match 0 files"),
        ("meta/stale-ignore", cfg.governance.on_stale_ignore, "Fail/warn on unused inline tea-guard:ignore"),
        ("meta/stale-override", cfg.governance.on_stale_override, "Fail/warn on unused size/structure overrides"),
    ];
    for (rid, action, desc) in meta_gates {
        if let Some(sev) = match action {
            EmptyRuleAction::Off => None,
            EmptyRuleAction::Warn => Some(Severity::Warn),
            EmptyRuleAction::Error => Some(Severity::Error),
        } {
            b.push(rid, EngineKind::Meta, sev, sev != Severity::Error, "configured", desc, vec![]);
        }
    }
}
