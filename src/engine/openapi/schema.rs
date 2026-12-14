use super::refs::RefResolver;
use crate::config::OpenApiConfig;
use crate::model::{Diagnostic, EngineKind, Severity};
use serde_json::Value;
use std::collections::HashSet;

const MAX_SCHEMA_DEPTH: usize = 12;
const MAX_SCHEMA_VISITS: usize = 512;

pub(super) fn schema_declares_enum(
    doc: &str,
    schema: &Value,
    resolver: &mut RefResolver<'_>,
) -> bool {
    let Ok((s_doc, s_val)) = resolver.deref_value(doc, schema) else {
        return false;
    };
    if has_non_empty_enum(&s_val) {
        return true;
    }
    s_val
        .get("items")
        .and_then(|items| resolver.deref_value(&s_doc, items).ok())
        .is_some_and(|(_, item_val)| has_non_empty_enum(&item_val))
}

fn has_non_empty_enum(val: &Value) -> bool {
    val.get("enum")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_operation_responses(
    file: &str,
    line: usize,
    op_label: &str,
    item_doc: &str,
    op: &serde_json::Map<String, Value>,
    cfg: &OpenApiConfig,
    envelope_fields: &[String],
    resolver: &mut RefResolver<'_>,
    diags: &mut Vec<Diagnostic>,
) {
    if envelope_fields.is_empty() && !cfg.require_explicit_response_fields {
        return;
    }
    let Some(responses) = op.get("responses").and_then(Value::as_object) else {
        return;
    };
    for (status, raw_resp) in responses {
        if !status.starts_with('2') || status == "204" {
            continue;
        }
        let Ok((r_doc, resp_val)) = resolver.deref_value(item_doc, raw_resp) else {
            continue;
        };
        let Some(content) = resp_val.get("content").and_then(Value::as_object) else {
            continue;
        };
        for (media, media_obj) in content {
            if !is_json_media_type(media) {
                continue;
            }
            let Some(raw_schema) = media_obj.get("schema") else {
                continue;
            };
            if !envelope_fields.is_empty() {
                check_response_envelope(
                    file,
                    line,
                    op_label,
                    status,
                    &r_doc,
                    raw_schema,
                    envelope_fields,
                    cfg.severity,
                    resolver,
                    diags,
                );
            }
            if cfg.require_explicit_response_fields {
                let mut ctx = ExplicitFieldCtx {
                    file,
                    line,
                    op_label,
                    status,
                    severity: cfg.severity,
                    active_refs: HashSet::new(),
                    remaining_visits: MAX_SCHEMA_VISITS,
                    diags,
                };
                let empty_req = HashSet::new();
                check_explicit_fields(&mut ctx, &r_doc, raw_schema, "", &empty_req, 0, resolver);
            }
        }
    }
}

fn is_json_media_type(media: &str) -> bool {
    let base = media
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    base == "application/json" || base.ends_with("+json")
}

#[allow(clippy::too_many_arguments)]
fn check_response_envelope(
    file: &str,
    line: usize,
    op_label: &str,
    status: &str,
    doc: &str,
    raw_schema: &Value,
    envelope_fields: &[String],
    severity: Severity,
    resolver: &mut RefResolver<'_>,
    diags: &mut Vec<Diagnostic>,
) {
    let props = collect_top_level_properties(doc, raw_schema, resolver, 0);
    let missing: Vec<&str> = envelope_fields
        .iter()
        .filter(|f| !props.contains(f.as_str()))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        diags.push(
            Diagnostic::new(
                "openapi/missing-response-envelope",
                EngineKind::OpenApi,
                severity,
                file,
                line,
                format!(
                    "Response {status} on '{op_label}' is missing envelope field(s): [{}]",
                    missing.join(", ")
                ),
            )
            .with_hint(format!(
                "Ensure 2xx JSON responses include top-level properties [{}].",
                envelope_fields.join(", ")
            )),
        );
    }
}

fn collect_top_level_properties(
    doc: &str,
    raw_schema: &Value,
    resolver: &mut RefResolver<'_>,
    depth: usize,
) -> HashSet<String> {
    let mut props = HashSet::new();
    if depth >= MAX_SCHEMA_DEPTH {
        return props;
    }
    let Ok((s_doc, schema)) = resolver.deref_value(doc, raw_schema) else {
        return props;
    };
    if let Some(map) = schema.get("properties").and_then(Value::as_object) {
        props.extend(map.keys().cloned());
    }
    if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            props.extend(collect_top_level_properties(&s_doc, sub, resolver, depth + 1));
        }
    }
    props
}

struct ExplicitFieldCtx<'a> {
    file: &'a str,
    line: usize,
    op_label: &'a str,
    status: &'a str,
    severity: Severity,
    active_refs: HashSet<(String, String)>,
    remaining_visits: usize,
    diags: &'a mut Vec<Diagnostic>,
}

fn collect_combined_required(
    doc: &str,
    schema: &Value,
    inherited: &HashSet<String>,
    resolver: &mut RefResolver<'_>,
    depth: usize,
) -> HashSet<String> {
    let mut req = inherited.clone();
    if let Some(arr) = schema.get("required").and_then(Value::as_array) {
        for item in arr.iter().filter_map(Value::as_str) {
            req.insert(item.to_string());
        }
    }
    if depth < MAX_SCHEMA_DEPTH {
        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            for sub in all_of {
                if let Ok((sub_doc, sub_val)) = resolver.deref_value(doc, sub) {
                    req.extend(collect_combined_required(
                        &sub_doc,
                        &sub_val,
                        &HashSet::new(),
                        resolver,
                        depth + 1,
                    ));
                }
            }
        }
    }
    req
}

fn check_explicit_fields(
    ctx: &mut ExplicitFieldCtx<'_>,
    doc: &str,
    raw_schema: &Value,
    path_prefix: &str,
    inherited_required: &HashSet<String>,
    depth: usize,
    resolver: &mut RefResolver<'_>,
) {
    if depth >= MAX_SCHEMA_DEPTH || ctx.remaining_visits == 0 {
        return;
    }
    ctx.remaining_visits -= 1;

    let mut active_key = None;
    let (s_doc, schema) = if let Some(ref_str) = raw_schema
        .as_object()
        .and_then(|m| m.get("$ref"))
        .and_then(Value::as_str)
    {
        let Ok((target_doc, target_ptr, resolved)) = resolver.resolve_ref_detailed(doc, ref_str)
        else {
            return;
        };
        let key = (target_doc.clone(), target_ptr);
        if !ctx.active_refs.insert(key.clone()) {
            return;
        }
        active_key = Some(key);
        (target_doc, resolved)
    } else {
        (doc.to_string(), raw_schema.clone())
    };

    let combined_req = collect_combined_required(&s_doc, &schema, inherited_required, resolver, depth);
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        check_object_properties(ctx, &s_doc, props, &combined_req, path_prefix, depth, resolver);
    }
    check_nested_compositions(ctx, &s_doc, &schema, &combined_req, path_prefix, depth, resolver);

    if let Some(key) = active_key {
        ctx.active_refs.remove(&key);
    }
}

fn check_nested_compositions(
    ctx: &mut ExplicitFieldCtx<'_>,
    s_doc: &str,
    schema: &Value,
    combined_req: &HashSet<String>,
    path_prefix: &str,
    depth: usize,
    resolver: &mut RefResolver<'_>,
) {
    if let Some(items) = schema.get("items") {
        let arr_prefix = if path_prefix.is_empty() {
            "[]".to_string()
        } else {
            format!("{path_prefix}[]")
        };
        let empty = HashSet::new();
        check_explicit_fields(ctx, s_doc, items, &arr_prefix, &empty, depth + 1, resolver);
    }
    if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            check_explicit_fields(ctx, s_doc, sub, path_prefix, combined_req, depth + 1, resolver);
        }
    }
    for union_key in ["anyOf", "oneOf"] {
        if let Some(branches) = schema.get(union_key).and_then(Value::as_array) {
            for sub in branches {
                if !is_pure_null_schema(sub) {
                    check_explicit_fields(
                        ctx,
                        s_doc,
                        sub,
                        path_prefix,
                        combined_req,
                        depth + 1,
                        resolver,
                    );
                }
            }
        }
    }
}

fn check_object_properties(
    ctx: &mut ExplicitFieldCtx<'_>,
    s_doc: &str,
    props: &serde_json::Map<String, Value>,
    req_set: &HashSet<String>,
    path_prefix: &str,
    depth: usize,
    resolver: &mut RefResolver<'_>,
) {
    let empty = HashSet::new();
    for (prop_name, prop_schema) in props {
        let field_path = if path_prefix.is_empty() {
            prop_name.clone()
        } else {
            format!("{path_prefix}.{prop_name}")
        };
        let is_required = req_set.contains(prop_name);
        let is_nullable = schema_is_explicitly_nullable(s_doc, prop_schema, resolver, 0);
        if !is_required && !is_nullable {
            ctx.diags.push(
                Diagnostic::new(
                    "openapi/implicit-response-fields",
                    EngineKind::OpenApi,
                    ctx.severity,
                    ctx.file,
                    ctx.line,
                    format!(
                        "Response {} on '{}' field '{}' is neither in `required` nor explicitly nullable",
                        ctx.status, ctx.op_label, field_path
                    ),
                )
                .with_hint("List the property in `required` or mark it nullable (`nullable: true`, `type: [..., \"null\"]`, or `anyOf`/`oneOf` with `type: \"null\"`)."),
            );
        }
        check_explicit_fields(ctx, s_doc, prop_schema, &field_path, &empty, depth + 1, resolver);
    }
}

fn is_pure_null_schema(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("null")
}

fn schema_is_explicitly_nullable(
    doc: &str,
    raw: &Value,
    resolver: &mut RefResolver<'_>,
    depth: usize,
) -> bool {
    if depth >= MAX_SCHEMA_DEPTH {
        return false;
    }
    if raw_schema_is_nullable(doc, raw, resolver, depth) {
        return true;
    }
    resolver
        .deref_value(doc, raw)
        .ok()
        .is_some_and(|(s_doc, resolved)| raw_schema_is_nullable(&s_doc, &resolved, resolver, depth + 1))
}

fn raw_schema_is_nullable(
    doc: &str,
    schema: &Value,
    resolver: &mut RefResolver<'_>,
    depth: usize,
) -> bool {
    if schema.get("nullable").and_then(Value::as_bool) == Some(true) || is_pure_null_schema(schema) {
        return true;
    }
    if schema
        .get("type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|t| t.as_str() == Some("null")))
    {
        return true;
    }
    for union_key in ["anyOf", "oneOf"] {
        if let Some(branches) = schema.get(union_key).and_then(Value::as_array) {
            if branches
                .iter()
                .any(|sub| schema_is_explicitly_nullable(doc, sub, resolver, depth + 1))
            {
                return true;
            }
        }
    }
    false
}
