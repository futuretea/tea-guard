# Changelog

All notable changes to `tea-guard` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html) (pre-v1.0 schema may evolve in minor releases).

## [0.13.0] - 2026-12-30

### Added

- **Staged pre-commit check mode (`check --staged`)**: evaluates staged Git index blobs in memory against `HEAD` (including unborn `HEAD` and staged `size.asset_budgets`, isolating untracked files and nested untracked repos, exiting `0` cleanly when nothing is staged, and failing fast with exit `2` if active configs, default config candidates, or `baseline.path` have unstaged working-tree drift).
- **Flexible CI gate flags & structured completeness (`check`)**: adds `--fail-on error|warn|none` (unsuppressible security, governance, and strict-bytecode errors still fail closed with exit `1`), `--warning-exit-code <3-255>`, `-o/--output <PATH>`, `--no-inline-ignores` (pure in-memory suppression audit), `complete` / `skipped_engines` fields on JSON `CheckReport` (and `--format agent` summary when incomplete), and a structured JSON error envelope on exit `2` when `--format json` is requested.
- **Cross-language AST structural clone detection (`clones` & `radar`)**: normalized bottom-up iterative Tree-sitter subtree hashing with root-fair capping, per-site maximal-family subsumption, single-file multi-function guard, and built-in filtering for static data tables, import blocks, and auto-generated codegen files (`*.pb.go`, `*_pb2.py`, `zz_generated.*`, and leading generated-code comment preambles) across all 17 built-in grammars; surfaces `CLONE` groups automatically in `tea-guard report` (`radar.top_clones`, `clone_min_nodes`, `clone_min_lines`) and supports an opt-in diff-aware `clones` gate (`clones/duplicate-structure`, protected by `locked`).
- **Offline dependency supply-chain hardening (`structure.package_hardening`)**: pure offline checks for `pnpm-workspace.yaml` hardening (`minimumReleaseAge`, `blockExoticSubdeps`, `trustPolicy: no-downgrade`) and unpinned/exotic `package.json` / `Cargo.toml` dependencies (including Cargo `[target.<cfg>.*dependencies]` and 7–40 hex `rev` SHA validation) with self-expiring `allowlist` and symmetric `locked` protection.
- **Rule inventory & explanation subcommand (`tea-guard rules`)**: read-only inspection of effective active, disabled, and locked rules (`--engine`, `--locked-only`, `--include-disabled`, `--explain <RULE_ID>`, `--format human|agent|json`).
- **Official composite GitHub Action (`action.yml`) & PR comment renderer (`scripts/render-github-action-comment.mjs`)**: downloads SHA-256-verified prebuilt binaries, runs PR merge-base diff checks, publishes sticky PR summary comments + Job Summary, and optionally posts diff-hunk inline review comments (post-before-delete) and SARIF output.
- **Agent Stop Hook & entropy remediation guides**: adds `skills/tea-guard/references/agent-hooks.md` (Claude Code / Cursor loop-guarded Stop hooks and `--staged` pre-commit hook) and `skills/tea-guard/references/entropy-remediation.md` (leverage-ranked `report` cleanup workflow).
- **Verification & performance harnesses**: adds metamorphic invariance & pathological stress tests (`tests/invariance_fuzz.rs`), `--synthetic-stress` + `--max-regression-pct`/`--min-regression-ms` regression gating in `scripts/benchmark.mjs`, and packed npm tarball smoke verification (`scripts/smoke-npm-pack.mjs`).

### Fixed

- **Stacked `tea-guard:ignore` directives & near-miss hints**: consecutive standalone `tea-guard:ignore` comments above a code line (including file-header stacks above the first code line) now all bind to that target line, and near-miss suppressions append actionable hints to diagnostics (suppressed for `locked.forbid_inline_ignore` rules).
- **Type-only cycle filtering, `.gitattributes` & test-path precision**: adds `graph.no_cycles[].ignore_type_only` to ignore compile-time TypeScript type-only import cycles, skips `linguist-generated` / `linguist-vendored` files declared in confined `.gitattributes` / `info/attributes`, recognizes `*_tests.rs`/`*_tests.py`/`__fixtures__`/`__mocks__` as test paths, and prevents Next.js/web routes like `app/tests/page.tsx` from being misclassified as test files.

## [0.12.1] - 2026-12-26

### Changed

- **Lower peak memory for checks and reports**: finish tree-dependent analysis per file and release syntax trees before repository-wide checks.
- **Faster diff checks**: batch Git snapshot reads, skip unnecessary historical function parsing, and compare independent historical sources in parallel while preserving diagnostic order.

### Added

- **Local performance comparison**: `scripts/benchmark.mjs` compares wall time, peak RSS, output and exit codes across two CLI builds. See [CONTRIBUTING.md](CONTRIBUTING.md#compare-two-local-builds-optional).

## [0.12.0] - 2026-12-24

### Added

- **Read-only frozen paths (`structure.frozen_paths`)**: diff-mode gate blocking additions and modifications to retired or migration-bound paths (`structure/frozen-path/<name>`), with configurable `allow_delete`, `exclude`, and `locked` protection.
- **Deterministic mirror & i18n/config key-parity engine (`sync`)**:
  - `sync.mirrors`: verifies byte-for-byte (with optional CRLF normalization) parity between templated source/target paths using `{name}` / `{**name}` captures (`sync/mirror/<name>`).
  - `sync.key_parity`: verifies structured key-set parity across JSON, YAML, TOML, and Apple `.strings` files with CLDR plural suffix handling (`ignore_plural_suffixes`), `forbid_extra`, `forbid_empty`, and self-expiring `allowlist` (`sync/key-parity/<name>`, `sync/key-parity-stale-allowlist/<name>`).
- **Enhanced cross-artifact coverage (`docs.coverage`)**: adds `extract_template` for normalized multi-capture symbols, `diff_new_only` for incremental ratchet adoption, and `forbid_dangling_targets` + `require_in[].extract` for bidirectional drift detection (`docs/coverage-dangling/<name>`).
- **Scoped regex combinators & negation (`pattern.rules[]`)**: adds `within: file | function`, `all_of`, and `unless_matching` (combinable with `mask_comments_and_strings: true`), isolating nested functions/closures via CST byte spans and detecting guard removals in `--diff` mode.
- **High-churn entropy radar signals (`radar`)**: adds `ignore_commit_patterns` (filters release/bot commit noise before `max_commits` truncation with explicit cap warning), `hidden_co_changes` (surfaces frequent unconfigured co-committed pairs while excluding `co_change` rules and transitive `sync.mirrors` + `sync.key_parity` equivalence groups), and directory-level `revert_hotspots`.

### Fixed

- **Multi-module Go auto-discovery & monorepo scanning**: automatically discovers nested `go.mod` modules (longest-prefix routing), excludes `third_party` directories and minified JS/CSS bundles (`.min.*`, `.bundle.js`) from text scanning while preserving them for `size.asset_budgets`, and restricts `size` checks to recognized source languages.
- **Docs fallback, JVM external wildcards & radar accuracy**: falls back to document-relative paths in subprojects for `docs/broken-path`, keeps unresolved JVM wildcard imports as `External` edges without polluting `unresolved_imports`, focuses `radar` hotspots/mixed-naming on source files, activates Swift targets cleanly without hiding dead targets, and bounds HTML thermal reports safely.

## [0.11.0] - 2026-12-22

### Added

- **JS/TS monorepo workspace `package.json#exports` resolution**: auto-discovers `pnpm-workspace.yaml` and root `package.json#workspaces` members and resolves exact, wildcard, and conditional `exports` (plus `types`/`module`/`main` fallbacks) to internal files so cross-package `layer_stacks`, `no_cycles`, `forbid_imports`, and `radar` orphan detection work without `tsconfig` `paths` duplication.
- **SQL production migration safety guards**: adds native PostgreSQL `DROP INDEX CONCURRENTLY` preprocessing & transaction-safety checks, cross-branch migration version collision detection against `<base>` tip under `--diff <base>...`, and opt-in `sql.min_version`, `sql.implicit_transaction`, `sql.require_concurrent_drop_index`, `sql.require_single_statement_concurrent_index`, `sql.require_statement_timeout`, `sql.max_altered_tables_per_migration`, `sql.require_down_migration`, and `sql.forbid_cascade_update` (all monotonically enforced by `locked`).
- **Markdown link & local-path leak checks (`docs`)**: validates Markdown inline links, images, reference definitions, and local autolinks (`docs/broken-path` and `docs/local-path-link` for `file://`, Windows drive paths, `~/...`, and Unix machine-local prefixes while permitting origin-relative web routes).
- **Parameterized `co_change` stem/path pairing**: supports `{name}` (single-segment) and `{**name}` (multi-segment directory) captures in `co_change.when` / `co_change.require` for per-file sibling sync (such as multi-locale docs or `.up.sql`/`.down.sql` pairs) without breaking `{a,b}` glob alternations.
- **Dead-island orphan detection (`radar`) & scoped reachability gate (`graph.no_unreachable`)**: upgrades `radar` orphan detection with Tarjan SCC unrooted dead-island detection, and adds opt-in `graph.no_unreachable` to block unreachable modules (including mutually-referencing dead clusters and test-only modules) inside guarded scopes.
- **Diff-aware binary/asset byte ratchet (`size.asset_budgets`)**: metadata-only byte size budgets for images and static assets (`git cat-file --batch-check` in diff mode) that block newly added or grown oversized assets while allowing downward recompression.
- **Governance stale-exemption gates (`governance.on_stale_ignore` & `on_stale_override`)**: opt-in full-repository (`--all` / `tea-guard test`) gates emitting `meta/stale-ignore` and `meta/stale-override` (unsuppressible when `error`, monotonically protected by `locked`).
- **Cross-artifact symbol coverage (`docs.coverage`) & CommonMark bold check (`docs.check_unrendered_bold`)**: declarative regex symbol extraction (with extension-aware comment masking) verified across target configs/docs with self-expiring `allowlist` (`docs/coverage/<name>`, `docs/coverage-stale-allowlist/<name>`), plus opt-in `docs/unrendered-bold` detection for CommonMark non-right-flanking closing `**` delimiters in CJK/punctuation prose.
- **Monorepo workspace dependency drift & catalog governance (`structure.workspace_deps`)**: pure in-memory checks for JS/TS workspaces (`pnpm-workspace.yaml` `catalog`/`catalogs` + `package.json#workspaces`) and Rust Cargo workspaces (`[workspace.dependencies]`), enforcing version alignment (`structure/workspace-dep-drift`), shared catalog/workspace inheritance (`structure/workspace-dep-catalog`), and self-expiring `allowlist` (`structure/workspace-dep-stale-allowlist`).

### Changed

- Bundle an offline `tea-guard.yaml` configuration schema reference (`skills/tea-guard/references/configuration.md`) in the `tea-guard` Agent Skill and document `languages`, `radar`, `plugins`, and top-level keys in `SKILL.md` so agents can author valid `deny_unknown_fields` configs offline.
- Add a pure-inspection diff reuse & reinvention review guide (`skills/tea-guard/references/reuse-review.md`) to the `tea-guard` Agent Skill to audit newly added helpers against repository wrappers, version-checked stdlib APIs, and declared dependencies, and promote recurring patterns into `primitives`/`pattern` rules (zero CLI or runtime impact).
- Ship the optional Go and TypeScript mutation runners and their guides with the existing `tea-guard` skill. The CLI stays static and has no new runtime dependencies.

## [0.10.1] - 2026-12-17

### Fixed
- **Linux npm optional dependency metadata (`libc`)**: set `libc: ["glibc"]` instead of `["gnu"]` in staged Linux platform packages (`@futuretea/tea-guard-linux-x64-gnu` and `@futuretea/tea-guard-linux-arm64-gnu`) so npm and pnpm install the prebuilt Linux binary instead of skipping it as incompatible.

## [0.10.0] - 2026-12-15

### Added
- **Pure-Rust JVM `.class` bytecode architecture gate (`class`)**: parses compiled `.class` files in-process via `ristretto_classfile` (zero JVM runtime) with Maven/Gradle auto-discovery (`classes_dirs`), `SourceFile` + `LineNumberTable` source line mapping, built-in guards (`forbid_reflection`, `forbid_field_injection`, `forbid_package_cycles`), ArchUnit-style `rules` (`select` + `must`/`forbid`), and strict-bytecode escalation in CI, `require_bytecode: true`, or `governance.on_empty_rule: error`.
- **Standalone Configuration Reference (`docs/configuration.md`)**: complete `tea-guard.yaml` schema reference with defaults and validated minimal YAML examples for every engine and governance policy.

### Changed
- **Enhanced Java source-level analysis**: added inline FQN expression extraction with local variable shadowing and constant guards, top-level declaration indexing, and unambiguous same-package class reference resolution.
- **Documentation & npm packaging hygiene**: streamlined `README.md` / `README.zh-CN.md`, aligned `SECURITY.md`, `CONTRIBUTING.md`, and `skills/tea-guard/SKILL.md` with current engines and unsuppressible rules, and rewrote non-`LICENSE` relative README links to version-pinned GitHub URLs during `@futuretea/tea-guard` npm staging.

## [0.9.0] - 2026-12-15

### Added
- **Interactive offline HTML thermal architecture report (`report --format html`, `-o/--output`, `--open`)**:
  - Generates a self-contained single-file HTML thermal dashboard (zero external URLs, zero frontend build dependencies) visualizing repository health across dependency `Layers` (`graph.layer_stacks`), automatic topological `Auto-DAG`, and `Treemap` layouts.
  - Uses an absolute clinical temperature scale (`36.0–37.2°C` healthy, `37.3–38.9°C` advisory warnings, `39.0–42.0°C` blocking errors) alongside a separate `Activity` churn view, `Dark`/`Light` theme toggle, search/filter controls, and an interactive dependency & diagnostic inspector.
  - Strictly read-only (never executes repo plugins), honors `--scope`, `--exclude-tests`, disabled rules, inline ignores, `layer_stacks` `scope`/`exclude`/bottom-up precedence, and directory-level `structure/*` diagnostics; rejects `--open` with non-HTML formats (exit `2`), writes private `0o600` temp files when `--open` omits `-o`, and launches the system browser directly without shell invocation.

## [0.8.0] - 2026-12-15

### Added
- **Repeatable scoped checks and reports (`--scope <PATH|GLOB>`)**: filters diagnostics, unresolved imports, stale baseline checks, and entropy radar outputs to target path(s)/glob(s) while preserving full-repository import graph resolution (no false orphans, full cross-boundary SCC cycles, multi-trigger `co_change`, and all unsuppressible security/governance errors).
- **Branch merge-base diff (`--diff <base>...` / `<base>...HEAD`)**: resolves Git merge-base automatically for branch/PR diffs without requiring callers to compute SHAs manually.
- **Fast file-local check mode (`check --files <PATH>...`)**: runs `size`, `pattern`, and `docs` directly on target files (supporting `--all`, `--diff`, untracked files, repository confinement, and hierarchical nested/ancestor `.gitignore` resolution) while skipping repo-wide engines with an explicit warning and avoiding false cross-file `meta/baseline-stale` noise.
- **Shrink-only baseline pruning (`check --prune-baseline`)**: forces a full-repository non-diff scan and removes only resolved baseline entries (`new ⊆ old`), preserving existing `reason`/`owner` metadata and never adding new violations.
- **Dual-threshold `size` warnings**: adds optional `warn_file_lines`, `warn_func_lines`, and `warn_cyclomatic` (validated `0 < warn < max`, supported in `overrides`, enforced by `locked`) with distinct `:warn` fingerprints so baselined warnings never mask upgraded errors.
- **Expanded `report` topology/debt summaries & `no-bare-todo` preset**: adds `structure_summary` (directory counts, depth, bucket dirs, mixed naming), `dependency_summary` (cross-directory fan-in/fan-out and Tarjan SCC directory cycles), `todo_summary` (Tree-sitter comment-only `TODO`/`FIXME`/`HACK`/`XXX` tracking), and `baseline_summary`; adds opt-in `pattern.presets: ["no-bare-todo"]` across all 17 built-in Tree-sitter language variants (protected by `locked`).
- **Focused rule self-testing & static repo pre-scan (`tea-guard test --rule <ID> --scan-repo --sample-limit <N>`)**: filters fixture runs by rule ID (exiting `2` if zero rules match) and optionally pre-scans the repository statically (auto-excluding `fixtures_dir/**`, never executing plugins) to preview existing violation counts and samples.

### Fixed
- **Monorepo `--root <subdir>` Git path alignment**: resolves `git rev-parse --show-prefix` and applies `-- .` pathspecs consistently across `git diff`, `git log`, and `git show` so subdirectory roots accurately collect Git history and diff hunks.
- **Per-language `extends` merging**: preserves parent `languages` entries per language rather than clobbering sibling language configurations during config inheritance.

## [0.7.0] - 2026-12-14

### Added
- **Pure-static OpenAPI 3.0/3.1 contract gate (`openapi`)**: validates JSON/YAML OpenAPI specs with confined local `$ref` resolution and cycle detection, multi-group route overlap and security enforcement, `operationId`, closed `allowed_tags`, explicit response `required`/`nullable`, enum query/sort parameters, response envelopes, and remote `$ref` bans.
- **Pure-static SQL DDL & migration contract gate (`sql`)**: replays SQL migrations across `generic`, `postgresql`, `mysql`, and `sqlite` dialects with zero live DB connection:
  - Presets `safe` (deterministic static bugs) and dialect-aware `recommended` with per-flag overrides.
  - Statement & schema guards (`forbid_destructive_ddl`, `forbid_unqualified_dml`, `require_if_not_exists`, `require_primary_key`, `require_explicit_nullability`, table/column comments, `required_indexes` with `unique`/`leading_only`/`where_clause`).
  - Relation, index & tenant integrity (`check_foreign_key_integrity`, `require_foreign_key_index`, `forbid_cascade_delete`, `forbid_redundant_indexes` respecting composite `DESC`/`NULLS` ordering, `forbid_fk_cycles`, `forbid_check_constraints`, `forbid_composite_foreign_keys`, `forbid_foreign_keys_on`, `multi_tenant`).
  - Migration discipline, dialect online DDL & static snapshot drift (`forbid_modify_existing_migrations`, `forbid_duplicate_migration_versions`, `check_transaction_safety`, PostgreSQL `DO $$ ... $$;` tolerance, `require_concurrent_index`, `require_lock_timeout`, `require_not_valid_constraints`, `forbid_table_rewrite_ddl`, MySQL `require_utf8mb4`, SQLite `require_strict_tables`, `forbid_float_types`, `require_timestamptz`, and AST-level `schema_snapshot` diffing).
- **Layer 2 Team Governance Foundation**:
  - **Deterministic fingerprints & SARIF deduplication**: line-number-independent `tg1:<24hex>` diagnostic fingerprints (with diff-priority occurrence disambiguation preventing duplicate-sibling bypasses) emitted in JSON and SARIF 2.1.0 `partialFingerprints`.
  - **Governed external baseline (`baseline` & `tea-guard check --write-baseline`)**: repository-confined YAML baseline supporting stale/duplicate/metadata (`require_reason`, `require_owner`) enforcement while preserving human annotations on refresh.
  - **Anti-fake-green controls (`governance.on_empty_rule` & `tea-guard test`)**: detects rules matching 0 repository files and provides a pure-static, in-process `pass/` + `fail/` rule & baseline fixture runner (never executing external plugins).
  - **Offline config inheritance (`extends`) & tamper-resistant `locked` rules**: repository-confined multi-parent/diamond `extends` with single-read `sha256` verification and `config_digest` attribution, plus monotonic `locked` policies blocking child `disable`, overrides, severity downgrades, guard relaxations, override-precedence shadowing, and runtime inline-ignore/baseline bypasses (`forbid_inline_ignore`, `forbid_baseline`, `forbid_global_exclude`).
- **CI output formats & smarter `tea-guard init`**: added `--format github` (GitHub Actions workflow annotations) and `--format sarif` (SARIF 2.1.0); `tea-guard init` now auto-detects SQL migrations/dialects/presets and OpenAPI 3.x specs.
- **CST-masked & multiline `pattern` regex**: added `mask_comments_and_strings: true` (preserving original line numbers across all built-in Tree-sitter language families) and linear-time `multiline: true` matching.

### Changed
- **JVM source-level import hardening**: external wildcard imports emit external edges, same-package references are handled accurately, and high-confidence inline fully-qualified annotations/types are extracted.
- **Plugin trust hardening**: repo-relative `v2` SHA-256 content fingerprints, Git common-dir scoping across worktrees, and pinned CI allowlisting via `--trust-plugin <id>=<sha256>` / `TEA_GUARD_TRUSTED_PLUGINS`.

## [0.6.0] - 2026-12-12

### Added
- **10 new built-in languages (zero target runtime required)**:
  - **JVM (`java`, `kotlin`, `scala`)**: shared source-root auto-inference (`languages.java/kotlin/scala.source_roots`), cross-language Java/Kotlin/Scala import resolution, wildcard blind-spot tracking, and function/cyclomatic metrics.
  - **Swift (`swift`)**: automatic SPM `Sources/<Module>` and `Modules/<Module>` discovery (`languages.swift.module_roots`), cross-module `import` resolution, and `/* ... */` multiline comment support.
  - **PHP (`php`)**: `composer.json` PSR-4 autoloading plus namespace/type indexing (`languages.php.source_roots`), grouped `use`, and static/dynamic `require`/`include` handling.
  - **Ruby (`ruby`)**: `require`, `require_relative`, and `load` resolution (`languages.ruby.source_roots`) with dynamic `require` blind-spot tracking.
  - **C# (`csharp` / `c#`)**: file-scoped and block-scoped namespace/type indexing for `using`, `global using`, `using static`, and alias directives.
  - **C & C++ (`c`, `cpp` / `c++`)**: `#include "..."` and `#include <...>` resolution with auto-discovered or explicit `languages.c/cpp.include_dirs` and macro/relative blind-spot tracking.
  - **Lua (`lua`)**: `require` and `pcall(require, ...)` resolution (`languages.lua.source_roots`) plus `--` and `--[[ ... ]]` suppression comments.
- **Expanded built-in presets, test paths, and `radar` heuristics**: extended `pattern/no-empty-catch` to Java, Kotlin, Scala, Swift, PHP, Ruby (`rescue`), C#, and C++; added language-aware entrypoint, orphan, test-path, and stdlib bypass detection for all new languages.

### Changed
- **License**: switched project and npm package license from MIT to **Apache-2.0**.
- **CI/Release**: enabled `Swatinem/rust-cache@v2` in GitHub Actions CI and Release workflows.

## [0.5.0] - 2026-12-09

### Added
- **Declarative `primitives` lock rules**: define single-entry safe primitives (`entry`, `scope`, `exclude`, `forbid_imports`, `forbid_pattern`, `forbid_query`) that auto-exclude `entry`, generate remediation hints, and fail checks if `entry` matches zero files.
- **New `radar` architectural signals**: added `CROSS_DOMAIN_FIX` (multi-domain `fix` commit clustering over `graph.isolate` rules) and `BYPASS` (external dependency wrapper bypass detection across `graph.layer_stacks`).
- **Open-source docs & templates**: added `README.zh-CN.md`, `CONTRIBUTING.md`, `SECURITY.md`, GitHub issue/PR templates, and Dependabot configuration.

## [0.4.0] - 2026-12-08

### Added
- **Diff-mode `co_change` sync engine**: declare cross-file synchronization contracts (`when`, `exclude`, optional `when_matching` regex over added/modified/removed diff lines, `require`, `require_all`), including whole-file deletion detection.
- **Go workspace & local `replace` resolution**: resolves `go.work` and `go.mod` local `replace` directives confined within `repo_root` (`go.work` takes precedence over `go.mod`).
- **Expanded test filename detection**: recognizes `.test.cjs`, `.spec.cjs`, `.spec.mjs`, `.spec.jsx`, and `.cy.*` suffixes.

### Changed
- **Static web-asset orphan filtering**: `radar` `ORPHAN` detection excludes common static web asset locations (`public/`, `static/`, and plain `.js` under `assets/`) by default to reduce false positives in full-stack repositories.

## [0.3.0] - 2026-12-08

### Added
- **`docs` path drift engine**: validates inline backticked repository path references across documentation and project skill files in both `--diff` and `--all` modes, skipping fenced code blocks and non-root prose tokens.
- **Anti-bloat radar signals in `report`**: surfaces zero-in-degree `ORPHAN` modules, unused `STALE_IGNORE` directives, and redundant relaxing `STALE_OVERRIDE` entries.
- **Smart `tea-guard init`**: auto-detects languages, test layouts, documentation paths, and TSX view directories to generate a ready-to-pass `tea-guard.yaml` (with `--minimal` for a static template).

## [0.2.0] - 2026-12-08

### Added
- **Rust language adapter**: built-in Tree-sitter Rust parsing and crate module resolution.
- **Monorepo multi-`tsconfig.json` / `jsconfig.json` discovery**: nearest-ancestor resolution for TypeScript/JavaScript path aliases.
- **Directory-level cycle detection**: `graph.no_cycles` supports `granularity: dir` alongside `file`.
- **Transitive forbidden imports**: `graph.forbid_imports` supports `transitive: true` across internal module graphs.
- **`structure` engine**: enforces `forbid_dir_names`, `forbid_paths`, `max_files_per_dir`, `max_subdirs_per_dir`, `max_depth`, and per-directory `overrides`.

## [0.1.0] - 2026-12-08

### Added
- Initial single-binary Rust CLI (`check`, `report`, `trust`, `init`) with embedded Tree-sitter parsers for TypeScript/JavaScript, Go, and Python.
- Core engines: `graph` (`no_relative_parent`, `layer_stacks`, `isolate`, `no_cycles`, `forbid_imports`), diff-aware four-state `size` ratchet, AST/regex `pattern` rules and built-in presets, Git entropy `radar`, and fail-closed external `plugins` protocol with SHA-256 trust ledger.
- Automated 5-platform GitHub Releases (`SHA256SUMS.txt`) and `@futuretea/tea-guard` npm wrapper + platform packages distribution.

[0.13.0]: https://github.com/futuretea/tea-guard/compare/v0.12.1...v0.13.0
[0.12.1]: https://github.com/futuretea/tea-guard/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/futuretea/tea-guard/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/futuretea/tea-guard/compare/v0.10.1...v0.11.0
[0.10.1]: https://github.com/futuretea/tea-guard/compare/v0.10.0...v0.10.1
[0.10.0]: https://github.com/futuretea/tea-guard/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/futuretea/tea-guard/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/futuretea/tea-guard/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/futuretea/tea-guard/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/futuretea/tea-guard/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/futuretea/tea-guard/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/futuretea/tea-guard/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/futuretea/tea-guard/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/futuretea/tea-guard/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/futuretea/tea-guard/releases/tag/v0.1.0
