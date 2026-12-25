use super::scope::ScopeFilter;
use crate::config::EffectiveConfig;
use crate::engine::graph::LayerStackMatcher;
use crate::lang::ParsedFile;
use crate::model::{
    extract_todo_marker, has_tracking_link, is_test_path, normalize_rel_path, AppError, Diagnostic,
    EngineKind, FileSnapshot, ImportEdge, ImportTarget, RadarInput, RadarReport, Severity,
    ThermalFile, ThermalFinding, ThermalLayer, ThermalReport, ThermalSizeLimits,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

fn compile_layer_stack(cfg: &EffectiveConfig) -> (Vec<ThermalLayer>, Option<LayerStackMatcher>) {
    let Some(stack) = cfg.graph.layer_stacks.first() else {
        return (Vec::new(), None);
    };
    // Display top-to-bottom (`layers[n-1]` at rank 0 -> `layers[0]` at rank n-1).
    let thermal_layers: Vec<ThermalLayer> = stack
        .layers
        .iter()
        .enumerate()
        .rev()
        .enumerate()
        .map(|(display_idx, (orig_idx, def))| ThermalLayer {
            id: format!("L{orig_idx}"),
            name: def.name.clone(),
            rank: display_idx,
        })
        .collect();
    let matcher = LayerStackMatcher::compile(stack).ok();
    (thermal_layers, matcher)
}

fn parent_dir(rel: &str) -> String {
    let norm = normalize_rel_path(rel);
    norm.rsplit_once('/')
        .map_or_else(|| ".".to_string(), |(d, _)| d.to_string())
}

fn dir_prefix(rel: &str, depth: usize) -> String {
    let dir = parent_dir(rel);
    if dir == "." || depth == 0 {
        return ".".to_string();
    }
    dir.split('/').take(depth).collect::<Vec<_>>().join("/")
}

fn collect_dir_edges(edges: &[ImportEdge]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        if edge.is_external_test_pkg {
            continue;
        }
        let from_dir = edge
            .from_pkg
            .as_deref()
            .map(normalize_rel_path)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| parent_dir(&edge.from_file));
        let to_dir = match &edge.target {
            ImportTarget::InternalFile(dst) => parent_dir(dst),
            ImportTarget::InternalPackage(pkg) => {
                let norm = normalize_rel_path(pkg);
                if norm.is_empty() { ".".to_string() } else { norm }
            }
            ImportTarget::External(_) => continue,
        };
        if from_dir != to_dir {
            map.entry(from_dir).or_default().insert(to_dir);
        }
    }
    map.into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

fn short_tag_for_rule(rule_id: &str) -> String {
    if rule_id.contains("cycle") {
        "CYCLE".to_string()
    } else if rule_id.contains("layer") {
        "LAYER".to_string()
    } else if rule_id.contains("size/") {
        "SIZE".to_string()
    } else if rule_id.contains("structure/") {
        "STRUCT".to_string()
    } else if rule_id.contains("forbid") || rule_id.contains("primitive") {
        "BOUNDARY".to_string()
    } else if rule_id.contains("docs/") {
        "DOCS".to_string()
    } else if rule_id.contains("sync/") {
        "SYNC".to_string()
    } else if rule_id.contains("sql/") {
        "SQL".to_string()
    } else if rule_id.contains("openapi/") {
        "API".to_string()
    } else {
        rule_id
            .rsplit('/')
            .next()
            .unwrap_or(rule_id)
            .chars()
            .take(8)
            .collect::<String>()
            .to_ascii_uppercase()
    }
}

fn collect_touches(input: &RadarInput) -> HashMap<String, usize> {
    let mut touches: HashMap<String, usize> = HashMap::new();
    for commit in &input.git_history.commits {
        let mut seen = BTreeSet::new();
        for (file, _, _) in &commit.files {
            let norm = normalize_rel_path(file);
            if seen.insert(norm.clone()) {
                *touches.entry(norm).or_insert(0) += 1;
            }
        }
    }
    touches
}

fn collect_bare_todo_counts(input: &RadarInput) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for (file, comments) in &input.file_comments {
        let bare = comments
            .iter()
            .filter(|c| extract_todo_marker(&c.text).is_some() && !has_tracking_link(&c.text))
            .count();
        if bare > 0 {
            counts.insert(normalize_rel_path(file), bare);
        }
    }
    counts
}

struct FileFindingMaps {
    errors: HashMap<String, Vec<ThermalFinding>>,
    warns: HashMap<String, Vec<ThermalFinding>>,
}

fn attach_diagnostic_to_targets(
    d: &Diagnostic,
    file_set: &BTreeSet<String>,
    norm_files: &[String],
    out: &mut HashMap<String, Vec<ThermalFinding>>,
) {
    let target = normalize_rel_path(&d.file);
    let entry = ThermalFinding {
        rule: d.rule_id.clone(),
        tag: short_tag_for_rule(&d.rule_id),
        msg: d.message.clone(),
        line: d.line,
    };
    let is_dir_diag = (d.engine == EngineKind::Structure
        && d.rule_id != "structure/forbid-path"
        && !d.rule_id.starts_with("structure/frozen-path/")
        && !d.rule_id.starts_with("structure/workspace-dep-"))
        || !file_set.contains(&target);
    if !is_dir_diag {
        out.entry(target).or_default().push(entry);
        return;
    }
    let dir_target = if target.is_empty() { ".".to_string() } else { target };
    let direct: Vec<&String> = norm_files
        .iter()
        .filter(|f| parent_dir(f) == dir_target)
        .collect();
    if !direct.is_empty() {
        for f in direct {
            out.entry((*f).clone()).or_default().push(entry.clone());
        }
        return;
    }
    let prefix = format!("{dir_target}/");
    for f in norm_files {
        if dir_target == "." || f.starts_with(&prefix) {
            out.entry(f.clone()).or_default().push(entry.clone());
        }
    }
}

fn build_file_findings(
    diagnostics: &[Diagnostic],
    report: &RadarReport,
    bare_todos: &HashMap<String, usize>,
    files: &[FileSnapshot],
    scope: Option<&ScopeFilter>,
    dir_depth: usize,
) -> FileFindingMaps {
    let mut errors: HashMap<String, Vec<ThermalFinding>> = HashMap::new();
    let mut warns: HashMap<String, Vec<ThermalFinding>> = HashMap::new();
    let norm_files: Vec<String> = files.iter().map(|f| normalize_rel_path(&f.rel_path)).collect();
    let file_set: BTreeSet<String> = norm_files.iter().cloned().collect();

    for d in diagnostics {
        if scope.is_some_and(|sf| !sf.matches_diagnostic(d)) {
            continue;
        }
        let bucket = match d.severity {
            Severity::Error => &mut errors,
            Severity::Warn | Severity::Info => &mut warns,
        };
        attach_diagnostic_to_targets(d, &file_set, &norm_files, bucket);
    }

    for b in &report.primitive_bypasses {
        for sf in &b.sample_files {
            warns
                .entry(normalize_rel_path(sf))
                .or_default()
                .push(ThermalFinding {
                    rule: "radar/bypass".to_string(),
                    tag: "BYPASS".to_string(),
                    msg: format!("Bypasses '{}' to use '{}'", b.wrapper, b.external),
                    line: 0,
                });
        }
    }
    for (file, &count) in bare_todos {
        warns.entry(file.clone()).or_default().push(ThermalFinding {
            rule: "radar/bare-todo".to_string(),
            tag: "TODO".to_string(),
            msg: format!("{count} bare TODO/FIXME marker(s) without tracking link"),
            line: 0,
        });
    }
    let streak_dirs: BTreeMap<&str, usize> = report
        .fix_streak_alerts
        .iter()
        .map(|a| (a.directory.as_str(), a.consecutive_fixes))
        .collect();
    for norm in &norm_files {
        let prefix = dir_prefix(norm, dir_depth);
        if let Some(&streak) = streak_dirs.get(prefix.as_str()) {
            warns.entry(norm.clone()).or_default().push(ThermalFinding {
                rule: "radar/fix-streak".to_string(),
                tag: "STREAK".to_string(),
                msg: format!("Directory '{prefix}' has {streak} consecutive fix commits"),
                line: 0,
            });
        }
    }
    FileFindingMaps { errors, warns }
}

pub(super) struct ThermalBuildCtx<'a> {
    pub repo_root: &'a Path,
    pub cfg: &'a EffectiveConfig,
    pub files: &'a [FileSnapshot],
    pub parsed_map: &'a HashMap<&'a str, &'a ParsedFile>,
    pub input: &'a RadarInput,
    pub report: &'a RadarReport,
    pub diagnostics: &'a [Diagnostic],
    pub scope: Option<&'a ScopeFilter>,
    pub exclude_tests: bool,
}

fn build_thermal_files(
    ctx: &ThermalBuildCtx<'_>,
    stack: Option<&LayerStackMatcher>,
    touches: &HashMap<String, usize>,
    bare_todos: &HashMap<String, usize>,
    orphans: &BTreeSet<String>,
    ignore_counts: &HashMap<String, usize>,
    findings: &mut FileFindingMaps,
) -> Vec<ThermalFile> {
    let has_any_source = ctx.files.iter().any(|f| {
        let norm = normalize_rel_path(&f.rel_path);
        !(ctx.exclude_tests && is_test_path(&norm))
            && ctx.input.file_in_scope(&norm)
            && ctx.parsed_map.contains_key(f.rel_path.as_str())
    });
    let mut thermal_files = Vec::new();
    for f in ctx.files {
        let norm = normalize_rel_path(&f.rel_path);
        if (ctx.exclude_tests && is_test_path(&norm)) || !ctx.input.file_in_scope(&norm) {
            continue;
        }
        let parsed = ctx.parsed_map.get(f.rel_path.as_str()).copied();
        let errors = findings.errors.remove(&norm).unwrap_or_default();
        let warns = findings.warns.remove(&norm).unwrap_or_default();
        if has_any_source && parsed.is_none() && errors.is_empty() && warns.is_empty() {
            continue;
        }
        let max_func_lines = parsed
            .and_then(|pf| pf.functions.iter().map(|fnm| fnm.line_count).max())
            .unwrap_or(0);
        let max_cc = parsed
            .and_then(|pf| pf.functions.iter().map(|fnm| fnm.cyclomatic).max())
            .unwrap_or(0);
        let layer_index = stack.and_then(|s| {
            let n = s.layer_count();
            s.match_file(&norm).map(|orig_idx| n - 1 - orig_idx)
        });
        thermal_files.push(ThermalFile {
            path: norm.clone(),
            dir: parent_dir(&norm),
            layer_index,
            is_source: parsed.is_some(),
            is_test: is_test_path(&norm),
            loc: f.line_count,
            max_func_lines,
            max_cc,
            touches: touches.get(&norm).copied().unwrap_or(0),
            bare_todos: bare_todos.get(&norm).copied().unwrap_or(0),
            ignores: ignore_counts.get(&norm).copied().unwrap_or(0),
            is_orphan: orphans.contains(&norm),
            errors,
            warns,
        });
    }
    thermal_files
}

fn resolve_repo_display_name(repo_root: &Path) -> String {
    let canon = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    canon
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("repository")
        .to_string()
}

pub(super) fn build_thermal_report(ctx: &ThermalBuildCtx<'_>) -> ThermalReport {
    let (layers, stack) = compile_layer_stack(ctx.cfg);
    let touches = collect_touches(ctx.input);
    let bare_todos = collect_bare_todo_counts(ctx.input);
    let orphans: BTreeSet<String> = ctx
        .report
        .orphan_files
        .iter()
        .map(|o| normalize_rel_path(&o.file))
        .collect();
    let mut ignore_counts: HashMap<String, usize> = HashMap::new();
    for ig in &ctx.input.ignores {
        *ignore_counts.entry(normalize_rel_path(&ig.file)).or_insert(0) += 1;
    }
    let mut findings = build_file_findings(
        ctx.diagnostics,
        ctx.report,
        &bare_todos,
        ctx.files,
        ctx.scope,
        ctx.cfg.radar.dir_depth,
    );
    let thermal_files = build_thermal_files(
        ctx,
        stack.as_ref(),
        &touches,
        &bare_todos,
        &orphans,
        &ignore_counts,
        &mut findings,
    );
    let dir_cycles = ctx
        .report
        .dependency_summary
        .as_ref()
        .map(|d| d.dir_cycles.iter().map(|c| c.directories.clone()).collect())
        .unwrap_or_default();

    ThermalReport {
        repo_name: resolve_repo_display_name(ctx.repo_root),
        scope: ctx.report.scope.clone(),
        git_available: ctx.report.git_available,
        warnings: ctx.report.warnings.clone(),
        size_limits: ThermalSizeLimits {
            max_file_lines: ctx.cfg.size.max_file_lines,
            warn_file_lines: ctx.cfg.size.warn_file_lines,
            max_func_lines: ctx.cfg.size.max_func_lines,
            warn_func_lines: ctx.cfg.size.warn_func_lines,
            max_cyclomatic: ctx.cfg.size.max_cyclomatic,
            warn_cyclomatic: ctx.cfg.size.warn_cyclomatic,
        },
        layers,
        files: thermal_files,
        dir_edges: collect_dir_edges(&ctx.input.import_edges),
        dir_cycles,
    }
}

fn write_private_temp_html(repo_root: &Path, content: &[u8]) -> Result<PathBuf, AppError> {
    let canon = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let slug: String = resolve_repo_display_name(&canon)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .take(32)
        .collect();
    let mut hasher = Sha256::new();
    hasher.update(canon.to_string_lossy().as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    let short_hash = &digest[..8];
    let pid = std::process::id();
    let base_dir = std::env::temp_dir();

    for attempt in 0..16u32 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = base_dir.join(format!(
            "tea-guard-report-{slug}-{short_hash}-{pid}-{nanos:x}-{seq}-{attempt}.html"
        ));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut file) => {
                file.write_all(content).map_err(|e| {
                    AppError::Io(format!("failed to write temp report '{}': {e}", path.display()))
                })?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(AppError::Io(format!(
                    "failed to create private temp report '{}': {e}",
                    path.display()
                )));
            }
        }
    }
    Err(AppError::Io(
        "failed to allocate unique temporary HTML report file".to_string(),
    ))
}

pub(super) fn deliver_report_output(
    repo_root: &Path,
    rendered: String,
    output_path: Option<&Path>,
    should_open: bool,
) -> Result<String, AppError> {
    let target = match (output_path, should_open) {
        (Some(p), _) => {
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        AppError::Io(format!(
                            "failed to create output directory '{}': {e}",
                            parent.display()
                        ))
                    })?;
                }
            }
            std::fs::write(p, rendered.as_bytes()).map_err(|e| {
                AppError::Io(format!("failed to write report to '{}': {e}", p.display()))
            })?;
            p.to_path_buf()
        }
        (None, true) => write_private_temp_html(repo_root, rendered.as_bytes())?,
        (None, false) => return Ok(rendered),
    };
    if should_open {
        open_in_browser(&target)?;
        Ok(format!("Opened thermal report: {}", target.display()))
    } else {
        Ok(format!("Wrote report: {}", target.display()))
    }
}

fn open_in_browser(path: &Path) -> Result<(), AppError> {
    if std::env::var_os("TEA_GUARD_NO_BROWSER").is_some_and(|v| !v.is_empty() && v != "0") {
        return Ok(());
    }
    let canon = std::fs::canonicalize(path).map_err(|e| {
        AppError::Io(format!(
            "failed to canonicalize report path '{}' before opening: {e}",
            path.display()
        ))
    })?;
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(&canon);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(&canon);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let s = canon.to_string_lossy();
        let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
        let mut c = Command::new("rundll32.exe");
        c.arg("url.dll,FileProtocolHandler").arg(clean);
        c
    };
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        return Err(AppError::Io(format!(
            "opening '{}' in a browser is not supported on this platform",
            canon.display()
        )));
    }
    #[cfg(any(unix, target_os = "windows"))]
    {
        let status = cmd.status().map_err(|e| {
            AppError::Io(format!(
                "failed to launch browser for '{}': {e}",
                canon.display()
            ))
        })?;
        if !status.success() {
            return Err(AppError::Io(format!(
                "browser opener exited with status {} for '{}'",
                status,
                canon.display()
            )));
        }
        Ok(())
    }
}
