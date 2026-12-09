# Contributing to tea-guard

Thanks for your interest in contributing to `tea-guard`!

## Prerequisites

- **Rust** stable toolchain (`cargo`, `clippy`)
- **Git** (used by diff-mode and radar integration tests)
- **Node.js >= 18** (only needed when touching `npm/` or `scripts/stage-npm-packages.mjs`)

## Local Verification Workflow

Before opening a pull request, run the same checks enforced by CI (`.github/workflows/ci.yml`):

```bash
# 1. Verify Cargo.toml and npm package versions match
node scripts/stage-npm-packages.mjs --check-only

# 2. Lint with zero warnings
cargo clippy --all-targets -- -D warnings

# 3. Run unit and integration tests
cargo test

# 4. Self-dogfooding architecture, size, structure, docs, and pattern checks
cargo build --release
./target/release/tea-guard check --all --format agent
```

## Architecture Boundaries

`tea-guard` enforces its own layered architecture via `tea-guard.yaml`:

- **Layer order**: `src/model/` → `src/config/`, `src/fs/` → `src/lang/` → `src/engine/` → `src/cli/`, `src/output/` → `src/app/`
- **Engine isolation**: Built-in engines under `src/engine/` are pure and isolated from each other and from `src/fs/`, `src/cli/`, `src/output/`, and `src/app/`.
- **Zero subprocesses in core**: Only `src/fs/git.rs` and `src/engine/plugin.rs` may spawn subprocesses (`std::process::Command`). Language parsers and built-in engines must stay purely offline and static.
- **Size discipline**: Keep files ≤ 600 lines, functions ≤ 80 lines, and cyclomatic complexity ≤ 15 (test helpers have relaxed overrides in `tea-guard.yaml`).

## Guidelines for Changes

- **Keep rules general and low-noise**: Built-in engines and defaults must work across heterogeneous repositories without overfitting to a single project layout.
- **Prove bug fixes with failing tests**: Write a regression test that genuinely fails against the pre-fix behavior before fixing the implementation.
- **Update docs & version parity**: If you add a config field or CLI flag, update `README.md` (and `tea-guard init` templates if appropriate). Any version bump in `Cargo.toml` must also update `npm/tea-guard/package.json`.
