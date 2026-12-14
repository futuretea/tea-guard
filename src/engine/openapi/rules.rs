use super::refs::{collect_all_refs, find_line, find_operation_line, RefError, RefResolver};
use super::schema::{check_operation_responses, schema_declares_enum};
use crate::config::OpenApiConfig;
use crate::model::{Diagnostic, EngineKind, Severity};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

const HTTP_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

pub(super) struct EffectiveGroupRules<'a> {
    pub(super) group_name: &'a str,
    pub(super) route_prefixes: &'a [String],
    pub(super) allowed_tags: &'a [String],
    pub(super) require_security: bool,
    pub(super) require_response_envelope: &'a [String],
}

pub(super) struct RouteRecord {
    pub(super) group: String,
    pub(super) file: String,
    pub(super) route: String,
    pub(super) line: usize,
}

pub(super) fn validate_doc_version(
    file: &str,
    content: &str,
    doc: &Value,
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) -> bool {
    let version = doc.get("openapi").and_then(Value::as_str).unwrap_or("");
    if version.starts_with("3.") {
        return true;
    }
    let openapi_line = find_line(content, "openapi");
    let line = if openapi_line > 0 {
        openapi_line
    } else {
        find_line(content, "swagger")
    };
    let msg = if version.is_empty() {
        "OpenAPI document is missing a valid `openapi: 3.x` version field".to_string()
    } else {
        format!("Unsupported OpenAPI version '{version}'; expected 3.0.x or 3.1.x")
    };
    diags.push(
        Diagnostic::new("openapi/invalid-spec", EngineKind::OpenApi, severity, file, line, msg)
            .with_hint("Ensure the file is a valid OpenAPI 3.0 or 3.1 specification."),
    );
    false
}

/// Validate `$ref`s in `root_file` and recursively across referenced in-repo fragment targets.
pub(super) fn check_document_refs(
    root_file: &str,
    root_doc: &Value,
    cfg: &OpenApiConfig,
    resolver: &mut RefResolver<'_>,
    diags: &mut Vec<Diagnostic>,
) {
    let mut queue: VecDeque<(String, Value)> = VecDeque::new();
    let mut visited_targets: HashSet<(String, String)> = HashSet::new();
    let mut checked_refs: HashSet<(String, String)> = HashSet::new();
    visited_targets.insert((root_file.to_string(), String::new()));
    queue.push_back((root_file.to_string(), root_doc.clone()));

    while let Some((cur_doc, node)) = queue.pop_front() {
        let mut raw_refs = Vec::new();
        collect_all_refs(&node, &mut raw_refs);
        for ref_str in raw_refs {
            if !checked_refs.insert((cur_doc.clone(), ref_str.clone())) {
                continue;
            }
            let content = resolver.get_raw(&cur_doc).unwrap_or("");
            match resolver.resolve_ref_detailed(&cur_doc, &ref_str) {
                Ok((target_doc, target_ptr, resolved)) => {
                    if visited_targets.insert((target_doc.clone(), target_ptr)) {
                        queue.push_back((target_doc, resolved));
                    }
                }
                Err(RefError::Remote(url)) if cfg.forbid_remote_refs => {
                    let line = find_line(content, &ref_str);
                    diags.push(
                        Diagnostic::new(
                            "openapi/remote-ref",
                            EngineKind::OpenApi,
                            cfg.severity,
                            &cur_doc,
                            line,
                            format!("Remote OpenAPI $ref '{url}' is forbidden"),
                        )
                        .with_why("Remote $ref links break offline, deterministic CI verification.")
                        .with_hint("Vendor the schema inside the repository and use a local relative $ref."),
                    );
                }
                Err(RefError::Remote(_)) => {}
                Err(RefError::Broken(reason) | RefError::Cycle(reason)) => {
                    let line = find_line(content, &ref_str);
                    diags.push(
                        Diagnostic::new(
                            "openapi/broken-ref",
                            EngineKind::OpenApi,
                            cfg.severity,
                            &cur_doc,
                            line,
                            format!("Invalid OpenAPI $ref '{ref_str}': {reason}"),
                        )
                        .with_hint("Fix the target file path or JSON Pointer inside the repository."),
                    );
                }
            }
        }
    }
}

pub(super) type OpLocation = (String, String, String);

#[allow(clippy::too_many_arguments)]
pub(super) fn check_document_paths(
    file: &str,
    content: &str,
    doc: &Value,
    cfg: &OpenApiConfig,
    rules: &EffectiveGroupRules<'_>,
    resolver: &mut RefResolver<'_>,
    seen_op_ids: &mut BTreeMap<String, OpLocation>,
    route_index: &mut BTreeMap<(String, String), Vec<RouteRecord>>,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(paths_obj) = doc.get("paths").and_then(Value::as_object) else {
        return;
    };
    let root_has_security = has_non_empty_security(doc.get("security"));

    for (route, raw_item) in paths_obj {
        if !route_matches_prefixes(route, rules.route_prefixes) {
            continue;
        }
        let Ok((item_doc, path_item)) = resolver.deref_value(file, raw_item) else {
            continue;
        };
        let Some(item_map) = path_item.as_object() else {
            continue;
        };
        let path_params = item_map
            .get("parameters")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for &method in HTTP_METHODS {
            let Some(op) = item_map.get(method).and_then(Value::as_object) else {
                continue;
            };
            check_single_operation(
                file,
                content,
                route,
                method,
                &item_doc,
                &path_params,
                op,
                root_has_security,
                cfg,
                rules,
                resolver,
                seen_op_ids,
                route_index,
                diags,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_single_operation(
    file: &str,
    content: &str,
    route: &str,
    method: &str,
    item_doc: &str,
    path_params: &[Value],
    op: &serde_json::Map<String, Value>,
    root_has_security: bool,
    cfg: &OpenApiConfig,
    rules: &EffectiveGroupRules<'_>,
    resolver: &mut RefResolver<'_>,
    seen_op_ids: &mut BTreeMap<String, OpLocation>,
    route_index: &mut BTreeMap<(String, String), Vec<RouteRecord>>,
    diags: &mut Vec<Diagnostic>,
) {
    let line = find_operation_line(content, route, method);
    let upper = method.to_ascii_uppercase();
    let op_label = format!("{upper} {route}");
    route_index
        .entry((upper.clone(), normalize_route_template(route)))
        .or_default()
        .push(RouteRecord {
            group: rules.group_name.to_string(),
            file: file.to_string(),
            route: route.to_string(),
            line,
        });

    let loc = (file.to_string(), route.to_string(), upper);
    check_operation_id(file, line, &op_label, &loc, op, cfg, seen_op_ids, diags);
    check_operation_tags(file, line, &op_label, op, rules.allowed_tags, cfg.severity, diags);
    check_operation_security(
        file,
        line,
        &op_label,
        op,
        root_has_security,
        rules.require_security,
        cfg.severity,
        diags,
    );
    check_enum_parameters(file, line, &op_label, item_doc, path_params, op, cfg, resolver, diags);
    check_operation_responses(
        file,
        line,
        &op_label,
        item_doc,
        op,
        cfg,
        rules.require_response_envelope,
        resolver,
        diags,
    );
}

pub(super) fn check_route_overlaps(
    route_index: &BTreeMap<(String, String), Vec<RouteRecord>>,
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    for ((method, norm_route), entries) in route_index {
        let groups: BTreeSet<&str> = entries.iter().map(|e| e.group.as_str()).collect();
        if groups.len() < 2 {
            continue;
        }
        let group_list: Vec<&str> = groups.into_iter().collect();
        for rec in entries {
            diags.push(
                Diagnostic::new(
                    "openapi/route-overlap",
                    EngineKind::OpenApi,
                    severity,
                    &rec.file,
                    rec.line,
                    format!(
                        "Route '{method} {}' (normalized '{norm_route}') overlaps across OpenAPI groups [{}]",
                        rec.route,
                        group_list.join(", ")
                    ),
                )
                .with_hint("Assign each route exclusively to a single OpenAPI group."),
            );
        }
    }
}

fn route_matches_prefixes(route: &str, prefixes: &[String]) -> bool {
    prefixes.is_empty()
        || prefixes.iter().any(|p| {
            if p == "/" || p.ends_with('/') {
                route.starts_with(p.as_str())
            } else {
                route == p
                    || route
                        .strip_prefix(p.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }
        })
}

pub(super) fn normalize_route_template(route: &str) -> String {
    let mut out = String::with_capacity(route.len());
    let mut in_param = false;
    for ch in route.chars() {
        match ch {
            '{' if !in_param => {
                in_param = true;
                out.push_str("{}");
            }
            '}' if in_param => in_param = false,
            _ if !in_param => out.push(ch),
            _ => {}
        }
    }
    if out.len() > 1 {
        out.trim_end_matches('/').to_string()
    } else {
        out
    }
}

#[allow(clippy::too_many_arguments)]
fn check_operation_id(
    file: &str,
    line: usize,
    op_label: &str,
    loc: &OpLocation,
    op: &serde_json::Map<String, Value>,
    cfg: &OpenApiConfig,
    seen_op_ids: &mut BTreeMap<String, OpLocation>,
    diags: &mut Vec<Diagnostic>,
) {
    let op_id = op
        .get("operationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match op_id {
        None if cfg.require_operation_id => {
            diags.push(
                Diagnostic::new(
                    "openapi/missing-operation-id",
                    EngineKind::OpenApi,
                    cfg.severity,
                    file,
                    line,
                    format!("Operation '{op_label}' is missing a non-empty `operationId`"),
                )
                .with_hint("Add a unique `operationId` to keep generated clients and diagnostics stable."),
            );
        }
        Some(id) => match seen_op_ids.get(id) {
            Some(prev) if prev != loc => {
                diags.push(
                    Diagnostic::new(
                        "openapi/duplicate-operation-id",
                        EngineKind::OpenApi,
                        cfg.severity,
                        file,
                        line,
                        format!(
                            "Duplicate `operationId` '{id}' on '{op_label}' (already used by {} ({} {}))",
                            prev.0, prev.2, prev.1
                        ),
                    )
                    .with_hint("Make every `operationId` unique across the OpenAPI surface."),
                );
            }
            Some(_) => {}
            None => {
                seen_op_ids.insert(id.to_string(), loc.clone());
            }
        },
        None => {}
    }
}

fn check_operation_tags(
    file: &str,
    line: usize,
    op_label: &str,
    op: &serde_json::Map<String, Value>,
    allowed_tags: &[String],
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    if allowed_tags.is_empty() {
        return;
    }
    let tags: Vec<&str> = op
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if tags.is_empty() {
        diags.push(
            Diagnostic::new(
                "openapi/invalid-tag",
                EngineKind::OpenApi,
                severity,
                file,
                line,
                format!("Operation '{op_label}' must declare at least one tag from allowed_tags"),
            )
            .with_hint(format!("Allowed tags: [{}]", allowed_tags.join(", "))),
        );
        return;
    }
    for tag in tags {
        if !allowed_tags.iter().any(|a| a == tag) {
            diags.push(
                Diagnostic::new(
                    "openapi/invalid-tag",
                    EngineKind::OpenApi,
                    severity,
                    file,
                    line,
                    format!("Operation '{op_label}' uses disallowed tag '{tag}'"),
                )
                .with_hint(format!("Allowed tags: [{}]", allowed_tags.join(", "))),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_operation_security(
    file: &str,
    line: usize,
    op_label: &str,
    op: &serde_json::Map<String, Value>,
    root_has_security: bool,
    require_security: bool,
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    if !require_security {
        return;
    }
    let effective = match op.get("security") {
        Some(op_sec) => has_non_empty_security(Some(op_sec)),
        None => root_has_security,
    };
    if !effective {
        diags.push(
            Diagnostic::new(
                "openapi/missing-security",
                EngineKind::OpenApi,
                severity,
                file,
                line,
                format!("Operation '{op_label}' has no active security requirement"),
            )
            .with_hint("Declare a non-empty `security` scheme on the operation or document root (without empty `{}` optional entries)."),
        );
    }
}

/// In OpenAPI 3.x, `security` is an OR-list where an empty object `{}` permits anonymous access.
/// Require a non-empty list where every alternative enforces at least one security scheme.
fn has_non_empty_security(val: Option<&Value>) -> bool {
    val.and_then(Value::as_array).is_some_and(|arr| {
        !arr.is_empty()
            && arr
                .iter()
                .all(|item| item.as_object().is_some_and(|m| !m.is_empty()))
    })
}

#[allow(clippy::too_many_arguments)]
fn check_enum_parameters(
    file: &str,
    line: usize,
    op_label: &str,
    item_doc: &str,
    path_params: &[Value],
    op: &serde_json::Map<String, Value>,
    cfg: &OpenApiConfig,
    resolver: &mut RefResolver<'_>,
    diags: &mut Vec<Diagnostic>,
) {
    if cfg.require_enum_parameters.is_empty() {
        return;
    }
    let mut merged: BTreeMap<(String, String), (String, Value)> = BTreeMap::new();
    let op_params = op.get("parameters").and_then(Value::as_array);
    for raw in path_params.iter().chain(op_params.into_iter().flatten()) {
        let Ok((p_doc, p_val)) = resolver.deref_value(item_doc, raw) else {
            continue;
        };
        let Some(p_obj) = p_val.as_object() else {
            continue;
        };
        let Some(name) = p_obj.get("name").and_then(Value::as_str) else {
            continue;
        };
        let loc = p_obj.get("in").and_then(Value::as_str).unwrap_or("");
        merged.insert((name.to_ascii_lowercase(), loc.to_string()), (p_doc, p_val));
    }

    for ((name_lower, _), (p_doc, p_val)) in merged {
        if !cfg
            .require_enum_parameters
            .iter()
            .any(|req| req.eq_ignore_ascii_case(&name_lower))
        {
            continue;
        }
        let has_enum = p_val
            .get("schema")
            .is_some_and(|s| schema_declares_enum(&p_doc, s, resolver));
        if !has_enum {
            let display_name = p_val.get("name").and_then(Value::as_str).unwrap_or(&name_lower);
            diags.push(
                Diagnostic::new(
                    "openapi/non-enum-parameter",
                    EngineKind::OpenApi,
                    cfg.severity,
                    file,
                    line,
                    format!(
                        "Parameter '{display_name}' on '{op_label}' must declare an explicit `enum`"
                    ),
                )
                .with_hint("Define `schema.enum` (or `schema.items.enum` for arrays) instead of an unconstrained string."),
            );
        }
    }
}
