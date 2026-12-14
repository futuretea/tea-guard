use crate::config::{self, OpenApiConfig};
use crate::engine::{openapi, sql};
use crate::model::{is_test_path, normalize_rel_path, FileSnapshot, Severity};
use std::collections::{BTreeMap, BTreeSet};

const IGNORED_SEGMENTS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "testdata",
    "fixture",
    "fixtures",
    "__fixtures__",
    "mocks",
    "third_party",
    "third-party-projects",
    "node_modules",
    "vendor",
    "target",
    "dist",
    ".project",
    ".auto-runs",
];

const MIGRATION_SEGMENTS: &[&str] = &["migrations", "drizzle", "flyway", "liquibase", "migrate"];

pub(super) struct SqlInitDetection {
    pub(super) paths: Vec<String>,
    pub(super) exclude: Vec<String>,
    pub(super) dialect: Option<String>,
    pub(super) preset: Option<String>,
    pub(super) size_excludes: Vec<String>,
}

pub(super) struct OpenApiInitDetection {
    pub(super) paths: Vec<String>,
    pub(super) active: bool,
    pub(super) size_excludes: Vec<String>,
}

fn has_ignored_segment(rel: &str) -> bool {
    rel.split('/').any(|seg| {
        let low = seg.to_ascii_lowercase();
        IGNORED_SEGMENTS.contains(&low.as_str())
    })
}

fn is_down_migration(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    let fname = low.rsplit('/').next().unwrap_or(&low);
    fname == "down.sql"
        || fname.ends_with(".down.sql")
        || fname.ends_with("_down.sql")
        || fname.ends_with("-down.sql")
        || low.split('/').any(|seg| seg == "down")
}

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

fn find_migration_root(rel: &str) -> Option<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() < 2 {
        return None;
    }
    let dir_parts = &parts[..parts.len() - 1];
    let idx = dir_parts.iter().position(|seg| {
        let low = seg.to_ascii_lowercase();
        MIGRATION_SEGMENTS.contains(&low.as_str())
    })?;
    Some(dir_parts[..=idx].join("/"))
}

pub(super) fn detect_sql_init(files: &[FileSnapshot]) -> SqlInitDetection {
    let mut by_root: BTreeMap<String, Vec<&FileSnapshot>> = BTreeMap::new();
    for f in files {
        let rel = normalize_rel_path(&f.rel_path);
        if !rel.ends_with(".sql") || is_test_path(&rel) || has_ignored_segment(&rel) {
            continue;
        }
        if let Some(root) = find_migration_root(&rel) {
            by_root.entry(root).or_default().push(f);
        }
    }
    if by_root.is_empty() {
        return SqlInitDetection {
            paths: Vec::new(),
            exclude: Vec::new(),
            dialect: None,
            preset: None,
            size_excludes: Vec::new(),
        };
    }

    let mut paths = Vec::new();
    let mut exclude = BTreeSet::new();
    let mut size_excludes = Vec::new();
    let mut sample_files = Vec::new();

    for (root, group) in &by_root {
        let esc_root = escape_glob_literal(root);
        let prefix = format!("{root}/");
        let has_nested = group.iter().any(|f| {
            let rel = normalize_rel_path(&f.rel_path);
            rel.strip_prefix(&prefix)
                .is_some_and(|rest| rest.contains('/'))
        });
        let has_dot_up = group
            .iter()
            .any(|f| f.rel_path.to_ascii_lowercase().ends_with(".up.sql"));
        let has_diesel_up = group.iter().any(|f| {
            let rel = normalize_rel_path(&f.rel_path);
            rel.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("up.sql"))
        });

        let glob = if has_dot_up {
            if has_nested {
                format!("{esc_root}/**/*.up.sql")
            } else {
                format!("{esc_root}/*.up.sql")
            }
        } else if has_diesel_up {
            format!("{esc_root}/**/up.sql")
        } else {
            collect_down_excludes(&esc_root, group, &mut exclude);
            if has_nested {
                format!("{esc_root}/**/*.sql")
            } else {
                format!("{esc_root}/*.sql")
            }
        };
        paths.push(glob);
        size_excludes.push(format!("{esc_root}/**"));
        for f in group {
            let rel = normalize_rel_path(&f.rel_path);
            if !is_down_migration(&rel) {
                sample_files.push(*f);
            }
        }
    }

    let exclude_vec: Vec<String> = exclude.into_iter().collect();
    let dialect = infer_sql_dialect(&sample_files, files);
    let preset = probe_sql_preset(&dialect, &paths, &exclude_vec, files);
    SqlInitDetection {
        paths,
        exclude: exclude_vec,
        dialect: Some(dialect),
        preset,
        size_excludes,
    }
}

fn collect_down_excludes(esc_root: &str, group: &[&FileSnapshot], exclude: &mut BTreeSet<String>) {
    for f in group {
        let rel = normalize_rel_path(&f.rel_path).to_ascii_lowercase();
        let fname = rel.rsplit('/').next().unwrap_or(&rel);
        if fname.ends_with(".down.sql") {
            exclude.insert(format!("{esc_root}/**/*.down.sql"));
        } else if fname.ends_with("_down.sql") {
            exclude.insert(format!("{esc_root}/**/*_down.sql"));
        } else if fname.ends_with("-down.sql") {
            exclude.insert(format!("{esc_root}/**/*-down.sql"));
        } else if fname == "down.sql" {
            exclude.insert(format!("{esc_root}/**/down.sql"));
        } else if rel.split('/').any(|s| s == "down") {
            exclude.insert(format!("{esc_root}/**/down/**/*.sql"));
        }
    }
}

fn count_signals(haystack: &str, needles: &[&str]) -> usize {
    needles.iter().filter(|n| haystack.contains(**n)).count()
}

fn infer_sql_dialect(sql_files: &[&FileSnapshot], all_files: &[FileSnapshot]) -> String {
    let mut pg = 0usize;
    let mut mysql = 0usize;
    let mut sqlite = 0usize;

    for f in sql_files {
        let low = f.content.to_ascii_lowercase();
        pg += count_signals(
            &low,
            &[
                "timestamptz",
                "with time zone",
                "jsonb",
                "bigserial",
                "serial primary key",
                "bytea",
                "comment on ",
                "concurrently",
                "partition by",
                "gen_random_uuid",
                "::text",
                "::jsonb",
            ],
        );
        mysql += count_signals(
            &low,
            &[
                "auto_increment",
                "engine=innodb",
                "engine = innodb",
                "default charset",
                "utf8mb4",
                "unsigned",
                "tinyint",
                "mediumtext",
                "longtext",
            ],
        );
        sqlite += count_signals(&low, &["autoincrement", "without rowid", ") strict", "pragma "]);
    }

    for f in all_files {
        let rel = normalize_rel_path(&f.rel_path);
        if rel.ends_with("drizzle.config.ts") || rel.ends_with("drizzle.config.js") {
            let low = f.content.to_ascii_lowercase();
            if low.contains("postgresql") || low.contains("pg-core") {
                pg += 3;
            } else if low.contains("mysql") {
                mysql += 3;
            } else if low.contains("sqlite") {
                sqlite += 3;
            }
        }
    }

    if pg > mysql && pg > sqlite {
        "postgresql".to_string()
    } else if mysql > pg && mysql > sqlite {
        "mysql".to_string()
    } else if sqlite > pg && sqlite > mysql {
        "sqlite".to_string()
    } else {
        "generic".to_string()
    }
}

fn format_yaml_list(items: &[String]) -> String {
    items
        .iter()
        .map(|p| {
            let quoted = serde_json::to_string(p).unwrap_or_else(|_| format!("\"{p}\""));
            format!("    - {quoted}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn probe_sql_preset(
    dialect: &str,
    paths: &[String],
    exclude: &[String],
    files: &[FileSnapshot],
) -> Option<String> {
    let path_list = format_yaml_list(paths);
    let exclude_block = if exclude.is_empty() {
        String::new()
    } else {
        format!("  exclude:\n{}\n", format_yaml_list(exclude))
    };
    for preset in ["recommended", "safe"] {
        let yaml = format!(
            "version: 1\nextends_defaults: false\nsql:\n  dialect: {dialect}\n  preset: {preset}\n  paths:\n{path_list}\n{exclude_block}"
        );
        let Ok(eff) = config::parse_config_str(&yaml, None) else {
            continue;
        };
        if let Ok(diags) = sql::run_sql(&eff.sql, files, None, "tea-guard.yaml") {
            if !diags.iter().any(|d| d.severity == Severity::Error) {
                return Some(preset.to_string());
            }
        }
    }
    None
}

fn is_valid_openapi_root(val: &serde_json::Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    let Some(ver) = obj.get("openapi").and_then(|v| v.as_str()) else {
        return false;
    };
    (ver.starts_with("3.0.") || ver.starts_with("3.1."))
        && obj.get("info").is_some_and(|v| v.is_object())
}

fn is_openapi_3_spec(rel: &str, content: &str) -> bool {
    let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !matches!(ext.as_str(), "yaml" | "yml" | "json") {
        return false;
    }
    let fname = rel.rsplit('/').next().unwrap_or(rel);
    if matches!(
        fname,
        "tea-guard.yaml"
            | ".tea-guard.yaml"
            | "package.json"
            | "package-lock.json"
            | "tsconfig.json"
            | "composer.json"
    ) {
        return false;
    }
    if ext == "json" {
        if !content.contains("\"openapi\"") {
            return false;
        }
        return serde_json::from_str::<serde_json::Value>(content)
            .is_ok_and(|v| is_valid_openapi_root(&v));
    }
    let has_header = content.lines().take(40).any(|line| {
        if line.starts_with(' ') || line.starts_with('\t') {
            return false;
        }
        let Some(rest) = line.strip_prefix("openapi:") else {
            return false;
        };
        let ver = rest.trim().trim_matches(['"', '\'']);
        ver.starts_with("3.0.") || ver.starts_with("3.1.")
    });
    if !has_header {
        return false;
    }
    serde_saphyr::from_str::<serde_json::Value>(content).is_ok_and(|v| is_valid_openapi_root(&v))
}

pub(super) fn detect_openapi_init(files: &[FileSnapshot]) -> OpenApiInitDetection {
    let mut found = BTreeSet::new();
    let mut size_excludes = Vec::new();
    for f in files {
        let rel = normalize_rel_path(&f.rel_path);
        if has_ignored_segment(&rel) {
            continue;
        }
        if is_openapi_3_spec(&rel, &f.content) {
            if f.line_count > 600 {
                size_excludes.push(escape_glob_literal(&rel));
            }
            found.insert(rel);
        }
    }
    if found.is_empty() {
        return OpenApiInitDetection {
            paths: Vec::new(),
            active: false,
            size_excludes: Vec::new(),
        };
    }
    let paths: Vec<String> = found.into_iter().collect();
    let probe_paths: Vec<String> = paths.iter().map(|p| escape_glob_literal(p)).collect();
    let probe_cfg = OpenApiConfig {
        paths: probe_paths,
        forbid_remote_refs: true,
        ..OpenApiConfig::default()
    };
    let active = openapi::run_openapi(&probe_cfg, files)
        .is_ok_and(|diags| !diags.iter().any(|d| d.severity == Severity::Error));
    OpenApiInitDetection {
        paths,
        active,
        size_excludes,
    }
}
