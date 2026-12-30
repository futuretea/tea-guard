use super::{compile_glob_set, matches_internal, parent_dir};
use crate::config::{CycleGranularity, GraphConfig};
use crate::model::{AppError, Diagnostic, EngineKind, ImportEdge, ImportTarget, Severity};
use globset::GlobSet;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type CycleGraphData = (
    Vec<String>,
    Vec<Vec<usize>>,
    BTreeMap<(String, String), (String, usize)>,
    BTreeSet<String>,
);

fn edge_cycle_nodes(edge: &ImportEdge, granularity: CycleGranularity) -> Option<(String, String, bool)> {
    match (&edge.target, granularity) {
        (ImportTarget::InternalPackage(to_pkg), _) => {
            let from = edge.from_pkg.clone().unwrap_or_else(|| parent_dir(&edge.from_file));
            (from != *to_pkg).then(|| (from, to_pkg.clone(), true))
        }
        (ImportTarget::InternalFile(to_file), CycleGranularity::Dir) => {
            let (from, to) = (parent_dir(&edge.from_file), parent_dir(to_file));
            (from != to).then_some((from, to, true))
        }
        (ImportTarget::InternalFile(to_file), CycleGranularity::File) => {
            Some((edge.from_file.clone(), to_file.clone(), false))
        }
        (ImportTarget::External(_), _) => None,
    }
}

fn build_cycle_graph(
    edges: &[ImportEdge],
    paths: &GlobSet,
    exclude: &GlobSet,
    granularity: CycleGranularity,
    ignore_type_only: bool,
) -> CycleGraphData {
    let mut adj_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut anchors: BTreeMap<(String, String), (String, usize)> = BTreeMap::new();
    let mut dir_nodes: BTreeSet<String> = BTreeSet::new();

    for edge in edges {
        if edge.is_external_test_pkg
            || (ignore_type_only && edge.is_type_only)
            || exclude.is_match(&edge.from_file)
            || matches_internal(&edge.target, |p| exclude.is_match(p))
            || !paths.is_match(&edge.from_file)
            || !matches_internal(&edge.target, |p| paths.is_match(p))
        {
            continue;
        }
        let Some((src, dst, is_dir)) = edge_cycle_nodes(edge, granularity) else {
            continue;
        };
        if is_dir {
            dir_nodes.insert(src.clone());
            dir_nodes.insert(dst.clone());
        }
        adj_map.entry(src.clone()).or_default().insert(dst.clone());
        adj_map.entry(dst.clone()).or_default();
        anchors
            .entry((src, dst))
            .and_modify(|cur| {
                if (edge.from_file.as_str(), edge.line) < (cur.0.as_str(), cur.1) {
                    *cur = (edge.from_file.clone(), edge.line);
                }
            })
            .or_insert_with(|| (edge.from_file.clone(), edge.line));
    }

    let nodes: Vec<String> = adj_map.keys().cloned().collect();
    let id_of: BTreeMap<&str, usize> = nodes.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    let adj = adj_map
        .values()
        .map(|s| s.iter().map(|d| id_of[d.as_str()]).collect())
        .collect();
    (nodes, adj, anchors, dir_nodes)
}

struct Tarjan<'a> {
    adj: &'a [Vec<usize>],
    next_idx: usize,
    indices: Vec<Option<usize>>,
    lowlink: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<usize>,
    sccs: Vec<Vec<usize>>,
}

impl<'a> Tarjan<'a> {
    fn run(adj: &'a [Vec<usize>]) -> Vec<Vec<usize>> {
        let n = adj.len();
        let mut t = Self {
            adj,
            next_idx: 0,
            indices: vec![None; n],
            lowlink: vec![0; n],
            on_stack: vec![false; n],
            stack: Vec::new(),
            sccs: Vec::new(),
        };
        for v in 0..n {
            if t.indices[v].is_none() {
                t.visit(v);
            }
        }
        t.sccs.sort_by_key(|c| c[0]);
        t.sccs
    }

    fn visit(&mut self, v: usize) {
        let idx = self.next_idx;
        self.indices[v] = Some(idx);
        self.lowlink[v] = idx;
        self.next_idx += 1;
        self.on_stack[v] = true;
        self.stack.push(v);

        for &w in &self.adj[v] {
            if self.indices[w].is_none() {
                self.visit(w);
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
            scc.sort_unstable();
            self.sccs.push(scc);
        }
    }
}

fn shortest_cycle_bfs(start: usize, scc: &[usize], adj: &[Vec<usize>]) -> Option<Vec<usize>> {
    if adj[start].contains(&start) {
        return Some(vec![start, start]);
    }
    let in_scc: BTreeSet<usize> = scc.iter().copied().collect();
    let mut parent: BTreeMap<usize, usize> = BTreeMap::new();
    let mut queue = VecDeque::new();
    for &w in &adj[start] {
        if in_scc.contains(&w) && parent.insert(w, start).is_none() {
            queue.push_back(w);
        }
    }
    while let Some(u) = queue.pop_front() {
        for &w in &adj[u] {
            if !in_scc.contains(&w) {
                continue;
            }
            if w == start {
                let mut chain = vec![start, u];
                let mut cur = u;
                while let Some(&p) = parent.get(&cur) {
                    chain.push(p);
                    if p == start {
                        break;
                    }
                    cur = p;
                }
                chain.reverse();
                return Some(chain);
            }
            if let std::collections::btree_map::Entry::Vacant(e) = parent.entry(w) {
                e.insert(u);
                queue.push_back(w);
            }
        }
    }
    None
}

pub(super) fn check_no_cycles(
    cfg: &GraphConfig,
    edges: &[ImportEdge],
    changed: Option<&BTreeSet<String>>,
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let changed_dirs: Option<BTreeSet<String>> =
        changed.map(|cf| cf.iter().map(|p| parent_dir(p)).collect());
    for rule in &cfg.no_cycles {
        let paths = compile_glob_set(&rule.paths)?;
        let exclude = compile_glob_set(&rule.exclude)?;
        let (nodes, adj, anchors, dir_nodes) = build_cycle_graph(
            edges,
            &paths,
            &exclude,
            rule.granularity,
            rule.ignore_type_only,
        );
        for scc in Tarjan::run(&adj) {
            if scc.len() <= 1 && !adj[scc[0]].contains(&scc[0]) {
                continue;
            }
            if rule.from_default && !scc_touches_changed(&scc, &nodes, &dir_nodes, changed, changed_dirs.as_ref()) {
                continue;
            }
            let Some(cycle) = shortest_cycle_bfs(scc[0], &scc, &adj) else {
                continue;
            };
            let chain = cycle.iter().map(|&i| nodes[i].as_str()).collect::<Vec<_>>().join(" -> ");
            let key = (nodes[cycle[0]].clone(), nodes[cycle[1]].clone());
            let (file, line) = anchors
                .get(&key)
                .map(|(f, l)| (f.as_str(), *l))
                .unwrap_or((nodes[cycle[0]].as_str(), 1));
            let kind = match rule.granularity {
                CycleGranularity::File => "Circular dependency",
                CycleGranularity::Dir => "Directory circular dependency",
            };
            let scc_members: Vec<String> = scc.iter().map(|&i| nodes[i].clone()).collect();
            diags.push(
                Diagnostic::new(
                    "graph/no-cycles",
                    EngineKind::Graph,
                    Severity::Error,
                    file,
                    line,
                    format!("{kind} detected ({}): {chain}", rule.name),
                )
                .with_hint("Break the cycle by extracting shared abstractions into a lower module")
                .with_related_files(scc_members),
            );
        }
    }
    Ok(())
}

fn scc_touches_changed(
    scc: &[usize],
    nodes: &[String],
    dir_nodes: &BTreeSet<String>,
    changed: Option<&BTreeSet<String>>,
    changed_dirs: Option<&BTreeSet<String>>,
) -> bool {
    let (Some(cf), Some(cd)) = (changed, changed_dirs) else {
        return true;
    };
    scc.iter()
        .any(|&i| cf.contains(&nodes[i]) || (dir_nodes.contains(&nodes[i]) && cd.contains(&nodes[i])))
}
