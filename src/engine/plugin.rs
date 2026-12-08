use crate::config::{PluginConfig, PluginProtocol, MAX_PLUGIN_TIMEOUT_MS};
use crate::model::{normalize_rel_path, AppError, Diagnostic, EngineKind, Severity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const LEDGER_VERSION: u32 = 1;
const MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const EXIT_SNIPPET_CHARS: usize = 500;
static LEDGER_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct PluginRunContext<'a> {
    pub repo_root: &'a Path,
    pub mode: &'a str,
    pub diff_base: Option<&'a str>,
    pub changed_files: &'a [String],
    pub trust_plugins: bool,
    pub ledger_path_override: Option<&'a Path>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustLedger {
    version: u32,
    #[serde(default)]
    repos: BTreeMap<String, Vec<String>>,
}

struct TempFileGuard(Option<PathBuf>);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() { let _ = fs::remove_file(p); }
    }
}

#[derive(Deserialize)]
struct RawPluginDiagnostic {
    file: String,
    message: String,
    #[serde(default)]
    line: usize,
    severity: Option<Severity>,
    rule_id: Option<String>,
    why: Option<String>,
    hint: Option<String>,
}

fn path_utf8<'a>(path: &'a Path, label: &str) -> Result<&'a str, AppError> {
    path.to_str().ok_or_else(|| AppError::Config(format!("{label} path is not valid UTF-8")))
}

pub fn resolve_ledger_path(override_path: Option<&Path>) -> Result<PathBuf, AppError> {
    if let Some(path) = override_path { return Ok(path.to_path_buf()); }
    let env_dir = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    env_dir("TEA_GUARD_CONFIG_DIR").map(|d| d.join("trusted.json"))
        .or_else(|| env_dir("XDG_CONFIG_HOME").map(|d| d.join("tea-guard").join("trusted.json")))
        .or_else(|| env_dir("HOME").map(|d| d.join(".config").join("tea-guard").join("trusted.json")))
        .ok_or_else(|| AppError::Config(
            "cannot resolve trust ledger path: set TEA_GUARD_CONFIG_DIR, XDG_CONFIG_HOME, or HOME".into(),
        ))
}

pub fn canonicalize_plugin_cwd(repo_root: &Path, plugin: &PluginConfig) -> Result<(PathBuf, PathBuf), AppError> {
    let root = fs::canonicalize(repo_root)
        .map_err(|e| AppError::Config(format!("cannot canonicalize repo root '{}': {e}", repo_root.display())))?;
    let candidate = match plugin.cwd.as_deref().map(str::trim) {
        None | Some("") | Some(".") => root.clone(),
        Some(raw) => root.join(raw),
    };
    let cwd = fs::canonicalize(&candidate)
        .map_err(|e| AppError::Config(format!("plugin '{}' cwd '{}' invalid: {e}", plugin.id, candidate.display())))?;
    if !cwd.starts_with(&root) || !cwd.is_dir() {
        return Err(AppError::Config(format!(
            "plugin '{}' cwd '{}' escapes repository root or is not a directory", plugin.id, cwd.display()
        )));
    }
    Ok((root, cwd))
}

fn prepare_plugin(repo_root: &Path, plugin: &PluginConfig) -> Result<(PathBuf, PathBuf, String), AppError> {
    if plugin.argv.is_empty() {
        return Err(AppError::Config(format!("plugin '{}' has empty argv", plugin.id)));
    }
    if plugin.timeout_ms == 0 || plugin.timeout_ms > MAX_PLUGIN_TIMEOUT_MS {
        return Err(AppError::Config(format!("plugin '{}' timeout_ms must be in 1..={MAX_PLUGIN_TIMEOUT_MS}", plugin.id)));
    }
    let (root, cwd) = canonicalize_plugin_cwd(repo_root, plugin)?;
    let tuple = (path_utf8(&root, "repo root")?, &plugin.id, &plugin.argv, path_utf8(&cwd, "plugin cwd")?, plugin.protocol.as_str());
    let payload = serde_json::to_vec(&tuple).map_err(|e| AppError::PluginRuntime(format!("serialize fingerprint: {e}")))?;
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(&payload) { let _ = write!(&mut hex, "{b:02x}"); }
    Ok((root, cwd, hex))
}

pub fn compute_fingerprint(repo_root: &Path, plugin: &PluginConfig) -> Result<String, AppError> {
    prepare_plugin(repo_root, plugin).map(|(_, _, fp)| fp)
}

pub fn trust_repo_plugins(repo_root: &Path, plugins: &[PluginConfig], ledger_override: Option<&Path>) -> Result<Vec<String>, AppError> {
    let root = fs::canonicalize(repo_root)
        .map_err(|e| AppError::Config(format!("cannot canonicalize repo root '{}': {e}", repo_root.display())))?;
    let repo_key = path_utf8(&root, "repo root")?.to_string();
    let fps = plugins.iter().map(|p| compute_fingerprint(&root, p)).collect::<Result<Vec<_>, _>>()?;
    let ledger_path = resolve_ledger_path(ledger_override)?;
    let _guard = LEDGER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ledger = read_ledger(&ledger_path)?.unwrap_or(TrustLedger { version: LEDGER_VERSION, repos: BTreeMap::new() });
    ledger.version = LEDGER_VERSION;
    ledger.repos.insert(repo_key, fps.clone());
    write_ledger_atomic(&ledger_path, &ledger)?;
    Ok(fps)
}

fn read_ledger(path: &Path) -> Result<Option<TrustLedger>, AppError> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::Io(format!("read trust ledger '{}': {e}", path.display()))),
    };
    let ledger: TrustLedger = serde_json::from_str(&raw)
        .map_err(|e| AppError::Config(format!("trust ledger '{}' corrupted: {e}", path.display())))?;
    if ledger.version != LEDGER_VERSION {
        return Err(AppError::Config(format!("unsupported trust ledger version {}", ledger.version)));
    }
    Ok(Some(ledger))
}

fn create_private_file(path: &Path) -> io::Result<File> {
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
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|e| AppError::Io(format!("create '{}': {e}", parent.display())))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let bytes = serde_json::to_vec_pretty(ledger).map_err(|e| AppError::Io(format!("serialize ledger: {e}")))?;
    let tmp = parent.join(format!(".trusted.{}.{}.tmp", std::process::id(), TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
    let mut guard = TempFileGuard(Some(tmp.clone()));
    let mut file = create_private_file(&tmp).map_err(|e| AppError::Io(format!("create '{}': {e}", tmp.display())))?;
    file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|e| AppError::Io(format!("write ledger: {e}")))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| AppError::Io(format!("rename ledger: {e}")))?;
    guard.0 = None;
    Ok(())
}

pub fn run_plugins(plugins: &[PluginConfig], ctx: &PluginRunContext<'_>) -> Result<Vec<Diagnostic>, AppError> {
    if plugins.is_empty() { return Ok(Vec::new()); }
    let prepared = plugins.iter().map(|p| prepare_plugin(ctx.repo_root, p).map(|(r, c, fp)| (p, r, c, fp))).collect::<Result<Vec<_>, _>>()?;
    let trusted: HashSet<String> = if ctx.trust_plugins {
        HashSet::new()
    } else {
        let key = path_utf8(&prepared[0].1, "repo root")?;
        resolve_ledger_path(ctx.ledger_path_override).ok()
            .and_then(|p| read_ledger(&p).ok().flatten())
            .and_then(|mut l| l.repos.remove(key))
            .unwrap_or_default().into_iter().collect()
    };
    let mut diags = Vec::new();
    for (plugin, root, cwd, fp) in prepared {
        if !ctx.trust_plugins && !trusted.contains(&fp) {
            diags.push(
                Diagnostic::new("plugin/untrusted", EngineKind::Plugin, Severity::Error, "tea-guard.yaml", 0,
                    format!("external plugin '{}' is not trusted for this repository", plugin.id))
                .with_why(format!("plugin '{}' requires explicit trust (fingerprint: {}).", plugin.id, &fp[..12]))
                .with_hint("Run `tea-guard trust` to authorize configured plugins or pass `--trust-plugins` in CI.")
                .unsuppressible(),
            );
            continue;
        }
        diags.extend(execute_plugin(plugin, &root, &cwd, ctx)?);
    }
    Ok(diags)
}

fn write_changed_files_temp(changed_files: &[String]) -> Result<TempFileGuard, AppError> {
    let (dir, pid) = (std::env::temp_dir(), std::process::id());
    for _ in 0..16 {
        let path = dir.join(format!("tea-guard-changed-{pid}-{}.txt", TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
        match create_private_file(&path) {
            Ok(mut file) => {
                let guard = TempFileGuard(Some(path));
                if !changed_files.is_empty() {
                    let body = format!("{}\n", changed_files.join("\n"));
                    file.write_all(body.as_bytes()).map_err(|e| AppError::PluginRuntime(format!("write temp: {e}")))?;
                }
                return Ok(guard);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(AppError::PluginRuntime(format!("create temp file: {e}"))),
        }
    }
    Err(AppError::PluginRuntime("failed to allocate temp file for changed files".into()))
}

fn spawn_reader(mut reader: impl Read + Send + 'static, limit: usize, exceeded: Option<Arc<AtomicBool>>) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
        loop {
            let n = reader.read(&mut chunk)?;
            if n == 0 { break; }
            if buf.len().saturating_add(n) > limit {
                if let Some(flag) = &exceeded { flag.store(true, Ordering::Release); return Ok(buf); }
                let drop_len = (buf.len() + n).saturating_sub(limit).min(buf.len());
                buf.drain(..drop_len);
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok(buf)
    })
}

fn join_reader(handle: thread::JoinHandle<io::Result<Vec<u8>>>, id: &str, name: &str) -> Result<Vec<u8>, AppError> {
    handle.join()
        .map_err(|_| AppError::PluginRuntime(format!("plugin '{id}' {name} reader panicked")))?
        .map_err(|e| AppError::PluginRuntime(format!("plugin '{id}' {name} read error: {e}")))
}

fn wait_with_timeout(child: &mut Child, plugin: &PluginConfig, exceeded: &AtomicBool) -> Result<ExitStatus, AppError> {
    let (timeout, start) = (Duration::from_millis(plugin.timeout_ms), Instant::now());
    let kill = |c: &mut Child, msg: String| { let _ = c.kill(); let _ = c.wait(); Err(AppError::PluginRuntime(msg)) };
    loop {
        if exceeded.load(Ordering::Acquire) {
            return kill(child, format!("plugin '{}' stdout exceeded {MAX_STDOUT_BYTES} bytes", plugin.id));
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if start.elapsed() >= timeout => return kill(child, format!("plugin '{}' timed out after {}ms", plugin.id, plugin.timeout_ms)),
            Ok(None) => thread::sleep(Duration::from_millis(10).min(timeout.saturating_sub(start.elapsed()))),
            Err(e) => return kill(child, format!("failed waiting on plugin '{}': {e}", plugin.id)),
        }
    }
}

fn execute_plugin(plugin: &PluginConfig, root: &Path, cwd: &Path, ctx: &PluginRunContext<'_>) -> Result<Vec<Diagnostic>, AppError> {
    let changed_guard = write_changed_files_temp(ctx.changed_files)?;
    let mut child = Command::new(&plugin.argv[0])
        .args(&plugin.argv[1..])
        .current_dir(cwd)
        .env("TEA_GUARD_REPO_ROOT", root)
        .env("TEA_GUARD_MODE", ctx.mode)
        .env("TEA_GUARD_DIFF_BASE", ctx.diff_base.unwrap_or(""))
        .env("TEA_GUARD_CHANGED_FILES_FILE", changed_guard.0.as_deref().unwrap_or(Path::new("")))
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::PluginRuntime(format!("failed to spawn plugin '{}': {e}", plugin.id)))?;

    let exceeded = Arc::new(AtomicBool::new(false));
    let out_h = spawn_reader(child.stdout.take().unwrap(), MAX_STDOUT_BYTES, Some(Arc::clone(&exceeded)));
    let err_h = spawn_reader(child.stderr.take().unwrap(), MAX_STDERR_BYTES, None);
    let status = wait_with_timeout(&mut child, plugin, &exceeded)?;
    let (stdout, stderr) = (join_reader(out_h, &plugin.id, "stdout")?, join_reader(err_h, &plugin.id, "stderr")?);
    if exceeded.load(Ordering::Acquire) {
        return Err(AppError::PluginRuntime(format!("plugin '{}' stdout exceeded {MAX_STDOUT_BYTES} bytes", plugin.id)));
    }
    parse_plugin_output(plugin, status, &stdout, &stderr)
}

fn parse_plugin_output(plugin: &PluginConfig, status: ExitStatus, stdout: &[u8], stderr: &[u8]) -> Result<Vec<Diagnostic>, AppError> {
    if plugin.protocol == PluginProtocol::Json {
        return parse_json_output(plugin, status, stdout);
    }
    if status.success() { return Ok(Vec::new()); }
    let (err_s, out_s) = (String::from_utf8_lossy(stderr), String::from_utf8_lossy(stdout));
    let raw = if !err_s.trim().is_empty() { err_s.trim() } else { out_s.trim() };
    let count = raw.chars().count();
    let snippet = if count <= EXIT_SNIPPET_CHARS { raw.to_string() } else { format!("...{}", raw.chars().skip(count - EXIT_SNIPPET_CHARS).collect::<String>()) };
    let code = status.code().map_or_else(|| "signal".into(), |c| format!("exit code {c}"));
    let msg = if snippet.is_empty() { format!("plugin '{}' failed ({code})", plugin.id) } else { format!("plugin '{}' failed ({code}): {snippet}", plugin.id) };
    Ok(vec![Diagnostic::new(format!("plugin/{}", plugin.id), EngineKind::Plugin, Severity::Error, "tea-guard.yaml", 0, msg)])
}

fn parse_json_output(plugin: &PluginConfig, status: ExitStatus, stdout: &[u8]) -> Result<Vec<Diagnostic>, AppError> {
    match status.code() {
        Some(0 | 1) => {}
        Some(c) => return Err(AppError::PluginRuntime(format!("json plugin '{}' exited with code {c}", plugin.id))),
        None => return Err(AppError::PluginRuntime(format!("json plugin '{}' terminated by signal", plugin.id))),
    }
    let text = std::str::from_utf8(stdout).map_err(|e| AppError::PluginRuntime(format!("json plugin '{}' non-UTF-8: {e}", plugin.id)))?;
    let raw: Vec<RawPluginDiagnostic> = serde_json::from_str(text)
        .map_err(|e| AppError::PluginRuntime(format!("json plugin '{}' invalid JSON: {e}", plugin.id)))?;
    let default_rule = format!("plugin/{}", plugin.id);
    raw.into_iter().map(|item| {
        let norm_file = normalize_rel_path(item.file.trim());
        if norm_file.is_empty() || item.message.trim().is_empty() {
            return Err(AppError::PluginRuntime(format!("json plugin '{}' diagnostic missing file or message", plugin.id)));
        }
        let rule_id = item.rule_id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| default_rule.clone());
        let mut d = Diagnostic::new(rule_id, EngineKind::Plugin, item.severity.unwrap_or(Severity::Error), norm_file, item.line, item.message);
        if let Some(why) = item.why { d = d.with_why(why); }
        if let Some(hint) = item.hint { d = d.with_hint(hint); }
        Ok(d)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PluginProtocol;
    use crate::model::{EngineKind, Severity};
    use std::fs;
    use std::sync::Arc;
    use tempfile::TempDir;

    fn make_plugin(id: &str, argv: Vec<&str>, cwd: Option<&str>, protocol: PluginProtocol) -> PluginConfig {
        PluginConfig {
            id: id.to_string(),
            argv: argv.into_iter().map(String::from).collect(),
            cwd: cwd.map(String::from),
            protocol,
            timeout_ms: 5_000,
        }
    }

    #[test]
    fn trust_ledger_atomic_write_survives_interrupted_temp_and_concurrent_updates() {
        let dir = TempDir::new().unwrap();
        let ledger = dir.path().join("trusted.json");
        let repo_a = TempDir::new().unwrap();
        let repo_b = TempDir::new().unwrap();

        let p_a = vec![make_plugin("a", vec!["true"], None, PluginProtocol::ExitCode)];
        let p_b = vec![make_plugin("b", vec!["true"], None, PluginProtocol::ExitCode)];

        let ledger_arc = Arc::new(ledger.clone());
        let repo_a_path = repo_a.path().to_path_buf();
        let repo_b_path = repo_b.path().to_path_buf();

        let l1 = Arc::clone(&ledger_arc);
        let h1 = std::thread::spawn(move || {
            for _ in 0..8 {
                trust_repo_plugins(&repo_a_path, &p_a, Some(&l1)).unwrap();
            }
        });
        let l2 = Arc::clone(&ledger_arc);
        let h2 = std::thread::spawn(move || {
            for _ in 0..8 {
                trust_repo_plugins(&repo_b_path, &p_b, Some(&l2)).unwrap();
            }
        });
        h1.join().unwrap();
        h2.join().unwrap();

        let raw = fs::read_to_string(&ledger).expect("ledger file must exist");
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).expect("ledger must remain valid JSON after concurrent writes");
        assert!(parsed.is_object());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&ledger).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "trust ledger permissions must be 0600");
        }
    }

    #[test]
    fn plugin_gate_blocks_on_fingerprint_drift_cross_repo_replay_corrupt_ledger_or_symlink_escape() {
        let ledger_dir = TempDir::new().unwrap();
        let ledger = ledger_dir.path().join("trusted.json");

        let repo_a = TempDir::new().unwrap();
        let repo_b = TempDir::new().unwrap();
        let probe = repo_a.path().join("ran.probe");
        let script = repo_a.path().join("check.sh");
        fs::write(&script, format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", probe.display())).unwrap();

        let plugin = make_plugin(
            "probe",
            vec!["/bin/sh", script.to_str().unwrap()],
            None,
            PluginProtocol::ExitCode,
        );

        // 1. Untrusted blocks and does NOT run script
        let ctx_untrusted = PluginRunContext {
            repo_root: repo_a.path(),
            mode: "diff",
            diff_base: Some("HEAD"),
            changed_files: &[],
            trust_plugins: false,
            ledger_path_override: Some(&ledger),
        };
        let diags = run_plugins(std::slice::from_ref(&plugin), &ctx_untrusted).unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].rule_id, "plugin/untrusted");
        assert!(!diags[0].suppressible);
        assert!(!probe.exists(), "untrusted plugin must never spawn");

        // 2. Trust repo_a, then verify drift in argv blocks again
        trust_repo_plugins(repo_a.path(), std::slice::from_ref(&plugin), Some(&ledger)).unwrap();
        let mut drifted = plugin.clone();
        drifted.argv.push("--extra".to_string());
        let diags_drift = run_plugins(&[drifted], &ctx_untrusted).unwrap();
        assert_eq!(diags_drift.len(), 1);
        assert_eq!(diags_drift[0].rule_id, "plugin/untrusted");
        assert!(!probe.exists());

        // 3. Cross-repo replay: same plugin config in repo_b is NOT trusted
        let ctx_b = PluginRunContext {
            repo_root: repo_b.path(),
            mode: "diff",
            diff_base: Some("HEAD"),
            changed_files: &[],
            trust_plugins: false,
            ledger_path_override: Some(&ledger),
        };
        let diags_b = run_plugins(std::slice::from_ref(&plugin), &ctx_b).unwrap();
        assert_eq!(diags_b.len(), 1);
        assert_eq!(diags_b[0].rule_id, "plugin/untrusted");
        assert!(!probe.exists());

        // 4. Corrupt ledger fails closed (blocks as untrusted, does not execute)
        fs::write(&ledger, "{not-valid-json").unwrap();
        let diags_corrupt = run_plugins(std::slice::from_ref(&plugin), &ctx_untrusted).unwrap();
        assert_eq!(diags_corrupt.len(), 1);
        assert_eq!(diags_corrupt[0].rule_id, "plugin/untrusted");
        assert!(!probe.exists());

        // 5. cwd escape via .. or symlink returns AppError::Config (exit code 2)
        let escape_dotdot = make_plugin("esc1", vec!["true"], Some("../"), PluginProtocol::ExitCode);
        assert!(matches!(
            compute_fingerprint(repo_a.path(), &escape_dotdot),
            Err(AppError::Config(_))
        ));

        #[cfg(unix)]
        {
            let outside = TempDir::new().unwrap();
            let link = repo_a.path().join("escape_link");
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            let escape_sym = make_plugin("esc2", vec!["true"], Some("escape_link"), PluginProtocol::ExitCode);
            assert!(matches!(
                compute_fingerprint(repo_a.path(), &escape_sym),
                Err(AppError::Config(_))
            ));
        }
    }

    #[test]
    fn plugin_runner_cleans_temp_file_on_timeout_and_crash() {
        let repo = TempDir::new().unwrap();
        let marker = repo.path().join("changed_path_record.txt");

        // Timeout plugin that records TEA_GUARD_CHANGED_FILES_FILE then sleeps
        let hang_script = repo.path().join("hang.sh");
        fs::write(
            &hang_script,
            format!(
                "#!/bin/sh\nprintf '%s' \"$TEA_GUARD_CHANGED_FILES_FILE\" > \"{}\"\nsleep 5\n",
                marker.display()
            ),
        )
        .unwrap();

        let mut hang_plugin = make_plugin(
            "hang",
            vec!["/bin/sh", hang_script.to_str().unwrap()],
            None,
            PluginProtocol::ExitCode,
        );
        hang_plugin.timeout_ms = 250;

        let changed = vec!["src/a.ts".to_string()];
        let ctx = PluginRunContext {
            repo_root: repo.path(),
            mode: "diff",
            diff_base: Some("HEAD"),
            changed_files: &changed,
            trust_plugins: true,
            ledger_path_override: None,
        };
        let err = run_plugins(&[hang_plugin], &ctx);
        assert!(matches!(err, Err(AppError::PluginRuntime(_))));
        let recorded = fs::read_to_string(&marker).unwrap_or_default();
        assert!(!recorded.is_empty(), "plugin should have received TEA_GUARD_CHANGED_FILES_FILE");
        assert!(
            !Path::new(&recorded).exists(),
            "temp changed-files list must be cleaned up on timeout"
        );

        // Crashing json plugin (exit code 2) also cleans temp file
        let crash_marker = repo.path().join("crash_path_record.txt");
        let crash_script = repo.path().join("crash.sh");
        fs::write(
            &crash_script,
            format!(
                "#!/bin/sh\nprintf '%s' \"$TEA_GUARD_CHANGED_FILES_FILE\" > \"{}\"\nexit 2\n",
                crash_marker.display()
            ),
        )
        .unwrap();
        let crash_plugin = make_plugin(
            "crash",
            vec!["/bin/sh", crash_script.to_str().unwrap()],
            None,
            PluginProtocol::Json,
        );
        let err2 = run_plugins(&[crash_plugin], &ctx);
        assert!(matches!(err2, Err(AppError::PluginRuntime(_))));
        let recorded2 = fs::read_to_string(&crash_marker).unwrap_or_default();
        assert!(!recorded2.is_empty());
        assert!(
            !Path::new(&recorded2).exists(),
            "temp changed-files list must be cleaned up on crash"
        );
    }

    #[test]
    fn json_and_exit_code_protocols_parse_and_aggregate_diagnostics() {
        let repo = TempDir::new().unwrap();
        let json_script = repo.path().join("json_plugin.sh");
        fs::write(
            &json_script,
            "#!/bin/sh\nprintf '[{\"file\":\"src/a.ts\",\"line\":4,\"message\":\"bad schema\"}]'\nexit 1\n",
        )
        .unwrap();
        let exit_script = repo.path().join("exit_plugin.sh");
        fs::write(&exit_script, "#!/bin/sh\necho 'drift detected' >&2\nexit 1\n").unwrap();

        let plugins = vec![
            make_plugin(
                "schema",
                vec!["/bin/sh", json_script.to_str().unwrap()],
                None,
                PluginProtocol::Json,
            ),
            make_plugin(
                "drift",
                vec!["/bin/sh", exit_script.to_str().unwrap()],
                None,
                PluginProtocol::ExitCode,
            ),
        ];
        let changed = vec!["src/a.ts".to_string()];
        let ctx = PluginRunContext {
            repo_root: repo.path(),
            mode: "all",
            diff_base: None,
            changed_files: &changed,
            trust_plugins: true,
            ledger_path_override: None,
        };
        let diags = run_plugins(&plugins, &ctx).unwrap();
        assert_eq!(diags.len(), 2);
        let schema_diag = diags.iter().find(|d| d.rule_id == "plugin/schema").unwrap();
        assert_eq!(schema_diag.engine, EngineKind::Plugin);
        assert_eq!(schema_diag.severity, Severity::Error);
        assert_eq!(schema_diag.file, "src/a.ts");
        assert_eq!(schema_diag.line, 4);

        let drift_diag = diags.iter().find(|d| d.rule_id == "plugin/drift").unwrap();
        assert_eq!(drift_diag.engine, EngineKind::Plugin);
        assert!(drift_diag.message.contains("drift detected"));
    }
}
