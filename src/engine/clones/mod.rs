use crate::config::ClonesConfig;
use crate::model::{
    is_test_path, normalize_rel_path, sort_diagnostics, AppError, CloneFragment, CloneGroup,
    CloneOccurrence, Diagnostic, DiffBaseline, EngineKind, RuleMatchCount,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub struct CloneDetectOptions<'a> {
    pub paths: &'a [String],
    pub exclude: &'a [String],
    pub exclude_tests: bool,
    pub min_nodes: usize,
    pub min_lines: usize,
    pub min_occurrences: usize,
    pub max_groups: usize,
}

#[derive(Debug, Clone)]
struct CandidateFamily<'a> {
    hash: String,
    language: String,
    node_count: usize,
    line_count: usize,
    sites: Vec<&'a CloneFragment>,
}

fn compile_optional_glob_set(patterns: &[String], label: &str) -> Result<Option<GlobSet>, AppError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for pat in patterns {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}' in `{label}`: {e}")))?,
        );
    }
    b.build()
        .map(Some)
        .map_err(|e| AppError::Config(format!("failed to compile globs in `{label}`: {e}")))
}

fn dedupe_non_overlapping<'a>(mut sites: Vec<&'a CloneFragment>) -> Vec<&'a CloneFragment> {
    sites.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.start_byte.cmp(&b.start_byte))
            .then_with(|| b.end_byte.cmp(&a.end_byte))
    });
    let mut out: Vec<&'a CloneFragment> = Vec::with_capacity(sites.len());
    for site in sites {
        if let Some(prev) = out.last() {
            if prev.file == site.file && site.start_byte < prev.end_byte {
                continue;
            }
        }
        out.push(site);
    }
    out
}

fn passes_single_file_guard(sites: &[&CloneFragment]) -> bool {
    let distinct_files: HashSet<&str> = sites.iter().map(|s| s.file.as_str()).collect();
    if distinct_files.len() >= 2 {
        return true;
    }
    let distinct_roots: HashSet<usize> = sites.iter().map(|s| s.root_id).collect();
    distinct_roots.len() >= 2
}

fn site_is_subsumed(
    site: &CloneFragment,
    accepted_by_file: &HashMap<&str, Vec<(usize, usize)>>,
) -> bool {
    accepted_by_file.get(site.file.as_str()).is_some_and(|spans| {
        spans
            .iter()
            .any(|&(as_, ae)| as_ <= site.start_byte && site.end_byte <= ae)
    })
}

fn collect_candidate_families<'a>(
    fragments: &'a [CloneFragment],
    opts: &CloneDetectOptions<'_>,
    include: Option<&GlobSet>,
    exclude: Option<&GlobSet>,
) -> Vec<CandidateFamily<'a>> {
    let mut buckets: BTreeMap<(&str, &str), Vec<&CloneFragment>> = BTreeMap::new();
    for frag in fragments {
        if !fragment_eligible(frag, opts, include, exclude) {
            continue;
        }
        buckets
            .entry((frag.language.as_str(), frag.hash.as_str()))
            .or_default()
            .push(frag);
    }

    let mut families = Vec::new();
    for ((lang, hash), raw_sites) in buckets {
        if raw_sites.len() < opts.min_occurrences {
            continue;
        }
        let sites = dedupe_non_overlapping(raw_sites);
        if sites.len() < opts.min_occurrences || !passes_single_file_guard(&sites) {
            continue;
        }
        let node_count = sites.iter().map(|s| s.node_count).max().unwrap_or(0);
        let line_count = sites.iter().map(|s| s.line_count).max().unwrap_or(0);
        families.push(CandidateFamily {
            hash: hash.to_string(),
            language: lang.to_string(),
            node_count,
            line_count,
            sites,
        });
    }
    families
}

fn fragment_eligible(
    frag: &CloneFragment,
    opts: &CloneDetectOptions<'_>,
    include: Option<&GlobSet>,
    exclude: Option<&GlobSet>,
) -> bool {
    frag.node_count >= opts.min_nodes
        && frag.line_count >= opts.min_lines
        && !(opts.exclude_tests && is_test_path(&frag.file))
        && include.is_none_or(|m| m.is_match(&frag.file))
        && !exclude.is_some_and(|m| m.is_match(&frag.file))
}

fn subsume_and_sort_families(
    mut families: Vec<CandidateFamily<'_>>,
    min_occurrences: usize,
    max_groups: usize,
) -> Vec<CloneGroup> {
    families.sort_by(|a, b| {
        b.node_count
            .cmp(&a.node_count)
            .then_with(|| b.sites.len().cmp(&a.sites.len()))
            .then_with(|| a.hash.cmp(&b.hash))
    });

    let mut accepted_by_file: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
    let mut groups: Vec<CloneGroup> = Vec::new();
    for fam in families {
        let remaining: Vec<&CloneFragment> = fam
            .sites
            .into_iter()
            .filter(|s| !site_is_subsumed(s, &accepted_by_file))
            .collect();
        if remaining.len() < min_occurrences || !passes_single_file_guard(&remaining) {
            continue;
        }
        for s in &remaining {
            accepted_by_file
                .entry(s.file.as_str())
                .or_default()
                .push((s.start_byte, s.end_byte));
        }
        let occurrences = remaining
            .into_iter()
            .map(|s| CloneOccurrence {
                file: s.file.clone(),
                start_line: s.start_line,
                end_line: s.end_line,
                label: s.label.clone(),
            })
            .collect();
        groups.push(CloneGroup {
            hash: fam.hash,
            language: fam.language,
            node_count: fam.node_count,
            line_count: fam.line_count,
            occurrences,
        });
    }

    groups.sort_by(|a, b| {
        let waste_a = a.line_count * a.occurrences.len().saturating_sub(1);
        let waste_b = b.line_count * b.occurrences.len().saturating_sub(1);
        let fa = a.occurrences.first().map(|o| (o.file.as_str(), o.start_line));
        let fb = b.occurrences.first().map(|o| (o.file.as_str(), o.start_line));
        waste_b
            .cmp(&waste_a)
            .then_with(|| b.node_count.cmp(&a.node_count))
            .then_with(|| fa.cmp(&fb))
            .then_with(|| a.hash.cmp(&b.hash))
    });
    groups.truncate(max_groups);
    groups
}

/// Group AST structural clone fragments into deduplicated, maximally subsumed `CloneGroup`s.
pub fn detect_clone_groups(
    fragments: &[CloneFragment],
    opts: &CloneDetectOptions<'_>,
) -> Result<Vec<CloneGroup>, AppError> {
    if opts.max_groups == 0 || fragments.is_empty() {
        return Ok(Vec::new());
    }
    let include = compile_optional_glob_set(opts.paths, "clones.paths")?;
    let exclude = compile_optional_glob_set(opts.exclude, "clones.exclude")?;
    let families = collect_candidate_families(fragments, opts, include.as_ref(), exclude.as_ref());
    Ok(subsume_and_sort_families(
        families,
        opts.min_occurrences,
        opts.max_groups,
    ))
}

/// Enforce configured `clones` gate, honoring `diff_new_only` in diff/staged mode.
pub fn run_clones(
    cfg: &ClonesConfig,
    fragments: &[CloneFragment],
    baseline: Option<&DiffBaseline>,
) -> Result<Vec<Diagnostic>, AppError> {
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let opts = CloneDetectOptions {
        paths: &cfg.paths,
        exclude: &cfg.exclude,
        exclude_tests: cfg.exclude_tests,
        min_nodes: cfg.min_nodes,
        min_lines: cfg.min_lines,
        min_occurrences: cfg.min_occurrences,
        max_groups: usize::MAX,
    };
    let groups = detect_clone_groups(fragments, &opts)?;
    let mut diags = Vec::new();
    for group in groups {
        let primary = select_primary_occurrence(&group, baseline, cfg.diff_new_only);
        let Some(primary) = primary else {
            continue;
        };
        let others: Vec<String> = group
            .occurrences
            .iter()
            .filter(|o| {
                !(o.file == primary.file
                    && o.start_line == primary.start_line
                    && o.end_line == primary.end_line)
            })
            .take(4)
            .map(|o| format!("{}:{}-{}", o.file, o.start_line, o.end_line))
            .collect();
        let related: Vec<String> = group
            .occurrences
            .iter()
            .map(|o| o.file.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut d = Diagnostic::new(
            "clones/duplicate-structure",
            EngineKind::Clones,
            cfg.severity,
            &primary.file,
            primary.start_line,
            format!(
                "Structurally duplicate {} block ({} lines, {} AST nodes, {} sites); also at {}",
                group.language,
                group.line_count,
                group.node_count,
                group.occurrences.len(),
                others.join(", ")
            ),
        )
        .with_fingerprint_key(format!("clone:{}:{}", group.hash, primary.file))
        .with_related_files(related);
        if let Some(ref why) = cfg.why {
            d = d.with_why(why);
        }
        let hint = cfg.hint.as_deref().unwrap_or(
            "Extract the duplicated structural logic into a shared helper function or module.",
        );
        d = d.with_hint(hint);
        diags.push(d);
    }
    sort_diagnostics(&mut diags);
    Ok(diags)
}

fn select_primary_occurrence<'a>(
    group: &'a CloneGroup,
    baseline: Option<&DiffBaseline>,
    diff_new_only: bool,
) -> Option<&'a CloneOccurrence> {
    match baseline {
        Some(b) if diff_new_only => group
            .occurrences
            .iter()
            .find(|o| b.overlaps_range(&o.file, o.start_line, o.end_line)),
        _ => group.occurrences.first(),
    }
}

pub fn collect_rule_matches(cfg: &ClonesConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    if !cfg.enabled {
        return Vec::new();
    }
    let exclude = compile_optional_glob_set(&cfg.exclude, "clones.exclude")
        .ok()
        .flatten();
    cfg.paths
        .iter()
        .map(|pat| {
            let matched = GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map(|g| {
                    let m = g.compile_matcher();
                    file_paths
                        .iter()
                        .filter(|p| {
                            let norm = normalize_rel_path(p);
                            m.is_match(&norm)
                                && !exclude.as_ref().is_some_and(|e| e.is_match(&norm))
                                && (!cfg.exclude_tests || !is_test_path(&norm))
                        })
                        .count()
                })
                .unwrap_or(0);
            RuleMatchCount {
                rule_id: "clones/duplicate-structure".to_string(),
                engine: EngineKind::Clones,
                glob: pat.clone(),
                matched_files: matched,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LanguagesConfig;
    use crate::lang::{self, syntax, ResolverContext};
    use crate::model::FileSnapshot;

    fn extract_for(files: &[(&str, &str)]) -> Vec<CloneFragment> {
        let snaps: Vec<FileSnapshot> = files
            .iter()
            .map(|(p, c)| FileSnapshot {
                rel_path: (*p).to_string(),
                content: (*c).to_string(),
                line_count: c.lines().count(),
            })
            .collect();
        let ctx = ResolverContext::default();
        let _ = LanguagesConfig::default();
        let mut frags = Vec::new();
        for f in &snaps {
            if let Some(pf) = lang::parse_file(f, &ctx) {
                frags.extend(syntax::extract_clone_fragments(&pf, &f.content, 20, 5));
            }
        }
        frags
    }

    #[test]
    fn detects_renamed_structural_clones_and_subsumes_nested_children() {
        let a = r#"
export function processOrders(orders: number[], threshold: number) {
  let total = 0;
  for (let i = 0; i < orders.length; i++) {
    const val = orders[i];
    if (val > threshold && val < 1000) {
      total += val * 2;
    } else {
      total += val;
    }
  }
  return total;
}
"#;
        let b = r#"
export function computeInvoices(items: number[], limit: number) {
  let sum = 0;
  for (let idx = 0; idx < items.length; idx++) {
    const amt = items[idx];
    if (amt > limit && amt < 9999) {
      sum += amt * 3;
    } else {
      sum += amt;
    }
  }
  return sum;
}
"#;
        let frags = extract_for(&[("src/orders.ts", a), ("src/invoices.ts", b)]);
        let groups = detect_clone_groups(
            &frags,
            &CloneDetectOptions {
                paths: &["**/*".into()],
                exclude: &[],
                exclude_tests: true,
                min_nodes: 20,
                min_lines: 5,
                min_occurrences: 2,
                max_groups: 10,
            },
        )
        .unwrap();
        assert_eq!(groups.len(), 1, "subsumption should collapse nested inner clone into 1 maximal family: {groups:?}");
        assert_eq!(groups[0].occurrences.len(), 2);
        assert_eq!(groups[0].language, "typescript");
    }

    #[test]
    fn single_file_guard_ignores_repeated_blocks_inside_same_function() {
        let same_fn = r#"
export function handle(x: number, y: number) {
  let a = 0;
  if (x > 1 && x < 10) {
    for (let i = 0; i < x; i++) {
      a += i + 1;
    }
  }
  let b = 0;
  if (y > 2 && y < 20) {
    for (let j = 0; j < y; j++) {
      b += j + 2;
    }
  }
  return a + b;
}
"#;
        let frags = extract_for(&[("src/single.ts", same_fn)]);
        let groups = detect_clone_groups(
            &frags,
            &CloneDetectOptions {
                paths: &["**/*".into()],
                exclude: &[],
                exclude_tests: true,
                min_nodes: 15,
                min_lines: 4,
                min_occurrences: 2,
                max_groups: 10,
            },
        )
        .unwrap();
        assert!(groups.is_empty(), "same-function repeated blocks must not trigger: {groups:?}");
    }
}
