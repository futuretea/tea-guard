use crate::config::RadarConfig;
use crate::model::{
    extract_todo_marker, has_tracking_link, normalize_rel_path, RadarInput, TodoDirEntry,
    TodoSampleEntry, TodoSummary,
};
use std::collections::BTreeMap;

fn parent_dir(rel: &str) -> String {
    let norm = normalize_rel_path(rel);
    norm.rsplit_once('/')
        .map_or_else(|| ".".to_string(), |(d, _)| d.to_string())
}

pub(super) fn compute_todo_summary(cfg: &RadarConfig, input: &RadarInput) -> Option<TodoSummary> {
    if input.file_comments.is_empty() {
        return None;
    }
    let mut total = 0usize;
    let mut bare_count = 0usize;
    let mut linked_count = 0usize;
    let mut by_dir: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut bare_samples: Vec<TodoSampleEntry> = Vec::new();

    for (raw_file, comments) in &input.file_comments {
        let file = normalize_rel_path(raw_file);
        if !input.file_in_scope(&file) {
            continue;
        }
        let dir = parent_dir(&file);
        for c in comments {
            let Some(marker) = extract_todo_marker(&c.text) else {
                continue;
            };
            total += 1;
            let entry = by_dir.entry(dir.clone()).or_insert((0, 0, 0));
            entry.0 += 1;
            if has_tracking_link(&c.text) {
                linked_count += 1;
                entry.2 += 1;
            } else {
                bare_count += 1;
                entry.1 += 1;
                if bare_samples.len() < cfg.top_todos {
                    let text: String = c.text.trim().chars().take(120).collect();
                    bare_samples.push(TodoSampleEntry {
                        file: file.clone(),
                        line: c.line,
                        marker: marker.to_string(),
                        text,
                    });
                }
            }
        }
    }

    let mut by_directory: Vec<TodoDirEntry> = by_dir
        .into_iter()
        .map(|(directory, (total, bare, linked))| TodoDirEntry {
            directory,
            total,
            bare,
            linked,
        })
        .collect();
    by_directory.sort_by(|a, b| {
        b.bare
            .cmp(&a.bare)
            .then_with(|| b.total.cmp(&a.total))
            .then_with(|| a.directory.cmp(&b.directory))
    });
    by_directory.truncate(cfg.top_dirs);

    Some(TodoSummary {
        total,
        bare_count,
        linked_count,
        by_directory,
        top_bare_samples: bare_samples,
    })
}
