use crate::config::{PluginConfig, MAX_PLUGIN_TIMEOUT_MS};
use crate::model::{normalize_rel_path, AppError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

const LEDGER_VERSION: u32 = 2;
const FINGERPRINT_VERSION: &str = "v2";
static LEDGER_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct TrustLedger {
    version: u32,
    #[serde(default)]
    pub(super) repos: BTreeMap<String, Vec<String>>,
}

pub(super) struct TempFileGuard(pub(super) Option<PathBuf>);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

pub(super) fn next_temp_id() -> u64 {
    TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn path_utf8<'a>(path: &'a Path, label: &str) -> Result<&'a str, AppError> {
    path.to_str()
        .ok_or_else(|| AppError::Config(format!("{label} path is not valid UTF-8")))
}

pub fn resolve_ledger_path(override_path: Option<&Path>) -> Result<PathBuf, AppError> {
    if let Some(path) = override_path {
        return Ok(path.to_path_buf());
    }
    let env_dir = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    env_dir("TEA_GUARD_CONFIG_DIR")
        .map(|d| d.join("trusted.json"))
        .or_else(|| env_dir("XDG_CONFIG_HOME").map(|d| d.join("tea-guard").join("trusted.json")))
        .or_else(|| env_dir("HOME").map(|d| d.join(".config").join("tea-guard").join("trusted.json")))
        .ok_or_else(|| {
            AppError::Config(
                "cannot resolve trust ledger path: set TEA_GUARD_CONFIG_DIR, XDG_CONFIG_HOME, or HOME"
                    .into(),
            )
        })
}

pub fn canonicalize_plugin_cwd(
    repo_root: &Path,
    plugin: &PluginConfig,
) -> Result<(PathBuf, PathBuf), AppError> {
    let root = fs::canonicalize(repo_root).map_err(|e| {
        AppError::Config(format!(
            "cannot canonicalize repo root '{}': {e}",
            repo_root.display()
        ))
    })?;
    let candidate = match plugin.cwd.as_deref().map(str::trim) {
        None | Some("") | Some(".") => root.clone(),
        Some(raw) => root.join(raw),
    };
    let cwd = fs::canonicalize(&candidate).map_err(|e| {
        AppError::Config(format!(
            "plugin '{}' cwd '{}' invalid: {e}",
            plugin.id,
            candidate.display()
        ))
    })?;
    if !cwd.starts_with(&root) || !cwd.is_dir() {
        return Err(AppError::Config(format!(
            "plugin '{}' cwd '{}' escapes repository root or is not a directory",
            plugin.id,
            cwd.display()
        )));
    }
    Ok((root, cwd))
}

pub(super) fn prepare_plugin(
    repo_root: &Path,
    plugin: &PluginConfig,
) -> Result<(PathBuf, PathBuf, String), AppError> {
    if plugin.argv.is_empty() {
        return Err(AppError::Config(format!(
            "plugin '{}' has empty argv",
            plugin.id
        )));
    }
    if plugin.timeout_ms == 0 || plugin.timeout_ms > MAX_PLUGIN_TIMEOUT_MS {
        return Err(AppError::Config(format!(
            "plugin '{}' timeout_ms must be in 1..={MAX_PLUGIN_TIMEOUT_MS}",
            plugin.id
        )));
    }
    let (root, cwd) = canonicalize_plugin_cwd(repo_root, plugin)?;
    let rel_cwd_path = cwd.strip_prefix(&root).map_err(|_| {
        AppError::Config(format!(
            "plugin '{}' cwd '{}' escapes repository root",
            plugin.id,
            cwd.display()
        ))
    })?;
    let rel_cwd_raw = path_utf8(rel_cwd_path, "plugin relative cwd")?;
    let rel_cwd = {
        let norm = normalize_rel_path(rel_cwd_raw);
        if norm.is_empty() {
            ".".to_string()
        } else {
            norm
        }
    };
    let tuple = (
        FINGERPRINT_VERSION,
        &plugin.id,
        &plugin.argv,
        &rel_cwd,
        plugin.protocol.as_str(),
    );
    let payload = serde_json::to_vec(&tuple)
        .map_err(|e| AppError::PluginRuntime(format!("serialize fingerprint: {e}")))?;
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(&payload) {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok((root, cwd, hex))
}

pub fn compute_fingerprint(repo_root: &Path, plugin: &PluginConfig) -> Result<String, AppError> {
    prepare_plugin(repo_root, plugin).map(|(_, _, fp)| fp)
}

/// Parse `<id>=<64-hex-sha256>` allowlist entries from CLI flags and optional env var.
pub fn parse_explicit_plugin_trusts(
    cli_entries: &[String],
    env_raw: Option<&str>,
) -> Result<HashMap<String, HashSet<String>>, AppError> {
    let mut allow: HashMap<String, HashSet<String>> = HashMap::new();
    let mut parse_one = |raw: &str, source: &str| -> Result<(), AppError> {
        let entry = raw.trim();
        if entry.is_empty() {
            return Ok(());
        }
        let Some((id_raw, hash_raw)) = entry.split_once('=') else {
            return Err(AppError::Config(format!(
                "invalid {source} entry '{entry}': expected `<id>=<64-char-sha256>`"
            )));
        };
        let id = id_raw.trim();
        let hash = hash_raw.trim().to_ascii_lowercase();
        if id.is_empty() || id.chars().any(char::is_whitespace) {
            return Err(AppError::Config(format!(
                "invalid plugin id in {source} entry '{entry}'"
            )));
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AppError::Config(format!(
                "invalid SHA-256 fingerprint for plugin '{id}' in {source}: expected 64 hex characters"
            )));
        }
        allow.entry(id.to_string()).or_default().insert(hash);
        Ok(())
    };

    for entry in cli_entries {
        parse_one(entry, "--trust-plugin")?;
    }
    if let Some(raw) = env_raw {
        for part in raw.split([',', '\n', ';']) {
            parse_one(part, "TEA_GUARD_TRUSTED_PLUGINS")?;
        }
    }
    Ok(allow)
}

pub fn trust_repo_plugins(
    repo_root: &Path,
    repo_scope_key: Option<&str>,
    plugins: &[PluginConfig],
    ledger_override: Option<&Path>,
) -> Result<Vec<(String, String)>, AppError> {
    let root = fs::canonicalize(repo_root).map_err(|e| {
        AppError::Config(format!(
            "cannot canonicalize repo root '{}': {e}",
            repo_root.display()
        ))
    })?;
    let repo_key = match repo_scope_key {
        Some(k) if !k.is_empty() => k.to_string(),
        _ => path_utf8(&root, "repo root")?.to_string(),
    };
    let entries: Vec<(String, String)> = plugins
        .iter()
        .map(|p| compute_fingerprint(&root, p).map(|fp| (p.id.clone(), fp)))
        .collect::<Result<Vec<_>, _>>()?;
    let fps: Vec<String> = entries.iter().map(|(_, fp)| fp.clone()).collect();

    let ledger_path = resolve_ledger_path(ledger_override)?;
    let _guard = LEDGER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ledger = read_ledger(&ledger_path)?.unwrap_or(TrustLedger {
        version: LEDGER_VERSION,
        repos: BTreeMap::new(),
    });
    ledger.version = LEDGER_VERSION;
    if fps.is_empty() {
        ledger.repos.remove(&repo_key);
    } else {
        ledger.repos.insert(repo_key, fps);
    }
    write_ledger_atomic(&ledger_path, &ledger)?;
    Ok(entries)
}

pub(super) fn load_trusted_for_repo(
    repo_key: &str,
    ledger_override: Option<&Path>,
) -> HashSet<String> {
    resolve_ledger_path(ledger_override)
        .ok()
        .and_then(|p| read_ledger(&p).ok().flatten())
        .and_then(|mut l| l.repos.remove(repo_key))
        .unwrap_or_default()
        .into_iter()
        .collect()
}

pub(super) fn read_ledger(path: &Path) -> Result<Option<TrustLedger>, AppError> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(AppError::Io(format!(
                "read trust ledger '{}': {e}",
                path.display()
            )))
        }
    };
    let ledger: TrustLedger = serde_json::from_str(&raw).map_err(|e| {
        AppError::Config(format!("trust ledger '{}' corrupted: {e}", path.display()))
    })?;
    match ledger.version {
        LEDGER_VERSION => Ok(Some(ledger)),
        // Legacy v1 ledgers used absolute-path fingerprints; treat as unmatched so users
        // receive a clean `plugin/untrusted` prompt instead of a config crash.
        1 => Ok(None),
        other => Err(AppError::Config(format!(
            "unsupported trust ledger version {other}"
        ))),
    }
}

pub(super) fn create_private_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let file = opts.open(path)?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

fn write_ledger_atomic(path: &Path, ledger: &TrustLedger) -> Result<(), AppError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::Io(format!("create '{}': {e}", parent.display())))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let bytes = serde_json::to_vec_pretty(ledger)
        .map_err(|e| AppError::Io(format!("serialize ledger: {e}")))?;
    let tmp = parent.join(format!(
        ".trusted.{}.{}.tmp",
        std::process::id(),
        next_temp_id()
    ));
    let mut guard = TempFileGuard(Some(tmp.clone()));
    let mut file = create_private_file(&tmp)
        .map_err(|e| AppError::Io(format!("create '{}': {e}", tmp.display())))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| AppError::Io(format!("write ledger: {e}")))?;
    drop(file);
    fs::rename(&tmp, path)
        .map_err(|e| AppError::Io(format!("rename ledger: {e}")))?;
    guard.0 = None;
    Ok(())
}
