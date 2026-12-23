use super::{compile_glob_set, parent_dir, with_why_hint};
use crate::config::{GraphConfig, NoUnreachableRule};
use crate::model::{
    is_test_path, normalize_rel_path, AppError, Diagnostic, EngineKind, ImportEdge, ImportTarget,
};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

pub fn run_unreachable(
    cfg: &GraphConfig,
    source_files: &[String],
    edges: &[ImportEdge],
    rust_mod_edges: &[(String, String)],
) -> Result<Vec<Diagnostic>, AppError> {
    if cfg.no_unreachable.is_empty() {
        return Ok(Vec::new());
    }
    let norm_sources: Vec<String> = source_files.iter().map(|p| normalize_rel_path(p)).collect();
    let files_by_dir = index_files_by_dir(&norm_sources);
    let mut diags = Vec::new();
    for rule in &cfg.no_unreachable {
        check_rule(rule, &norm_sources, &files_by_dir, edges, rust_mod_edges, &mut diags)?;
    }
    Ok(diags)
}

fn index_files_by_dir(sources: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in sources {
        map.entry(parent_dir(file)).or_default().push(file.clone());
    }
    map
}

fn build_adj(
    sources: &[String],
    edges: &[ImportEdge],
    rust_mod_edges: &[(String, String)],
    files_by_dir: &BTreeMap<String, Vec<String>>,
    ignore_tests: bool,
) -> BTreeMap<String, Vec<String>> {
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in edges {
        let from = normalize_rel_path(&edge.from_file);
        if ignore_tests && (edge.is_external_test_pkg || is_test_path(&from)) {
            continue;
        }
        match &edge.target {
            ImportTarget::InternalFile(dst) => {
                let norm = normalize_rel_path(dst);
                if norm != from {
                    adj.entry(from).or_default().push(norm);
                }
            }
            ImportTarget::InternalPackage(pkg) => {
                add_package_targets(&from, pkg, sources, files_by_dir, &mut adj);
            }
            ImportTarget::External(_) => {}
        }
    }
    for (from, to) in rust_mod_edges {
        if ignore_tests && is_test_path(from) {
            continue;
        }
        if from != to {
            adj.entry(from.clone()).or_default().push(to.clone());
        }
    }
    add_c_cpp_header_source_edges(sources, &mut adj);
    adj
}

fn add_package_targets(
    from: &str,
    pkg: &str,
    sources: &[String],
    files_by_dir: &BTreeMap<String, Vec<String>>,
    adj: &mut BTreeMap<String, Vec<String>>,
) {
    let norm_pkg = normalize_rel_path(pkg);
    let key = if norm_pkg.is_empty() { ".".to_string() } else { norm_pkg };
    let entry = adj.entry(from.to_string()).or_default();
    if let Some(members) = files_by_dir.get(&key) {
        for m in members {
            if m != from {
                entry.push(m.clone());
            }
        }
    }
    // Swift modules span nested subdirectories beneath their module root.
    if key != "." {
        let prefix = format!("{key}/");
        for file in sources {
            if file.ends_with(".swift") && file.starts_with(&prefix) && file != from {
                entry.push(file.clone());
            }
        }
    }
}

fn add_c_cpp_header_source_edges(sources: &[String], adj: &mut BTreeMap<String, Vec<String>>) {
    let mut sources_by_stem: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in sources {
        if let Some(stem) = c_cpp_ext_stem(file, &["c", "cc", "cpp", "cxx", "c++"]) {
            sources_by_stem.entry(stem).or_default().push(file.clone());
        }
    }
    for file in sources {
        if let Some(stem) = c_cpp_ext_stem(file, &["h", "hpp", "hh", "hxx", "h++"]) {
            if let Some(impls) = sources_by_stem.get(&stem) {
                adj.entry(file.clone()).or_default().extend(impls.iter().cloned());
            }
        }
    }
}

fn c_cpp_ext_stem(norm: &str, exts: &[&str]) -> Option<String> {
    let fname = norm.rsplit('/').next().unwrap_or(norm);
    let (stem, ext) = fname.rsplit_once('.')?;
    exts.contains(&ext.to_ascii_lowercase().as_str())
        .then(|| stem.to_string())
}

fn check_rule(
    rule: &NoUnreachableRule,
    sources: &[String],
    files_by_dir: &BTreeMap<String, Vec<String>>,
    edges: &[ImportEdge],
    rust_mod_edges: &[(String, String)],
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let scope = compile_glob_set(&rule.scope)?;
    let exclude = compile_glob_set(&rule.exclude)?;
    let entrypoints = compile_glob_set(&rule.entrypoints)?;

    let guarded: BTreeSet<String> = sources
        .iter()
        .filter(|f| {
            !is_test_path(f) && scope.is_match(f.as_str()) && !exclude.is_match(f.as_str())
        })
        .cloned()
        .collect();
    if guarded.is_empty() {
        return Ok(());
    }

    let adj = build_adj(sources, edges, rust_mod_edges, files_by_dir, rule.ignore_test_importers);
    let seeds = collect_root_seeds(rule, sources, edges, &scope, &entrypoints);
    let reached = bfs_reachable(seeds, &adj);
    emit_unreachable_diags(rule, &guarded, &reached, diags);
    Ok(())
}

fn collect_root_seeds(
    rule: &NoUnreachableRule,
    sources: &[String],
    edges: &[ImportEdge],
    scope: &globset::GlobSet,
    entrypoints: &globset::GlobSet,
) -> Vec<String> {
    let mut seeds = Vec::new();
    for file in sources {
        let outside_scope = !scope.is_match(file.as_str());
        let allowed_outside = outside_scope && (!rule.ignore_test_importers || !is_test_path(file));
        if allowed_outside || entrypoints.is_match(file.as_str()) {
            seeds.push(file.clone());
        }
    }
    for edge in edges {
        let from = normalize_rel_path(&edge.from_file);
        let skip_test = rule.ignore_test_importers && (edge.is_external_test_pkg || is_test_path(&from));
        if !scope.is_match(from.as_str()) && !skip_test {
            seeds.push(from);
        }
    }
    seeds
}

fn bfs_reachable(seeds: Vec<String>, adj: &BTreeMap<String, Vec<String>>) -> HashSet<String> {
    let mut reached: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    for s in seeds {
        if reached.insert(s.clone()) {
            queue.push_back(s);
        }
    }
    while let Some(cur) = queue.pop_front() {
        for next in adj.get(&cur).into_iter().flatten() {
            if reached.insert(next.clone()) {
                queue.push_back(next.clone());
            }
        }
    }
    reached
}

fn emit_unreachable_diags(
    rule: &NoUnreachableRule,
    guarded: &BTreeSet<String>,
    reached: &HashSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let rule_id = format!("graph/no-unreachable/{}", rule.name);
    let default_hint =
        "Delete the unused module or list it in `graph.no_unreachable[].entrypoints` if it is an intentional public entrypoint.";
    for dead in guarded.iter().filter(|f| !reached.contains(*f)) {
        let d = Diagnostic::new(
            &rule_id,
            EngineKind::Graph,
            rule.severity,
            dead,
            1,
            format!(
                "Unreachable module '{dead}' (rule '{}'): not reachable from outside scope or declared entrypoints",
                rule.name
            ),
        );
        diags.push(with_why_hint(
            d,
            rule.why.as_deref(),
            Some(rule.hint.as_deref().unwrap_or(default_hint)),
        ));
    }
}
