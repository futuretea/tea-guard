mod primitives;
mod stdlib;
mod todos;
mod topology;

use crate::config::{GraphConfig, RadarConfig};
use crate::model::{
    is_test_path, normalize_rel_path, CommitEntry, FileGrowthEntry, FixStreakAlert, HotspotEntry,
    ImportTarget, Language, OrphanEntry, RadarInput, RadarReport, ZombieRule,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub fn run_radar(cfg: &RadarConfig, graph: &GraphConfig, input: &RadarInput) -> RadarReport {
    let git_available = input.git_history.is_git_repo && input.git_history.has_commits;
    let mut warnings = input.extra_warnings.clone();
    if !input.git_history.is_git_repo {
        warnings.push("Git repository not detected; skipping Git history metrics (hotspots, fix streaks, file growth).".into());
    } else if !input.git_history.has_commits {
        warnings.push("Git repository has no commits yet; skipping Git history metrics.".into());
    }

    let (hotspots, fix_streak_alerts, large_file_growth) = if git_available {
        (
            compute_hotspots(cfg, input),
            compute_fix_streaks(cfg, input),
            compute_file_growth(cfg, input),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    let hygiene = collect_scoped_hygiene(input);
    let (orphan_count, orphan_files) = compute_orphans(cfg, input);
    let (cross_domain_fix_count, cross_domain_fixes) = if git_available {
        primitives::compute_cross_domain_fixes(cfg, graph, &input.git_history.commits)
    } else {
        (0, Vec::new())
    };

    RadarReport {
        schema_version: 1,
        git_available,
        scope: input.scope_patterns.clone(),
        warnings,
        hotspots,
        fix_streak_alerts,
        large_file_growth,
        zombie_rules: hygiene.zombie_rules,
        ignore_count: hygiene.ignore_count,
        ignores_by_rule: hygiene.ignores_by_rule,
        unresolved_import_count: hygiene.unresolved_imports.len(),
        unresolved_imports: hygiene.unresolved_imports,
        orphan_count,
        orphan_files,
        stale_ignores: hygiene.stale_ignores,
        stale_overrides: hygiene.stale_overrides,
        cross_domain_fix_count,
        cross_domain_fixes,
        primitive_bypasses: primitives::compute_primitive_bypasses(cfg, graph, input),
        structure_summary: topology::compute_structure_summary(cfg, input),
        dependency_summary: topology::compute_dependency_summary(cfg, input),
        todo_summary: todos::compute_todo_summary(cfg, input),
        baseline_summary: input.baseline_summary.clone(),
    }
}

struct ScopedHygiene {
    zombie_rules: Vec<ZombieRule>,
    ignore_count: usize,
    ignores_by_rule: BTreeMap<String, usize>,
    unresolved_imports: Vec<crate::model::UnresolvedImport>,
    stale_ignores: Vec<crate::model::StaleIgnoreEntry>,
    stale_overrides: Vec<crate::model::StaleOverrideEntry>,
}

fn collect_scoped_hygiene(input: &RadarInput) -> ScopedHygiene {
    let mut zombie_rules: Vec<ZombieRule> = input
        .rule_matches
        .iter()
        .filter(|r| r.matched_files == 0)
        .map(|r| ZombieRule { rule_id: r.rule_id.clone(), engine: r.engine, glob: r.glob.clone() })
        .collect();
    zombie_rules.sort_by(|a, b| (&a.rule_id, &a.glob, a.engine).cmp(&(&b.rule_id, &b.glob, b.engine)));

    let mut ignore_count = 0usize;
    let mut ignores_by_rule: BTreeMap<String, usize> = BTreeMap::new();
    for ignore in &input.ignores {
        if input.file_in_scope(&normalize_rel_path(&ignore.file)) {
            ignore_count += 1;
            *ignores_by_rule.entry(ignore.rule_id.clone()).or_insert(0) += 1;
        }
    }

    let mut unresolved_imports: Vec<crate::model::UnresolvedImport> = input
        .unresolved_imports
        .iter()
        .filter(|u| input.file_in_scope(&normalize_rel_path(&u.file)))
        .cloned()
        .collect();
    unresolved_imports.sort_by(|a, b| {
        (&a.file, a.line, &a.specifier, &a.reason).cmp(&(&b.file, b.line, &b.specifier, &b.reason))
    });

    let mut stale_ignores: Vec<crate::model::StaleIgnoreEntry> = input
        .stale_ignores
        .iter()
        .filter(|si| input.file_in_scope(&normalize_rel_path(&si.file)))
        .cloned()
        .collect();
    stale_ignores.sort_by(|a, b| (&a.file, a.line, &a.rule_id).cmp(&(&b.file, b.line, &b.rule_id)));

    let mut stale_overrides = input.stale_overrides.clone();
    stale_overrides.sort_by(|a, b| {
        (a.engine, &a.rule_id, &a.target).cmp(&(b.engine, &b.rule_id, &b.target))
    });

    ScopedHygiene {
        zombie_rules,
        ignore_count,
        ignores_by_rule,
        unresolved_imports,
        stale_ignores,
        stale_overrides,
    }
}

fn compile_orphan_excludes(patterns: &[String]) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        if let Ok(g) = GlobBuilder::new(pat).literal_separator(true).build() {
            b.add(g);
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

fn is_builtin_entrypoint(
    rel: &str,
    lang: &str,
    go_main_files: &BTreeSet<String>,
    entrypoint_files: &BTreeSet<String>,
) -> bool {
    let norm = normalize_rel_path(rel);
    if is_test_path(&norm) || entrypoint_files.contains(&norm) {
        return true;
    }
    let fname = norm.rsplit('/').next().unwrap_or(&norm);
    let top = norm.split('/').next().unwrap_or("");
    if matches!(top, "scripts" | "bin" | "examples" | "benches")
        || norm.contains("/bin/")
        || norm.contains("/scripts/")
    {
        return true;
    }
    is_lang_entrypoint(&norm, fname, top, lang, go_main_files)
}

const ENTRYPOINT_FILENAMES: &[(&str, &[&str])] = &[
    ("rust", &["main.rs", "lib.rs", "mod.rs", "build.rs"]),
    ("go", &["main.go", "doc.go"]),
    (
        "python",
        &["__init__.py", "__main__.py", "main.py", "cli.py", "conftest.py", "setup.py", "manage.py"],
    ),
    (
        "java",
        &["Main.java", "App.java", "Application.java", "package-info.java", "module-info.java"],
    ),
    ("kotlin", &["Main.kt", "App.kt", "Application.kt"]),
    ("scala", &["Main.scala", "App.scala", "package.scala"]),
    (
        "swift",
        &["main.swift", "App.swift", "AppDelegate.swift", "SceneDelegate.swift", "Package.swift"],
    ),
    ("php", &["index.php", "bootstrap.php", "server.php"]),
    (
        "ruby",
        &["Rakefile", "Gemfile", "config.ru", "main.rb", "cli.rb", "application.rb", "routes.rb", "environment.rb"],
    ),
    ("csharp", &["Program.cs", "Startup.cs", "GlobalUsings.cs", "AssemblyInfo.cs"]),
    ("c", &["main.c"]),
    ("cpp", &["main.cc", "main.cpp", "main.cxx"]),
    ("lua", &["init.lua", "main.lua", "conf.lua"]),
];

const ENTRYPOINT_SUFFIXES: &[(&str, &[&str])] = &[
    ("java", &["Application.java"]),
    ("kotlin", &["Application.kt"]),
    ("swift", &["App.swift"]),
    ("csharp", &[".Designer.cs", ".g.cs"]),
];

const ENTRYPOINT_TOP_DIRS: &[(&str, &[&str])] = &[
    ("php", &["public", "routes", "config"]),
    ("ruby", &["config", "db"]),
    ("lua", &["plugin", "ftplugin", "ftdetect", "after", "autoload"]),
];

fn is_lang_entrypoint(
    norm: &str,
    fname: &str,
    top: &str,
    lang: &str,
    go_main_files: &BTreeSet<String>,
) -> bool {
    let table_hit = ENTRYPOINT_FILENAMES
        .iter()
        .any(|&(l, names)| l == lang && names.contains(&fname))
        || ENTRYPOINT_SUFFIXES
            .iter()
            .any(|&(l, sfxs)| l == lang && sfxs.iter().any(|s| fname.ends_with(s)))
        || ENTRYPOINT_TOP_DIRS
            .iter()
            .any(|&(l, dirs)| l == lang && dirs.contains(&top));
    if table_hit {
        return true;
    }
    match lang {
        "rust" => norm.starts_with("src/bin/") || norm.contains("/src/bin/"),
        "go" => top == "cmd" || norm.contains("/cmd/") || go_main_files.contains(norm),
        "typescript" | "javascript" => is_js_ts_entrypoint(norm, fname),
        _ => false,
    }
}

fn is_static_web_asset(norm: &str, fname: &str) -> bool {
    let has_seg = |dir: &str| norm.split('/').any(|s| s == dir);
    if has_seg("public") || has_seg("static") {
        return true;
    }
    let is_plain_js = fname.ends_with(".js") || fname.ends_with(".mjs") || fname.ends_with(".cjs");
    is_plain_js && has_seg("assets")
}

fn is_js_ts_entrypoint(norm: &str, fname: &str) -> bool {
    if fname.ends_with(".d.ts")
        || fname.contains(".config.")
        || fname.contains(".setup.")
        || matches!(fname, "instrumentation.ts" | "instrumentation.js")
        || is_static_web_asset(norm, fname)
    {
        return true;
    }
    let stem = fname.rsplit_once('.').map_or(fname, |(s, _)| s);
    matches!(
        stem,
        "index"
            | "main"
            | "page"
            | "layout"
            | "route"
            | "loading"
            | "error"
            | "not-found"
            | "global-error"
            | "template"
            | "default"
            | "middleware"
            | "proxy"
    ) || norm.split('/').any(|s| s == "pages")
}

fn normalize_pkg_dir(pkg: &str) -> String {
    let norm = normalize_rel_path(pkg);
    if norm.is_empty() {
        ".".to_string()
    } else {
        norm
    }
}

fn is_swift_target_entrypoint(norm: &str, entrypoint_files: &BTreeSet<String>) -> bool {
    if is_test_path(norm) {
        return false;
    }
    let top = norm.split('/').next().unwrap_or("");
    if matches!(top, "bin" | "scripts" | "examples" | "benches") {
        return false;
    }
    let fname = norm.rsplit('/').next().unwrap_or(norm);
    if fname == "Package.swift" {
        return false;
    }
    entrypoint_files.contains(norm)
        || matches!(fname, "main.swift" | "App.swift" | "AppDelegate.swift" | "SceneDelegate.swift")
        || fname.ends_with("App.swift")
}

fn compute_orphans(cfg: &RadarConfig, input: &RadarInput) -> (usize, Vec<OrphanEntry>) {
    if input.source_files.is_empty() {
        return (0, Vec::new());
    }
    let (referenced_files, mut referenced_pkgs) = collect_referenced_targets(input);
    for target in topology::collect_active_swift_targets(input, |norm| {
        is_swift_target_entrypoint(norm, &input.entrypoint_files)
    }) {
        referenced_pkgs.insert(target);
    }
    let referenced_header_stems: HashSet<String> = referenced_files
        .iter()
        .filter_map(|p| c_cpp_header_stem(p))
        .collect();
    let user_excludes = compile_orphan_excludes(&cfg.orphan_exclude);
    let dead_islands = collect_dead_islands(
        input,
        &user_excludes,
        &referenced_pkgs,
        &referenced_header_stems,
    );

    let mut orphans: Vec<OrphanEntry> = input
        .source_files
        .iter()
        .filter_map(|sf| {
            let norm = normalize_rel_path(&sf.file);
            if !input.file_in_scope(&norm)
                || is_builtin_entrypoint(&norm, &sf.language, &input.go_main_files, &input.entrypoint_files)
                || user_excludes.is_match(norm.as_str())
            {
                return None;
            }
            let is_orphan = dead_islands.contains(&norm)
                || !is_referenced_source(
                    &norm,
                    &sf.language,
                    &referenced_files,
                    &referenced_pkgs,
                    &referenced_header_stems,
                );
            is_orphan.then_some(OrphanEntry {
                file: norm,
                loc: sf.loc,
                language: sf.language.clone(),
            })
        })
        .collect();

    orphans.sort_by(|a, b| b.loc.cmp(&a.loc).then_with(|| a.file.cmp(&b.file)));
    let total = orphans.len();
    orphans.truncate(cfg.top_orphans);
    (total, orphans)
}

fn collect_referenced_targets(input: &RadarInput) -> (HashSet<String>, HashSet<String>) {
    let mut referenced_files: HashSet<String> = input.rust_mod_targets.iter().cloned().collect();
    let mut referenced_pkgs: HashSet<String> = HashSet::new();
    for edge in &input.import_edges {
        let from = normalize_rel_path(&edge.from_file);
        match &edge.target {
            ImportTarget::InternalFile(dst) => {
                let norm = normalize_rel_path(dst);
                if norm != from {
                    referenced_files.insert(norm);
                }
            }
            ImportTarget::InternalPackage(pkg) => {
                let norm = normalize_pkg_dir(pkg);
                let from_pkg = edge.from_pkg.as_deref().map(normalize_pkg_dir);
                if from_pkg.as_deref() != Some(norm.as_str()) {
                    referenced_pkgs.insert(norm);
                }
            }
            ImportTarget::External(_) => {}
        }
    }
    (referenced_files, referenced_pkgs)
}

fn collect_dead_islands(
    input: &RadarInput,
    user_excludes: &GlobSet,
    referenced_pkgs: &HashSet<String>,
    referenced_header_stems: &HashSet<String>,
) -> HashSet<String> {
    let mut non_entry_candidates: Vec<String> = Vec::new();
    let mut externally_live: HashSet<String> = HashSet::new();
    let mut has_known_entrypoint = false;
    for sf in &input.source_files {
        let norm = normalize_rel_path(&sf.file);
        let is_entry = is_builtin_entrypoint(&norm, &sf.language, &input.go_main_files, &input.entrypoint_files)
            || user_excludes.is_match(norm.as_str());
        if is_entry {
            has_known_entrypoint = true;
            continue;
        }
        if is_externally_referenced(
            &norm,
            &sf.language,
            &input.rust_mod_targets,
            referenced_pkgs,
            referenced_header_stems,
        ) {
            externally_live.insert(norm.clone());
        }
        non_entry_candidates.push(norm);
    }
    if has_known_entrypoint {
        topology::find_dead_island_files(&non_entry_candidates, &input.import_edges, &externally_live)
    } else {
        HashSet::new()
    }
}

fn is_externally_referenced(
    norm: &str,
    lang: &str,
    rust_mod_targets: &BTreeSet<String>,
    referenced_pkgs: &HashSet<String>,
    referenced_header_stems: &HashSet<String>,
) -> bool {
    rust_mod_targets.contains(norm)
        || is_referenced_source(norm, lang, &HashSet::new(), referenced_pkgs, referenced_header_stems)
}

fn is_referenced_source(
    norm: &str,
    lang: &str,
    referenced_files: &HashSet<String>,
    referenced_pkgs: &HashSet<String>,
    referenced_header_stems: &HashSet<String>,
) -> bool {
    if referenced_files.contains(norm) {
        return true;
    }
    if ["go", "java", "kotlin", "scala", "csharp", "php"].contains(&lang) {
        let pkg_dir = norm
            .rsplit_once('/')
            .map_or_else(|| ".".to_string(), |(d, _)| d.to_string());
        if referenced_pkgs.contains(&pkg_dir) {
            return true;
        }
    }
    if lang == "swift"
        && referenced_pkgs
            .iter()
            .any(|pkg| norm == *pkg || norm.starts_with(&format!("{pkg}/")))
    {
        return true;
    }
    matches!(lang, "c" | "cpp")
        && c_cpp_source_stem(norm).is_some_and(|stem| referenced_header_stems.contains(&stem))
}

fn c_cpp_header_stem(norm: &str) -> Option<String> {
    let fname = norm.rsplit('/').next().unwrap_or(norm);
    let (stem, ext) = fname.rsplit_once('.')?;
    matches!(ext.to_ascii_lowercase().as_str(), "h" | "hpp" | "hh" | "hxx" | "h++")
        .then(|| stem.to_string())
}

fn c_cpp_source_stem(norm: &str) -> Option<String> {
    let fname = norm.rsplit('/').next().unwrap_or(norm);
    let (stem, ext) = fname.rsplit_once('.')?;
    matches!(ext.to_ascii_lowercase().as_str(), "c" | "cc" | "cpp" | "cxx" | "c++")
        .then(|| stem.to_string())
}

fn dir_prefix(rel_path: &str, dir_depth: usize) -> String {
    let normalized = normalize_rel_path(rel_path);
    let segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() <= 1 || dir_depth == 0 {
        return ".".to_string();
    }
    let parent = &segments[..segments.len() - 1];
    parent[..dir_depth.min(parent.len())].join("/")
}

fn format_commit_ref(commit: &CommitEntry) -> String {
    let short_hash: String = commit.hash.chars().take(7).collect();
    match (short_hash.is_empty(), commit.subject.is_empty()) {
        (true, _) => commit.subject.clone(),
        (false, true) => short_hash,
        (false, false) => format!("{short_hash} {}", commit.subject),
    }
}

fn compute_hotspots(cfg: &RadarConfig, input: &RadarInput) -> Vec<HotspotEntry> {
    let filter_to_source = input
        .source_files
        .iter()
        .any(|sf| input.file_in_scope(&normalize_rel_path(&sf.file)))
        || input
            .file_lines
            .keys()
            .any(|p| {
                let norm = normalize_rel_path(p);
                input.file_in_scope(&norm) && Language::from_path(&norm).is_some()
            });
    let mut touch_counts: BTreeMap<String, usize> = BTreeMap::new();
    for commit in &input.git_history.commits {
        let touched: BTreeSet<String> = commit
            .files
            .iter()
            .map(|(p, _, _)| normalize_rel_path(p))
            .filter(|p| {
                input.file_in_scope(p) && (!filter_to_source || Language::from_path(p).is_some())
            })
            .collect();
        for file in touched {
            *touch_counts.entry(file).or_insert(0) += 1;
        }
    }
    let mut hotspots: Vec<HotspotEntry> = touch_counts
        .into_iter()
        .map(|(file, touches)| {
            let loc = input.file_lines.get(&file).copied().unwrap_or(0);
            HotspotEntry { file, touches, loc, score: touches.saturating_mul(loc) }
        })
        .collect();
    hotspots.sort_by(|a, b| {
        (b.score, b.touches, b.loc, &a.file).cmp(&(a.score, a.touches, a.loc, &b.file))
    });
    hotspots.truncate(cfg.top_hotspots);
    hotspots
}

fn compute_fix_streaks(cfg: &RadarConfig, input: &RadarInput) -> Vec<FixStreakAlert> {
    let mut streaks: BTreeMap<String, (bool, Vec<String>)> = BTreeMap::new();
    for commit in &input.git_history.commits {
        let dirs: BTreeSet<String> = commit
            .files
            .iter()
            .map(|(p, _, _)| normalize_rel_path(p))
            .filter(|p| input.file_in_scope(p))
            .map(|p| dir_prefix(&p, cfg.dir_depth))
            .collect();
        for dir in dirs {
            let (broken, recent) = streaks.entry(dir).or_insert_with(|| (false, Vec::new()));
            if !*broken {
                if commit.is_fix {
                    recent.push(format_commit_ref(commit));
                } else {
                    *broken = true;
                }
            }
        }
    }

    let mut alerts: Vec<FixStreakAlert> = streaks
        .into_iter()
        .filter_map(|(directory, (_, recent_commits))| {
            let consecutive_fixes = recent_commits.len();
            (consecutive_fixes > 0 && consecutive_fixes >= cfg.fix_streak_threshold).then_some(
                FixStreakAlert { directory, consecutive_fixes, recent_commits },
            )
        })
        .collect();
    alerts.sort_by(|a, b| {
        b.consecutive_fixes.cmp(&a.consecutive_fixes).then_with(|| a.directory.cmp(&b.directory))
    });
    alerts
}

fn compute_file_growth(cfg: &RadarConfig, input: &RadarInput) -> Vec<FileGrowthEntry> {
    let mut net_changes: BTreeMap<String, i64> = BTreeMap::new();
    for commit in &input.git_history.commits {
        for (path, added, deleted) in &commit.files {
            let norm = normalize_rel_path(path);
            if !input.file_in_scope(&norm) {
                continue;
            }
            let delta = (*added as i64).saturating_sub(*deleted as i64);
            let entry = net_changes.entry(norm).or_insert(0);
            *entry = entry.saturating_add(delta);
        }
    }

    let mut growth: Vec<FileGrowthEntry> = net_changes
        .into_iter()
        .filter(|(_, net)| *net > 0)
        .map(|(file, net_lines_added)| {
            let current_loc = input.file_lines.get(&file).copied().unwrap_or(0);
            FileGrowthEntry { file, net_lines_added, current_loc }
        })
        .collect();
    growth.sort_by(|a, b| {
        b.net_lines_added.cmp(&a.net_lines_added).then_with(|| a.file.cmp(&b.file))
    });
    growth.truncate(cfg.top_hotspots);
    growth
}


#[cfg(test)]
mod tests;
