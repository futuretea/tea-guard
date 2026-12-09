# Security Policy

## Security Model

`tea-guard` is designed to be safe to run on untrusted or third-party repositories by default:

1. **Zero code execution for built-in engines**: `graph`, `structure`, `docs`, `co_change`, `size`, `pattern`, and `radar` perform static analysis using embedded Tree-sitter grammars and local filesystem/Git metadata only. They never invoke `node`, `go`, `python`, `cargo`, or arbitrary shell scripts.
2. **Read-only `report` command**: `tea-guard report` never executes configured external plugins.
3. **Fail-closed external plugin trust**: External commands declared under `plugins` in `tea-guard.yaml` are never executed without explicit authorization (`tea-guard trust` or `--trust-plugins`).
   - Trust fingerprints hash `(canonical_repo_root, id, argv, canonical_cwd, protocol)` with SHA-256 and are stored outside the repository in a `0600` user ledger (`trusted.json`).
   - Modifying `id`, `argv`, `cwd`, or `protocol`, or copying a config into another repository invalidates trust.
   - Plugins execute directly via `argv` array (never `sh -c`), and `cwd` is canonicalized and strictly confined within `canonical_repo_root` (escaping via `..` or symlinks fails with exit code `2`).
4. **Unsuppressible integrity rules**: `plugin/untrusted` and `meta/invalid-ignore` cannot be suppressed via inline `tea-guard:ignore` comments.
5. **Confined path resolution**: Local Go `replace` targets and documentation path checks are canonicalized and confined inside the repository root.

## Supported Versions

Security fixes are applied to the latest `0.x` minor release on `main`.

## Reporting a Vulnerability

Please **do not** open public GitHub Issues for suspected security vulnerabilities (such as plugin trust bypasses, `cwd` confinement escapes, path traversal, or arbitrary command execution).

Instead, report vulnerabilities privately through [GitHub Security Advisories](https://github.com/futuretea/tea-guard/security/advisories/new) with:

- Affected `tea-guard --version` and OS/architecture
- Minimal `tea-guard.yaml` or repository layout reproducing the issue
- Observed behavior vs expected security boundary

We aim to acknowledge reports within 72 hours and coordinate a fix and disclosure timeline.
