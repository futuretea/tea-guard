use super::loader::{parse_raw_yaml, resolve_confined_rel_path, resolve_raw_config};
use super::lock::enforce_locked_against_ancestor;
use super::merge::{merge_raw_configs, RawConfig};
use super::schema::{normalize_sha256_hex, validate_extends, validate_locked, EffectiveConfig};
use crate::model::{normalize_rel_path, AppError};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const MAX_EXTENDS_DEPTH: usize = 8;
const MAX_EXTENDS_NODES: usize = 64;

struct ChainState {
    active_stack: HashSet<PathBuf>,
    seen_digest_paths: HashSet<PathBuf>,
    chain_bytes: Vec<(String, Vec<u8>)>,
    locked_ancestors: Vec<EffectiveConfig>,
    visited_nodes: usize,
}

impl ChainState {
    fn new() -> Self {
        Self {
            active_stack: HashSet::new(),
            seen_digest_paths: HashSet::new(),
            chain_bytes: Vec::new(),
            locked_ancestors: Vec::new(),
            visited_nodes: 0,
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn compute_chain_digest(chain: &[(String, Vec<u8>)]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"tg-cfg-v1\0");
    for (rel, bytes) in chain {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Load a config file and recursively resolve any repository-confined `extends` chain,
/// verifying optional `sha256` digests on the single read buffer, enforcing EVERY locked
/// ancestor against the final merged `EffectiveConfig`, and computing `config_digest`.
pub(super) fn load_config_chain(
    repo_root: &Path,
    start_path: &Path,
    display_path: String,
) -> Result<EffectiveConfig, AppError> {
    let mut state = ChainState::new();
    let (_, mut effective) =
        resolve_node(repo_root, start_path, &display_path, None, 0, &mut state)?;
    for ancestor in &state.locked_ancestors {
        enforce_locked_against_ancestor(ancestor, &effective)?;
    }
    effective.config_path = Some(display_path);
    effective.config_chain_paths = state
        .chain_bytes
        .iter()
        .map(|(rel, _)| rel.clone())
        .collect();
    effective.config_digest = Some(compute_chain_digest(&state.chain_bytes));
    Ok(effective)
}

fn resolve_node(
    repo_root: &Path,
    file_path: &Path,
    display_path: &str,
    expected_sha256: Option<&str>,
    depth: usize,
    state: &mut ChainState,
) -> Result<(RawConfig, EffectiveConfig), AppError> {
    if depth > MAX_EXTENDS_DEPTH {
        return Err(AppError::Config(format!(
            "`extends` nesting depth exceeded maximum ({MAX_EXTENDS_DEPTH}) at '{display_path}'"
        )));
    }
    state.visited_nodes += 1;
    if state.visited_nodes > MAX_EXTENDS_NODES {
        return Err(AppError::Config(format!(
            "`extends` resolution exceeded maximum node count ({MAX_EXTENDS_NODES})"
        )));
    }
    let canon = std::fs::canonicalize(file_path).map_err(|err| {
        AppError::Config(format!(
            "failed to canonicalize config '{display_path}': {err}"
        ))
    })?;
    if !state.active_stack.insert(canon.clone()) {
        return Err(AppError::Config(format!(
            "circular `extends` detected involving '{display_path}'"
        )));
    }

    let result = resolve_node_inner(repo_root, &canon, display_path, expected_sha256, depth, state);
    state.active_stack.remove(&canon);
    result
}

fn resolve_node_inner(
    repo_root: &Path,
    canon_path: &Path,
    display_path: &str,
    expected_sha256: Option<&str>,
    depth: usize,
    state: &mut ChainState,
) -> Result<(RawConfig, EffectiveConfig), AppError> {
    // Single read: verify sha256, parse YAML, and compute config_digest from the exact same buffer.
    let bytes = std::fs::read(canon_path).map_err(|err| {
        AppError::Config(format!("failed to read config '{display_path}': {err}"))
    })?;
    if let Some(expected) = expected_sha256 {
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(AppError::Config(format!(
                "sha256 mismatch for `extends` '{display_path}': expected {expected}, got {actual}"
            )));
        }
    }
    let content = std::str::from_utf8(&bytes).map_err(|err| {
        AppError::Config(format!("config '{display_path}' is not valid UTF-8: {err}"))
    })?;
    let raw = parse_raw_yaml(content, Some(display_path))?;
    validate_extends(&raw.extends)?;
    validate_locked(&raw.locked)?;

    let mut seen_entries = HashSet::new();
    let mut parent_raw_acc: Option<RawConfig> = None;
    for entry in &raw.extends {
        let rel = normalize_rel_path(entry.path());
        if !seen_entries.insert(rel.clone()) {
            return Err(AppError::Config(format!(
                "duplicate `extends` entry '{rel}' in '{display_path}'"
            )));
        }
        let expected = match entry.sha256() {
            Some(s) => Some(normalize_sha256_hex(s, &format!("`extends` '{rel}'"))?),
            None => None,
        };
        let parent_path = resolve_confined_rel_path(repo_root, &rel, "`extends` config")?
            .ok_or_else(|| {
                AppError::Config(format!(
                    "`extends` target '{rel}' referenced by '{display_path}' does not exist"
                ))
            })?;
        let (p_raw, p_eff) =
            resolve_node(repo_root, &parent_path, &rel, expected.as_deref(), depth + 1, state)?;
        if !p_eff.locked.is_empty() {
            state.locked_ancestors.push(p_eff);
        }
        parent_raw_acc = Some(match parent_raw_acc {
            None => p_raw,
            Some(prev) => merge_raw_configs(prev, p_raw),
        });
    }

    if state.seen_digest_paths.insert(canon_path.to_path_buf()) {
        state.chain_bytes.push((normalize_rel_path(display_path), bytes));
    }

    let merged_raw = match parent_raw_acc {
        None => raw,
        Some(parent_raw) => merge_raw_configs(parent_raw, raw),
    };
    let merged_eff = resolve_raw_config(merged_raw.clone(), Some(display_path.to_string()))?;
    Ok((merged_raw, merged_eff))
}
