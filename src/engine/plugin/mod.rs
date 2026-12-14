#[cfg(test)]
mod tests;
mod trust;

pub use trust::{
    canonicalize_plugin_cwd, compute_fingerprint, parse_explicit_plugin_trusts,
    resolve_ledger_path, trust_repo_plugins,
};

use crate::config::{PluginConfig, PluginProtocol};
use crate::model::{normalize_rel_path, AppError, Diagnostic, EngineKind, Severity};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    io::{self, ErrorKind, Read, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use trust::{create_private_file, load_trusted_for_repo, next_temp_id, path_utf8, prepare_plugin, TempFileGuard};

const MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const EXIT_SNIPPET_CHARS: usize = 500;

pub struct PluginRunContext<'a> {
    pub repo_root: &'a Path,
    pub repo_scope_key: Option<&'a str>,
    pub mode: &'a str,
    pub diff_base: Option<&'a str>,
    pub changed_files: &'a [String],
    pub trust_plugins: bool,
    pub explicit_trusted: &'a HashMap<String, HashSet<String>>,
    pub ledger_path_override: Option<&'a Path>,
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

pub fn run_plugins(
    plugins: &[PluginConfig],
    ctx: &PluginRunContext<'_>,
) -> Result<Vec<Diagnostic>, AppError> {
    if plugins.is_empty() {
        return Ok(Vec::new());
    }
    let prepared = plugins
        .iter()
        .map(|p| prepare_plugin(ctx.repo_root, p).map(|(r, c, fp)| (p, r, c, fp)))
        .collect::<Result<Vec<_>, _>>()?;
    let trusted: HashSet<String> = if ctx.trust_plugins {
        HashSet::new()
    } else {
        let key = match ctx.repo_scope_key {
            Some(k) if !k.is_empty() => k,
            _ => path_utf8(&prepared[0].1, "repo root")?,
        };
        load_trusted_for_repo(key, ctx.ledger_path_override)
    };

    let mut diags = Vec::new();
    for (plugin, root, cwd, fp) in prepared {
        let explicitly_allowed = ctx
            .explicit_trusted
            .get(&plugin.id)
            .is_some_and(|fps| fps.contains(&fp));
        if !ctx.trust_plugins && !explicitly_allowed && !trusted.contains(&fp) {
            diags.push(
                Diagnostic::new(
                    "plugin/untrusted",
                    EngineKind::Plugin,
                    Severity::Error,
                    "tea-guard.yaml",
                    0,
                    format!(
                        "external plugin '{}' is not trusted for this repository",
                        plugin.id
                    ),
                )
                .with_why(format!(
                    "plugin '{}' requires explicit trust (fingerprint: {}).",
                    plugin.id, fp
                ))
                .with_hint(format!(
                    "Run `tea-guard trust` locally, or pass `--trust-plugin {}={}` in CI.",
                    plugin.id, fp
                ))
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
        let path = dir.join(format!("tea-guard-changed-{pid}-{}.txt", next_temp_id()));
        match create_private_file(&path) {
            Ok(mut file) => {
                let guard = TempFileGuard(Some(path));
                if !changed_files.is_empty() {
                    let body = format!("{}\n", changed_files.join("\n"));
                    file.write_all(body.as_bytes())
                        .map_err(|e| AppError::PluginRuntime(format!("write temp: {e}")))?;
                }
                return Ok(guard);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(AppError::PluginRuntime(format!("create temp file: {e}"))),
        }
    }
    Err(AppError::PluginRuntime(
        "failed to allocate temp file for changed files".into(),
    ))
}

fn spawn_reader(
    mut reader: impl Read + Send + 'static,
    limit: usize,
    exceeded: Option<Arc<AtomicBool>>,
) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
        loop {
            let n = reader.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > limit {
                if let Some(flag) = &exceeded {
                    flag.store(true, Ordering::Release);
                    return Ok(buf);
                }
                let drop_len = (buf.len() + n).saturating_sub(limit).min(buf.len());
                buf.drain(..drop_len);
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok(buf)
    })
}

fn join_reader(
    handle: thread::JoinHandle<io::Result<Vec<u8>>>,
    id: &str,
    name: &str,
) -> Result<Vec<u8>, AppError> {
    handle
        .join()
        .map_err(|_| AppError::PluginRuntime(format!("plugin '{id}' {name} reader panicked")))?
        .map_err(|e| AppError::PluginRuntime(format!("plugin '{id}' {name} read error: {e}")))
}

fn wait_with_timeout(
    child: &mut Child,
    plugin: &PluginConfig,
    exceeded: &AtomicBool,
) -> Result<ExitStatus, AppError> {
    let (timeout, start) = (Duration::from_millis(plugin.timeout_ms), Instant::now());
    let kill = |c: &mut Child, msg: String| {
        let _ = c.kill();
        let _ = c.wait();
        Err(AppError::PluginRuntime(msg))
    };
    loop {
        if exceeded.load(Ordering::Acquire) {
            return kill(
                child,
                format!(
                    "plugin '{}' stdout exceeded {MAX_STDOUT_BYTES} bytes",
                    plugin.id
                ),
            );
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if start.elapsed() >= timeout => {
                return kill(
                    child,
                    format!(
                        "plugin '{}' timed out after {}ms",
                        plugin.id, plugin.timeout_ms
                    ),
                )
            }
            Ok(None) => thread::sleep(Duration::from_millis(10).min(timeout.saturating_sub(start.elapsed()))),
            Err(e) => {
                return kill(
                    child,
                    format!("failed waiting on plugin '{}': {e}", plugin.id),
                )
            }
        }
    }
}

fn execute_plugin(
    plugin: &PluginConfig,
    root: &Path,
    cwd: &Path,
    ctx: &PluginRunContext<'_>,
) -> Result<Vec<Diagnostic>, AppError> {
    let changed_guard = write_changed_files_temp(ctx.changed_files)?;
    let mut child = Command::new(&plugin.argv[0])
        .args(&plugin.argv[1..])
        .current_dir(cwd)
        .env("TEA_GUARD_REPO_ROOT", root)
        .env("TEA_GUARD_MODE", ctx.mode)
        .env("TEA_GUARD_DIFF_BASE", ctx.diff_base.unwrap_or(""))
        .env(
            "TEA_GUARD_CHANGED_FILES_FILE",
            changed_guard.0.as_deref().unwrap_or(Path::new("")),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::PluginRuntime(format!("failed to spawn plugin '{}': {e}", plugin.id)))?;

    let exceeded = Arc::new(AtomicBool::new(false));
    let out_h = spawn_reader(
        child.stdout.take().unwrap(),
        MAX_STDOUT_BYTES,
        Some(Arc::clone(&exceeded)),
    );
    let err_h = spawn_reader(child.stderr.take().unwrap(), MAX_STDERR_BYTES, None);
    let status = wait_with_timeout(&mut child, plugin, &exceeded)?;
    let (stdout, stderr) = (
        join_reader(out_h, &plugin.id, "stdout")?,
        join_reader(err_h, &plugin.id, "stderr")?,
    );
    if exceeded.load(Ordering::Acquire) {
        return Err(AppError::PluginRuntime(format!(
            "plugin '{}' stdout exceeded {MAX_STDOUT_BYTES} bytes",
            plugin.id
        )));
    }
    parse_plugin_output(plugin, status, &stdout, &stderr)
}

fn parse_plugin_output(
    plugin: &PluginConfig,
    status: ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<Vec<Diagnostic>, AppError> {
    if plugin.protocol == PluginProtocol::Json {
        return parse_json_output(plugin, status, stdout);
    }
    if status.success() {
        return Ok(Vec::new());
    }
    let (err_s, out_s) = (
        String::from_utf8_lossy(stderr),
        String::from_utf8_lossy(stdout),
    );
    let raw = if !err_s.trim().is_empty() {
        err_s.trim()
    } else {
        out_s.trim()
    };
    let count = raw.chars().count();
    let snippet = if count <= EXIT_SNIPPET_CHARS {
        raw.to_string()
    } else {
        format!(
            "...{}",
            raw.chars()
                .skip(count - EXIT_SNIPPET_CHARS)
                .collect::<String>()
        )
    };
    let code = status
        .code()
        .map_or_else(|| "signal".into(), |c| format!("exit code {c}"));
    let msg = if snippet.is_empty() {
        format!("plugin '{}' failed ({code})", plugin.id)
    } else {
        format!("plugin '{}' failed ({code}): {snippet}", plugin.id)
    };
    Ok(vec![Diagnostic::new(
        format!("plugin/{}", plugin.id),
        EngineKind::Plugin,
        Severity::Error,
        "tea-guard.yaml",
        0,
        msg,
    )])
}

fn parse_json_output(
    plugin: &PluginConfig,
    status: ExitStatus,
    stdout: &[u8],
) -> Result<Vec<Diagnostic>, AppError> {
    match status.code() {
        Some(0 | 1) => {}
        Some(c) => {
            return Err(AppError::PluginRuntime(format!(
                "json plugin '{}' exited with code {c}",
                plugin.id
            )))
        }
        None => {
            return Err(AppError::PluginRuntime(format!(
                "json plugin '{}' terminated by signal",
                plugin.id
            )))
        }
    }
    let text = std::str::from_utf8(stdout).map_err(|e| {
        AppError::PluginRuntime(format!("json plugin '{}' non-UTF-8: {e}", plugin.id))
    })?;
    let raw: Vec<RawPluginDiagnostic> = serde_json::from_str(text).map_err(|e| {
        AppError::PluginRuntime(format!("json plugin '{}' invalid JSON: {e}", plugin.id))
    })?;
    let default_rule = format!("plugin/{}", plugin.id);
    raw.into_iter()
        .map(|item| {
            let norm_file = normalize_rel_path(item.file.trim());
            if norm_file.is_empty() || item.message.trim().is_empty() {
                return Err(AppError::PluginRuntime(format!(
                    "json plugin '{}' diagnostic missing file or message",
                    plugin.id
                )));
            }
            let rule_id = item
                .rule_id
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| default_rule.clone());
            let mut d = Diagnostic::new(
                rule_id,
                EngineKind::Plugin,
                item.severity.unwrap_or(Severity::Error),
                norm_file,
                item.line,
                item.message,
            );
            if let Some(why) = item.why {
                d = d.with_why(why);
            }
            if let Some(hint) = item.hint {
                d = d.with_hint(hint);
            }
            Ok(d)
        })
        .collect()
}
