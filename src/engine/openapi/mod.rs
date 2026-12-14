mod refs;
mod rules;
mod schema;
#[cfg(test)]
mod tests;

use crate::config::OpenApiConfig;
use crate::model::{
    normalize_rel_path, sort_diagnostics, AppError, Diagnostic, EngineKind, FileSnapshot,
    RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use refs::RefResolver;
use rules::{
    check_document_paths, check_document_refs, check_route_overlaps, validate_doc_version,
    EffectiveGroupRules, OpLocation, RouteRecord,
};
use std::collections::{BTreeMap, HashMap, HashSet};

struct CompiledGroup<'a> {
    paths: GlobSet,
    exclude: GlobSet,
    rules: EffectiveGroupRules<'a>,
}

pub fn run_openapi(
    cfg: &OpenApiConfig,
    files: &[FileSnapshot],
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.is_active() {
        return Ok(Vec::new());
    }
    let groups = compile_groups(cfg)?;
    let mut resolver = RefResolver::new(files);
    let mut diags = Vec::new();
    let mut doc_valid: HashMap<String, bool> = HashMap::new();
    let mut seen_op_ids: BTreeMap<String, OpLocation> = BTreeMap::new();
    let mut route_index: BTreeMap<(String, String), Vec<RouteRecord>> = BTreeMap::new();

    for group in &groups {
        for file in files {
            let rel = normalize_rel_path(&file.rel_path);
            if !group.paths.is_match(&rel) || group.exclude.is_match(&rel) {
                continue;
            }
            let valid = match doc_valid.get(&rel).copied() {
                Some(v) => v,
                None => {
                    let v = validate_file_once(&rel, &file.content, cfg, &mut resolver, &mut diags);
                    doc_valid.insert(rel.clone(), v);
                    v
                }
            };
            if !valid {
                continue;
            }
            let Ok(doc) = resolver.get_doc(&rel) else {
                continue;
            };
            check_document_paths(
                &rel,
                &file.content,
                &doc,
                cfg,
                &group.rules,
                &mut resolver,
                &mut seen_op_ids,
                &mut route_index,
                &mut diags,
            );
        }
    }

    if cfg.forbid_route_overlap {
        check_route_overlaps(&route_index, cfg.severity, &mut diags);
    }
    sort_diagnostics(&mut diags);
    dedup_diagnostics(&mut diags);
    Ok(diags)
}

fn validate_file_once(
    rel: &str,
    content: &str,
    cfg: &OpenApiConfig,
    resolver: &mut RefResolver<'_>,
    diags: &mut Vec<Diagnostic>,
) -> bool {
    let doc = match resolver.get_doc(rel) {
        Ok(d) => d,
        Err(err) => {
            diags.push(Diagnostic::new(
                "openapi/invalid-spec",
                EngineKind::OpenApi,
                cfg.severity,
                rel,
                1,
                format!("Failed to parse OpenAPI document: {err}"),
            ));
            return false;
        }
    };
    if !validate_doc_version(rel, content, &doc, cfg.severity, diags) {
        return false;
    }
    check_document_refs(rel, &doc, cfg, resolver, diags);
    true
}

fn dedup_diagnostics(diags: &mut Vec<Diagnostic>) {
    let mut seen = HashSet::new();
    diags.retain(|d| {
        seen.insert((
            d.rule_id.clone(),
            d.file.clone(),
            d.line,
            d.message.clone(),
        ))
    });
}

pub fn collect_rule_matches(cfg: &OpenApiConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    if !cfg.is_active() {
        return Vec::new();
    }
    let norm: Vec<String> = file_paths.iter().map(|p| normalize_rel_path(p)).collect();
    let global_exclude = compile_glob_set(&cfg.exclude, "openapi.exclude").ok();
    let mut counts = Vec::new();

    for pat in &cfg.paths {
        counts.push(RuleMatchCount {
            rule_id: "openapi/spec".to_string(),
            engine: EngineKind::OpenApi,
            glob: pat.clone(),
            matched_files: count_matching(&norm, pat, global_exclude.as_ref(), None),
        });
    }
    for group in &cfg.groups {
        let grp_exclude = compile_glob_set(&group.exclude, "openapi.groups.exclude").ok();
        for pat in &group.paths {
            counts.push(RuleMatchCount {
                rule_id: format!("openapi/group/{}", group.name),
                engine: EngineKind::OpenApi,
                glob: pat.clone(),
                matched_files: count_matching(
                    &norm,
                    pat,
                    global_exclude.as_ref(),
                    grp_exclude.as_ref(),
                ),
            });
        }
    }
    counts
}

fn compile_groups<'a>(cfg: &'a OpenApiConfig) -> Result<Vec<CompiledGroup<'a>>, AppError> {
    let mut out = Vec::new();
    if !cfg.paths.is_empty() {
        out.push(CompiledGroup {
            paths: compile_glob_set(&cfg.paths, "openapi.paths")?,
            exclude: compile_glob_set(&cfg.exclude, "openapi.exclude")?,
            rules: EffectiveGroupRules {
                group_name: "default",
                route_prefixes: &cfg.route_prefixes,
                allowed_tags: &cfg.allowed_tags,
                require_security: cfg.require_security,
                require_response_envelope: &cfg.require_response_envelope,
            },
        });
    }
    for (i, group) in cfg.groups.iter().enumerate() {
        let mut combined_exclude = cfg.exclude.clone();
        combined_exclude.extend(group.exclude.iter().cloned());
        let route_prefixes = group
            .route_prefixes
            .as_deref()
            .unwrap_or(cfg.route_prefixes.as_slice());
        let allowed_tags = group
            .allowed_tags
            .as_deref()
            .unwrap_or(cfg.allowed_tags.as_slice());
        let require_response_envelope = group
            .require_response_envelope
            .as_deref()
            .unwrap_or(cfg.require_response_envelope.as_slice());
        out.push(CompiledGroup {
            paths: compile_glob_set(&group.paths, &format!("openapi.groups[{i}].paths"))?,
            exclude: compile_glob_set(&combined_exclude, &format!("openapi.groups[{i}].exclude"))?,
            rules: EffectiveGroupRules {
                group_name: group.name.as_str(),
                route_prefixes,
                allowed_tags,
                require_security: group.require_security.unwrap_or(cfg.require_security),
                require_response_envelope,
            },
        });
    }
    Ok(out)
}

fn compile_glob_set(patterns: &[String], field: &str) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `{field}`: {e}")))?,
        );
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile globs in `{field}`: {e}")))
}

fn count_matching(
    files: &[String],
    pat: &str,
    ex1: Option<&GlobSet>,
    ex2: Option<&GlobSet>,
) -> usize {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .map(|g| {
            let m = g.compile_matcher();
            files
                .iter()
                .filter(|p| {
                    m.is_match(p.as_str())
                        && !ex1.is_some_and(|e| e.is_match(p.as_str()))
                        && !ex2.is_some_and(|e| e.is_match(p.as_str()))
                })
                .count()
        })
        .unwrap_or(0)
}
