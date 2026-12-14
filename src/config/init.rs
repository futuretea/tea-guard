use crate::model::RepoInitProfile;
use std::fmt::Write;

pub fn render_init_template() -> &'static str {
    r#"# tea-guard v1 configuration
# Built-in defaults (size ratchet, no-cycles, pattern presets) are enabled automatically
# when `extends_defaults` is true (the default).
version: 1
extends_defaults: true

# Disable specific built-in rules or presets:
# disable:
#   - no-bare-to-throw
#   - graph/no-cycles
#   - size

# Extra paths to exclude (in addition to .gitignore and built-in excludes):
# exclude:
#   - "generated/**"

# Incremental size ratchet thresholds:
# size:
#   exclude_tests: true
#   max_file_lines: 600
#   max_func_lines: 80
#   max_cyclomatic: 15
#   legacy_growth_limit: 30
#   legacy_func_growth_limit: 10

# Dependency graph boundaries:
# graph:
#   layer_stacks:
#     - name: core
#       layers:
#         - name: domain
#           paths: ["src/domain/**"]
#         - name: app
#           paths: ["src/app/**"]
#   isolate:
#     - name: features
#       pattern: "src/features/*/**"
#   forbid_imports:
#     - name: no-direct-db
#       from: ["src/ui/**"]
#       to: ["src/db/**"]

# Custom regex / Tree-sitter query rules:
# pattern:
#   rules:
#     - id: no-todo-fixme
#       paths: ["src/**"]
#       regex: "TODO\\(blocker\\)"
#       message: "Resolve blocker TODO before merging"

# External command plugins (require explicit `tea-guard trust` before execution):
# plugins:
#   - id: custom-check
#     argv: ["scripts/check.sh"]
#     protocol: exit-code
#     timeout_ms: 30000
"#
}

fn yaml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

/// Escape glob metacharacters so literal doc file paths (e.g. `docs/routes/[id].md`)
/// compile cleanly as exact matches in `globset`.
fn escape_glob_literal(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '*' | '?' | '[' | ']' | '{' | '}' => {
                out.push('[');
                out.push(ch);
                out.push(']');
            }
            _ => out.push(ch),
        }
    }
    out
}

fn is_profile_empty(profile: &RepoInitProfile) -> bool {
    profile.languages.is_empty()
        && profile.doc_paths.is_empty()
        && !profile.has_tests
        && profile.sql_paths.is_empty()
        && profile.openapi_paths.is_empty()
}

pub fn render_smart_init(profile: &RepoInitProfile) -> String {
    if is_profile_empty(profile) {
        return render_init_template().to_string();
    }

    let mut out = String::new();
    let _ = writeln!(out, "# tea-guard v1 configuration (auto-detected starter)");
    if !profile.languages.is_empty() {
        let _ = writeln!(out, "# Detected languages: {}", profile.languages.join(", "));
    }
    if !profile.code_roots.is_empty() {
        let _ = writeln!(out, "# Detected source roots: {}", profile.code_roots.join(", "));
    }
    if profile.existing_cycles > 0 {
        let _ = writeln!(
            out,
            "# Note: {} existing import cycle(s) detected; default diff-mode no-cycles only blocks newly introduced cycles.",
            profile.existing_cycles
        );
    }
    let _ = writeln!(out, "version: 1");
    let _ = writeln!(out, "extends_defaults: true");

    write_init_size_section(&mut out, profile);
    write_init_docs_section(&mut out, profile);
    write_init_openapi_section(&mut out, profile);
    write_init_sql_section(&mut out, profile);
    write_init_hints(&mut out, profile);
    out
}

fn write_init_size_section(out: &mut String, profile: &RepoInitProfile) {
    let has_active_size = profile.has_tests || !profile.size_excludes.is_empty();
    if !(has_active_size || profile.has_oversized_tsx) {
        return;
    }
    if has_active_size {
        let _ = writeln!(out, "\nsize:");
        if profile.has_tests {
            let _ = writeln!(out, "  exclude_tests: true");
        }
        if !profile.size_excludes.is_empty() {
            let _ = writeln!(out, "  exclude:");
            for p in &profile.size_excludes {
                let _ = writeln!(out, "    - {}", yaml_quote(p));
            }
        }
    } else {
        let _ = writeln!(out, "\n# size:");
    }
    if profile.has_oversized_tsx {
        let _ = writeln!(
            out,
            "  # JSX/TSX view components often exceed default function thresholds; uncomment to tune:"
        );
        let _ = writeln!(out, "  # overrides:");
        let _ = writeln!(out, "  #   - paths: [\"**/*.tsx\"]");
        let _ = writeln!(out, "  #     max_func_lines: 200");
        let _ = writeln!(out, "  #     max_cyclomatic: 30");
    }
}

fn write_init_openapi_section(out: &mut String, profile: &RepoInitProfile) {
    if profile.openapi_paths.is_empty() {
        return;
    }
    if profile.openapi_active {
        let _ = writeln!(out, "\nopenapi:");
        let _ = writeln!(out, "  paths:");
        for p in &profile.openapi_paths {
            let _ = writeln!(out, "    - {}", yaml_quote(&escape_glob_literal(p)));
        }
        let _ = writeln!(out, "  forbid_remote_refs: true");
    } else {
        let _ = writeln!(
            out,
            "\n# OpenAPI 3.x specs detected with existing violations; uncomment after fixing:"
        );
        let _ = writeln!(out, "# openapi:");
        let _ = writeln!(out, "#   paths:");
        for p in &profile.openapi_paths {
            let _ = writeln!(out, "#     - {}", yaml_quote(&escape_glob_literal(p)));
        }
        let _ = writeln!(out, "#   forbid_remote_refs: true");
    }
}

fn write_init_sql_section(out: &mut String, profile: &RepoInitProfile) {
    if profile.sql_paths.is_empty() {
        return;
    }
    let dialect = profile.sql_dialect.as_deref().unwrap_or("generic");
    if let Some(preset) = profile.sql_preset.as_deref() {
        let _ = writeln!(out, "\nsql:");
        let _ = writeln!(out, "  dialect: {dialect}");
        let _ = writeln!(out, "  preset: {preset}");
        if preset == "safe" {
            let _ = writeln!(
                out,
                "  # Upgrade to `preset: recommended` when ready for full dialect guardrails."
            );
        }
        let _ = writeln!(out, "  paths:");
        for p in &profile.sql_paths {
            let _ = writeln!(out, "    - {}", yaml_quote(p));
        }
        if !profile.sql_exclude.is_empty() {
            let _ = writeln!(out, "  exclude:");
            for p in &profile.sql_exclude {
                let _ = writeln!(out, "    - {}", yaml_quote(p));
            }
        }
    } else {
        let _ = writeln!(
            out,
            "\n# SQL migrations detected with existing violations; uncomment and tune when ready:"
        );
        let _ = writeln!(out, "# sql:");
        let _ = writeln!(out, "#   dialect: {dialect}");
        let _ = writeln!(out, "#   preset: safe");
        let _ = writeln!(out, "#   paths:");
        for p in &profile.sql_paths {
            let _ = writeln!(out, "#     - {}", yaml_quote(p));
        }
        if !profile.sql_exclude.is_empty() {
            let _ = writeln!(out, "#   exclude:");
            for p in &profile.sql_exclude {
                let _ = writeln!(out, "#     - {}", yaml_quote(p));
            }
        }
    }
}

fn write_init_docs_section(out: &mut String, profile: &RepoInitProfile) {
    if profile.doc_paths.is_empty() {
        return;
    }
    let _ = writeln!(out, "\ndocs:");
    let _ = writeln!(out, "  paths:");
    for p in &profile.doc_paths {
        let _ = writeln!(out, "    - {}", yaml_quote(p));
    }
    if !profile.broken_doc_files.is_empty() {
        let _ = writeln!(
            out,
            "  # Excluded legacy docs with existing broken path references (remove once repaired):"
        );
        let _ = writeln!(out, "  exclude:");
        for p in &profile.broken_doc_files {
            let _ = writeln!(out, "    - {}", yaml_quote(&escape_glob_literal(p)));
        }
    }
}

fn write_init_hints(out: &mut String, profile: &RepoInitProfile) {
    let sample_root = profile
        .code_roots
        .first()
        .map(String::as_str)
        .unwrap_or("src");
    let _ = writeln!(out, "\n# Directory hygiene (uncomment and tune to your layout):");
    let _ = writeln!(out, "# structure:");
    let _ = writeln!(out, "#   paths: [\"{sample_root}/**\"]");
    let _ = writeln!(
        out,
        "#   forbid_dir_names: [\"utils\", \"common\", \"misc\", \"helpers\", \"shared\"]"
    );
    let _ = writeln!(out, "#   max_files_per_dir: 15");
    let _ = writeln!(
        out,
        "\n# Architecture boundaries (uncomment to enforce layer stacks / forbidden imports):"
    );
    let _ = writeln!(out, "# graph:");
    let _ = writeln!(out, "#   layer_stacks:");
    let _ = writeln!(out, "#     - name: core");
    let _ = writeln!(out, "#       scope: \"{sample_root}/**\"");
    let _ = writeln!(out, "#       layers:");
    let _ = writeln!(out, "#         - name: domain");
    let _ = writeln!(out, "#           paths: [\"{sample_root}/domain/**\"]");
    let _ = writeln!(out, "#         - name: app");
    let _ = writeln!(out, "#           paths: [\"{sample_root}/app/**\"]");
}

pub fn format_init_summary(profile: &RepoInitProfile, minimal: bool) -> String {
    if minimal || is_profile_empty(profile) {
        return String::new();
    }
    let mut lines = Vec::new();
    if !profile.languages.is_empty() {
        lines.push(format!("  languages: {}", profile.languages.join(", ")));
    }
    if profile.has_tests {
        lines.push("  size: enabled exclude_tests: true".to_string());
    }
    if !profile.doc_paths.is_empty() {
        let excluded = if profile.broken_doc_files.is_empty() {
            String::new()
        } else {
            format!(" ({} legacy doc(s) auto-excluded)", profile.broken_doc_files.len())
        };
        lines.push(format!(
            "  docs: watching {} path pattern(s){excluded}",
            profile.doc_paths.len()
        ));
    }
    if !profile.openapi_paths.is_empty() {
        let status = if profile.openapi_active {
            "enabled"
        } else {
            "detected (commented starter due to existing violations)"
        };
        lines.push(format!(
            "  openapi: {status} for {} spec(s)",
            profile.openapi_paths.len()
        ));
    }
    if !profile.sql_paths.is_empty() {
        let dialect = profile.sql_dialect.as_deref().unwrap_or("generic");
        let status = match profile.sql_preset.as_deref() {
            Some(p) => format!("enabled (dialect={dialect}, preset={p})"),
            None => format!("detected (dialect={dialect}, commented starter due to existing violations)"),
        };
        lines.push(format!(
            "  sql: {status} for {} pattern(s)",
            profile.sql_paths.len()
        ));
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}
