use crate::config::{ForbidImportRule, GraphConfig, IsolateRule, LayerStack, RadarConfig};
use crate::model::{
    is_test_path, normalize_rel_path, CommitEntry, CrossDomainFixEntry, ImportEdge, ImportTarget,
    PrimitiveBypassEntry, RadarInput,
};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use std::collections::{BTreeMap, BTreeSet};

// Exact or `/`-prefixed submodule ignores (JS/TS and Go ubiquitous runtime/stdlib).
const BUILTIN_BYPASS_IGNORE_SLASH: &[&str] = &[
    // JS/TS core runtime
    "node:path",
    "node:url",
    "node:util",
    "react",
    "react-dom",
    "react/jsx-runtime",
    // Go ubiquitous stdlib
    "bytes",
    "context",
    "errors",
    "fmt",
    "io",
    "maps",
    "math",
    "path",
    "path/filepath",
    "regexp",
    "slices",
    "sort",
    "strconv",
    "strings",
    "sync",
    "sync/atomic",
    "testing",
    "time",
    // C/C++ ubiquitous standard headers
    "stdio.h",
    "stdlib.h",
    "stdint.h",
    "string.h",
    "stdbool.h",
    "stddef.h",
    "math.h",
    "errno.h",
    "assert.h",
    "vector",
    "string",
    "memory",
    "iostream",
    "algorithm",
    "map",
    "unordered_map",
    "set",
    "unordered_set",
    "optional",
    "utility",
    "functional",
    "cstdint",
    "cstdio",
    "cstdlib",
    "cstring",
];

// Exact or `.`-prefixed submodule ignores (Python/Java/C# ubiquitous stdlib).
const BUILTIN_BYPASS_IGNORE_DOT: &[&str] = &[
    "abc",
    "collections",
    "dataclasses",
    "datetime",
    "enum",
    "functools",
    "itertools",
    "json",
    "logging",
    "os",
    "pathlib",
    "re",
    "sys",
    "typing",
    "uuid",
    "java.lang",
    "java.util",
    "java.io",
    "java.nio",
    "java.time",
    "System",
];

// Exact or `::`-prefixed submodule ignores (Rust ubiquitous crates/stdlib).
const BUILTIN_BYPASS_IGNORE_COLON: &[&str] = &[
    "alloc",
    "core",
    "serde",
    "serde_json",
    "std",
];

fn compile_glob(pat: &str) -> Option<GlobMatcher> {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g| g.compile_matcher())
}

fn compile_glob_set(pats: &[String]) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        if let Ok(g) = GlobBuilder::new(pat).literal_separator(true).build() {
            b.add(g);
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

fn format_commit_ref(commit: &CommitEntry) -> String {
    let short_hash: String = commit.hash.chars().take(7).collect();
    match (short_hash.is_empty(), commit.subject.is_empty()) {
        (true, _) => commit.subject.clone(),
        (false, true) => short_hash,
        (false, false) => format!("{short_hash} {}", commit.subject),
    }
}

fn isolate_prefix(rule: &IsolateRule) -> Option<String> {
    let segs: Vec<&str> = rule.pattern.split('/').collect();
    let idx = segs.iter().position(|&s| s == "*")?;
    Some(if idx == 0 {
        String::new()
    } else {
        format!("{}/", segs[..idx].join("/"))
    })
}

fn extract_sibling<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix)?
        .split('/')
        .next()
        .filter(|s| !s.is_empty())
}

pub(super) fn compute_cross_domain_fixes(
    cfg: &RadarConfig,
    graph: &GraphConfig,
    commits: &[CommitEntry],
) -> (usize, Vec<CrossDomainFixEntry>) {
    if graph.isolate.is_empty() || commits.is_empty() {
        return (0, Vec::new());
    }
    let mut entries = Vec::new();
    for rule in &graph.isolate {
        let Some(pat) = compile_glob(&rule.pattern) else {
            continue;
        };
        let Some(prefix) = isolate_prefix(rule) else {
            continue;
        };
        let exclude = compile_glob_set(&rule.exclude);
        let shared = compile_glob_set(&rule.allow_shared);
        collect_rule_cross_domain_fixes(
            cfg,
            rule,
            &pat,
            &prefix,
            &exclude,
            &shared,
            commits,
            &mut entries,
        );
    }

    entries.sort_by(|a, b| {
        b.domain_count
            .cmp(&a.domain_count)
            .then_with(|| b.file_count.cmp(&a.file_count))
            .then_with(|| a.isolate_rule.cmp(&b.isolate_rule))
            .then_with(|| a.commit.cmp(&b.commit))
    });
    let total = entries.len();
    entries.truncate(cfg.top_cross_domain_fixes);
    (total, entries)
}

#[allow(clippy::too_many_arguments)]
fn collect_rule_cross_domain_fixes(
    cfg: &RadarConfig,
    rule: &IsolateRule,
    pat: &GlobMatcher,
    prefix: &str,
    exclude: &GlobSet,
    shared: &GlobSet,
    commits: &[CommitEntry],
    out: &mut Vec<CrossDomainFixEntry>,
) {
    for commit in commits.iter().filter(|c| c.is_fix) {
        let mut domains: BTreeSet<String> = BTreeSet::new();
        let mut matched_files: BTreeSet<String> = BTreeSet::new();
        for (raw_path, _, _) in &commit.files {
            let norm = normalize_rel_path(raw_path);
            if exclude.is_match(&norm) || shared.is_match(&norm) || !pat.is_match(&norm) {
                continue;
            }
            if let Some(dom) = extract_sibling(&norm, prefix) {
                domains.insert(dom.to_string());
                matched_files.insert(norm);
            }
        }
        if domains.len() >= cfg.cross_domain_fix_threshold {
            out.push(CrossDomainFixEntry {
                isolate_rule: rule.name.clone(),
                commit: format_commit_ref(commit),
                domain_count: domains.len(),
                file_count: matched_files.len(),
                domains: domains.into_iter().collect(),
            });
        }
    }
}

fn matches_builtin_prefix(list: &[&str], spec: &str, sep: &str) -> bool {
    list.iter().any(|base| {
        *base == spec || spec.strip_prefix(base).is_some_and(|rest| rest.starts_with(sep))
    })
}

fn is_ignored_external(spec: &str, extra_ignore: &GlobSet) -> bool {
    extra_ignore.is_match(spec)
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_SLASH, spec, "/")
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_DOT, spec, ".")
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_COLON, spec, "::")
}

fn assign_stack_layers(stack: &LayerStack, files: &[String]) -> BTreeMap<String, usize> {
    let scope = stack.scope.as_deref().and_then(compile_glob);
    let exclude = compile_glob_set(&stack.exclude);
    let layer_matchers: Vec<GlobSet> = stack
        .layers
        .iter()
        .map(|l| compile_glob_set(&l.paths))
        .collect();
    let mut map = BTreeMap::new();
    for file in files {
        let norm = normalize_rel_path(file);
        if is_test_path(&norm) || exclude.is_match(&norm) {
            continue;
        }
        if scope.as_ref().is_some_and(|s| !s.is_match(&norm)) {
            continue;
        }
        if let Some(idx) = layer_matchers.iter().position(|m| m.is_match(&norm)) {
            map.insert(norm, idx);
        }
    }
    map
}

fn pkg_dir_of(norm_file: &str) -> String {
    norm_file
        .rsplit_once('/')
        .map_or_else(|| ".".to_string(), |(d, _)| d.to_string())
}

struct CompiledCanImport {
    raw: String,
    glob: Option<GlobMatcher>,
}

struct CompiledForbidExternal {
    targets: Vec<(String, Option<GlobMatcher>)>,
    from: GlobSet,
    except_from: GlobSet,
}

fn compile_stack_can_imports(stack: &LayerStack) -> Vec<Option<Vec<CompiledCanImport>>> {
    let layer_names: BTreeSet<&str> = stack.layers.iter().map(|l| l.name.as_str()).collect();
    stack
        .layers
        .iter()
        .map(|layer| {
            layer.can_import.as_ref().map(|list| {
                list.iter()
                    .map(|raw| CompiledCanImport {
                        glob: if layer_names.contains(raw.as_str()) {
                            None
                        } else {
                            compile_glob(raw)
                        },
                        raw: raw.clone(),
                    })
                    .collect()
            })
        })
        .collect()
}

fn compile_external_forbids(forbid_rules: &[ForbidImportRule]) -> Vec<CompiledForbidExternal> {
    forbid_rules
        .iter()
        .filter(|rule| rule.symbols.is_empty())
        .map(|rule| CompiledForbidExternal {
            targets: rule
                .to
                .iter()
                .map(|t| (t.clone(), compile_glob(t)))
                .collect(),
            from: compile_glob_set(&rule.from),
            except_from: compile_glob_set(&rule.except_from),
        })
        .collect()
}

fn layer_can_import_file(
    stack: &LayerStack,
    compiled_can_imports: &[Option<Vec<CompiledCanImport>>],
    from_idx: usize,
    to_idx: usize,
    to_file: &str,
) -> bool {
    if from_idx == to_idx {
        return false;
    }
    let to_layer_name = stack.layers[to_idx].name.as_str();
    match &compiled_can_imports[from_idx] {
        Some(list) => {
            let pkg_dir = (to_file.ends_with(".go")
                || to_file.ends_with(".java")
                || to_file.ends_with(".cs"))
            .then(|| pkg_dir_of(to_file));
            list.iter().any(|entry| {
                entry.raw == to_layer_name
                    || entry.glob.as_ref().is_some_and(|m| {
                        m.is_match(to_file) || pkg_dir.as_deref().is_some_and(|d| m.is_match(d))
                    })
            })
        }
        None => from_idx > to_idx,
    }
}

fn is_upper_over_lower(
    stack: &LayerStack,
    compiled_can_imports: &[Option<Vec<CompiledCanImport>>],
    from_idx: usize,
    from_file: &str,
    lower_idx: usize,
    lower_file: &str,
) -> bool {
    layer_can_import_file(stack, compiled_can_imports, from_idx, lower_idx, lower_file)
        && !layer_can_import_file(stack, compiled_can_imports, lower_idx, from_idx, from_file)
}

fn is_file_external_forbidden(
    forbid_rules: &[CompiledForbidExternal],
    file: &str,
    external: &str,
) -> bool {
    forbid_rules.iter().any(|rule| {
        let targets_external = rule.targets.iter().any(|(pat, glob)| {
            pat == external
                || external.starts_with(&format!("{pat}/"))
                || glob.as_ref().is_some_and(|m| m.is_match(external))
        });
        targets_external && rule.from.is_match(file) && !rule.except_from.is_match(file)
    })
}

pub(super) fn compute_primitive_bypasses(
    cfg: &RadarConfig,
    graph: &GraphConfig,
    input: &RadarInput,
) -> Vec<PrimitiveBypassEntry> {
    if graph.layer_stacks.is_empty() || input.import_edges.is_empty() {
        return Vec::new();
    }
    let all_files: Vec<String> = input.source_files.iter().map(|s| s.file.clone()).collect();
    let extra_ignore = compile_glob_set(&cfg.bypass_ignore);
    let compiled_forbids = compile_external_forbids(&graph.forbid_imports);
    let mut results = Vec::new();

    for stack in &graph.layer_stacks {
        let layer_of = assign_stack_layers(stack, &all_files);
        if layer_of.is_empty() {
            continue;
        }
        let compiled_can_imports = compile_stack_can_imports(stack);
        collect_stack_bypasses(
            cfg,
            &compiled_forbids,
            stack,
            &compiled_can_imports,
            &layer_of,
            &input.import_edges,
            &extra_ignore,
            &mut results,
        );
    }

    results.sort_by(|a, b| {
        b.wrapper_callers
            .cmp(&a.wrapper_callers)
            .then_with(|| a.bypass_count.cmp(&b.bypass_count))
            .then_with(|| a.external.cmp(&b.external))
            .then_with(|| a.wrapper.cmp(&b.wrapper))
    });
    results.truncate(cfg.top_bypasses);
    results
}

type StackEdgeIndex = (
    BTreeMap<String, BTreeSet<String>>,
    BTreeMap<String, BTreeSet<String>>,
);

fn index_stack_edges(
    stack: &LayerStack,
    compiled_can_imports: &[Option<Vec<CompiledCanImport>>],
    layer_of: &BTreeMap<String, usize>,
    edges: &[ImportEdge],
    extra_ignore: &GlobSet,
) -> StackEdgeIndex {
    let mut file_externals: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut pkg_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in layer_of.keys() {
        pkg_files.entry(pkg_dir_of(file)).or_default().push(file.clone());
    }
    let mut upper_callers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for edge in edges {
        if edge.is_type_only {
            continue;
        }
        let from = normalize_rel_path(&edge.from_file);
        let Some(&from_layer) = layer_of.get(&from) else {
            continue;
        };
        record_stack_edge(
            stack,
            compiled_can_imports,
            &from,
            from_layer,
            &edge.target,
            layer_of,
            &pkg_files,
            extra_ignore,
            &mut file_externals,
            &mut upper_callers,
        );
    }
    (file_externals, upper_callers)
}

#[allow(clippy::too_many_arguments)]
fn record_stack_edge(
    stack: &LayerStack,
    compiled_can_imports: &[Option<Vec<CompiledCanImport>>],
    from: &str,
    from_layer: usize,
    target: &ImportTarget,
    layer_of: &BTreeMap<String, usize>,
    pkg_files: &BTreeMap<String, Vec<String>>,
    extra_ignore: &GlobSet,
    file_externals: &mut BTreeMap<String, BTreeSet<String>>,
    upper_callers: &mut BTreeMap<String, BTreeSet<String>>,
) {
    match target {
        ImportTarget::External(ext) => {
            if !is_ignored_external(ext, extra_ignore) {
                file_externals.entry(from.to_string()).or_default().insert(ext.clone());
            }
        }
        ImportTarget::InternalFile(dst) => {
            let dst_norm = normalize_rel_path(dst);
            if layer_of.get(&dst_norm).is_some_and(|&dl| {
                is_upper_over_lower(stack, compiled_can_imports, from_layer, from, dl, &dst_norm)
            }) {
                upper_callers.entry(dst_norm).or_default().insert(from.to_string());
            }
        }
        ImportTarget::InternalPackage(pkg) => {
            let pkg_norm = normalize_rel_path(pkg);
            let key = if pkg_norm.is_empty() { ".".to_string() } else { pkg_norm };
            if let Some(members) = pkg_files.get(&key) {
                for member in members {
                    if layer_of.get(member).is_some_and(|&dl| {
                        is_upper_over_lower(stack, compiled_can_imports, from_layer, from, dl, member)
                    }) {
                        upper_callers.entry(member.clone()).or_default().insert(from.to_string());
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_stack_bypasses(
    cfg: &RadarConfig,
    compiled_forbids: &[CompiledForbidExternal],
    stack: &LayerStack,
    compiled_can_imports: &[Option<Vec<CompiledCanImport>>],
    layer_of: &BTreeMap<String, usize>,
    edges: &[ImportEdge],
    extra_ignore: &GlobSet,
    out: &mut Vec<PrimitiveBypassEntry>,
) {
    let (file_externals, upper_callers) =
        index_stack_edges(stack, compiled_can_imports, layer_of, edges, extra_ignore);
    let mut best_by_ext: BTreeMap<String, PrimitiveBypassEntry> = BTreeMap::new();

    for (wrapper, callers) in &upper_callers {
        if callers.len() < cfg.bypass_min_wrapper_callers {
            continue;
        }
        let (Some(&wrapper_layer), Some(exts)) = (layer_of.get(wrapper), file_externals.get(wrapper)) else {
            continue;
        };
        for ext in exts {
            consider_external_bypass(
                stack,
                compiled_can_imports,
                compiled_forbids,
                wrapper,
                wrapper_layer,
                callers.len(),
                ext,
                layer_of,
                &file_externals,
                &mut best_by_ext,
            );
        }
    }
    out.extend(best_by_ext.into_values());
}

#[allow(clippy::too_many_arguments)]
fn consider_external_bypass(
    stack: &LayerStack,
    compiled_can_imports: &[Option<Vec<CompiledCanImport>>],
    compiled_forbids: &[CompiledForbidExternal],
    wrapper: &str,
    wrapper_layer: usize,
    wrapper_callers: usize,
    ext: &str,
    layer_of: &BTreeMap<String, usize>,
    file_externals: &BTreeMap<String, BTreeSet<String>>,
    best_by_ext: &mut BTreeMap<String, PrimitiveBypassEntry>,
) {
    let bypassers: BTreeSet<String> = file_externals
        .iter()
        .filter(|(f, f_exts)| {
            f.as_str() != wrapper
                && f_exts.contains(ext)
                && layer_of.get(f.as_str()).is_some_and(|&fl| {
                    is_upper_over_lower(stack, compiled_can_imports, fl, f.as_str(), wrapper_layer, wrapper)
                })
                && !is_file_external_forbidden(compiled_forbids, f.as_str(), ext)
        })
        .map(|(f, _)| f.clone())
        .collect();
    if bypassers.is_empty() || bypassers.len().saturating_mul(3) > wrapper_callers {
        return;
    }
    let replace = best_by_ext
        .get(ext)
        .is_none_or(|prev| wrapper_callers > prev.wrapper_callers);
    if replace {
        best_by_ext.insert(
            ext.to_string(),
            PrimitiveBypassEntry {
                stack: stack.name.clone(),
                external: ext.to_string(),
                wrapper: wrapper.to_string(),
                wrapper_callers,
                bypass_count: bypassers.len(),
                sample_files: bypassers.into_iter().take(3).collect(),
            },
        );
    }
}
