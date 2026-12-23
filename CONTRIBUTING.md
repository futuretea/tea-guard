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

`tea-guard` enforces its own layered architecture via `tea-guard.yaml` (`graph.layer_stacks` `tea-guard-layers`):

| Layer | Paths | Allowed imports (`can_import`) |
|-------|-------|--------------------------------|
| `model` | `src/model/**` | `model` |
| `foundation` | `src/config/**`, `src/fs/**` | `model`, `foundation` |
| `lang` | `src/lang/**` | `model`, `src/config/**`, `lang` (no `src/fs/**`) |
| `engine` | `src/engine/<engine>/**` (excluding `src/engine/mod.rs`) | `model`, `src/config/**`, `lang` (`allow_same_layer: false`; isolated from other engines and from `src/fs/**`, `src/cli/**`, `src/output/**`, `src/app/**`) |
| `cli-output` | `src/cli/**`, `src/output/**` | `model`, `cli-output` (no `engine`, `lang`, `config`, or `fs`) |
| `app` | `src/app/**` | All lower layers |

- **Zero subprocesses in core**: Language parsers (`src/lang/`) and built-in static engines must stay purely offline and static (`no-command-in-core`). Production `std::process::Command` usage is restricted to `src/fs/git.rs` and `src/fs/assets.rs` (Git metadata/diffs), `src/engine/plugin/` (explicitly trusted external plugins), and `src/app/report_html.rs` (direct OS browser opener for `report --format html --open`, without shell invocation).
- **Size discipline**: Keep files ≤ 600 lines, functions ≤ 80 lines, and cyclomatic complexity ≤ 15 (test helpers have relaxed overrides in `tea-guard.yaml`).

## Guidelines for Changes

- **Keep rules general and low-noise**: Built-in engines and defaults must work across heterogeneous repositories without overfitting to a single project layout.
- **Prove bug fixes with failing tests**: Write a regression test that genuinely fails against the pre-fix behavior before fixing the implementation.
- **Update docs & version parity**: If you add or change a config field, CLI flag, engine, or security boundary, update `docs/configuration.md`, `README.md`, `README.zh-CN.md`, `skills/tea-guard/SKILL.md`, `skills/tea-guard/references/configuration.md`, `CHANGELOG.md`, and `SECURITY.md` (plus `tea-guard init` templates if appropriate). Any version bump in `Cargo.toml` must also update `version` and `optionalDependencies` in `npm/tea-guard/package.json`.
