use super::*;
use crate::config::OpenApiGroupConfig;
use crate::model::Severity;

fn snap(rel_path: &str, content: &str) -> FileSnapshot {
    FileSnapshot {
        rel_path: rel_path.to_string(),
        line_count: content.lines().count(),
        content: content.to_string(),
    }
}

const COMMON_YAML: &str = r#"
components:
  schemas:
    Envelope:
      type: object
      required: [code, data]
      properties:
        code:
          type: integer
        data:
          type: object
          nullable: true
    BadPayload:
      type: object
      required: [id]
      properties:
        id:
          type: string
        nickname:
          type: string
        note:
          type: ["string", "null"]
"#;

const PUBLIC_YAML: &str = r##"
openapi: "3.1.0"
info: { title: Public API, version: "1.0" }
paths:
  /api/v1/users/{id}:
    get:
      operationId: getUser
      tags: [users]
      parameters:
        - name: sort
          in: query
          schema: { type: string }
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                allOf:
                  - $ref: "../common.yaml#/components/schemas/Envelope"
                  - type: object
                    required: [payload]
                    properties:
                      payload:
                        $ref: "../common.yaml#/components/schemas/BadPayload"
  /api/v1/broken:
    post:
      tags: [unknown-tag]
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                $ref: "#/components/schemas/DoesNotExist"
        "201":
          description: remote
          content:
            application/json:
              schema:
                $ref: "https://example.com/schema.json"
"##;

const INTERNAL_YAML: &str = r#"
openapi: "3.0.3"
info: { title: Internal API, version: "1.0" }
paths:
  /api/v1/users/{userId}:
    get:
      operationId: getUser
      tags: [users]
      responses:
        "204": { description: no content }
"#;

#[test]
fn openapi_validates_refs_operation_id_tags_security_enums_envelope_and_explicit_fields() {
    let files = vec![
        snap("api/common.yaml", COMMON_YAML),
        snap("api/public/openapi.yaml", PUBLIC_YAML),
        snap("api/internal/openapi.yaml", INTERNAL_YAML),
    ];
    let cfg = OpenApiConfig {
        groups: vec![
            OpenApiGroupConfig {
                name: "public".into(),
                paths: vec!["api/public/*.yaml".into()],
                exclude: vec![],
                route_prefixes: None,
                require_security: Some(false),
                require_response_envelope: Some(vec!["code".into(), "data".into()]),
                allowed_tags: None,
            },
            OpenApiGroupConfig {
                name: "internal".into(),
                paths: vec!["api/internal/*.yaml".into()],
                exclude: vec![],
                route_prefixes: None,
                require_security: Some(true),
                require_response_envelope: Some(vec![]),
                allowed_tags: None,
            },
        ],
        require_operation_id: true,
        allowed_tags: vec!["users".into()],
        forbid_route_overlap: true,
        require_explicit_response_fields: true,
        require_enum_parameters: vec!["sort".into()],
        forbid_remote_refs: true,
        severity: Severity::Error,
        ..OpenApiConfig::default()
    };

    let diags = run_openapi(&cfg, &files).unwrap();
    let rules: Vec<&str> = diags.iter().map(|d| d.rule_id.as_str()).collect();
    for expected in [
        "openapi/non-enum-parameter",
        "openapi/implicit-response-fields",
        "openapi/missing-operation-id",
        "openapi/duplicate-operation-id",
        "openapi/invalid-tag",
        "openapi/broken-ref",
        "openapi/remote-ref",
        "openapi/missing-security",
        "openapi/route-overlap",
    ] {
        assert!(rules.contains(&expected), "expected {expected} in {diags:#?}");
    }
    let implicit: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "openapi/implicit-response-fields")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(implicit.len(), 1);
    assert!(implicit[0].contains("nickname"));
    assert!(!diags.iter().any(|d| d.rule_id == "openapi/missing-response-envelope" && d.message.contains("/api/v1/users")));
}

#[test]
fn openapi_detects_circular_refs_path_escape_and_explicit_empty_security_override() {
    let spec = r##"
openapi: "3.0.3"
info: { title: Test, version: "1.0" }
security:
  - bearerAuth: []
paths:
  /open:
    get:
      operationId: openOp
      security: []
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                $ref: "#/components/schemas/NodeA"
  /escape:
    get:
      operationId: escapeOp
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                $ref: "../../outside.yaml#/Foo"
components:
  schemas:
    NodeA:
      $ref: "#/components/schemas/NodeB"
    NodeB:
      $ref: "#/components/schemas/NodeA"
"##;
    let files = vec![snap("api/spec.yaml", spec)];
    let cfg = OpenApiConfig {
        paths: vec!["api/*.yaml".into()],
        require_security: true,
        require_response_envelope: vec!["data".into()],
        ..OpenApiConfig::default()
    };

    let diags = run_openapi(&cfg, &files).unwrap();
    assert!(diags.iter().any(|d| d.rule_id == "openapi/missing-security" && d.message.contains("/open")));
    assert!(!diags.iter().any(|d| d.rule_id == "openapi/missing-security" && d.message.contains("/escape")));
    assert!(diags.iter().any(|d| d.rule_id == "openapi/broken-ref" && d.message.contains("circular")));
    assert!(diags.iter().any(|d| d.rule_id == "openapi/broken-ref" && d.message.contains("escapes repository root")));
}

#[test]
fn openapi_clean_json_spec_and_route_prefix_filtering_pass() {
    let spec = r#"{
  "openapi": "3.0.3",
  "info": { "title": "Orders", "version": "1.0" },
  "security": [{ "apiKey": [] }],
  "paths": {
    "/api/v1/orders": {
      "get": {
        "operationId": "listOrders",
        "tags": ["orders"],
        "parameters": [
          { "name": "sort", "in": "query", "schema": { "type": "string", "enum": ["created_at", "total"] } }
        ],
        "responses": {
          "200": {
            "description": "ok",
            "content": {
              "application/json": {
                "schema": {
                  "type": "object",
                  "required": ["code", "data"],
                  "properties": {
                    "code": { "type": "integer" },
                    "data": { "type": "array", "items": { "type": "string" } }
                  }
                }
              }
            }
          }
        }
      }
    },
    "/internal/ignored": {
      "get": { "responses": { "200": { "description": "ignored by prefix" } } }
    }
  }
}"#;
    let files = vec![snap("api/orders.json", spec)];
    let cfg = OpenApiConfig {
        paths: vec!["api/*.json".into()],
        route_prefixes: vec!["/api/v1/".into()],
        require_operation_id: true,
        allowed_tags: vec!["orders".into()],
        require_security: true,
        require_explicit_response_fields: true,
        require_enum_parameters: vec!["sort".into()],
        require_response_envelope: vec!["code".into(), "data".into()],
        ..OpenApiConfig::default()
    };

    let diags = run_openapi(&cfg, &files).unwrap();
    assert!(diags.is_empty(), "expected clean spec, got: {diags:#?}");
}

const P1_SHARED_FRAG: &str = r##"
components:
  schemas:
    Wrapper:
      type: object
      required: [nested]
      properties:
        nested:
          $ref: "#/components/schemas/MissingInFragment"
"##;

const P1_SPEC: &str = r##"
openapi: "3.1.0"
info: { title: EdgeCases, version: "1.0" }
paths:
  /api/v1/users/{id}:
    get:
      operationId: getById
      security:
        - {}
        - bearerAuth: []
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                type: object
                required: [createdBy, updatedBy, profile, base]
                properties:
                  createdBy: { $ref: "#/components/schemas/User" }
                  updatedBy: { $ref: "#/components/schemas/User" }
                  profile:
                    anyOf:
                      - $ref: "#/components/schemas/CleanProfile"
                      - type: "null"
                  base:
                    allOf:
                      - $ref: "#/components/schemas/BaseEmail"
                      - required: [email]
  /api/v1/users:
    get:
      operationId: listUsers
      security:
        - bearerAuth: []
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                $ref: "../shared.yaml#/components/schemas/Wrapper"
  /api/v10/other:
    get:
      operationId: v10Op
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                $ref: "%2fshared.yaml#/components/schemas/Wrapper"
        "201":
          description: file uri
          content:
            application/json:
              schema:
                $ref: "file:///etc/passwd"
components:
  schemas:
    User:
      type: object
      required: [id]
      properties:
        id: { type: string }
        nickname: { type: string }
    CleanProfile:
      type: object
      required: [bio]
      properties:
        bio: { type: string }
    BaseEmail:
      type: object
      properties:
        email: { type: string }
"##;

#[test]
fn openapi_p1_regressions_refs_security_prefixes_shared_refs_31_nullable_and_exact_lines() {
    let files = vec![snap("shared.yaml", P1_SHARED_FRAG), snap("api/spec.yaml", P1_SPEC)];
    let cfg = OpenApiConfig {
        paths: vec!["api/spec.yaml".into()],
        groups: vec![OpenApiGroupConfig {
            name: "v1".into(),
            paths: vec!["api/spec.yaml".into()],
            exclude: vec![],
            route_prefixes: Some(vec!["/api/v1".into()]),
            require_security: Some(true),
            require_response_envelope: None,
            allowed_tags: None,
        }],
        require_operation_id: true,
        require_explicit_response_fields: true,
        forbid_remote_refs: false,
        forbid_route_overlap: false,
        ..OpenApiConfig::default()
    };

    let diags = run_openapi(&cfg, &files).unwrap();
    assert!(diags.iter().any(|d| d.rule_id == "openapi/broken-ref" && d.message.contains("%2fshared.yaml")));
    assert!(diags.iter().any(|d| d.rule_id == "openapi/broken-ref" && d.message.contains("file:///etc/passwd")));
    assert!(diags.iter().any(|d| d.rule_id == "openapi/broken-ref" && d.file == "shared.yaml" && d.message.contains("MissingInFragment")));
    assert!(!diags.iter().any(|d| d.rule_id == "openapi/duplicate-operation-id"));
    assert!(diags.iter().any(|d| d.rule_id == "openapi/missing-security" && d.message.contains("/api/v1/users/{id}")));
    assert!(!diags.iter().any(|d| d.rule_id == "openapi/missing-security" && d.message.contains("/api/v10/other")));
    let implicit: Vec<&str> = diags
        .iter()
        .filter(|d| d.rule_id == "openapi/implicit-response-fields")
        .map(|d| d.message.as_str())
        .collect();
    assert!(implicit.iter().any(|m| m.contains("createdBy.nickname")), "{implicit:?}");
    assert!(implicit.iter().any(|m| m.contains("updatedBy.nickname")), "{implicit:?}");
    assert!(!implicit.iter().any(|m| m.contains("profile") || m.contains("email")), "{implicit:?}");
    let list_line = refs::find_operation_line(P1_SPEC, "/api/v1/users", "get");
    let id_line = refs::find_operation_line(P1_SPEC, "/api/v1/users/{id}", "get");
    assert!(list_line > id_line + 15, "list_line={list_line}, id_line={id_line}");
}
