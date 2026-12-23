use super::{compile_glob_set, matches_internal, parent_dir, target_display, with_why_hint};
use crate::config::{ForbidImportRule, GraphConfig};
use crate::model::{AppError, Diagnostic, EngineKind, ImportEdge, ImportTarget, Language};
use globset::{GlobBuilder, GlobMatcher};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type CompiledTarget<'a> = (&'a str, Option<GlobMatcher>);

fn matches_forbid_target(
    target: &ImportTarget,
    from_file: &str,
    raw_specifier: &str,
    entries: &[CompiledTarget<'_>],
) -> bool {
    match target {
        ImportTarget::External(name) => matches_external_specifier(name, from_file, entries),
        ImportTarget::InternalFile(_) | ImportTarget::InternalPackage(_) => entries.iter().any(
            |(pat, g)| {
                g.as_ref()
                    .is_some_and(|m| matches_internal(target, |p| m.is_match(p)))
                    || matches_workspace_specifier(raw_specifier, pat, g.as_ref())
            },
        ),
    }
}

fn matches_external_specifier(
    name: &str,
    from_file: &str,
    entries: &[CompiledTarget<'_>],
) -> bool {
    let lang = Language::from_path(from_file);
    let allow_dot = matches!(
        lang,
        Some(
            Language::Java
                | Language::Kotlin
                | Language::Scala
                | Language::Python
                | Language::CSharp
                | Language::Lua
                | Language::Swift
        )
    );
    let allow_colon = matches!(lang, Some(Language::Rust | Language::Cpp | Language::Ruby));
    entries.iter().any(|(pat, g)| {
        name == *pat
            || name.starts_with(&format!("{pat}/"))
            || (allow_dot && name.starts_with(&format!("{pat}.")))
            || (allow_colon && name.starts_with(&format!("{pat}::")))
            || g.as_ref().is_some_and(|m| m.is_match(name))
    })
}

fn matches_workspace_specifier(
    raw_specifier: &str,
    pat: &str,
    glob: Option<&GlobMatcher>,
) -> bool {
    if raw_specifier.is_empty() || raw_specifier.starts_with('.') || pat.starts_with('.') {
        return false;
    }
    if pat.starts_with('@') {
        return raw_specifier == pat
            || raw_specifier.starts_with(&format!("{pat}/"))
            || glob.is_some_and(|m| m.is_match(raw_specifier));
    }
    if !pat.contains('/') {
        return raw_specifier == pat
            || raw_specifier.starts_with(&format!("{pat}/"))
            || glob.is_some_and(|m| m.is_match(raw_specifier));
    }
    !pat.contains("**") && (raw_specifier == pat || raw_specifier.starts_with(&format!("{pat}/")))
}

fn edge_src_node(edge: &ImportEdge) -> String {
    match &edge.target {
        ImportTarget::InternalPackage(_) => {
            edge.from_pkg.clone().unwrap_or_else(|| parent_dir(&edge.from_file))
        }
        _ => edge
            .from_pkg
            .clone()
            .unwrap_or_else(|| edge.from_file.clone()),
    }
}

fn edge_matches_rule_filters(rule: &ForbidImportRule, edge: &ImportEdge) -> Option<Vec<String>> {
    if rule.ignore_type_only && edge.is_type_only {
        return None;
    }
    if rule.symbols.is_empty() {
        return Some(Vec::new());
    }
    let hits: Vec<String> = edge
        .symbols
        .iter()
        .filter(|s| rule.symbols.iter().any(|r| r == *s))
        .cloned()
        .collect();
    (!hits.is_empty()).then_some(hits)
}

pub(super) fn check_forbid_imports(
    cfg: &GraphConfig,
    edges: &[ImportEdge],
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    let internal_adj = build_internal_adj(edges);
    for rule in &cfg.forbid_imports {
        let (from, except) = (compile_glob_set(&rule.from)?, compile_glob_set(&rule.except_from)?);
        let to_entries: Vec<CompiledTarget<'_>> = rule
            .to
            .iter()
            .map(|p| {
                let m = GlobBuilder::new(p)
                    .literal_separator(true)
                    .build()
                    .ok()
                    .map(|g| g.compile_matcher());
                (p.as_str(), m)
            })
            .collect();

        let mut direct_flagged_sources: BTreeSet<String> = BTreeSet::new();
        for edge in edges {
            if !from.is_match(&edge.from_file) || except.is_match(&edge.from_file) {
                continue;
            }
            if !matches_forbid_target(&edge.target, &edge.from_file, &edge.raw_specifier, &to_entries) {
                continue;
            }
            let Some(hits) = edge_matches_rule_filters(rule, edge) else {
                continue;
            };
            direct_flagged_sources.insert(edge_src_node(edge));
            emit_direct_forbid(rule, edge, &hits, diags);
        }

        if rule.transitive {
            check_transitive_forbid(
                rule,
                edges,
                &from,
                &except,
                &to_entries,
                &internal_adj,
                &direct_flagged_sources,
                diags,
            );
        }
    }
    Ok(())
}

fn emit_direct_forbid(
    rule: &ForbidImportRule,
    edge: &ImportEdge,
    hits: &[String],
    diags: &mut Vec<Diagnostic>,
) {
    let tgt = target_display(&edge.target);
    let msg = if hits.is_empty() {
        format!("Forbidden import '{tgt}' (rule '{}')", rule.name)
    } else {
        format!(
            "Forbidden import of symbol(s) [{}] from '{tgt}' (rule '{}')",
            hits.join(", "),
            rule.name
        )
    };
    let d = Diagnostic::new(
        format!("graph/forbid/{}", rule.name),
        EngineKind::Graph,
        rule.severity,
        &edge.from_file,
        edge.line,
        msg,
    );
    diags.push(with_why_hint(d, rule.why.as_deref(), rule.hint.as_deref()));
}

type NodeAdj<'a> = BTreeMap<String, Vec<&'a ImportEdge>>;

fn build_internal_adj<'a>(edges: &'a [ImportEdge]) -> NodeAdj<'a> {
    let mut adj: NodeAdj<'a> = BTreeMap::new();
    for edge in edges {
        if edge.is_external_test_pkg {
            continue;
        }
        adj.entry(edge_src_node(edge)).or_default().push(edge);
    }
    adj
}

#[allow(clippy::too_many_arguments)]
fn check_transitive_forbid(
    rule: &ForbidImportRule,
    edges: &[ImportEdge],
    from: &globset::GlobSet,
    except: &globset::GlobSet,
    to_entries: &[CompiledTarget<'_>],
    adj: &NodeAdj<'_>,
    direct_flagged: &BTreeSet<String>,
    diags: &mut Vec<Diagnostic>,
) {
    let mut starts: BTreeSet<String> = BTreeSet::new();
    for edge in edges {
        if edge.is_external_test_pkg
            || !from.is_match(&edge.from_file)
            || except.is_match(&edge.from_file)
        {
            continue;
        }
        let src = edge_src_node(edge);
        if !direct_flagged.contains(&src) {
            starts.insert(src);
        }
    }

    for start_node in starts {
        if let Some((chain, anchor_file, anchor_line)) =
            bfs_forbidden_path(&start_node, rule, except, to_entries, adj)
        {
            let tgt = chain.last().map(String::as_str).unwrap_or("");
            let path_str = chain.join(" -> ");
            let msg = format!(
                "Transitive forbidden import '{tgt}' via {path_str} (rule '{}')",
                rule.name
            );
            let d = Diagnostic::new(
                format!("graph/forbid/{}", rule.name),
                EngineKind::Graph,
                rule.severity,
                anchor_file,
                anchor_line,
                msg,
            );
            diags.push(with_why_hint(d, rule.why.as_deref(), rule.hint.as_deref()));
        }
    }
}

type BfsEntry<'a> = (String, Vec<String>, Option<(&'a str, usize)>);

fn bfs_forbidden_path<'a>(
    start: &str,
    rule: &ForbidImportRule,
    except: &globset::GlobSet,
    to_entries: &[CompiledTarget<'_>],
    adj: &NodeAdj<'a>,
) -> Option<(Vec<String>, &'a str, usize)> {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    visited.insert(start.to_string());
    let mut queue: VecDeque<BfsEntry<'a>> = VecDeque::new();
    queue.push_back((start.to_string(), vec![start.to_string()], None));

    while let Some((cur, chain, first_hop)) = queue.pop_front() {
        let Some(out_edges) = adj.get(&cur) else {
            continue;
        };
        for edge in out_edges {
            if except.is_match(&edge.from_file) || (rule.ignore_type_only && edge.is_type_only) {
                continue;
            }
            let anchor = first_hop.unwrap_or((edge.from_file.as_str(), edge.line));
            if chain.len() >= 2
                && matches_forbid_target(
                    &edge.target,
                    &edge.from_file,
                    &edge.raw_specifier,
                    to_entries,
                )
                && edge_matches_rule_filters(rule, edge).is_some()
            {
                let mut full = chain.clone();
                full.push(target_display(&edge.target).to_string());
                return Some((full, anchor.0, anchor.1));
            }
            let next_node = match &edge.target {
                ImportTarget::InternalFile(p) | ImportTarget::InternalPackage(p) => p,
                ImportTarget::External(_) => continue,
            };
            if visited.insert(next_node.clone()) {
                let mut next_chain = chain.clone();
                next_chain.push(next_node.clone());
                queue.push_back((next_node.clone(), next_chain, Some(anchor)));
            }
        }
    }
    None
}
