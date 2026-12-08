use crate::config::RadarConfig;
use crate::model::{
    normalize_rel_path, CommitEntry, FileGrowthEntry, FixStreakAlert, HotspotEntry, RadarInput,
    RadarReport, ZombieRule,
};
use std::collections::{BTreeMap, BTreeSet};

pub fn run_radar(cfg: &RadarConfig, input: &RadarInput) -> RadarReport {
    let git_available = input.git_history.is_git_repo && input.git_history.has_commits;
    let mut warnings = Vec::new();
    if !input.git_history.is_git_repo {
        warnings.push("Git repository not detected; skipping Git history metrics (hotspots, fix streaks, file growth).".into());
    } else if !input.git_history.has_commits {
        warnings.push("Git repository has no commits yet; skipping Git history metrics.".into());
    }

    let (hotspots, fix_streak_alerts, large_file_growth) = if git_available {
        (
            compute_hotspots(cfg, input),
            compute_fix_streaks(cfg, &input.git_history.commits),
            compute_file_growth(cfg, input),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let mut zombie_rules: Vec<ZombieRule> = input
        .rule_matches
        .iter()
        .filter(|r| r.matched_files == 0)
        .map(|r| ZombieRule { rule_id: r.rule_id.clone(), engine: r.engine, glob: r.glob.clone() })
        .collect();
    zombie_rules.sort_by(|a, b| (&a.rule_id, &a.glob, a.engine).cmp(&(&b.rule_id, &b.glob, b.engine)));

    let mut ignores_by_rule: BTreeMap<String, usize> = BTreeMap::new();
    for ignore in &input.ignores {
        *ignores_by_rule.entry(ignore.rule_id.clone()).or_insert(0) += 1;
    }

    let mut unresolved_imports = input.unresolved_imports.clone();
    unresolved_imports.sort_by(|a, b| {
        (&a.file, a.line, &a.specifier, &a.reason).cmp(&(&b.file, b.line, &b.specifier, &b.reason))
    });

    RadarReport {
        schema_version: 1,
        git_available,
        warnings,
        hotspots,
        fix_streak_alerts,
        large_file_growth,
        zombie_rules,
        ignore_count: input.ignores.len(),
        ignores_by_rule,
        unresolved_import_count: unresolved_imports.len(),
        unresolved_imports,
    }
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
    let mut touch_counts: BTreeMap<String, usize> = BTreeMap::new();
    for commit in &input.git_history.commits {
        let touched: BTreeSet<String> = commit.files.iter().map(|(p, _, _)| normalize_rel_path(p)).collect();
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

fn compute_fix_streaks(cfg: &RadarConfig, commits: &[CommitEntry]) -> Vec<FixStreakAlert> {
    let mut streaks: BTreeMap<String, (bool, Vec<String>)> = BTreeMap::new();
    for commit in commits {
        let dirs: BTreeSet<String> =
            commit.files.iter().map(|(p, _, _)| dir_prefix(p, cfg.dir_depth)).collect();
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
            let delta = (*added as i64).saturating_sub(*deleted as i64);
            let entry = net_changes.entry(normalize_rel_path(path)).or_insert(0);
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
mod tests {
    use super::*;
    use crate::model::{
        CommitEntry, EngineKind, GitHistory, IgnoreDirective, RuleMatchCount, UnresolvedImport,
    };
    use std::collections::BTreeMap;

    #[test]
    fn detects_fix_streak_hotspots_zombie_rules_ignores_and_unresolved() {
        let cfg = RadarConfig::default();
        let mut file_lines = BTreeMap::new();
        file_lines.insert("src/db/repo.ts".to_string(), 400);
        file_lines.insert("src/ui/btn.ts".to_string(), 50);

        let input = RadarInput {
            file_lines,
            rule_matches: vec![
                RuleMatchCount {
                    rule_id: "active-rule".into(),
                    engine: EngineKind::Pattern,
                    glob: "src/**/*.ts".into(),
                    matched_files: 2,
                },
                RuleMatchCount {
                    rule_id: "dead-rule".into(),
                    engine: EngineKind::Graph,
                    glob: "legacy/**/*.ts".into(),
                    matched_files: 0,
                },
            ],
            ignores: vec![IgnoreDirective {
                file: "src/db/repo.ts".into(),
                comment_line: 10,
                target_line: Some(11),
                rule_id: "size/file-lines".into(),
                reason: "generated sql".into(),
            }],
            unresolved_imports: vec![UnresolvedImport {
                file: "src/db/repo.ts".into(),
                line: 2,
                specifier: "dyn".into(),
                reason: "dynamic import".into(),
            }],
            git_history: GitHistory {
                is_git_repo: true,
                has_commits: true,
                commits: vec![
                    CommitEntry {
                        hash: "c3".into(),
                        subject: "fix(db): retry deadlock".into(),
                        is_fix: true,
                        files: vec![("src/db/repo.ts".into(), 20, 5)],
                    },
                    CommitEntry {
                        hash: "c2".into(),
                        subject: "fix(db): null check".into(),
                        is_fix: true,
                        files: vec![("src/db/repo.ts".into(), 15, 2)],
                    },
                    CommitEntry {
                        hash: "c1".into(),
                        subject: "fix: connection leak".into(),
                        is_fix: true,
                        files: vec![("src/db/repo.ts".into(), 10, 1)],
                    },
                    CommitEntry {
                        hash: "c0".into(),
                        subject: "feat: button".into(),
                        is_fix: false,
                        files: vec![("src/ui/btn.ts".into(), 50, 0)],
                    },
                ],
            },
        };

        let report = run_radar(&cfg, &input);
        assert_eq!(report.schema_version, 1);
        assert!(report.git_available);
        assert_eq!(report.hotspots[0].file, "src/db/repo.ts");
        assert_eq!(report.hotspots[0].touches, 3);
        assert_eq!(report.hotspots[0].score, 1200);
        assert_eq!(report.fix_streak_alerts.len(), 1);
        assert_eq!(report.fix_streak_alerts[0].directory, "src/db");
        assert_eq!(report.fix_streak_alerts[0].consecutive_fixes, 3);
        assert_eq!(report.zombie_rules.len(), 1);
        assert_eq!(report.zombie_rules[0].rule_id, "dead-rule");
        assert_eq!(report.ignore_count, 1);
        assert_eq!(report.ignores_by_rule.get("size/file-lines"), Some(&1));
        assert_eq!(report.unresolved_import_count, 1);
    }

    #[test]
    fn degrades_gracefully_when_git_unavailable() {
        let cfg = RadarConfig::default();
        let input = RadarInput {
            git_history: GitHistory {
                is_git_repo: false,
                has_commits: false,
                commits: Vec::new(),
            },
            rule_matches: vec![RuleMatchCount {
                rule_id: "orphan".into(),
                engine: EngineKind::Pattern,
                glob: "none/**".into(),
                matched_files: 0,
            }],
            ..Default::default()
        };

        let report = run_radar(&cfg, &input);
        assert_eq!(report.schema_version, 1);
        assert!(!report.git_available);
        assert!(!report.warnings.is_empty());
        assert_eq!(report.zombie_rules.len(), 1);
    }

    fn mk_commit(hash: &str, subject: &str, is_fix: bool, files: Vec<(&str, usize, usize)>) -> CommitEntry {
        CommitEntry {
            hash: hash.into(),
            subject: subject.into(),
            is_fix,
            files: files.into_iter().map(|(p, a, d)| (p.into(), a, d)).collect(),
        }
    }

    #[test]
    fn fix_streak_resets_on_non_fix_commit_and_counts_each_commit_once_per_dir() {
        let cfg = RadarConfig::default();
        let input = RadarInput {
            git_history: GitHistory {
                is_git_repo: true,
                has_commits: true,
                commits: vec![
                    mk_commit("c5", "fix: patch a+b", true, vec![("src/db/a.ts", 2, 1), ("src/db/b.ts", 1, 0)]),
                    mk_commit("c4", "fix: patch a", true, vec![("src/db/a.ts", 3, 1)]),
                    mk_commit("c3", "feat: schema", false, vec![("src/db/a.ts", 10, 0)]),
                    mk_commit("c2", "fix: older 1", true, vec![("src/db/a.ts", 5, 0)]),
                    mk_commit("c1", "fix: older 2", true, vec![("src/db/a.ts", 5, 0)]),
                    mk_commit("r3", "fix: root 3", true, vec![("Cargo.toml", 1, 0)]),
                    mk_commit("r2", "fix: root 2", true, vec![("Cargo.toml", 1, 0)]),
                    mk_commit("r1", "fix: root 1", true, vec![("Cargo.toml", 1, 0)]),
                ],
            },
            ..Default::default()
        };

        let report = run_radar(&cfg, &input);
        assert_eq!(report.fix_streak_alerts.len(), 1);
        let alert = &report.fix_streak_alerts[0];
        assert_eq!((alert.directory.as_str(), alert.consecutive_fixes, alert.recent_commits.len()), (".", 3, 3));
    }

    #[test]
    fn large_file_growth_ranks_positive_net_growth_and_truncates() {
        let cfg = RadarConfig { top_hotspots: 2, ..RadarConfig::default() };
        let input = RadarInput {
            file_lines: BTreeMap::from([("src/a.ts".into(), 120), ("src/b.ts".into(), 200), ("src/c.ts".into(), 90)]),
            git_history: GitHistory {
                is_git_repo: true,
                has_commits: true,
                commits: vec![
                    mk_commit("c2", "feat: grow", false, vec![("src/b.ts", 40, 10), ("src/a.ts", 30, 0)]),
                    mk_commit("c1", "refactor: trim", false, vec![("src/c.ts", 5, 20), ("src/z.ts", 50, 0)]),
                ],
            },
            ..Default::default()
        };

        let report = run_radar(&cfg, &input);
        assert_eq!(report.large_file_growth.len(), 2);
        assert_eq!(
            (&report.large_file_growth[0].file, report.large_file_growth[0].net_lines_added, report.large_file_growth[0].current_loc),
            (&"src/z.ts".to_string(), 50, 0)
        );
        assert_eq!(
            (&report.large_file_growth[1].file, report.large_file_growth[1].net_lines_added, report.large_file_growth[1].current_loc),
            (&"src/a.ts".to_string(), 30, 120)
        );

        let no_commits = RadarInput {
            git_history: GitHistory { is_git_repo: true, has_commits: false, commits: Vec::new() },
            ..Default::default()
        };
        let empty = run_radar(&cfg, &no_commits);
        assert!(!empty.git_available);
        assert_eq!(empty.warnings, vec!["Git repository has no commits yet; skipping Git history metrics."]);
    }
}
