# Security Policy

## Security Model

`tea-guard` is designed to be safe to run on untrusted or third-party repositories by default:

1. **Zero code execution for built-in engines**: `graph`, `structure`, `docs`, `co_change`, `sync`, `openapi`, `sql`, `class`, `size`, `clones`, `pattern`, and `radar` perform static analysis using embedded Tree-sitter grammars, static parsers (`sqlparser`, `ristretto_classfile`), and local filesystem/Git metadata only. They never invoke target language runtimes (`node`, `tsc`, `go`, `python`, `cargo`, `javac`, `kotlinc`, `swiftc`, `php`, `ruby`, `dotnet`, `clang`, `lua`) or arbitrary shell scripts.
2. **Plugin-free `report`, `rules`, and `test` commands**: Neither `tea-guard report`, `tea-guard rules`, nor `tea-guard test` ever executes configured external plugins. When `tea-guard report --format html --open` is explicitly requested, it emits a self-contained zero-URL HTML file (creating a `0o600` private temp file if `-o` is omitted) and launches the OS browser opener (`open` / `xdg-open` / `rundll32.exe`) directly without shell invocation.
3. **Fail-closed external plugin trust**: External commands declared under `plugins` in `tea-guard.yaml` are never executed without explicit authorization (`tea-guard trust`, `--trust-plugin <id>=<sha256>`, `TEA_GUARD_TRUSTED_PLUGINS`, or unconditional `--trust-plugins`).
   - Content fingerprints hash `("v2", id, argv, rel_cwd, protocol)` with SHA-256 so fingerprints are deterministic across checkouts and CI runners while immediately invalidating on any change to `id`, `argv`, `cwd`, or `protocol`.
   - Local trust entries are stored outside the repository in a `0600` user ledger (`trusted.json`) keyed by the canonical Git common directory (sharing trust across linked `git worktree`s while blocking cross-repo config replay) or canonical repository root outside Git.
   - Untrusted PR CI pipelines should pin exact digests with `--trust-plugin <id>=<sha256>` or `TEA_GUARD_TRUSTED_PLUGINS` instead of `--trust-plugins` so a pull request modifying `tea-guard.yaml` cannot inject arbitrary commands.
   - Plugins execute directly via `argv` array (never `sh -c`), and `cwd` is canonicalized and strictly confined within `canonical_repo_root` (escaping via `..` or symlinks fails with exit code `2`).
4. **Unsuppressible security, governance, and strict-bytecode rules**: The following diagnostics can never be silenced via inline `tea-guard:ignore` comments, external baselines, or `--fail-on none` (error-level unsuppressible diagnostics always exit `1`):
   - Plugin & directive integrity: `plugin/untrusted`, `meta/invalid-ignore`.
   - Governance & baseline integrity: `meta/locked-ignore`, `meta/locked-baseline`, `meta/baseline-duplicate`, `meta/baseline-metadata`, `error`-level `meta/baseline-stale` (when `baseline.fail_on_stale: true`), `error`-level `meta/empty-rule-match` (when `governance.on_empty_rule: error`), and `error`-level `meta/stale-ignore` / `meta/stale-override` (when `governance.on_stale_ignore: error` / `on_stale_override: error`).
   - Strict JVM bytecode mode (`CI=true|1`, `class.require_bytecode: true`, or `governance.on_empty_rule: error`): `class/missing-bytecode`, `class/stale-bytecode`, and `class/invalid-classfile`.
5. **Confined path resolution & tamper-resistant governance**: All repository-relative path references are canonicalized and confined inside `canonical_repo_root` (rejecting `..`, absolute paths, and escaping symlinks), including `extends` chains (with optional single-read `sha256` verification, cycle/depth/node limits, and `config_digest`), `baseline.path`, `governance.fixtures_dir` (all symlinks rejected), Go local `replace` targets, `docs` path checks, `openapi` local `$ref`, `sql.schema_snapshot`, `class.classes_dirs`, and `check --files`. `locked` policies are enforced monotonically across all locked ancestors regardless of multi-parent ordering.

## Optional skill scripts

The Go and TypeScript mutation runners execute project code. Installing the
skill and running static checks never invoke them. Review the skill source
and target first. Use a separate authorized job without credentials, production
data or network access during tests. A fresh copy of the code provides no
sandbox. Keep reports outside the target and verify them using a digest
recorded by the trusted job before reusing their results.

## Supported Versions

Security fixes are applied to the latest `0.x` minor release on `main`.

## Reporting a Vulnerability

Please **do not** open public GitHub Issues for suspected security vulnerabilities (such as plugin trust bypasses, `cwd` confinement escapes, path traversal, or arbitrary command execution).

Instead, report vulnerabilities privately through [GitHub Security Advisories](https://github.com/futuretea/tea-guard/security/advisories/new) with:

- Affected `tea-guard --version` and OS/architecture
- Minimal `tea-guard.yaml` or repository layout reproducing the issue
- Observed behavior vs expected security boundary

We aim to acknowledge reports within 72 hours and coordinate a fix and disclosure timeline.
