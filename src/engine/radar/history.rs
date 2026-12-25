use super::{dir_prefix, format_commit_ref};
use crate::config::{
    co_change_pattern_to_glob, compile_path_template, expand_path_template,
    extract_co_change_placeholders, match_first_template, CoChangeRule, KeyParityRule, MirrorRule,
    RadarConfig, SyncConfig,
};
use crate::model::{
    normalize_rel_path, CommitEntry, FileGrowthEntry, FixStreakAlert, HiddenCoChangeEntry,
    HotspotEntry, Language, RadarInput, RevertHotspotEntry,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CO_CHANGE_COMMIT_FILES: usize = 20;

/// Filter out noisy commits matching `radar.ignore_commit_patterns` (e.g. version bumps)
/// and cap the resulting stream to `radar.max_commits`.
pub fn filter_commits(cfg: &RadarConfig, commits: &[CommitEntry]) -> Vec<CommitEntry> {
    let compiled: Vec<Regex> = cfg
        .ignore_commit_patterns
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect();
    commits
        .iter()
        .filter(|c| !compiled.iter().any(|re| re.is_match(&c.subject)))
        .take(cfg.max_commits)
        .cloned()
        .collect()
}

fn is_revert_subject(subject: &str) -> bool {
    let lower = subject.trim().to_ascii_lowercase();
    lower.starts_with("revert:")
        || lower.starts_with("revert!:")
        || lower.starts_with("revert(")
        || lower.starts_with("revert ")
        || lower.starts_with("revert\"")
}

pub(super) fn compute_revert_hotspots(
    cfg: &RadarConfig,
    commits: &[CommitEntry],
    input: &RadarInput,
) -> Vec<RevertHotspotEntry> {
    let mut by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for commit in commits {
        if !is_revert_subject(&commit.subject) {
            continue;
        }
        let dirs: BTreeSet<String> = commit
            .files
            .iter()
            .map(|(p, _, _)| normalize_rel_path(p))
            .filter(|p| input.file_in_scope(p))
            .map(|p| dir_prefix(&p, cfg.dir_depth))
            .collect();
        let cref = format_commit_ref(commit);
        for dir in dirs {
            by_dir.entry(dir).or_default().push(cref.clone());
        }
    }
    let mut out: Vec<RevertHotspotEntry> = by_dir
        .into_iter()
        .map(|(directory, mut recent)| {
            let revert_count = recent.len();
            recent.truncate(3);
            RevertHotspotEntry {
                directory,
                revert_count,
                recent_reverts: recent,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.revert_count
            .cmp(&a.revert_count)
            .then_with(|| a.directory.cmp(&b.directory))
    });
    out.truncate(cfg.top_dirs);
    out
}

pub(super) fn compute_hidden_co_changes(
    cfg: &RadarConfig,
    commits: &[CommitEntry],
    input: &RadarInput,
    co_changes: &[CoChangeRule],
    sync: &SyncConfig,
) -> Vec<HiddenCoChangeEntry> {
    if cfg.top_hidden_co_changes == 0 {
        return Vec::new();
    }
    let (file_commits, pair_commits) = tally_co_change_pairs(commits, input);
    let declared = DeclaredCouplings::compile(co_changes, &sync.mirrors, &sync.key_parity);
    let candidate_files: Vec<String> = pair_commits
        .iter()
        .filter(|(_, &c)| c >= cfg.co_change_min_commits)
        .flat_map(|((a, b), _)| [a.clone(), b.clone()])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let sync_components = declared.sync_components(&candidate_files);
    let mut out = Vec::new();
    for ((file_a, file_b), co_commits) in pair_commits {
        if co_commits < cfg.co_change_min_commits
            || (!input.file_in_scope(&file_a) && !input.file_in_scope(&file_b))
            || declared.covers_co_change(&file_a, &file_b)
            || sync_components.same_component(&file_a, &file_b)
        {
            continue;
        }
        let commits_a = file_commits.get(&file_a).copied().unwrap_or(co_commits);
        let commits_b = file_commits.get(&file_b).copied().unwrap_or(co_commits);
        let confidence_pct = co_commits.saturating_mul(100) / commits_a.min(commits_b).max(1);
        if confidence_pct < cfg.co_change_min_confidence_pct {
            continue;
        }
        out.push(HiddenCoChangeEntry {
            file_a,
            file_b,
            co_commits,
            commits_a,
            commits_b,
            confidence_pct,
        });
    }
    out.sort_by(|a, b| {
        b.co_commits
            .cmp(&a.co_commits)
            .then_with(|| b.confidence_pct.cmp(&a.confidence_pct))
            .then_with(|| (&a.file_a, &a.file_b).cmp(&(&b.file_a, &b.file_b)))
    });
    out.truncate(cfg.top_hidden_co_changes);
    out
}

fn tally_co_change_pairs(
    commits: &[CommitEntry],
    input: &RadarInput,
) -> (BTreeMap<String, usize>, BTreeMap<(String, String), usize>) {
    let existing: BTreeSet<String> = input
        .file_lines
        .keys()
        .map(|p| normalize_rel_path(p))
        .collect();
    let mut file_commits: BTreeMap<String, usize> = BTreeMap::new();
    let mut pair_commits: BTreeMap<(String, String), usize> = BTreeMap::new();

    for commit in commits {
        let raw_len = commit.raw_file_count.max(commit.files.len());
        if raw_len == 0 || raw_len > MAX_CO_CHANGE_COMMIT_FILES {
            continue;
        }
        let files: Vec<String> = commit
            .files
            .iter()
            .map(|(p, _, _)| normalize_rel_path(p))
            .filter(|p| existing.is_empty() || existing.contains(p))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if files.is_empty() {
            continue;
        }
        for f in &files {
            *file_commits.entry(f.clone()).or_insert(0) += 1;
        }
        for i in 0..files.len() {
            for j in (i + 1)..files.len() {
                *pair_commits
                    .entry((files[i].clone(), files[j].clone()))
                    .or_insert(0) += 1;
            }
        }
    }
    (file_commits, pair_commits)
}

struct ParameterizedCoChange {
    when_res: Vec<Regex>,
    require_templates: Vec<String>,
    exclude: GlobSet,
}

struct KeyParityGroup {
    base: String,
    targets: GlobSet,
    exclude: GlobSet,
}

struct DeclaredCouplings {
    co_change_pairs: Vec<(GlobSet, GlobSet, GlobSet)>,
    param_co_changes: Vec<ParameterizedCoChange>,
    mirror_pairs: Vec<(Regex, String, GlobSet)>,
    key_parity_groups: Vec<KeyParityGroup>,
}

impl DeclaredCouplings {
    fn compile(
        co_changes: &[CoChangeRule],
        mirrors: &[MirrorRule],
        key_parity: &[KeyParityRule],
    ) -> Self {
        let (co_change_pairs, param_co_changes) = compile_co_changes(co_changes);
        Self {
            co_change_pairs,
            param_co_changes,
            mirror_pairs: compile_mirrors(mirrors),
            key_parity_groups: compile_key_parity(key_parity),
        }
    }

    /// Build equivalence components for sync contracts (`mirrors` + `key_parity`) only.
    /// Directional `co_change` rules are checked pairwise so a shared hub (e.g. `docs/API.md`)
    /// does not collapse unrelated `when` files into one component.
    fn sync_components(&self, files: &[String]) -> CouplingComponents {
        let mut parent: Vec<usize> = (0..files.len()).collect();
        for i in 0..files.len() {
            for j in (i + 1)..files.len() {
                if self.covers_sync(&files[i], &files[j]) {
                    let ri = find_root(&mut parent, i);
                    let rj = find_root(&mut parent, j);
                    if ri != rj {
                        parent[rj] = ri;
                    }
                }
            }
        }
        let mut group_of = BTreeMap::new();
        for (idx, f) in files.iter().enumerate() {
            group_of.insert(f.clone(), find_root(&mut parent, idx));
        }
        CouplingComponents { group_of }
    }

    fn covers_co_change(&self, a: &str, b: &str) -> bool {
        self.covers_static_co_change(a, b)
            || self.param_co_changes.iter().any(|pc| {
                param_co_change_matches(pc, a, b) || param_co_change_matches(pc, b, a)
            })
    }

    fn covers_sync(&self, a: &str, b: &str) -> bool {
        self.mirror_pairs.iter().any(|(src_re, target_tpl, excl)| {
            mirror_matches(src_re, target_tpl, excl, a, b)
                || mirror_matches(src_re, target_tpl, excl, b, a)
        }) || self
            .key_parity_groups
            .iter()
            .any(|kp| in_key_parity_group(kp, a) && in_key_parity_group(kp, b))
    }

    fn covers_static_co_change(&self, a: &str, b: &str) -> bool {
        self.co_change_pairs.iter().any(|(when, req, excl)| {
            (when.is_match(a) && !excl.is_match(a) && req.is_match(b))
                || (when.is_match(b) && !excl.is_match(b) && req.is_match(a))
        })
    }
}

fn param_co_change_matches(pc: &ParameterizedCoChange, src: &str, dst: &str) -> bool {
    if pc.exclude.is_match(src) {
        return false;
    }
    let Some(caps) = match_first_template(&pc.when_res, src) else {
        return false;
    };
    pc.require_templates.iter().any(|tpl| {
        let (_, glob_pat) = expand_path_template(tpl, &caps);
        GlobBuilder::new(&glob_pat)
            .literal_separator(true)
            .backslash_escape(true)
            .build()
            .is_ok_and(|g| g.compile_matcher().is_match(dst))
    })
}

fn in_key_parity_group(kp: &KeyParityGroup, path: &str) -> bool {
    path == kp.base || (kp.targets.is_match(path) && !kp.exclude.is_match(path))
}

fn mirror_matches(
    src_re: &Regex,
    target_tpl: &str,
    excl: &GlobSet,
    src: &str,
    dst: &str,
) -> bool {
    if excl.is_match(src) {
        return false;
    }
    let Some(caps) = match_first_template(std::slice::from_ref(src_re), src) else {
        return false;
    };
    let (expanded, _) = expand_path_template(target_tpl, &caps);
    normalize_rel_path(&expanded) == dst
}

struct CouplingComponents {
    group_of: BTreeMap<String, usize>,
}

impl CouplingComponents {
    fn same_component(&self, a: &str, b: &str) -> bool {
        match (self.group_of.get(a), self.group_of.get(b)) {
            (Some(ga), Some(gb)) => ga == gb,
            _ => false,
        }
    }
}

fn find_root(parent: &mut [usize], mut idx: usize) -> usize {
    while parent[idx] != idx {
        parent[idx] = parent[parent[idx]];
        idx = parent[idx];
    }
    idx
}

fn compile_co_changes(
    co_changes: &[CoChangeRule],
) -> (Vec<(GlobSet, GlobSet, GlobSet)>, Vec<ParameterizedCoChange>) {
    let mut static_pairs = Vec::new();
    let mut param_pairs = Vec::new();
    for rule in co_changes {
        let is_param = rule
            .require
            .iter()
            .any(|p| !extract_co_change_placeholders(p).unwrap_or_default().is_empty());
        if is_param {
            let when_res: Vec<Regex> = rule
                .when
                .iter()
                .filter_map(|p| compile_path_template(p, &rule.id).ok())
                .collect();
            if let Some(exclude) = build_set(&rule.exclude) {
                if !when_res.is_empty() {
                    param_pairs.push(ParameterizedCoChange {
                        when_res,
                        require_templates: rule.require.clone(),
                        exclude,
                    });
                }
            }
            continue;
        }
        let when_globs: Vec<String> = rule.when.iter().map(|p| co_change_pattern_to_glob(p)).collect();
        let req_globs: Vec<String> = rule.require.iter().map(|p| co_change_pattern_to_glob(p)).collect();
        if let (Some(w), Some(r), Some(e)) =
            (build_set(&when_globs), build_set(&req_globs), build_set(&rule.exclude))
        {
            static_pairs.push((w, r, e));
        }
    }
    (static_pairs, param_pairs)
}

fn compile_mirrors(mirrors: &[MirrorRule]) -> Vec<(Regex, String, GlobSet)> {
    mirrors
        .iter()
        .filter_map(|m| {
            let src_re = compile_path_template(&m.source, &m.name).ok()?;
            let excl = build_set(&m.exclude)?;
            Some((src_re, m.target.clone(), excl))
        })
        .collect()
}

fn compile_key_parity(key_parity: &[KeyParityRule]) -> Vec<KeyParityGroup> {
    key_parity
        .iter()
        .filter_map(|kp| {
            let targets = build_set(&kp.targets)?;
            let exclude = build_set(&kp.exclude)?;
            Some(KeyParityGroup {
                base: normalize_rel_path(&kp.base),
                targets,
                exclude,
            })
        })
        .collect()
}

fn build_set(pats: &[String]) -> Option<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        let g = GlobBuilder::new(pat)
            .literal_separator(true)
            .backslash_escape(true)
            .build()
            .ok()?;
        b.add(g);
    }
    b.build().ok()
}

pub(super) fn compute_hotspots(
    cfg: &RadarConfig,
    commits: &[CommitEntry],
    input: &RadarInput,
) -> Vec<HotspotEntry> {
    let filter_to_source = input
        .source_files
        .iter()
        .any(|sf| input.file_in_scope(&normalize_rel_path(&sf.file)))
        || input.file_lines.keys().any(|p| {
            let norm = normalize_rel_path(p);
            input.file_in_scope(&norm) && Language::from_path(&norm).is_some()
        });
    let mut touch_counts: BTreeMap<String, usize> = BTreeMap::new();
    for commit in commits {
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

pub(super) fn compute_fix_streaks(
    cfg: &RadarConfig,
    commits: &[CommitEntry],
    input: &RadarInput,
) -> Vec<FixStreakAlert> {
    let mut streaks: BTreeMap<String, (bool, Vec<String>)> = BTreeMap::new();
    for commit in commits {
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

pub(super) fn compute_file_growth(
    cfg: &RadarConfig,
    commits: &[CommitEntry],
    input: &RadarInput,
) -> Vec<FileGrowthEntry> {
    let mut net_changes: BTreeMap<String, i64> = BTreeMap::new();
    for commit in commits {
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
