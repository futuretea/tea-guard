use crate::config::{GraphConfig, LayerDef, LayerStack};
use crate::model::{sort_diagnostics, AppError, Diagnostic, EngineKind, ImportEdge, ImportTarget, RuleMatchCount, Severity};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub fn run_graph(cfg: &GraphConfig, edges: &[ImportEdge], changed_files: Option<&BTreeSet<String>>) -> Result<Vec<Diagnostic>, AppError> {
    let mut diags = Vec::new();
    check_no_relative_parent(cfg, edges, &mut diags)?;
    check_layer_stacks(cfg, edges, &mut diags)?;
    check_isolate(cfg, edges, &mut diags)?;
    check_no_cycles(cfg, edges, changed_files, &mut diags)?;
    check_forbid_imports(cfg, edges, &mut diags)?;
    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(cfg: &GraphConfig, files: &[String]) -> Vec<RuleMatchCount> {
    let mut out = Vec::new();
    let mut add = |id: String, pats: &[String]| {
        for pat in pats {
            let matched_files = GlobBuilder::new(pat).literal_separator(true).build().map(|g| {
                let m = g.compile_matcher();
                files.iter().filter(|f| m.is_match(f.as_str())).count()
            }).unwrap_or(0);
            out.push(RuleMatchCount { rule_id: id.clone(), engine: EngineKind::Graph, glob: pat.clone(), matched_files });
        }
    };
    for r in &cfg.no_relative_parent { add("graph/no-relative-parent".into(), &r.paths); }
    for s in &cfg.layer_stacks {
        if let Some(sc) = &s.scope { add(format!("graph/layer/{}", s.name), std::slice::from_ref(sc)); }
        for l in &s.layers { add(format!("graph/layer/{}/{}", s.name, l.name), &l.paths); }
    }
    for r in &cfg.isolate { add(format!("graph/isolate/{}", r.name), std::slice::from_ref(&r.pattern)); }
    for r in cfg.no_cycles.iter().filter(|r| !r.from_default) { add(format!("graph/no-cycles/{}", r.name), &r.paths); }
    for r in &cfg.forbid_imports { add(format!("graph/forbid/{}", r.name), &r.from); }
    out
}

fn compile_glob(pat: &str) -> Result<GlobMatcher, AppError> {
    GlobBuilder::new(pat).literal_separator(true).build().map(|g| g.compile_matcher()).map_err(|e| AppError::Config(format!("invalid glob '{pat}': {e}")))
}
fn compile_glob_set(pats: &[String]) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in pats { b.add(GlobBuilder::new(pat).literal_separator(true).build().map_err(|e| AppError::Config(format!("invalid glob '{pat}': {e}")))?); }
    b.build().map_err(|e| AppError::Config(format!("failed to compile glob set: {e}")))
}
fn matches_internal(target: &ImportTarget, pred: impl Fn(&str) -> bool) -> bool {
    match target {
        ImportTarget::InternalFile(p) => pred(p),
        ImportTarget::InternalPackage(pkg) => pred(pkg) || pred(&format!("{pkg}/_")),
        ImportTarget::External(_) => false,
    }
}
fn target_display(target: &ImportTarget) -> &str {
    match target { ImportTarget::InternalFile(p) | ImportTarget::InternalPackage(p) | ImportTarget::External(p) => p }
}
fn with_why_hint(mut d: Diagnostic, why: Option<&str>, hint: Option<&str>) -> Diagnostic {
    if let Some(w) = why { d = d.with_why(w); }
    if let Some(h) = hint { d = d.with_hint(h); }
    d
}
fn parent_dir(path: &str) -> String {
    path.rsplit_once('/').map_or_else(|| ".".into(), |(dir, _)| dir.into())
}

fn check_no_relative_parent(cfg: &GraphConfig, edges: &[ImportEdge], diags: &mut Vec<Diagnostic>) -> Result<(), AppError> {
    for rule in &cfg.no_relative_parent {
        let (paths, exclude) = (compile_glob_set(&rule.paths)?, compile_glob_set(&rule.exclude)?);
        for edge in edges.iter().filter(|e| e.is_relative_parent && paths.is_match(&e.from_file) && !exclude.is_match(&e.from_file)) {
            let spec = if edge.raw_specifier.is_empty() { target_display(&edge.target) } else { &edge.raw_specifier };
            let d = Diagnostic::new("graph/no-relative-parent", EngineKind::Graph, rule.severity, &edge.from_file, edge.line, format!("Relative parent import '{spec}' is forbidden"));
            diags.push(with_why_hint(d, rule.why.as_deref(), rule.hint.as_deref()));
        }
    }
    Ok(())
}

type CompiledLayer<'a> = (&'a LayerDef, Vec<GlobMatcher>, Option<Vec<(&'a str, Option<GlobMatcher>)>>);

fn compile_layers(stack: &LayerStack) -> Result<Vec<CompiledLayer<'_>>, AppError> {
    let names: BTreeSet<&str> = stack.layers.iter().map(|l| l.name.as_str()).collect();
    stack.layers.iter().map(|def| {
        let paths = def.paths.iter().map(|p| compile_glob(p)).collect::<Result<Vec<_>, _>>()?;
        let allow = def.can_import.as_ref().map(|es| {
            es.iter().map(|e| Ok((e.as_str(), if names.contains(e.as_str()) { None } else { Some(compile_glob(e)?) }))).collect::<Result<Vec<_>, AppError>>()
        }).transpose()?;
        Ok((def, paths, allow))
    }).collect()
}

fn find_layer(layers: &[CompiledLayer<'_>], pred: impl Fn(&GlobMatcher) -> bool) -> Option<(usize, usize)> {
    layers.iter().enumerate().find_map(|(li, (_, paths, _))| paths.iter().position(&pred).map(|gi| (li, gi)))
}

fn check_layer_stacks(cfg: &GraphConfig, edges: &[ImportEdge], diags: &mut Vec<Diagnostic>) -> Result<(), AppError> {
    for stack in &cfg.layer_stacks {
        let (scope, layers) = (stack.scope.as_deref().map(compile_glob).transpose()?, compile_layers(stack)?);
        for edge in edges {
            if matches!(edge.target, ImportTarget::External(_)) { continue; }
            if let Some(s) = &scope {
                if !s.is_match(&edge.from_file) || !matches_internal(&edge.target, |p| s.is_match(p)) { continue; }
            }
            let (Some((si, sg)), Some((di, dg))) = (
                find_layer(&layers, |m| m.is_match(&edge.from_file)),
                find_layer(&layers, |m| matches_internal(&edge.target, |p| m.is_match(p))),
            ) else { continue };
            let ((src, _, allow), (dst, _, _)) = (&layers[si], &layers[di]);
            let same_ok = si == di && (src.allow_same_layer.unwrap_or(stack.allow_same_layer) || sg == dg);
            let allowed = if let Some(list) = allow {
                same_ok || list.iter().any(|(raw, g)| *raw == dst.name || g.as_ref().is_some_and(|m| matches_internal(&edge.target, |p| m.is_match(p))))
            } else if si == di { same_ok } else { si > di };
            if !allowed { diags.push(layer_diag(stack, src, dst, si == di, edge)); }
        }
    }
    Ok(())
}

fn layer_diag(stack: &LayerStack, src: &LayerDef, dst: &LayerDef, same: bool, edge: &ImportEdge) -> Diagnostic {
    let tgt = target_display(&edge.target);
    let (msg, hint) = if same {
        (format!("Same-layer import forbidden in '{}' (layer '{}'): '{}' -> '{tgt}'", stack.name, src.name, edge.from_file),
         format!("Move shared code to a lower layer or set allow_same_layer: true on '{}'", src.name))
    } else if src.can_import.is_some() {
        (format!("Layer '{}' in '{}' cannot import layer '{}' ('{tgt}')", src.name, stack.name, dst.name),
         format!("Only targets listed in '{}.can_import' are allowed", src.name))
    } else {
        (format!("Upward import forbidden in '{}': layer '{}' cannot import higher layer '{}' ('{tgt}')", stack.name, src.name, dst.name),
         format!("Invert the dependency or move shared code to layer '{}' or below", src.name))
    };
    Diagnostic::new(format!("graph/layer/{}", stack.name), EngineKind::Graph, Severity::Error, &edge.from_file, edge.line, msg).with_hint(hint)
}

fn extract_sibling<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix)?.split('/').next().filter(|s| !s.is_empty())
}

fn check_isolate(cfg: &GraphConfig, edges: &[ImportEdge], diags: &mut Vec<Diagnostic>) -> Result<(), AppError> {
    for rule in &cfg.isolate {
        let pat = compile_glob(&rule.pattern)?;
        let segs: Vec<&str> = rule.pattern.split('/').collect();
        let idx = segs.iter().position(|&s| s == "*")
            .ok_or_else(|| AppError::Config(format!("isolate pattern '{}' must contain a `*` segment", rule.pattern)))?;
        let prefix = if idx == 0 { String::new() } else { format!("{}/", segs[..idx].join("/")) };
        let shared = compile_glob_set(&rule.allow_shared)?;
        for edge in edges {
            if !pat.is_match(&edge.from_file) || !matches_internal(&edge.target, |p| pat.is_match(p)) || matches_internal(&edge.target, |p| shared.is_match(p)) { continue; }
            let (ImportTarget::InternalFile(dst) | ImportTarget::InternalPackage(dst)) = &edge.target else { continue };
            let (Some(s1), Some(s2)) = (extract_sibling(&edge.from_file, &prefix), extract_sibling(dst, &prefix)) else { continue };
            if s1 != s2 {
                let d = Diagnostic::new(format!("graph/isolate/{}", rule.name), EngineKind::Graph, Severity::Error, &edge.from_file, edge.line,
                    format!("Cross-sibling import forbidden by isolate '{}': '{}' -> '{}' ('{dst}')", rule.name, s1, s2))
                    .with_hint(format!("Move shared code out of '{s2}' or add it to `allow_shared`"));
                diags.push(with_why_hint(d, rule.why.as_deref(), None));
            }
        }
    }
    Ok(())
}

type CycleGraphData = (Vec<String>, Vec<Vec<usize>>, BTreeMap<(String, String), (String, usize)>, BTreeSet<String>);

fn build_cycle_graph(edges: &[ImportEdge], paths: &GlobSet) -> CycleGraphData {
    let (mut adj_map, mut anchors, mut pkg_nodes) = (BTreeMap::<String, BTreeSet<String>>::new(), BTreeMap::<(String, String), (String, usize)>::new(), BTreeSet::new());
    for edge in edges {
        if edge.is_external_test_pkg || !paths.is_match(&edge.from_file) || !matches_internal(&edge.target, |p| paths.is_match(p)) { continue; }
        let (src, dst, is_pkg) = match &edge.target {
            ImportTarget::InternalPackage(to_pkg) => {
                let from = edge.from_pkg.clone().unwrap_or_else(|| parent_dir(&edge.from_file));
                if from == *to_pkg { continue; }
                (from, to_pkg.clone(), true)
            }
            ImportTarget::InternalFile(to_file) => (edge.from_file.clone(), to_file.clone(), false),
            ImportTarget::External(_) => continue,
        };
        if is_pkg { pkg_nodes.insert(src.clone()); pkg_nodes.insert(dst.clone()); }
        adj_map.entry(src.clone()).or_default().insert(dst.clone());
        adj_map.entry(dst.clone()).or_default();
        anchors.entry((src, dst))
            .and_modify(|cur| if (edge.from_file.as_str(), edge.line) < (cur.0.as_str(), cur.1) { *cur = (edge.from_file.clone(), edge.line); })
            .or_insert_with(|| (edge.from_file.clone(), edge.line));
    }
    let nodes: Vec<String> = adj_map.keys().cloned().collect();
    let id_of: BTreeMap<&str, usize> = nodes.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    let adj = adj_map.values().map(|s| s.iter().map(|d| id_of[d.as_str()]).collect()).collect();
    (nodes, adj, anchors, pkg_nodes)
}

struct Tarjan<'a> {
    adj: &'a [Vec<usize>], next_idx: usize, indices: Vec<Option<usize>>,
    lowlink: Vec<usize>, on_stack: Vec<bool>, stack: Vec<usize>, sccs: Vec<Vec<usize>>,
}

impl<'a> Tarjan<'a> {
    fn run(adj: &'a [Vec<usize>]) -> Vec<Vec<usize>> {
        let n = adj.len();
        let mut t = Self { adj, next_idx: 0, indices: vec![None; n], lowlink: vec![0; n], on_stack: vec![false; n], stack: Vec::new(), sccs: Vec::new() };
        for v in 0..n { if t.indices[v].is_none() { t.visit(v); } }
        t.sccs.sort_by_key(|c| c[0]);
        t.sccs
    }

    fn visit(&mut self, v: usize) {
        let idx = self.next_idx;
        (self.indices[v], self.lowlink[v], self.next_idx, self.on_stack[v]) = (Some(idx), idx, idx + 1, true);
        self.stack.push(v);
        for &w in &self.adj[v] {
            if self.indices[w].is_none() { self.visit(w); self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]); }
            else if self.on_stack[w] { self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap()); }
        }
        if self.lowlink[v] == idx {
            let mut scc = Vec::new();
            while let Some(w) = self.stack.pop() { self.on_stack[w] = false; scc.push(w); if w == v { break; } }
            scc.sort_unstable();
            self.sccs.push(scc);
        }
    }
}

fn shortest_cycle_bfs(start: usize, scc: &[usize], adj: &[Vec<usize>]) -> Option<Vec<usize>> {
    if adj[start].contains(&start) { return Some(vec![start, start]); }
    let in_scc: BTreeSet<usize> = scc.iter().copied().collect();
    let (mut parent, mut queue) = (BTreeMap::<usize, usize>::new(), VecDeque::new());
    for &w in &adj[start] {
        if in_scc.contains(&w) && parent.insert(w, start).is_none() { queue.push_back(w); }
    }
    while let Some(u) = queue.pop_front() {
        for &w in &adj[u] {
            if !in_scc.contains(&w) { continue; }
            if w == start {
                let (mut chain, mut cur) = (vec![start, u], u);
                while let Some(&p) = parent.get(&cur) { chain.push(p); if p == start { break; } cur = p; }
                chain.reverse();
                return Some(chain);
            }
            if let std::collections::btree_map::Entry::Vacant(e) = parent.entry(w) { e.insert(u); queue.push_back(w); }
        }
    }
    None
}

fn check_no_cycles(cfg: &GraphConfig, edges: &[ImportEdge], changed: Option<&BTreeSet<String>>, diags: &mut Vec<Diagnostic>) -> Result<(), AppError> {
    let changed_dirs: Option<BTreeSet<String>> = changed.map(|cf| cf.iter().map(|p| parent_dir(p)).collect());
    for rule in &cfg.no_cycles {
        let (nodes, adj, anchors, pkg_nodes) = build_cycle_graph(edges, &compile_glob_set(&rule.paths)?);
        for scc in Tarjan::run(&adj) {
            if scc.len() <= 1 && !adj[scc[0]].contains(&scc[0]) { continue; }
            if rule.from_default {
                if let (Some(cf), Some(cd)) = (changed, changed_dirs.as_ref()) {
                    if !scc.iter().any(|&i| cf.contains(&nodes[i]) || (pkg_nodes.contains(&nodes[i]) && cd.contains(&nodes[i]))) { continue; }
                }
            }
            let Some(cycle) = shortest_cycle_bfs(scc[0], &scc, &adj) else { continue };
            let chain = cycle.iter().map(|&i| nodes[i].as_str()).collect::<Vec<_>>().join(" -> ");
            let key = (nodes[cycle[0]].clone(), nodes[cycle[1]].clone());
            let (file, line) = anchors.get(&key).map(|(f, l)| (f.as_str(), *l)).unwrap_or((nodes[cycle[0]].as_str(), 1));
            diags.push(Diagnostic::new("graph/no-cycles", EngineKind::Graph, Severity::Error, file, line, format!("Circular dependency detected ({}): {chain}", rule.name))
                .with_hint("Break the cycle by extracting shared abstractions into a lower module"));
        }
    }
    Ok(())
}

fn matches_forbid_target(target: &ImportTarget, entries: &[(&str, Option<GlobMatcher>)]) -> bool {
    match target {
        ImportTarget::External(name) => entries.iter().any(|(pat, g)| name == pat || name.starts_with(&format!("{pat}/")) || g.as_ref().is_some_and(|m| m.is_match(name))),
        ImportTarget::InternalFile(_) | ImportTarget::InternalPackage(_) => entries.iter().any(|(_, g)| g.as_ref().is_some_and(|m| matches_internal(target, |p| m.is_match(p)))),
    }
}

fn check_forbid_imports(cfg: &GraphConfig, edges: &[ImportEdge], diags: &mut Vec<Diagnostic>) -> Result<(), AppError> {
    for rule in &cfg.forbid_imports {
        let (from, except) = (compile_glob_set(&rule.from)?, compile_glob_set(&rule.except_from)?);
        let to_entries: Vec<(&str, Option<GlobMatcher>)> = rule.to.iter().map(|p| (p.as_str(), GlobBuilder::new(p).literal_separator(true).build().ok().map(|g| g.compile_matcher()))).collect();
        for edge in edges {
            if !from.is_match(&edge.from_file) || except.is_match(&edge.from_file) || (rule.ignore_type_only && edge.is_type_only) || !matches_forbid_target(&edge.target, &to_entries) { continue; }
            let hits: Vec<&str> = edge.symbols.iter().filter(|s| rule.symbols.iter().any(|r| r == *s)).map(String::as_str).collect();
            if !rule.symbols.is_empty() && hits.is_empty() { continue; }
            let tgt = target_display(&edge.target);
            let msg = if hits.is_empty() { format!("Forbidden import '{tgt}' (rule '{}')", rule.name) }
                else { format!("Forbidden import of symbol(s) [{}] from '{tgt}' (rule '{}')", hits.join(", "), rule.name) };
            let d = Diagnostic::new(format!("graph/forbid/{}", rule.name), EngineKind::Graph, Severity::Error, &edge.from_file, edge.line, msg);
            diags.push(with_why_hint(d, rule.why.as_deref(), rule.hint.as_deref()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        ForbidImportRule, IsolateRule, LayerDef, LayerStack, NoCyclesRule, NoRelativeParentRule,
    };
    use crate::model::{ImportTarget, Severity};

    fn edge(from: &str, target: ImportTarget, line: usize) -> ImportEdge {
        ImportEdge {
            from_file: from.to_string(),
            from_pkg: None,
            is_external_test_pkg: false,
            target,
            raw_specifier: String::new(),
            line,
            symbols: Vec::new(),
            is_type_only: false,
            is_relative_parent: false,
        }
    }

    #[test]
    fn no_relative_parent_blocks_parent_traversal() {
        let cfg = GraphConfig {
            no_relative_parent: vec![NoRelativeParentRule {
                paths: vec!["src/**".into()],
                exclude: vec![],
                severity: Severity::Error,
                why: Some("use path alias".into()),
                hint: None,
            }],
            ..Default::default()
        };
        let mut e = edge(
            "src/app/main.ts",
            ImportTarget::InternalFile("src/utils/a.ts".into()),
            3,
        );
        e.is_relative_parent = true;
        e.raw_specifier = "../utils/a".into();

        let diags = run_graph(&cfg, &[e], None).unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].rule_id, "graph/no-relative-parent");
        assert_eq!(diags[0].line, 3);
    }

    #[test]
    fn layer_stacks_enforces_direction_scope_same_layer_and_can_import_overrides() {
        let cfg = GraphConfig {
            layer_stacks: vec![LayerStack {
                name: "server".into(),
                scope: Some("src/server/**".into()),
                allow_same_layer: false,
                layers: vec![
                    LayerDef {
                        name: "db".into(),
                        paths: vec!["src/server/db/**".into()],
                        can_import: None,
                        allow_same_layer: Some(true),
                    },
                    LayerDef {
                        name: "service".into(),
                        paths: vec![
                            "src/server/auth/**".into(),
                            "src/server/billing/**".into(),
                        ],
                        can_import: Some(vec!["src/server/db/errors.ts".into()]),
                        allow_same_layer: None, // inherits false
                    },
                    LayerDef {
                        name: "routes".into(),
                        paths: vec!["src/server/routes/**".into()],
                        can_import: None,
                        allow_same_layer: None,
                    },
                ],
            }],
            ..Default::default()
        };

        let edges = vec![
            // Violation 1: db -> routes (upward)
            edge(
                "src/server/db/client.ts",
                ImportTarget::InternalFile("src/server/routes/api.ts".into()),
                1,
            ),
            // Violation 2: service -> db/client.ts (not in can_import override)
            edge(
                "src/server/auth/svc.ts",
                ImportTarget::InternalFile("src/server/db/client.ts".into()),
                2,
            ),
            // Allowed: service -> src/server/db/errors.ts (explicit file glob in can_import)
            edge(
                "src/server/auth/svc.ts",
                ImportTarget::InternalFile("src/server/db/errors.ts".into()),
                3,
            ),
            // Violation 3: auth -> billing (same layer, allow_same_layer=false, different path group)
            edge(
                "src/server/auth/svc.ts",
                ImportTarget::InternalFile("src/server/billing/charge.ts".into()),
                4,
            ),
            // Allowed: routes -> auth (higher -> lower)
            edge(
                "src/server/routes/api.ts",
                ImportTarget::InternalFile("src/server/auth/svc.ts".into()),
                5,
            ),
        ];

        let diags = run_graph(&cfg, &edges, None).unwrap();
        assert_eq!(diags.len(), 3, "expected 3 layer violations, got {:?}", diags);
    }

    #[test]
    fn isolate_blocks_cross_sibling_imports_and_allows_same_sibling() {
        let cfg = GraphConfig {
            isolate: vec![IsolateRule {
                name: "domains".into(),
                pattern: "src/domains/*/**".into(),
                allow_shared: vec![],
                why: Some("keep domains decoupled".into()),
            }],
            ..Default::default()
        };
        let edges = vec![
            edge(
                "src/domains/orders/service.ts",
                ImportTarget::InternalFile("src/domains/users/repo.ts".into()),
                10,
            ),
            edge(
                "src/domains/orders/service.ts",
                ImportTarget::InternalFile("src/domains/orders/repo.ts".into()),
                11,
            ),
        ];

        let diags = run_graph(&cfg, &edges, None).unwrap();
        assert_eq!(diags.len(), 1);
        assert!(diags[0].rule_id.contains("isolate"));
        assert_eq!(diags[0].file, "src/domains/orders/service.ts");
    }

    #[test]
    fn no_cycles_finds_shortest_cycle_including_go_packages_and_diff_default_filter() {
        // 1. Default no_cycles in diff mode ignores untouched legacy cycle, catches new cycle
        let cfg_default = GraphConfig {
            no_cycles: vec![NoCyclesRule {
                name: "no-cycles".into(),
                paths: vec!["**/*".into()],
                from_default: true,
            }],
            ..Default::default()
        };
        let edges = vec![
            edge("src/old_a.ts", ImportTarget::InternalFile("src/old_b.ts".into()), 1),
            edge("src/old_b.ts", ImportTarget::InternalFile("src/old_a.ts".into()), 1),
            edge("src/new_a.ts", ImportTarget::InternalFile("src/new_b.ts".into()), 1),
            edge("src/new_b.ts", ImportTarget::InternalFile("src/new_a.ts".into()), 1),
        ];
        let mut changed = BTreeSet::new();
        changed.insert("src/new_a.ts".to_string());
        let diags = run_graph(&cfg_default, &edges, Some(&changed)).unwrap();
        assert_eq!(diags.len(), 1, "only touched cycle should be flagged in default diff mode");
        assert!(diags[0].message.contains("src/new_a.ts"));

        // 2. Go package-level cycle normalized as dir(from) -> to_pkg, ignoring *_test external pkg
        let cfg_explicit = GraphConfig {
            no_cycles: vec![NoCyclesRule {
                name: "go-cycles".into(),
                paths: vec!["internal/**".into()],
                from_default: false,
            }],
            ..Default::default()
        };
        let mut go_a = edge(
            "internal/a/a.go",
            ImportTarget::InternalPackage("internal/b".into()),
            3,
        );
        go_a.from_pkg = Some("internal/a".into());
        let mut go_b = edge(
            "internal/b/b.go",
            ImportTarget::InternalPackage("internal/a".into()),
            3,
        );
        go_b.from_pkg = Some("internal/b".into());
        let mut go_test = edge(
            "internal/c/c_test.go",
            ImportTarget::InternalPackage("internal/c".into()),
            3,
        );
        go_test.from_pkg = Some("internal/c".into());
        go_test.is_external_test_pkg = true;

        let go_diags = run_graph(&cfg_explicit, &[go_a, go_b, go_test], None).unwrap();
        assert_eq!(go_diags.len(), 1, "Go pkg cycle should be detected while *_test is ignored");
    }

    #[test]
    fn forbid_imports_checks_internal_globs_go_pkgs_external_symbols_and_except_from() {
        let cfg = GraphConfig {
            forbid_imports: vec![
                ForbidImportRule {
                    name: "no-pgenum".into(),
                    from: vec!["src/**".into()],
                    except_from: vec!["src/db/schema.ts".into()],
                    to: vec!["drizzle-orm/pg-core".into()],
                    symbols: vec!["pgEnum".into()],
                    ignore_type_only: false,
                    why: Some("avoid pgEnum migrations".into()),
                    hint: None,
                },
                ForbidImportRule {
                    name: "no-go-db".into(),
                    from: vec!["internal/web/**".into()],
                    except_from: vec![],
                    to: vec!["internal/db/**".into()],
                    symbols: vec![],
                    ignore_type_only: false,
                    why: None,
                    hint: None,
                },
            ],
            ..Default::default()
        };

        let mut bad_enum = edge(
            "src/feature/x.ts",
            ImportTarget::External("drizzle-orm/pg-core".into()),
            1,
        );
        bad_enum.symbols = vec!["pgEnum".into(), "pgTable".into()];

        let mut ok_table = edge(
            "src/feature/y.ts",
            ImportTarget::External("drizzle-orm/pg-core".into()),
            1,
        );
        ok_table.symbols = vec!["pgTable".into()];

        let mut allowed_schema = edge(
            "src/db/schema.ts",
            ImportTarget::External("drizzle-orm/pg-core".into()),
            1,
        );
        allowed_schema.symbols = vec!["pgEnum".into()];

        let mut go_pkg_viol = edge(
            "internal/web/handler.go",
            ImportTarget::InternalPackage("internal/db".into()),
            5,
        );
        go_pkg_viol.from_pkg = Some("internal/web".into());

        let diags = run_graph(&cfg, &[bad_enum, ok_table, allowed_schema, go_pkg_viol], None).unwrap();
        assert_eq!(diags.len(), 2, "expected 2 forbid_imports violations, got {:?}", diags);
    }

    #[test]
    fn collect_rule_matches_and_extra_edge_cases() {
        let cfg = GraphConfig {
            isolate: vec![IsolateRule { name: "domains".into(), pattern: "src/domains/*/**".into(), allow_shared: vec!["src/domains/shared/**".into()], why: None }],
            no_cycles: vec![
                NoCyclesRule { name: "def".into(), paths: vec!["**/*".into()], from_default: true },
                NoCyclesRule { name: "dead".into(), paths: vec!["nonexistent/**".into()], from_default: false },
            ],
            forbid_imports: vec![ForbidImportRule { name: "no-zod".into(), from: vec!["src/**".into()], except_from: vec![], to: vec!["zod".into()], symbols: vec![], ignore_type_only: true, why: None, hint: None }],
            ..Default::default()
        };
        let counts = collect_rule_matches(&cfg, &["src/domains/a/x.ts".into()]);
        assert!(counts.iter().any(|c| c.rule_id == "graph/no-cycles/dead" && c.matched_files == 0));
        assert!(!counts.iter().any(|c| c.rule_id.contains("def")));
        assert!(counts.iter().any(|c| c.rule_id == "graph/isolate/domains" && c.matched_files == 1));
        let mut type_zod = edge("src/a.ts", ImportTarget::External("zod/v4".into()), 2);
        type_zod.is_type_only = true;
        let shared_ok = edge("src/domains/a/x.ts", ImportTarget::InternalFile("src/domains/shared/u.ts".into()), 3);
        let self_loop = edge("src/loop.ts", ImportTarget::InternalFile("src/loop.ts".into()), 4);
        let diags = run_graph(&cfg, &[type_zod, shared_ok, self_loop], None).unwrap();
        assert_eq!((diags.len(), diags[0].rule_id.as_str()), (1, "graph/no-cycles"));
    }
}
