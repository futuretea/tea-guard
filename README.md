# tea-guard

[![CI](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml/badge.svg)](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml)
[![npm version](https://img.shields.io/npm/v/%40futuretea%2Ftea-guard)](https://www.npmjs.com/package/@futuretea/tea-guard)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

**English** | [简体中文](README.zh-CN.md)

Cross-language, single-binary repository entropy control and architecture gate CLI written in Rust.

`tea-guard` enforces deterministic architectural boundaries, directory structure hygiene, doc/skill path drift checks, diff-mode co-change sync contracts, diff-aware size ratchets, high-confidence AST/regex rules, read-only anti-bloat Git entropy radar, and an opt-in external plugin protocol across **TypeScript/JavaScript**, **Go**, **Python**, **Rust**, **Java**, **Kotlin**, **Scala**, **Swift**, **PHP**, **Ruby**, **C#**, **C/C++**, and **Lua** — with **zero target language runtime dependencies** (no `node`, `tsc`, `go`, `python`, `cargo`, `javac`, `kotlinc`, `swiftc`, `php`, `ruby`, `dotnet`, `clang`, or `lua` required).

## Why tea-guard?

In fast-moving and AI-assisted repositories, prose rules (`AGENTS.md`, `REVIEW.md`) are easily forgotten under context pressure, while hand-written custom lint scripts become fragile and language-locked. `tea-guard` complements your native language linters (`tsc`, `golangci-lint`, `ruff`, `clippy`) by enforcing **repository-level structural invariants** in one declarative `tea-guard.yaml` — fast enough to run on every edit, incremental by default so legacy codebases can adopt it immediately without a big-bang rewrite. See [docs/why-entropy-control.md](docs/why-entropy-control.md) for the full design rationale.

## Core Guarantees

1. **Zero external runtime for built-in engines**: `graph`, `structure`, `docs`, `co_change`, `openapi`, `sql`, `class`, `size`, `pattern`, and `radar` run purely via embedded Tree-sitter grammars, static parsers (`sqlparser`, `ristretto_classfile`), and local filesystem/Git metadata.
2. **Fail-closed external plugin trust**: External commands declared in `tea-guard.yaml` are never executed silently. They require explicit local authorization (`tea-guard trust`), pinned CI allowlisting (`--trust-plugin <id>=<sha256>` / `TEA_GUARD_TRUSTED_PLUGINS`), or unconditional opt-in (`--trust-plugins`).
3. **Zero-config defaults**: Running `tea-guard check` in any repository without `tea-guard.yaml` enables built-in diff-aware ratchets, new-cycle detection, and high-confidence test/code smell presets.
4. **Conservative on static blind spots**: Dynamic imports, unresolved internal wildcard imports, and Go dot-imports never cause false-positive failures in `check`; they are tracked in `--verbose` and `report` (external JVM wildcard imports emit external edges so `forbid_imports` cannot be bypassed).

## Install

### npm / pnpm (Recommended for JS/TS repos & quick tryout)

Prebuilt native binaries are distributed via platform-specific `optionalDependencies` with **zero `postinstall` scripts**:

```bash
# Run directly without installing
npx @futuretea/tea-guard check

# Or add as a version-locked devDependency
pnpm add -D @futuretea/tea-guard
pnpm exec tea-guard check
```

Supported prebuilt platforms: `darwin-arm64`, `darwin-x64`, `linux-x64-gnu`, `linux-arm64-gnu`, `win32-x64-msvc`.

### GitHub Releases (Zero Node.js required — Go / Python / CI containers)

Download the prebuilt archive and verify `SHA256SUMS.txt` from [GitHub Releases](https://github.com/futuretea/tea-guard/releases).

### From Source (Cargo)

```bash
cargo install --git https://github.com/futuretea/tea-guard
# or from a local checkout:
cargo install --path .
```

### AI Agent Skill

This repository ships a standalone Agent Skill at [skills/tea-guard/SKILL.md](skills/tea-guard/SKILL.md) so AI coding agents use `--format agent`, respect fail-closed plugin trust and locked policies, and verify custom rules with `tea-guard test`:

```bash
npx skills add futuretea/tea-guard
```

## Quick Start

```bash
# Run diff-aware check against HEAD (zero-config supported)
tea-guard check

# Run full-repository check with compact agent-friendly output
tea-guard check --all --format agent

# Generate a starter tea-guard.yaml (auto-detects languages, tests, docs, SQL migrations, OpenAPI)
tea-guard init

# Run read-only entropy report (always exits 0 when config is valid)
tea-guard report --format human

# Run pure-static pass/fail self-verification fixtures for configured rules
tea-guard test

# Authorize configured external plugins for the current repository
tea-guard trust
```

Example `tea-guard check --format agent` output:

```text
ERROR graph/layer/app-layers src/core/order.ts:4 | Layer 'core' in 'app-layers' cannot import layer 'api' ('src/api/http.ts')
  hint: Only targets listed in 'core.can_import' are allowed
SUMMARY mode=diff scanned=184 errors=1 warnings=0 suppressed=0 unresolved=0 exit=1
```

## Example `tea-guard.yaml`

```yaml
version: 1

graph:
  layer_stacks:
    - name: app-layers
      scope: "src/**"
      layers:
        - name: core
          paths: ["src/core/**"]
          can_import: ["core"]
        - name: service
          paths: ["src/services/**"]
          can_import: ["core", "service"]
        - name: api
          paths: ["src/api/**"]
  isolate:
    - name: feature-isolation
      pattern: "src/features/*/**"
      allow_shared: ["src/features/_shared/**"]
  no_cycles:
    - name: acyclic-dirs
      paths: ["src/**"]
      granularity: dir

structure:
  paths: ["src/**"]
  forbid_dir_names: ["utils", "common", "misc"]
  max_files_per_dir: 15
  max_depth: 5

docs:
  paths: ["README.md", "AGENTS.md", "docs/**/*.md"]

co_change:
  - id: schema-migration-sync
    when: ["src/db/schema/**"]
    require: ["migrations/**"]
    message: "Database schema changed without adding a migration."

size:
  max_file_lines: 600
  max_func_lines: 80
  max_cyclomatic: 15
  exclude_tests: true
```

## CLI Subcommands & Exit Codes

| Command | Purpose |
|---------|---------|
| `tea-guard check [--diff <rev\|base...> \| --all] [--scope <path\|glob>] [--files <path>...] [--write-baseline \| --prune-baseline] [--format human\|agent\|json\|github\|sarif] [--trust-plugin <id>=<sha256>] [--trust-plugins] [--verbose]` | Enforce rules. Defaults to `--diff HEAD` in Git repos with commits (supports merge-base `--diff <base>...` / `<base>...HEAD`); falls back to `--all` with a note if no Git commits exist. `--scope` keeps full-repo graph context while filtering diagnostics to target paths/globs; `--files` runs fast file-local checks (`size`, `pattern`, `docs`) ideal for hooks; `--prune-baseline` strictly removes fixed/duplicate entries without adding new violations. |
| `tea-guard test [--fixtures <dir>] [--rule <rule_id>] [--scan-repo] [--sample-limit <n>] [--format human\|agent\|json]` | Run pure-static, in-process `pass/` and `fail/` self-verification fixture suites against configured rules and baselines (never executes external plugins). Use `--rule` to run selected rule cases and `--scan-repo` to report existing repo violation counts and samples. |
| `tea-guard report [--scope <path\|glob>] [--format human\|agent\|json\|html] [-o <path>] [--open] [--exclude-tests] [--verbose]` | Read-only entropy radar (hotspots, directory fix-streak alerts, file growth, directory structure topology, directory fan-in/fan-out and cycle clusters, comment TODO/FIXME/HACK/XXX aggregation, baseline debt counts, zombie rules, orphan modules, stale ignores/overrides, ignores, unresolved imports). `--format html` emits a self-contained offline layered thermal architecture scan (use `--open` to launch in the default browser or `-o <path>` to save). Never executes external plugins. |
| `tea-guard trust` | Record SHA-256 trust fingerprints for the current repository's configured plugins in the user trust ledger (`0600` atomic JSON, outside the repo). |
| `tea-guard init [--force] [--minimal]` | Auto-detect the repository (languages, tests, docs, TSX views, SQL migrations & dialect, OpenAPI 3.x specs) and write a ready-to-pass `tea-guard.yaml` (or static template with `--minimal`). Fails with exit code `2` if `tea-guard.yaml` already exists unless `--force` is passed. |

| Exit Code | Meaning |
|-----------|---------|
| `0` | Clean check (no `error` diagnostics), or valid `report` / `trust` / `init`. |
| `1` | One or more `error` diagnostics (including untrusted plugins `plugin/untrusted` or malformed `meta/invalid-ignore`). |
| `2` | Configuration error, invalid YAML/glob/regex/Tree-sitter query, invalid `--diff` ref, plugin `cwd` escape, plugin timeout, or broken plugin JSON protocol. |

## Configuration Reference (`tea-guard.yaml`)

> **Pre-v1.0 Notice**: Configuration schema (`version: 1`) may evolve before v1.0 based on real-world feedback; compatibility locks at v1.0.

`tea-guard` discovers `tea-guard.yaml`, then `.tea-guard.yaml`, or falls back to built-in defaults (`extends_defaults: true`).

- `extends_defaults`: `true` (default) inherits built-in `size` (600/80/15/+30/+10), diff-scoped `graph/no-cycles`, and `pattern.presets` (`no-bare-to-throw`, `no-empty-catch`, `no-only-tests`).
- `extends`: offline repository-confined config inheritance (string path or `{ path, sha256 }` with single-read integrity verification, cycle/depth/node-count guards, diamond deduplication, and deterministic `config_digest` in JSON output).
- `locked`: tamper-resistant governance policy (`rules`, `forbid_inline_ignore`, `forbid_baseline`, `forbid_global_exclude`) enforced across all locked ancestors regardless of multi-parent ordering — blocking child `disable`, rule overrides, severity downgrades, threshold/guard relaxations, override-precedence shadowing, and runtime suppression (`meta/locked-ignore`, `meta/locked-baseline`).
- `baseline`: governed external baseline file (`path`, `fail_on_stale`, `require_reason`, `require_owner`) keyed by deterministic, line-independent diagnostic fingerprints (`tg1:<24hex>`) — ideal for JSON OpenAPI specs and immutable SQL migrations; refreshed via `--write-baseline` or strictly shrunk via `--prune-baseline` while preserving existing `reason`/`owner` annotations.
- `governance`: anti-fake-green settings (`on_empty_rule: off | warn | error` to catch rules matching 0 repository files, and optional `fixtures_dir` for `tea-guard test`).
- `disable`: list of preset names or rule IDs to disable (e.g. `no-bare-to-throw`, `size`, `graph/no-cycles`).
- `primitives`: declarative single-entry safe primitive locks (`name`, `entry`, `scope`, `exclude`, `forbid_imports` / `symbols` / `transitive`, `forbid_pattern` or `forbid_query` + `language`, `hint`) that auto-exclude `entry`, generate remediation hints pointing to `entry`, and fail check if `entry` matches 0 repository files.
- `graph`: `no_relative_parent`, multi-scope `layer_stacks` (`scope`, `exclude`, `allow_same_layer`, `can_import`), `isolate` (`exclude`, `allow_shared`), `no_cycles` (`granularity: file | dir`, `exclude`), `forbid_imports` (`except_from`, `symbols`, `ignore_type_only`, `transitive: true`).
- `structure`: `paths`, `exclude`, `forbid_dir_names`, `forbid_paths` (retired path tombstones), `max_files_per_dir`, `max_subdirs_per_dir`, `max_depth`, and per-directory `overrides`.
- `docs`: opt-in broken repository path link checker (`paths`, `exclude`, `roots`, `ignore_patterns`) across `README.md`, `REVIEW.md`, `AGENTS.md`, `docs/**/*.md`, and project skills; runs in both `--diff` and `--all` modes, skipping fenced code blocks and non-root prose tokens.
- `co_change`: diff-mode cross-file sync contracts (`id`, `when`, `exclude`, optional `when_matching` regex on added/modified/removed diff lines, `require`, `require_all`) to keep derived artifacts, manifests, or migrations in sync when source files change or are deleted.
- `openapi`: opt-in pure-static OpenAPI 3.0/3.1 (YAML/JSON) contract gate (`paths`, `exclude`, multi-group `groups`, `route_prefixes`, `require_operation_id`, `allowed_tags`, `require_security`, `forbid_route_overlap`, `require_explicit_response_fields`, `require_enum_parameters`, `require_response_envelope`, `forbid_remote_refs`) with confined local `$ref` resolution and cycle detection.
- `sql`: opt-in pure-static SQL DDL & migration contract gate (`preset`: `safe` [deterministic static bug checks] | `recommended` [dialect-aware engineering guardrails] with per-flag override, `dialect`: `generic` | `postgresql` | `mysql` | `sqlite`, `paths`, `exclude`, statement guards `forbid_destructive_ddl`, `forbid_unqualified_dml`, `require_if_not_exists`, schema invariants `require_primary_key`, `require_explicit_nullability`, `require_table_comment`, `require_column_comment`, `required_indexes` with `unique`, `leading_only`, and partial `where_clause`, relation/index/tenant integrity `check_foreign_key_integrity`, `require_foreign_key_index`, `forbid_cascade_delete`, `forbid_redundant_indexes`, `forbid_fk_cycles`, `forbid_check_constraints`, `forbid_composite_foreign_keys`, `forbid_foreign_keys_on` (table names or `"*"`), `multi_tenant`, migration discipline `forbid_modify_existing_migrations`, `forbid_duplicate_migration_versions`, dialect-aware online-DDL & type guards `check_transaction_safety`, `require_concurrent_index` [`CREATE INDEX` only; `sqlparser 0.64` does not parse `DROP INDEX CONCURRENTLY`], `require_lock_timeout`, `require_not_valid_constraints`, `forbid_table_rewrite_ddl`, `require_utf8mb4`, `require_strict_tables`, `forbid_float_types`, `require_timestamptz`, and static AST `schema_snapshot` drift detection); replays DDL in path order with zero live database connection and fails fast on dialect-mismatched flags.
- `class`: opt-in pure-Rust JVM `.class` bytecode architecture gate (`classes_dirs` with Maven/Gradle auto-discovery, `require_bytecode`, `packages`, `exclude_packages`, `exclude_tests`, `severity`, built-in guards `forbid_reflection` / `forbid_field_injection` / `forbid_package_cycles`, and ArchUnit-style `rules` with `select` + `must` / `forbid` over package globs `*`/`**`, class regex, modifiers, annotations, transitive `extend`/`implement`, bytecode dependencies `depend_on`/`depend_on_annotated`, and `call_methods`). Parses compiled `.class` artifacts in-process with zero JVM runtime, maps diagnostics back to `.java`/`.kt`/`.scala` source lines via `SourceFile` + `LineNumberTable`, and warns/skips locally on missing or stale `.class` while escalating to `error` in CI, `require_bytecode: true`, or `governance.on_empty_rule: error`.
- `size`: four-state diff ratchet with optional dual warning/error thresholds (`exclude_tests`, `warn_file_lines`, `max_file_lines`, `warn_func_lines`, `max_func_lines`, `warn_cyclomatic`, `max_cyclomatic`, `legacy_growth_limit`, `legacy_func_growth_limit`, `exclude`, and per-path `overrides`).
- `languages`: monorepo multi-`tsconfig.json` nearest-ancestor auto-discovery (or explicit `languages.typescript.tsconfig`), Go `go.work`/`go.mod` with confined local `replace` resolution, Python `source_roots`, Rust crate resolution, shared JVM (`java`/`kotlin`/`scala`) auto-inferred/configured `source_roots` with cross-language resolution, external wildcard edges, high-confidence inline FQN annotations/types/expressions (guarded against local variable shadowing), and unambiguous same-package Java class references (use the `class` engine for compiled bytecode/reflection/transitive-hierarchy checks), Swift SPM/module auto-discovery (`languages.swift.module_roots`), PHP `composer.json` PSR-4 + namespace indexing (`languages.php.source_roots`), Ruby `require`/`require_relative` (`languages.ruby.source_roots`), C# namespace/type indexing, C/C++ `#include` resolution (`languages.c.include_dirs` / `languages.cpp.include_dirs`), and Lua `require` resolution (`languages.lua.source_roots`).
- `pattern`: built-in `presets` (default `no-bare-to-throw`, `no-empty-catch`, `no-only-tests`; opt-in `no-bare-todo` across all parsed languages) and custom `rules` (`regex` with optional `mask_comments_and_strings: true` CST masking and linear-time `multiline: true`, or Tree-sitter `query` + `language`), diff-hunk scoped in `--diff` mode with multi-line span and pure-deletion-in-block detection.
- `radar`: `window_days`, `max_commits`, `dir_depth`, `fix_streak_threshold`, `top_hotspots`, `orphan_exclude`, `top_orphans`, `cross_domain_fix_threshold`, `top_cross_domain_fixes`, `bypass_min_wrapper_callers`, `bypass_ignore`, `top_bypasses`, `top_dirs`, `top_todos` (surfaces directory structure topology, directory fan-in/fan-out and cycle clusters, comment TODO/FIXME/HACK/XXX aggregation, baseline counts, zero-in-degree `ORPHAN` modules, unused `STALE_IGNORE` directives, redundant `STALE_OVERRIDE` entries, multi-domain `CROSS_DOMAIN_FIX` clusters, and external dependency `BYPASS` candidates).

## Inline Suppression (`tea-guard:ignore`)

Every suppression **must** specify both a rule ID and a reason after `--`:

```ts
// tea-guard:ignore size/file-lines -- generated client file (header comment before first code line binds to file-level diagnostics)

// tea-guard:ignore graph/layer/server -- intentional adapter bridge (standalone comment binds to the next line)
import { bridge } from "@/server/bridge";

expect(() => run()).toThrow(); // tea-guard:ignore pattern/no-bare-to-throw -- inline comment binds to the same line
```

- Missing `rule_id` or `-- <reason>` emits an unsuppressible `meta/invalid-ignore` error.
- Security/integrity rules `plugin/untrusted` and `meta/invalid-ignore` can **never** be suppressed.

## External Plugin Protocol v1

Plugins execute directly via `argv` array (never `sh -c`) after passing trust verification.

```yaml
plugins:
  - id: schema-policy
    argv: ["pnpm", "exec", "vitest", "run", "src/db/schema.spec.ts"]
    cwd: "."
    protocol: exit-code # or "json"
    timeout_ms: 30000   # max 300000
```

### Trust Ledger & Fingerprinting
- Ledger path resolution: `TEA_GUARD_CONFIG_DIR/trusted.json` > `XDG_CONFIG_HOME/tea-guard/trusted.json` > `~/.config/tea-guard/trusted.json`.
- Content fingerprints hash `("v2", id, argv, rel_cwd, protocol)` with SHA-256 so the same plugin definition yields the same 64-char hex digest across checkouts, `git worktree`s, and CI runners. Any change to `id`, `argv`, `cwd`, or `protocol` invalidates trust.
- Local ledger entries are scoped by the repository's canonical Git common directory (sharing trust across linked `git worktree`s while preventing cross-repo replay) or canonical repo root outside Git.
- For ephemeral PR CI, pin exact plugin digests via `--trust-plugin <id>=<sha256>` (repeatable) or `TEA_GUARD_TRUSTED_PLUGINS` (comma/newline separated) rather than unconditional `--trust-plugins`. `tea-guard trust` prints ready-to-copy `<id>=<sha256>` entries.
- `cwd` is canonicalized and strictly confined within `canonical_repo_root` (escapes via `..` or symlinks exit with code `2`).

### Environment Contract Passed to Plugins

| Variable | `--diff <rev>` mode | `--all` mode |
|----------|---------------------|--------------|
| `TEA_GUARD_REPO_ROOT` | Canonical absolute path to repository root | Same |
| `TEA_GUARD_MODE` | `diff` | `all` |
| `TEA_GUARD_DIFF_BASE` | Resolved diff base ref (e.g. `HEAD`) | Empty string (`""`) |
| `TEA_GUARD_CHANGED_FILES_FILE` | Temp file with `\n`-separated changed repo-relative POSIX paths (deleted on exit/timeout) | Temp file with `\n`-separated all scanned repo-relative POSIX paths (deleted on exit/timeout) |

### Output Protocols
- **`exit-code`**: Exit `0` passes; non-zero emits a `plugin/<id>` error diagnostic with stderr/stdout tail summary. Spawn failure or timeout exits `2`.
- **`json`**: Exit `0` or `1` with stdout containing a JSON array of diagnostics (`file` and `message` required; optional `line`, `severity` default `error`, `rule_id` default `plugin/<id>`, `why`, `hint`; `4 MiB` stdout cap). Exit `>= 2`, invalid JSON, spawn failure, or timeout exits `2`.

## Releasing (Maintainers)

1. Bump `version` identically in both `Cargo.toml` and `npm/tea-guard/package.json` (including `optionalDependencies`).
2. Configure the `NPM_TOKEN` repository secret on GitHub (with publish access to the `@futuretea` scope).
3. Push a matching tag (e.g. `git tag vX.Y.Z && git push origin vX.Y.Z`) to trigger `.github/workflows/release.yml`, which builds all 5 platform binaries, creates the GitHub Release with `SHA256SUMS.txt`, and publishes the platform packages followed by `@futuretea/tea-guard` with npm provenance on public repositories.

## Contributing, Security & License

- **Changelog**: See [CHANGELOG.md](CHANGELOG.md).
- **Contributing**: See [CONTRIBUTING.md](CONTRIBUTING.md) for local build, test, and architecture guidelines.
- **Security**: See [SECURITY.md](SECURITY.md) for the plugin trust model and vulnerability reporting.
- **License**: [Apache-2.0](LICENSE) © 2026 futuretea.
