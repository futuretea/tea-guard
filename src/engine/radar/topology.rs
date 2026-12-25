use crate::config::RadarConfig;
use crate::model::{
    normalize_rel_path, DependencySummary, DirCycleEntry, DirDependencyEntry, DirDepthEntry,
    DirMetricEntry, ImportEdge, ImportTarget, Language, MixedNamingDir, RadarInput,
    StructureSummary,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const DEFAULT_BUCKET_NAMES: &[&str] = &[
    "utils", "common", "misc", "helpers", "shared", "stuff", "temp",
];

fn parent_dir(rel: &str) -> String {
    let norm = normalize_rel_path(rel);
    norm.rsplit_once('/')
        .map_or_else(|| ".".to_string(), |(d, _)| d.to_string())
}

fn dir_depth(dir: &str) -> usize {
    if dir == "." || dir.is_empty() {
        0
    } else {
        dir.split('/').count()
    }
}

fn classify_naming_style(name: &str) -> Option<&'static str> {
    let stem = name.split('.').next().unwrap_or(name);
    if stem.is_empty() || stem.starts_with('_') {
        return None;
    }
    let has_dash = stem.contains('-');
    let has_under = stem.contains('_');
    let has_upper = stem.chars().any(|c| c.is_ascii_uppercase());
    let has_lower = stem.chars().any(|c| c.is_ascii_lowercase());
    let first_upper = stem.chars().next().is_some_and(|c| c.is_ascii_uppercase());

    if has_dash && !has_under && !has_upper {
        Some("kebab-case")
    } else if has_under && !has_dash && !has_upper {
        Some("snake_case")
    } else if !has_dash && !has_under && has_upper && has_lower {
        if first_upper {
            Some("PascalCase")
        } else {
            Some("camelCase")
        }
    } else {
        None
    }
}

fn build_dir_tree(
    input: &RadarInput,
) -> (BTreeMap<String, Vec<String>>, BTreeMap<String, BTreeSet<String>>) {
    let mut dir_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut dir_subdirs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for raw_path in input.file_lines.keys() {
        let rel = normalize_rel_path(raw_path);
        if rel.is_empty() || !input.file_in_scope(&rel) {
            continue;
        }
        let dir = parent_dir(&rel);
        let fname = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        dir_files.entry(dir.clone()).or_default().push(fname);
        let mut cur = dir;
        while cur != "." {
            let parent = parent_dir(&cur);
            if input.dir_in_scope(&parent) {
                dir_subdirs.entry(parent.clone()).or_default().insert(cur.clone());
                dir_files.entry(parent.clone()).or_default();
            }
            cur = parent;
        }
    }
    (dir_files, dir_subdirs)
}

pub(super) fn compute_structure_summary(
    cfg: &RadarConfig,
    input: &RadarInput,
) -> Option<StructureSummary> {
    let (dir_files, dir_subdirs) = build_dir_tree(input);
    if dir_files.is_empty() {
        return None;
    }

    let mut bucket_names: BTreeSet<String> = DEFAULT_BUCKET_NAMES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    bucket_names.extend(input.extra_bucket_names.iter().map(|s| s.to_ascii_lowercase()));

    let mut depths: Vec<DirDepthEntry> = Vec::new();
    let mut by_files: Vec<DirMetricEntry> = Vec::new();
    let mut by_subdirs: Vec<DirMetricEntry> = Vec::new();
    let mut suspect_buckets: Vec<String> = Vec::new();
    let mut mixed_naming: Vec<MixedNamingDir> = Vec::new();

    for (dir, files) in &dir_files {
        depths.push(DirDepthEntry { directory: dir.clone(), depth: dir_depth(dir) });
        if !files.is_empty() {
            by_files.push(DirMetricEntry { directory: dir.clone(), count: files.len() });
        }
        let sub_count = dir_subdirs.get(dir).map_or(0, BTreeSet::len);
        if sub_count > 0 {
            by_subdirs.push(DirMetricEntry { directory: dir.clone(), count: sub_count });
        }
        if dir != "." {
            let leaf = dir.rsplit('/').next().unwrap_or(dir).to_ascii_lowercase();
            if bucket_names.contains(&leaf) {
                suspect_buckets.push(dir.clone());
            }
        }
        if let Some(mixed) = detect_mixed_naming(dir, files) {
            mixed_naming.push(mixed);
        }
    }

    let max_depth = depths.iter().map(|d| d.depth).max().unwrap_or(0);
    depths.sort_by(|a, b| b.depth.cmp(&a.depth).then_with(|| a.directory.cmp(&b.directory)));
    depths.truncate(cfg.top_dirs);
    by_files.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.directory.cmp(&b.directory)));
    by_files.truncate(cfg.top_dirs);
    by_subdirs.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.directory.cmp(&b.directory)));
    by_subdirs.truncate(cfg.top_dirs);
    suspect_buckets.sort();
    mixed_naming.truncate(cfg.top_dirs);

    Some(StructureSummary {
        total_dirs: dir_files.len(),
        max_depth,
        deepest_dirs: depths,
        largest_dirs_by_files: by_files,
        largest_dirs_by_subdirs: by_subdirs,
        suspect_bucket_dirs: suspect_buckets,
        mixed_naming_dirs: mixed_naming,
    })
}

fn detect_mixed_naming(dir: &str, filenames: &[String]) -> Option<MixedNamingDir> {
    let mut style_samples: BTreeMap<&'static str, String> = BTreeMap::new();
    for name in filenames {
        if Language::from_path(name).is_none() {
            continue;
        }
        if let Some(style) = classify_naming_style(name) {
            style_samples.entry(style).or_insert_with(|| name.clone());
        }
    }
    if style_samples.len() < 2 {
        return None;
    }
    Some(MixedNamingDir {
        directory: dir.to_string(),
        styles: style_samples.keys().map(|s| (*s).to_string()).collect(),
        sample_names: style_samples.into_values().collect(),
    })
}

/// Swift files within the same compilation target reference each other without `import`.
/// When a target contains an entrypoint (`@main`, `main.swift`, `*App.swift`, etc.),
/// mark that target root active so sibling target files are not flagged as orphans.
pub(super) fn collect_active_swift_targets(
    input: &RadarInput,
    is_entry: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut project_roots: Vec<String> = collect_swift_project_roots(input).into_iter().collect();
    project_roots.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

    let mut targets = BTreeSet::new();
    for sf in &input.source_files {
        if sf.language != "swift" {
            continue;
        }
        let norm = normalize_rel_path(&sf.file);
        if !is_entry(&norm) {
            continue;
        }
        if let Some(root) = swift_target_root(&norm, &project_roots) {
            targets.insert(root);
        }
    }
    targets.into_iter().collect()
}

fn collect_swift_project_roots(input: &RadarInput) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    for raw in input.file_lines.keys() {
        let norm = normalize_rel_path(raw);
        let fname = norm.rsplit('/').next().unwrap_or(&norm);
        if matches!(fname, "Package.swift" | "project.yml") {
            let dir = parent_dir(&norm);
            roots.insert(if dir == "." { String::new() } else { dir });
            continue;
        }
        let segs: Vec<&str> = norm.split('/').collect();
        for (idx, seg) in segs.iter().enumerate() {
            if seg.ends_with(".xcodeproj") || seg.ends_with(".xcworkspace") {
                roots.insert(segs[..idx].join("/"));
                break;
            }
        }
    }
    roots
}

fn swift_target_root(norm: &str, project_roots: &[String]) -> Option<String> {
    let segs: Vec<&str> = norm.split('/').collect();
    for (idx, &seg) in segs.iter().enumerate() {
        if matches!(seg, "Sources" | "Modules") && idx + 2 < segs.len() {
            return Some(segs[..=idx + 1].join("/"));
        }
    }
    for proj in project_roots {
        let rest = if proj.is_empty() {
            Some(norm)
        } else {
            norm.strip_prefix(&format!("{proj}/"))
        };
        if let Some(sub) = rest {
            return sub.split_once('/').map(|(target, _)| {
                if proj.is_empty() {
                    target.to_string()
                } else {
                    format!("{proj}/{target}")
                }
            });
        }
    }
    if segs.len() >= 2 && !matches!(segs[0], "Tests" | "tests" | "src") {
        return Some(segs[0].to_string());
    }
    None
}

fn collect_cross_dir_edges(
    input: &RadarInput,
) -> (BTreeMap<String, BTreeSet<String>>, BTreeMap<String, BTreeSet<String>>) {
    let mut out_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut in_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in &input.import_edges {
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
        if from_dir == to_dir {
            continue;
        }
        out_edges.entry(from_dir.clone()).or_default().insert(to_dir.clone());
        out_edges.entry(to_dir.clone()).or_default();
        in_edges.entry(to_dir).or_default().insert(from_dir);
    }
    (out_edges, in_edges)
}

pub(super) fn compute_dependency_summary(
    cfg: &RadarConfig,
    input: &RadarInput,
) -> Option<DependencySummary> {
    if input.source_files.is_empty() && input.import_edges.is_empty() {
        return None;
    }

    let mut dir_file_counts: BTreeMap<String, usize> = BTreeMap::new();
    for sf in &input.source_files {
        *dir_file_counts.entry(parent_dir(&sf.file)).or_insert(0) += 1;
    }
    let (out_edges, in_edges) = collect_cross_dir_edges(input);
    let mut all_dirs: BTreeSet<String> = dir_file_counts.keys().cloned().collect();
    all_dirs.extend(out_edges.keys().cloned());

    let dir_cycles = find_dir_cycles(&out_edges, input);
    let scoped_entries: Vec<DirDependencyEntry> = all_dirs
        .iter()
        .filter(|d| input.dir_in_scope(d))
        .map(|d| DirDependencyEntry {
            directory: d.clone(),
            fan_in: in_edges.get(d).map_or(0, BTreeSet::len),
            fan_out: out_edges.get(d).map_or(0, BTreeSet::len),
            file_count: dir_file_counts.get(d).copied().unwrap_or(0),
        })
        .collect();
    let total_cross_dir_edges: usize = scoped_entries.iter().map(|e| e.fan_out).sum();

    let mut top_fan_in: Vec<DirDependencyEntry> =
        scoped_entries.iter().filter(|e| e.fan_in > 0).cloned().collect();
    top_fan_in.sort_by(|a, b| b.fan_in.cmp(&a.fan_in).then_with(|| a.directory.cmp(&b.directory)));
    top_fan_in.truncate(cfg.top_dirs);

    let mut top_fan_out: Vec<DirDependencyEntry> =
        scoped_entries.iter().filter(|e| e.fan_out > 0).cloned().collect();
    top_fan_out.sort_by(|a, b| b.fan_out.cmp(&a.fan_out).then_with(|| a.directory.cmp(&b.directory)));
    top_fan_out.truncate(cfg.top_dirs);

    Some(DependencySummary {
        total_dirs: scoped_entries.len(),
        total_cross_dir_edges,
        top_fan_in,
        top_fan_out,
        dir_cycles,
    })
}

fn find_dir_cycles(
    out_edges: &BTreeMap<String, BTreeSet<String>>,
    input: &RadarInput,
) -> Vec<DirCycleEntry> {
    let nodes: Vec<&String> = out_edges.keys().collect();
    let id_of: BTreeMap<&str, usize> = nodes.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    let adj: Vec<Vec<usize>> = out_edges
        .values()
        .map(|dsts| dsts.iter().filter_map(|d| id_of.get(d.as_str()).copied()).collect())
        .collect();

    let mut state = TarjanState::new(nodes.len());
    for v in 0..nodes.len() {
        if state.indices[v].is_none() {
            state.visit(v, &adj);
        }
    }
    let mut cycles: Vec<DirCycleEntry> = state
        .sccs
        .into_iter()
        .filter(|scc| scc.len() > 1)
        .map(|scc| {
            let mut dirs: Vec<String> = scc.into_iter().map(|i| nodes[i].clone()).collect();
            dirs.sort();
            dirs
        })
        .filter(|dirs| dirs.iter().any(|d| input.dir_in_scope(d)))
        .map(|directories| DirCycleEntry { directories })
        .collect();
    cycles.sort_by(|a, b| a.directories.cmp(&b.directories));
    cycles
}

struct TarjanState {
    next_idx: usize,
    indices: Vec<Option<usize>>,
    lowlink: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<usize>,
    sccs: Vec<Vec<usize>>,
}

impl TarjanState {
    fn new(n: usize) -> Self {
        Self {
            next_idx: 0,
            indices: vec![None; n],
            lowlink: vec![0; n],
            on_stack: vec![false; n],
            stack: Vec::new(),
            sccs: Vec::new(),
        }
    }

    fn visit(&mut self, v: usize, adj: &[Vec<usize>]) {
        let idx = self.next_idx;
        self.indices[v] = Some(idx);
        self.lowlink[v] = idx;
        self.next_idx += 1;
        self.on_stack[v] = true;
        self.stack.push(v);

        for &w in &adj[v] {
            if self.indices[w].is_none() {
                self.visit(w, adj);
                self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
            } else if self.on_stack[w] {
                self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap());
            }
        }
        if self.lowlink[v] == idx {
            let mut scc = Vec::new();
            while let Some(w) = self.stack.pop() {
                self.on_stack[w] = false;
                scc.push(w);
                if w == v {
                    break;
                }
            }
            self.sccs.push(scc);
        }
    }
}

/// Find files belonging to mutually-referencing dead islands (SCCs of size >= 2 whose members
/// have no incoming references from outside the SCC and contain no live/entrypoint/excluded file).
pub(super) fn find_dead_island_files(
    candidate_files: &[String],
    edges: &[ImportEdge],
    externally_live: &HashSet<String>,
) -> HashSet<String> {
    if candidate_files.len() < 2 {
        return HashSet::new();
    }
    let id_of: BTreeMap<&str, usize> = candidate_files
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); candidate_files.len()];
    let mut in_from_inside: Vec<Vec<usize>> = vec![Vec::new(); candidate_files.len()];
    let mut has_external_in: Vec<bool> = candidate_files
        .iter()
        .map(|f| externally_live.contains(f))
        .collect();

    for edge in edges {
        let ImportTarget::InternalFile(raw_dst) = &edge.target else {
            continue;
        };
        let dst = normalize_rel_path(raw_dst);
        let Some(&dst_id) = id_of.get(dst.as_str()) else {
            continue;
        };
        let from = normalize_rel_path(&edge.from_file);
        if from == dst {
            continue;
        }
        if let Some(&src_id) = id_of.get(from.as_str()) {
            adj[src_id].push(dst_id);
            in_from_inside[dst_id].push(src_id);
        } else {
            has_external_in[dst_id] = true;
        }
    }

    let mut state = TarjanState::new(candidate_files.len());
    for v in 0..candidate_files.len() {
        if state.indices[v].is_none() {
            state.visit(v, &adj);
        }
    }

    let mut dead = HashSet::new();
    for scc in state.sccs {
        if scc.len() < 2 {
            continue;
        }
        let members: HashSet<usize> = scc.iter().copied().collect();
        let rooted = scc.iter().any(|&v| {
            has_external_in[v] || in_from_inside[v].iter().any(|u| !members.contains(u))
        });
        if !rooted {
            for v in scc {
                dead.insert(candidate_files[v].clone());
            }
        }
    }
    dead
}
