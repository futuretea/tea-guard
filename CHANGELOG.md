# Changelog

All notable changes to `tea-guard` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html) (pre-v1.0 schema may evolve in minor releases).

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

[0.6.0]: https://github.com/futuretea/tea-guard/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/futuretea/tea-guard/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/futuretea/tea-guard/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/futuretea/tea-guard/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/futuretea/tea-guard/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/futuretea/tea-guard/releases/tag/v0.1.0
