use super::classfile::ParsedBytecodeClass;
use crate::model::{is_test_path, normalize_rel_path, FileSnapshot};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone)]
pub(crate) struct IndexedClass {
    pub(crate) parsed: ParsedBytecodeClass,
    pub(crate) display_file: String,
    pub(crate) is_stale: bool,
    pub(crate) is_test: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PackageCycle {
    pub(crate) packages: Vec<String>,
    pub(crate) witness_file: String,
    pub(crate) witness_line: usize,
    pub(crate) witness_detail: String,
    pub(crate) related_files: Vec<String>,
}

pub(crate) struct ClassWorld {
    pub(crate) classes: Vec<IndexedClass>,
    by_fqn: HashMap<String, usize>,
}

impl ClassWorld {
    pub(crate) fn build(
        parsed_classes: Vec<ParsedBytecodeClass>,
        files: &[FileSnapshot],
        source_mtimes: &HashMap<String, u128>,
    ) -> Self {
        let source_lookup = build_source_lookup(files);
        let mut classes = Vec::with_capacity(parsed_classes.len());
        let mut by_fqn = HashMap::with_capacity(parsed_classes.len());

        for parsed in parsed_classes {
            let source_rel_path = resolve_source_path(&parsed, &source_lookup);
            let is_stale = match (&source_rel_path, parsed.modified_ms) {
                (Some(src_rel), Some(cls_ms)) => {
                    source_mtimes.get(src_rel).is_some_and(|&src_ms| src_ms > cls_ms)
                }
                _ => false,
            };
            let display_file = source_rel_path
                .clone()
                .unwrap_or_else(|| parsed.class_rel_path.clone());
            let is_test = is_test_path(&display_file)
                || parsed.class_rel_path.contains("/test-classes/")
                || parsed.class_rel_path.contains("/classes/java/test/")
                || parsed.class_rel_path.contains("/classes/kotlin/test/")
                || parsed.class_rel_path.contains("/classes/scala/test/");
            let idx = classes.len();
            by_fqn.insert(parsed.fqn.clone(), idx);
            classes.push(IndexedClass {
                parsed,
                display_file,
                is_stale,
                is_test,
            });
        }

        Self { classes, by_fqn }
    }

    pub(crate) fn get(&self, fqn: &str) -> Option<&IndexedClass> {
        self.by_fqn.get(fqn).map(|&i| &self.classes[i])
    }

    /// Return all transitive superclasses (excluding self) reachable in the loaded class world,
    /// plus external direct superclasses referenced by loaded classes.
    pub(crate) fn all_superclasses(&self, fqn: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut cur = self
            .get(fqn)
            .and_then(|c| c.parsed.super_class.clone());
        while let Some(sup) = cur {
            if !out.insert(sup.clone()) {
                break;
            }
            cur = self
                .get(&sup)
                .and_then(|c| c.parsed.super_class.clone());
        }
        out
    }

    /// Return all transitive implemented interfaces across superclasses and superinterfaces.
    pub(crate) fn all_interfaces(&self, fqn: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut visited_types = BTreeSet::new();
        let mut stack = vec![fqn.to_string()];
        while let Some(cur) = stack.pop() {
            if !visited_types.insert(cur.clone()) {
                continue;
            }
            let Some(cls) = self.get(&cur) else {
                continue;
            };
            if let Some(ref sup) = cls.parsed.super_class {
                stack.push(sup.clone());
            }
            for iface in &cls.parsed.interfaces {
                if out.insert(iface.clone()) {
                    stack.push(iface.clone());
                }
            }
        }
        out
    }

    /// Detect strongly connected cycles across packages of the active class set.
    pub(crate) fn find_package_cycles(&self, active_indices: &[usize]) -> Vec<PackageCycle> {
        let active_pkgs: BTreeSet<String> = active_indices
            .iter()
            .map(|&i| self.classes[i].parsed.package_name.clone())
            .filter(|p| !p.is_empty())
            .collect();

        // pkg_a -> pkg_b -> (witness_file, witness_line, detail)
        let mut adj: BTreeMap<String, BTreeMap<String, (String, usize, String)>> = BTreeMap::new();
        for &idx in active_indices {
            let cls = &self.classes[idx];
            let from_pkg = &cls.parsed.package_name;
            if from_pkg.is_empty() {
                continue;
            }
            for tr in &cls.parsed.type_refs {
                let to_pkg = package_of_fqn(&tr.target_fqn);
                if to_pkg.is_empty() || to_pkg == from_pkg || !active_pkgs.contains(to_pkg) {
                    continue;
                }
                adj.entry(from_pkg.clone())
                    .or_default()
                    .entry(to_pkg.to_string())
                    .or_insert_with(|| {
                        (
                            cls.display_file.clone(),
                            tr.line,
                            format!("{} -> {}", cls.parsed.fqn, tr.target_fqn),
                        )
                    });
            }
        }

        let sccs = tarjan_sccs(&active_pkgs, &adj);
        let mut cycles = Vec::new();
        for mut scc in sccs {
            if scc.len() < 2 {
                continue;
            }
            scc.sort();
            let scc_set: BTreeSet<&str> = scc.iter().map(String::as_str).collect();
            let mut witness: Option<(String, usize, String)> = None;
            let mut related = BTreeSet::new();
            for pkg in &scc {
                if let Some(edges) = adj.get(pkg) {
                    for (dst, w) in edges {
                        if scc_set.contains(dst.as_str()) {
                            related.insert(w.0.clone());
                            if witness.is_none() {
                                witness = Some(w.clone());
                            }
                        }
                    }
                }
            }
            let (witness_file, witness_line, witness_detail) =
                witness.unwrap_or_else(|| (String::new(), 1, String::new()));
            cycles.push(PackageCycle {
                packages: scc,
                witness_file,
                witness_line,
                witness_detail,
                related_files: related.into_iter().collect(),
            });
        }
        cycles
    }
}

fn build_source_lookup(files: &[FileSnapshot]) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for f in files {
        let norm = normalize_rel_path(&f.rel_path);
        if !(norm.ends_with(".java") || norm.ends_with(".kt") || norm.ends_with(".scala")) {
            continue;
        }
        if let Some(fname) = norm.rsplit('/').next() {
            map.entry(fname.to_string()).or_default().push(norm);
        }
    }
    map
}

fn resolve_source_path(
    parsed: &ParsedBytecodeClass,
    lookup: &HashMap<String, Vec<String>>,
) -> Option<String> {
    let source_name = parsed
        .source_file
        .clone()
        .unwrap_or_else(|| format!("{}.java", outer_simple_name(&parsed.simple_name)));
    let candidates = lookup.get(&source_name)?;
    let module_prefix = class_module_prefix(&parsed.class_rel_path);
    if parsed.package_name.is_empty() {
        return pick_module_candidate(candidates, module_prefix);
    }
    let expected_suffix = format!("{}/{source_name}", parsed.package_name.replace('.', "/"));
    let pkg_matches: Vec<String> = candidates
        .iter()
        .filter(|p| *p == &expected_suffix || p.ends_with(&format!("/{expected_suffix}")))
        .cloned()
        .collect();
    if !pkg_matches.is_empty() {
        return pick_module_candidate(&pkg_matches, module_prefix)
            .or_else(|| pkg_matches.into_iter().next());
    }
    // Kotlin/Scala files may not mirror package directories; match when unambiguous.
    if source_name.ends_with(".kt") || source_name.ends_with(".scala") {
        return pick_module_candidate(candidates, module_prefix);
    }
    None
}

fn class_module_prefix(class_rel_path: &str) -> Option<&str> {
    for marker in ["/target/", "/build/"] {
        if let Some((prefix, _)) = class_rel_path.split_once(marker) {
            if !prefix.is_empty() {
                return Some(prefix);
            }
        }
    }
    None
}

fn pick_module_candidate(candidates: &[String], module_prefix: Option<&str>) -> Option<String> {
    if let Some(prefix) = module_prefix {
        let with_slash = format!("{prefix}/");
        if let Some(found) = candidates.iter().find(|c| c.starts_with(&with_slash)) {
            return Some(found.clone());
        }
    }
    (candidates.len() == 1).then(|| candidates[0].clone())
}

fn outer_simple_name(simple: &str) -> &str {
    simple.split('$').next().unwrap_or(simple)
}

fn package_of_fqn(fqn: &str) -> &str {
    fqn.rsplit_once('.').map_or("", |(p, _)| p)
}

struct TarjanState<'a> {
    adj: &'a BTreeMap<String, BTreeMap<String, (String, usize, String)>>,
    index: usize,
    indices: HashMap<String, usize>,
    lowlink: HashMap<String, usize>,
    on_stack: BTreeSet<String>,
    stack: Vec<String>,
    sccs: Vec<Vec<String>>,
}

fn tarjan_sccs(
    nodes: &BTreeSet<String>,
    adj: &BTreeMap<String, BTreeMap<String, (String, usize, String)>>,
) -> Vec<Vec<String>> {
    let mut state = TarjanState {
        adj,
        index: 0,
        indices: HashMap::new(),
        lowlink: HashMap::new(),
        on_stack: BTreeSet::new(),
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for node in nodes {
        if !state.indices.contains_key(node) {
            strongconnect(node, &mut state);
        }
    }
    state.sccs
}

fn strongconnect(v: &str, s: &mut TarjanState<'_>) {
    s.indices.insert(v.to_string(), s.index);
    s.lowlink.insert(v.to_string(), s.index);
    s.index += 1;
    s.stack.push(v.to_string());
    s.on_stack.insert(v.to_string());

    if let Some(neighbors) = s.adj.get(v) {
        for w in neighbors.keys() {
            if !s.indices.contains_key(w) {
                strongconnect(w, s);
                let low_w = s.lowlink[w];
                if let Some(low_v) = s.lowlink.get_mut(v) {
                    *low_v = (*low_v).min(low_w);
                }
            } else if s.on_stack.contains(w) {
                let idx_w = s.indices[w];
                if let Some(low_v) = s.lowlink.get_mut(v) {
                    *low_v = (*low_v).min(idx_w);
                }
            }
        }
    }

    if s.lowlink[v] == s.indices[v] {
        let mut comp = Vec::new();
        while let Some(w) = s.stack.pop() {
            s.on_stack.remove(&w);
            let done = w == v;
            comp.push(w);
            if done {
                break;
            }
        }
        s.sccs.push(comp);
    }
}
