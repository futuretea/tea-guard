# tea-guard

[![CI](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml/badge.svg)](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml)
[![npm version](https://img.shields.io/npm/v/%40futuretea%2Ftea-guard)](https://www.npmjs.com/package/@futuretea/tea-guard)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

**English** | [简体中文](README.zh-CN.md)

Cross-language, single-binary repository entropy control and architecture gate CLI written in Rust.

`tea-guard` enforces deterministic architectural boundaries, directory structure hygiene, doc/skill path drift checks, diff-mode co-change sync contracts, static OpenAPI/SQL/JVM `.class` bytecode contract gates, diff-aware size ratchets, high-confidence AST/regex rules, tamper-resistant governance (`extends`/`locked`/`baseline`), read-only Git entropy radar, and an opt-in external plugin protocol. It supports **TypeScript/JavaScript**, **Go**, **Python**, **Rust**, **Java**, **Kotlin**, **Scala**, **Swift**, **PHP**, **Ruby**, **C#**, **C/C++**, and **Lua** with **zero target language runtime dependencies** (no `node`, `tsc`, `go`, `python`, `cargo`, `javac`, `kotlinc`, `swiftc`, `php`, `ruby`, `dotnet`, `clang`, or `lua` required).

## Why tea-guard?

In fast-moving and AI-assisted repositories, prose rules (`AGENTS.md`, `REVIEW.md`) are easily forgotten under context pressure, while hand-written custom lint scripts become fragile and language-locked. `tea-guard` complements your native language linters (`tsc`, `golangci-lint`, `ruff`, `clippy`) by enforcing **repository-level structural invariants** in one declarative `tea-guard.yaml` — fast enough to run on every edit, incremental by default so legacy codebases can adopt it immediately without a big-bang rewrite. See [docs/why-entropy-control.md](docs/why-entropy-control.md) for the full design rationale.

## Core Guarantees

1. **Zero external runtime for built-in engines**: `graph`, `structure`, `docs`, `co_change`, `openapi`, `sql`, `class`, `size`, `pattern`, and `radar` run purely via embedded Tree-sitter grammars, static parsers (`sqlparser`, `ristretto_classfile`), and local filesystem/Git metadata.
2. **Fail-closed external plugin trust**: External commands declared in `tea-guard.yaml` are never executed silently. They require explicit local authorization (`tea-guard trust`), pinned CI allowlisting (`--trust-plugin <id>=<sha256>` / `TEA_GUARD_TRUSTED_PLUGINS`), or unconditional opt-in (`--trust-plugins`).
3. **Zero-config defaults**: Running `tea-guard check` in any repository without `tea-guard.yaml` enables built-in diff-aware ratchets, new-cycle detection, and high-confidence test/code smell presets.
4. **Conservative on static blind spots**: Dynamic imports, unresolved internal wildcard imports, and Go dot-imports never cause false-positive failures in `check`; they are tracked in `--verbose` and `report` (external JVM wildcard imports emit external edges so `forbid_imports` cannot be bypassed).

## Install

### Homebrew (macOS & Linux — Recommended for global native CLI)

```bash
brew install futuretea/tap/tea-guard
```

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
npx skills add futuretea/tea-guard --skill tea-guard -g
```

The skill also ships an offline [tea-guard.yaml configuration reference](skills/tea-guard/references/configuration.md), a pure-inspection [diff reuse review guide](skills/tea-guard/references/reuse-review.md) (zero extra runtime dependencies) to audit newly added helpers against repository wrappers, version-checked stdlib APIs, and declared dependencies, plus optional mutation testing guides and scripts for
[Go](skills/tea-guard/references/go-mutation.md) and
[TypeScript with Vitest](skills/tea-guard/references/ts-mutation.md).
The command installs the skill outside the target, in your user profile.
Only set up runtime dependencies when using a mutation guide in an authorized isolated
job. Installing the CLI alone leaves these tools out. Static checks never run them.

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

# Run pure-static pass/fail rule self-tests (requires fixtures under .tea-guard/tests/<rule_id>/{pass,fail})
tea-guard test

# Authorize configured external plugins for the current repository
tea-guard trust
```

> **Note**: `tea-guard test` exits with code `2` until you add at least one fixture suite under `.tea-guard/tests/<rule_id>/{pass,fail}` (or `governance.fixtures_dir`). See [Governance & Self-Test Fixtures](docs/configuration.md#governance--self-test-fixtures).

See the [optional Go assertion check](docs/testing-quality.md) for a runnable pattern with pass and fail fixtures.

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

**Global flags** (accepted before or after any subcommand): `--config <path>` (explicit `tea-guard.yaml` path), `--root <dir>` (repository root directory; defaults to current directory).

| Command | Purpose |
|---------|---------|
| `tea-guard check [--diff <rev\|base...> \| --all] [--scope <path\|glob>] [--files <path>...] [--write-baseline \| --prune-baseline] [--format human\|agent\|json\|github\|sarif] [--trust-plugin <id>=<sha256>] [--trust-plugins] [--verbose]` | Enforce rules. Defaults to `--diff HEAD` in Git repos with commits (supports merge-base `--diff <base>...` / `<base>...HEAD`); falls back to `--all` with a note if no Git commits exist. `--scope` keeps full-repo graph context while filtering diagnostics to target paths/globs; `--files` runs fast file-local checks (`size`, `pattern`, `docs`) ideal for hooks; `--write-baseline` and `--prune-baseline` force full-repo scans and conflict with `--diff`, `--scope`, and `--files` (`--prune-baseline` strictly removes fixed/duplicate entries without adding new violations). |
| `tea-guard test [--fixtures <dir>] [--rule <rule_id>] [--scan-repo] [--sample-limit <n>] [--format human\|agent\|json]` | Run pure-static, in-process `pass/` and `fail/` self-verification fixture suites against configured rules and baselines (never executes external plugins). Use `--rule` to run selected rule cases and `--scan-repo` to report existing repo violation counts and samples. |
| `tea-guard report [--scope <path\|glob>] [--format human\|agent\|json\|html] [-o, --output <path>] [--open] [--exclude-tests] [--verbose]` | Read-only entropy radar (hotspots, directory fix-streak alerts, file growth, directory structure topology, directory fan-in/fan-out and cycle clusters, comment TODO/FIXME/HACK/XXX aggregation, baseline debt counts, zombie rules, orphan modules, stale ignores/overrides, ignores, unresolved imports). `--format html` emits a self-contained offline layered thermal architecture scan (use `--open` to launch in the default browser — requires `--format html`, exits `2` otherwise — or `-o, --output <path>` to save). Never executes external plugins. |
| `tea-guard trust` | Record SHA-256 trust fingerprints for the current repository's configured plugins in the user trust ledger (`0600` atomic JSON, outside the repo). |
| `tea-guard init [--force] [--minimal]` | Auto-detect the repository (languages, tests, docs, TSX views, SQL migrations & dialect, OpenAPI 3.x specs) and write a ready-to-pass `tea-guard.yaml` (or static template with `--minimal`). Fails with exit code `2` if `tea-guard.yaml` already exists unless `--force` is passed. |

| Exit Code | Meaning |
|-----------|---------|
| `0` | Clean `check` (no `error` diagnostics), all `test` fixtures passed, or valid `report` / `trust` / `init`. |
| `1` | One or more `error` diagnostics (including untrusted plugins `plugin/untrusted`, malformed `meta/invalid-ignore`, locked/baseline governance errors) or failing `tea-guard test` fixtures. |
| `2` | Configuration/YAML/schema/inheritance/baseline error, `locked` policy violation, invalid glob/regex/Tree-sitter query/`--diff` ref, missing fixtures dir or unmatched `--rule`, `--open` with non-HTML format, plugin `cwd` escape, plugin timeout, or broken plugin JSON protocol. |

## Configuration Overview (`tea-guard.yaml`)

> **Pre-v1.0 Notice**: Configuration schema (`version: 1`) may evolve before v1.0 based on real-world feedback; compatibility locks at v1.0.

`tea-guard` loads `--config <path>`, `tea-guard.yaml`, or `.tea-guard.yaml`, and otherwise falls back to built-in defaults (`extends_defaults: true`). All schema sections reject unknown fields (`deny_unknown_fields`). For complete field definitions, defaults, and minimal YAML examples, see **[docs/configuration.md](docs/configuration.md)**.

| Category | Sections | Summary |
|----------|----------|---------|
| **Top-level & Governance** | `version`, `extends_defaults`, `disable`, `exclude`, `extends`, `locked`, `baseline`, `governance` | Built-in defaults (`size` 600/80/15, diff `graph/no-cycles`, default presets), global path excludes, list-based offline `extends` (with optional `sha256`), monotonic `locked` policies, fingerprint-keyed `baseline`, `on_empty_rule`, and `tea-guard test` fixture settings ([reference](docs/configuration.md#governance-inheritance--baseline)). |
| **Architecture & Hygiene** | `graph`, `primitives`, `structure`, `docs`, `co_change` | Multi-scope `layer_stacks` (with stack/per-layer `allow_same_layer`), sibling `isolate`, `file`/`dir` cycles, transitive `forbid_imports`, `no_relative_parent`, single-entry safe `primitives`, directory caps/tombstones, Markdown path/link & local-path leak checks, and diff-mode sync contracts ([reference](docs/configuration.md#architecture--hygiene-engines)). |
| **Static Contracts & Bytecode** | `openapi`, `sql`, `class` | Pure-static OpenAPI 3.0/3.1 contract checks (`groups`, local `$ref`), SQL DDL/migration replay (`generic`/`postgresql`/`mysql`/`sqlite`, `safe`/`recommended` presets, online-DDL & snapshot drift), and pure-Rust JVM `.class` bytecode architecture rules ([reference](docs/configuration.md#static-contract--bytecode-engines)). |
| **Size, Pattern, Radar & Languages** | `size`, `pattern`, `radar`, `languages` | Four-state diff size/complexity ratchet with dual `warn_*`/`max_*` thresholds, default + opt-in `no-bare-todo` presets, CST-masked/multiline regex & Tree-sitter query rules, Git entropy `radar` tuning, and per-language resolver overrides (`tsconfig`, `go_mod`, `source_roots`, `module_roots`, `include_dirs`) ([reference](docs/configuration.md#size-pattern--radar)). |

## Inline Suppression (`tea-guard:ignore`)

Every suppression **must** specify both a rule ID and a reason after `--`:

```ts
// tea-guard:ignore size/file-lines -- generated client file (header comment before first code line binds to file-level diagnostics)

// tea-guard:ignore graph/layer/app-layers -- intentional adapter bridge (standalone comment binds to the next line)
import { bridge } from "@/server/bridge";

expect(() => run()).toThrow(); // tea-guard:ignore pattern/no-bare-to-throw -- inline comment binds to the same line
```

- Missing `rule_id` or `-- <reason>` emits an unsuppressible `meta/invalid-ignore` error.
- Security, governance, and strict-bytecode integrity rules (`plugin/untrusted`, `meta/invalid-ignore`, `meta/locked-*`, `meta/baseline-*`, `error`-level `meta/empty-rule-match`, and strict-bytecode `class/*`) can **never** be suppressed — see [SECURITY.md](SECURITY.md#security-model) for the full list.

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
- Ledger path resolution: `TEA_GUARD_CONFIG_DIR/trusted.json` > `XDG_CONFIG_HOME/tea-guard/trusted.json` > `$HOME/.config/tea-guard/trusted.json`. On Windows (where `HOME` is normally unset), set `TEA_GUARD_CONFIG_DIR` (or `XDG_CONFIG_HOME` / `HOME`) before running `tea-guard trust`.
- Content fingerprints hash `("v2", id, argv, rel_cwd, protocol)` with SHA-256 so the same plugin definition yields the same 64-char hex digest across checkouts, `git worktree`s, and CI runners. Any change to `id`, `argv`, `cwd`, or `protocol` invalidates trust.
- Local ledger entries are scoped by the repository's canonical Git common directory (sharing trust across linked `git worktree`s while preventing cross-repo replay) or canonical repo root outside Git.
- For ephemeral PR CI, pin exact plugin digests via `--trust-plugin <id>=<sha256>` (repeatable) or `TEA_GUARD_TRUSTED_PLUGINS` (comma, semicolon, or newline separated) rather than unconditional `--trust-plugins`. `tea-guard trust` prints ready-to-copy `<id>=<sha256>` entries.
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

1. Bump `version` identically in both `Cargo.toml` and `npm/tea-guard/package.json` (including `optionalDependencies`), and verify with `node scripts/stage-npm-packages.mjs --check-only`.
2. Move `[Unreleased]` entries into `## [X.Y.Z]` in `CHANGELOG.md` and update the compare links at the bottom of the file.
3. Configure the `NPM_TOKEN` repository secret on GitHub (with publish access to the `@futuretea` scope).
4. Push a matching tag (e.g. `git tag vX.Y.Z && git push origin vX.Y.Z`) to trigger `.github/workflows/release.yml`, which builds all 5 platform binaries, creates the GitHub Release with `SHA256SUMS.txt`, and publishes the platform packages followed by `@futuretea/tea-guard` with npm provenance on public repositories.

## Contributing, Security & License

- **Changelog**: See [CHANGELOG.md](CHANGELOG.md).
- **Contributing**: See [CONTRIBUTING.md](CONTRIBUTING.md) for local build, test, and architecture guidelines.
- **Security**: See [SECURITY.md](SECURITY.md) for the plugin trust model and vulnerability reporting.
- **License**: [Apache-2.0](LICENSE) © 2026 futuretea.
