use crate::config::{AssetBudgetRule, SizeConfig};
use crate::model::{
    normalize_rel_path, AppError, AssetFileMeta, Diagnostic, EngineKind, RuleMatchCount, Severity,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

pub fn collect_asset_rule_matches(
    cfg: &SizeConfig,
    asset_paths: &[String],
) -> Vec<RuleMatchCount> {
    if !cfg.enabled || cfg.asset_budgets.is_empty() {
        return Vec::new();
    }
    let global_exclude = build_glob_set(&cfg.exclude, "size.exclude").ok();
    let norm: Vec<String> = asset_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let mut out = Vec::new();
    for rule in &cfg.asset_budgets {
        let rule_exclude = build_glob_set(&rule.exclude, "size.asset_budgets[].exclude").ok();
        let rule_id = format!("size/asset-budget/{}", rule.name);
        for pat in &rule.paths {
            let matched_files = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .ok()
                .map(|g| {
                    let m = g.compile_matcher();
                    norm.iter()
                        .filter(|p| {
                            m.is_match(p.as_str())
                                && !global_exclude.as_ref().is_some_and(|e| e.is_match(p.as_str()))
                                && !rule_exclude.as_ref().is_some_and(|e| e.is_match(p.as_str()))
                        })
                        .count()
                })
                .unwrap_or(0);
            out.push(RuleMatchCount {
                rule_id: rule_id.clone(),
                engine: EngineKind::Size,
                glob: pat.clone(),
                matched_files,
            });
        }
    }
    out
}

pub fn run_asset_budgets(
    cfg: &SizeConfig,
    assets: &[AssetFileMeta],
    is_diff: bool,
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.enabled || cfg.asset_budgets.is_empty() {
        return Ok(Vec::new());
    }
    let global_exclude = build_glob_set(&cfg.exclude, "size.exclude")?;
    let mut diags = Vec::new();
    for (idx, rule) in cfg.asset_budgets.iter().enumerate() {
        let paths = build_glob_set(&rule.paths, &format!("size.asset_budgets[{idx}].paths"))?;
        let exclude = build_glob_set(&rule.exclude, &format!("size.asset_budgets[{idx}].exclude"))?;
        for asset in assets {
            let rel = normalize_rel_path(&asset.rel_path);
            if global_exclude.is_match(&rel)
                || !paths.is_match(&rel)
                || exclude.is_match(&rel)
                || (is_diff && !asset.changed_in_diff)
            {
                continue;
            }
            check_asset(rule, &rel, asset, is_diff, &mut diags);
        }
    }
    Ok(diags)
}

fn check_asset(
    rule: &AssetBudgetRule,
    rel: &str,
    asset: &AssetFileMeta,
    is_diff: bool,
    diags: &mut Vec<Diagnostic>,
) {
    let shrank_or_same = is_diff && asset.base_bytes.is_some_and(|was| asset.bytes <= was);
    if shrank_or_same {
        return;
    }
    let rule_id = format!("size/asset-budget/{}", rule.name);
    if asset.bytes > rule.max_bytes {
        let delta = format_delta(asset.base_bytes, is_diff);
        let msg = format!(
            "Asset '{rel}' is {}{delta}, exceeding the {} budget (rule '{}')",
            format_bytes(asset.bytes),
            format_bytes(rule.max_bytes),
            rule.name
        );
        let mut d = Diagnostic::new(&rule_id, EngineKind::Size, rule.severity, rel, 1, msg)
            .with_fingerprint_key(format!("asset-budget:{}", rule.name))
            .with_hint(rule.hint.as_deref().unwrap_or(
                "Compress, resize, or convert the asset to a smaller format (e.g. WebP/AVIF) before committing.",
            ));
        if let Some(why) = &rule.why {
            d = d.with_why(why);
        }
        diags.push(d);
    } else if let Some(warn_bytes) = rule.warn_bytes {
        if asset.bytes > warn_bytes {
            let delta = format_delta(asset.base_bytes, is_diff);
            let msg = format!(
                "Asset '{rel}' is {}{delta}, exceeding the {} warning threshold (rule '{}')",
                format_bytes(asset.bytes),
                format_bytes(warn_bytes),
                rule.name
            );
            let mut d = Diagnostic::new(&rule_id, EngineKind::Size, Severity::Warn, rel, 1, msg)
                .with_fingerprint_key(format!("asset-budget:{}:warn", rule.name))
                .with_hint(rule.hint.as_deref().unwrap_or(
                    "Consider optimizing this asset before it crosses `max_bytes`.",
                ));
            if let Some(why) = &rule.why {
                d = d.with_why(why);
            }
            diags.push(d);
        }
    }
}

fn format_delta(base_bytes: Option<u64>, is_diff: bool) -> String {
    if !is_diff {
        return String::new();
    }
    match base_bytes {
        Some(was) => format!(" (up from {})", format_bytes(was)),
        None => " (new file)".to_string(),
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn build_glob_set(patterns: &[String], field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for (idx, pat) in patterns.iter().enumerate() {
        let g = GlobBuilder::new(pat)
            .literal_separator(true)
            .build()
            .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `{field}[{idx}]`: {e}")))?;
        b.add(g);
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile `{field}` globs: {e}")))
}
