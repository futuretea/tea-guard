use crate::config::PackageHardeningConfig;
use crate::model::{
    normalize_rel_path, sort_diagnostics, Diagnostic, EngineKind, FileSnapshot,
};
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use toml::Value as TomlValue;

const JS_DEP_FIELDS: &[&str] = &["dependencies", "devDependencies", "optionalDependencies"];
const CARGO_DEP_FIELDS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

/// Pure offline supply-chain hardening checks:
/// - `pnpm-workspace.yaml` (`minimumReleaseAge`, `blockExoticSubdeps`, `trustPolicy`)
/// - Unpinned/exotic dependencies (`git+`, `git://`, `http://`, `https://`, `*`, `latest`, unpinned Cargo git deps)
pub fn run_package_hardening(
    repo_root: &Path,
    cfg: &PackageHardeningConfig,
    files: &[FileSnapshot],
    config_file: &str,
) -> Vec<Diagnostic> {
    if !cfg.enabled {
        return Vec::new();
    }
    let file_map: HashMap<String, &FileSnapshot> = files
        .iter()
        .map(|f| (normalize_rel_path(&f.rel_path), f))
        .collect();
    let allow_set: HashSet<&str> = cfg.allowlist.iter().map(String::as_str).collect();
    let mut used_allow: HashSet<String> = HashSet::new();
    let mut diags = Vec::new();

    check_pnpm_hardening(repo_root, cfg, &file_map, &mut diags);
    if cfg.forbid_exotic_deps {
        check_js_exotic_deps(cfg, files, &allow_set, &mut used_allow, &mut diags);
        check_cargo_exotic_deps(cfg, files, &allow_set, &mut used_allow, &mut diags);
    }
    emit_stale_allowlist(cfg, &used_allow, config_file, &mut diags);
    sort_diagnostics(&mut diags);
    diags
}

struct YamlScalar {
    value: String,
    line: usize,
}

#[derive(Default)]
struct PnpmSettings {
    minimum_release_age: Option<YamlScalar>,
    block_exotic_subdeps: Option<YamlScalar>,
    trust_policy: Option<YamlScalar>,
}

fn is_pnpm_managed(repo_root: &Path, file_map: &HashMap<String, &FileSnapshot>) -> bool {
    if file_map.contains_key("pnpm-workspace.yaml") {
        return true;
    }
    if std::fs::symlink_metadata(repo_root.join("pnpm-lock.yaml"))
        .is_ok_and(|m| m.is_file())
    {
        return true;
    }
    file_map
        .get("package.json")
        .and_then(|f| serde_json::from_str::<JsonValue>(&f.content).ok())
        .and_then(|v| v.get("packageManager").and_then(JsonValue::as_str).map(String::from))
        .is_some_and(|pm| pm.starts_with("pnpm@"))
}

fn check_pnpm_hardening(
    repo_root: &Path,
    cfg: &PackageHardeningConfig,
    file_map: &HashMap<String, &FileSnapshot>,
    diags: &mut Vec<Diagnostic>,
) {
    if !is_pnpm_managed(repo_root, file_map) {
        return;
    }
    let content = file_map
        .get("pnpm-workspace.yaml")
        .map(|f| f.content.as_str())
        .unwrap_or("");
    let settings = parse_pnpm_settings(content);

    if cfg.pnpm_min_release_age_minutes > 0 {
        check_min_release_age(cfg, &settings.minimum_release_age, diags);
    }
    if cfg.require_pnpm_block_exotic_subdeps {
        if let Some(ref s) = settings.block_exotic_subdeps {
            if s.value.eq_ignore_ascii_case("false") {
                diags.push(
                    Diagnostic::new(
                        "structure/pnpm-exotic-subdeps",
                        EngineKind::Structure,
                        cfg.severity,
                        "pnpm-workspace.yaml",
                        s.line,
                        "`blockExoticSubdeps: false` allows transitive git/file/tarball dependencies outside the registry",
                    )
                    .with_fingerprint_key("pnpm-hardening:blockExoticSubdeps")
                    .with_why("Exotic transitive subdependencies bypass registry integrity and provenance controls.")
                    .with_hint("Set `blockExoticSubdeps: true` (or remove the explicit `false`) in `pnpm-workspace.yaml`."),
                );
            }
        }
    }
    if cfg.require_pnpm_trust_policy {
        match settings.trust_policy {
            None => diags.push(
                Diagnostic::new(
                    "structure/pnpm-trust-policy",
                    EngineKind::Structure,
                    cfg.severity,
                    "pnpm-workspace.yaml",
                    1,
                    "pnpm-workspace.yaml is missing `trustPolicy: no-downgrade`",
                )
                .with_fingerprint_key("pnpm-hardening:trustPolicy")
                .with_why("Without `trustPolicy: no-downgrade`, package updates can silently drop npm provenance or signatures.")
                .with_hint("Add `trustPolicy: no-downgrade` to `pnpm-workspace.yaml`."),
            ),
            Some(ref s) if s.value != "no-downgrade" => diags.push(
                Diagnostic::new(
                    "structure/pnpm-trust-policy",
                    EngineKind::Structure,
                    cfg.severity,
                    "pnpm-workspace.yaml",
                    s.line,
                    format!("`trustPolicy: {}` is weaker than `no-downgrade`", s.value),
                )
                .with_fingerprint_key("pnpm-hardening:trustPolicy")
                .with_why("Weak trust policies allow updates that strip publisher provenance.")
                .with_hint("Set `trustPolicy: no-downgrade` in `pnpm-workspace.yaml`."),
            ),
            Some(_) => {}
        }
    }
}

fn check_min_release_age(
    cfg: &PackageHardeningConfig,
    setting: &Option<YamlScalar>,
    diags: &mut Vec<Diagnostic>,
) {
    let min_req = cfg.pnpm_min_release_age_minutes;
    match setting {
        None => diags.push(
            Diagnostic::new(
                "structure/pnpm-minimum-release-age",
                EngineKind::Structure,
                cfg.severity,
                "pnpm-workspace.yaml",
                1,
                format!("pnpm-workspace.yaml is missing `minimumReleaseAge` (required >= {min_req} minutes)"),
            )
            .with_fingerprint_key("pnpm-hardening:minimumReleaseAge")
            .with_why("Newly published compromised packages are often detected and unpublished within hours.")
            .with_hint(format!("Add `minimumReleaseAge: {min_req}` to `pnpm-workspace.yaml`.")),
        ),
        Some(s) => match parse_minutes(&s.value) {
            Some(actual) if actual >= min_req => {}
            _ => diags.push(
                Diagnostic::new(
                    "structure/pnpm-minimum-release-age",
                    EngineKind::Structure,
                    cfg.severity,
                    "pnpm-workspace.yaml",
                    s.line,
                    format!("`minimumReleaseAge: {}` is below required minimum of {min_req} minutes", s.value),
                )
                .with_fingerprint_key("pnpm-hardening:minimumReleaseAge")
                .with_hint(format!("Raise `minimumReleaseAge` to at least {min_req} in `pnpm-workspace.yaml`.")),
            ),
        },
    }
}

fn parse_minutes(raw: &str) -> Option<u64> {
    let cleaned = raw.trim().replace('_', "");
    let trimmed = cleaned.as_str();
    if let Ok(n) = trimmed.parse::<u64>() {
        return Some(n);
    }
    if let Some(days) = trimmed.strip_suffix('d') {
        return days.trim().parse::<u64>().ok().map(|d| d.saturating_mul(1_440));
    }
    if let Some(hours) = trimmed.strip_suffix('h') {
        return hours.trim().parse::<u64>().ok().map(|h| h.saturating_mul(60));
    }
    if let Some(mins) = trimmed.strip_suffix('m') {
        return mins.trim().parse::<u64>().ok();
    }
    None
}

fn parse_pnpm_settings(content: &str) -> PnpmSettings {
    let mut out = PnpmSettings::default();
    let stripped = content.strip_prefix('\u{feff}').unwrap_or(content);
    for (idx, line) in stripped.lines().enumerate() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_rest)) = trimmed.split_once(':') else {
            continue;
        };
        let key = unquote_scalar(raw_key.trim());
        let val = unquote_scalar(strip_inline_yaml_comment(raw_rest).trim());
        if val.is_empty() {
            continue;
        }
        let scalar = YamlScalar {
            value: val.to_string(),
            line: idx + 1,
        };
        match key {
            "minimumReleaseAge" => out.minimum_release_age = Some(scalar),
            "blockExoticSubdeps" => out.block_exotic_subdeps = Some(scalar),
            "trustPolicy" => out.trust_policy = Some(scalar),
            _ => {}
        }
    }
    out
}

fn strip_inline_yaml_comment(raw: &str) -> &str {
    let mut quote: Option<u8> = None;
    let bytes = raw.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            continue;
        }
        if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &raw[..i];
        }
    }
    raw
}

fn unquote_scalar(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        return &s[1..s.len() - 1];
    }
    s
}

fn is_unpinned_npm_alias(low: &str) -> bool {
    let Some(rest) = low.strip_prefix("npm:") else {
        return false;
    };
    let after_scope = rest.strip_prefix('@').unwrap_or(rest);
    match after_scope.rsplit_once('@') {
        Some((_, ver)) => {
            let v = ver.trim();
            v.is_empty() || v == "*" || v == "latest"
        }
        None => true,
    }
}

fn is_exotic_js_spec(spec: &str) -> bool {
    let low = spec.trim().to_ascii_lowercase();
    low == "*"
        || low == "latest"
        || low.starts_with("git+")
        || low.starts_with("git://")
        || low.starts_with("git@")
        || low.starts_with("github:")
        || low.starts_with("gitlab:")
        || low.starts_with("bitbucket:")
        || low.starts_with("http://")
        || low.starts_with("https://")
        || is_unpinned_npm_alias(&low)
}

fn find_js_key_line(content: &str, field: &str, key: &str) -> usize {
    let field_pat = format!("\"{field}\"");
    let key_pat = format!("\"{key}\"");
    let mut in_field = false;
    for (i, line) in content.lines().enumerate() {
        if !in_field {
            if line.contains(&field_pat) {
                in_field = true;
            }
            continue;
        }
        if line.contains(&key_pat) {
            return i + 1;
        }
    }
    content
        .lines()
        .enumerate()
        .find_map(|(i, line)| line.contains(&key_pat).then_some(i + 1))
        .unwrap_or(1)
}

fn allowlist_match(
    rel: &str,
    pkg: &str,
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
) -> bool {
    let scoped = format!("{rel}:{pkg}");
    if allow_set.contains(scoped.as_str()) {
        used_allow.insert(scoped);
        return true;
    }
    if allow_set.contains(pkg) {
        used_allow.insert(pkg.to_string());
        return true;
    }
    false
}

fn check_js_exotic_deps(
    cfg: &PackageHardeningConfig,
    files: &[FileSnapshot],
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    for file in files {
        let rel = normalize_rel_path(&file.rel_path);
        let is_pkg = rel == "package.json" || rel.ends_with("/package.json");
        if !is_pkg || rel.split('/').any(|s| s == "node_modules") {
            continue;
        }
        let Ok(val) = serde_json::from_str::<JsonValue>(&file.content) else {
            continue;
        };
        for &field in JS_DEP_FIELDS {
            let Some(obj) = val.get(field).and_then(JsonValue::as_object) else {
                continue;
            };
            for (name, spec_val) in obj {
                let Some(spec) = spec_val.as_str() else { continue };
                if !is_exotic_js_spec(spec) || allowlist_match(&rel, name, allow_set, used_allow) {
                    continue;
                }
                let line = find_js_key_line(&file.content, field, name);
                diags.push(
                    Diagnostic::new(
                        "structure/exotic-dependency",
                        EngineKind::Structure,
                        cfg.severity,
                        &rel,
                        line,
                        format!("Dependency '{name}' uses unpinned or exotic specifier '{spec}' in `{field}`"),
                    )
                    .with_fingerprint_key(format!("exotic-dep:js:{rel}:{field}:{name}"))
                    .with_why("Unpinned wildcards (`*`, `latest`) and direct git/URL specifiers weaken reproducibility and supply-chain integrity.")
                    .with_hint("Pin a concrete registry semver version (or allowlist explicitly if intentional)."),
                );
            }
        }
    }
}

fn check_cargo_exotic_deps(
    cfg: &PackageHardeningConfig,
    files: &[FileSnapshot],
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    for file in files {
        let rel = normalize_rel_path(&file.rel_path);
        if rel != "Cargo.toml" && !rel.ends_with("/Cargo.toml") {
            continue;
        }
        let Ok(val) = toml::from_str::<TomlValue>(&file.content) else {
            continue;
        };
        for &field in CARGO_DEP_FIELDS {
            if let Some(tbl) = val.get(field).and_then(TomlValue::as_table) {
                check_cargo_dep_table(cfg, &rel, &file.content, field, tbl, allow_set, used_allow, diags);
            }
        }
        if let Some(ws_deps) = val
            .get("workspace")
            .and_then(|w| w.get("dependencies"))
            .and_then(TomlValue::as_table)
        {
            check_cargo_dep_table(
                cfg,
                &rel,
                &file.content,
                "workspace.dependencies",
                ws_deps,
                allow_set,
                used_allow,
                diags,
            );
        }
        if let Some(targets) = val.get("target").and_then(TomlValue::as_table) {
            for (cfg_expr, target_val) in targets {
                let Some(target_tbl) = target_val.as_table() else { continue };
                for &field in CARGO_DEP_FIELDS {
                    if let Some(tbl) = target_tbl.get(field).and_then(TomlValue::as_table) {
                        let sec = format!("target.{cfg_expr}.{field}");
                        check_cargo_dep_table(
                            cfg, &rel, &file.content, &sec, tbl, allow_set, used_allow, diags,
                        );
                    }
                }
            }
        }
    }
}

fn is_pinned_git_sha(raw: &str) -> bool {
    let s = raw.trim();
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn find_cargo_key_line(content: &str, section: &str, name: &str) -> usize {
    let matches_key = |l: &str| {
        let t = l.trim_start();
        t.starts_with(name) && t[name.len()..].trim_start().starts_with('=')
    };
    let mut in_sec = false;
    for (i, line) in content.lines().enumerate() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            let hdr = t.trim_matches(|c| c == '[' || c == ']').trim().replace(['"', '\''], "");
            in_sec = hdr == section;
            continue;
        }
        if in_sec && matches_key(line) {
            return i + 1;
        }
    }
    content
        .lines()
        .enumerate()
        .find_map(|(i, l)| matches_key(l).then_some(i + 1))
        .unwrap_or(1)
}

#[allow(clippy::too_many_arguments)]
fn check_cargo_dep_table(
    cfg: &PackageHardeningConfig,
    rel: &str,
    content: &str,
    section: &str,
    tbl: &toml::map::Map<String, TomlValue>,
    allow_set: &HashSet<&str>,
    used_allow: &mut HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    for (name, entry) in tbl {
        let issue = match entry {
            TomlValue::String(s) if s.trim() == "*" => Some("wildcard version `*`"),
            TomlValue::Table(t) => {
                if t.get("version").and_then(TomlValue::as_str).is_some_and(|v| v.trim() == "*") {
                    Some("wildcard version `*`")
                } else if t.get("git").is_some()
                    && t.get("rev").and_then(TomlValue::as_str).is_none_or(|r| !is_pinned_git_sha(r))
                {
                    Some("git dependency without a pinned `rev` commit SHA")
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some(reason) = issue else { continue };
        if allowlist_match(rel, name, allow_set, used_allow) {
            continue;
        }
        let line = find_cargo_key_line(content, section, name);
        diags.push(
            Diagnostic::new(
                "structure/exotic-dependency",
                EngineKind::Structure,
                cfg.severity,
                rel,
                line,
                format!("Cargo dependency '{name}' in `{section}` uses {reason}"),
            )
            .with_fingerprint_key(format!("exotic-dep:cargo:{rel}:{section}:{name}"))
            .with_hint("Pin a concrete crate version or commit `rev` SHA."),
        );
    }
}

fn emit_stale_allowlist(
    cfg: &PackageHardeningConfig,
    used_allow: &HashSet<String>,
    config_file: &str,
    diags: &mut Vec<Diagnostic>,
) {
    let mut seen = HashSet::new();
    for entry in &cfg.allowlist {
        if !seen.insert(entry.as_str()) || used_allow.contains(entry) {
            continue;
        }
        diags.push(
            Diagnostic::new(
                "structure/package-hardening-stale-allowlist",
                EngineKind::Structure,
                cfg.severity,
                config_file,
                0,
                format!("Allowlisted dependency '{entry}' is no longer flagged by package_hardening"),
            )
            .with_fingerprint_key(format!("package-hardening-stale-allowlist:{entry}"))
            .with_hint("Remove the obsolete entry from `structure.package_hardening.allowlist`."),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn snap(rel: &str, content: &str) -> FileSnapshot {
        FileSnapshot {
            rel_path: rel.to_string(),
            content: content.to_string(),
            line_count: content.lines().count(),
        }
    }

    #[test]
    fn checks_pnpm_hardening_and_exotic_js_and_cargo_deps_with_stale_allowlist() {
        let dir = TempDir::new().unwrap();
        let cfg = PackageHardeningConfig {
            enabled: true,
            allowlist: vec!["legacy-pkg".into(), "unused-allow".into()],
            ..Default::default()
        };
        let files = vec![
            snap(
                "pnpm-workspace.yaml",
                "packages:\n  - 'packages/*'\nblockExoticSubdeps: false # relaxed\ntrustPolicy: off\n",
            ),
            snap(
                "package.json",
                r#"{"dependencies":{"bad":"git+https://example.com/a.git","legacy-pkg":"latest","good":"^1.2.3"}}"#,
            ),
            snap(
                "Cargo.toml",
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = { git = \"https://example.com/foo\" }\nbar = { git = \"https://example.com/bar\", rev = \"abc1234\" }\nbaz = \"*\"\n",
            ),
        ];
        let diags = run_package_hardening(dir.path(), &cfg, &files, "tea-guard.yaml");
        let rules: Vec<&str> = diags.iter().map(|d| d.rule_id.as_str()).collect();
        assert!(rules.contains(&"structure/pnpm-minimum-release-age"), "{diags:?}");
        assert!(rules.contains(&"structure/pnpm-exotic-subdeps"), "{diags:?}");
        assert!(rules.contains(&"structure/pnpm-trust-policy"), "{diags:?}");
        assert_eq!(rules.iter().filter(|&&r| r == "structure/exotic-dependency").count(), 3);
        assert!(rules.contains(&"structure/package-hardening-stale-allowlist"));
    }
}
