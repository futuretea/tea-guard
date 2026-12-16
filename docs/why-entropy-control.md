# Why Repository-Level Entropy Control?

When teams adopt high-throughput or AI-assisted coding workflows, the bottleneck shifts rapidly from **writing code fast** to **preventing structural decay**.

## Why `AGENTS.md` Alone Is Not Enough

Most teams start by adding rules to `AGENTS.md` or `CLAUDE.md` whenever a mistake happens. Over time, that single always-on prompt grows to hundreds of lines — yet regressions keep recurring:

1. **Threshold hugging & budget creep**: When a soft rule says "keep files under 600 lines," files cluster at 585–600 lines, and under deadline pressure contributors (or agents) quietly raise limits or add broad ignores instead of decomposing modules.
2. **Defensive bloat**: Without hard boundaries, agents tend to stack redundant fallbacks, unused compatibility shims, and speculative guards that have no external contract or caller requirement.
3. **Architecture & documentation drift**: Layer violations, circular dependencies, and stale paths in `README.md` / architecture docs accumulate silently across sessions, causing future edits to build on outdated assumptions.

## The Three-Tier Defense Model

Instead of stuffing every lesson into always-on prompts, separate constraints by how they are enforced:

| Tier | Carrier | When to Use |
|------|---------|-------------|
| **1. Working Memory** | Local session notes / memory | First occurrence of a non-automatable pitfall; avoids overfitting global rules to one-off incidents. |
| **2. Review Contracts** | Scoped `REVIEW.md` + minimal `AGENTS.md` | Patterns seen more than once that require human/LLM judgment (naming, module cohesion, API clarity). Keep always-on `AGENTS.md` restricted to universal safety boundaries. |
| **3. Mechanical Gates** | Deterministic CLI checks (`tea-guard`, native linters, contract tests) | Anything that can be decided deterministically — and any prose rule that keeps recurring despite being documented. |

## Where `tea-guard` Fits

`tea-guard` is **not** a replacement for language-native type checkers and linters (`tsc`, `golangci-lint`, `ruff`, `clippy`). Keep those for type soundness, memory/concurrency checks, and language idioms.

`tea-guard` handles the cross-language **repository-level entropy layer** that typically ends up scattered across brittle shell scripts or hundreds of lines of custom ESLint rules:

- **Incremental ratchets (`--diff HEAD`)**: Enforce strict limits on new code and cap growth on legacy files, so existing repositories can adopt gates on day one without a rewrite.
- **Declarative architecture boundaries**: Layer stacks, sibling domain isolation, file/directory cycle detection, and transitive forbidden imports in one YAML file across TS/JS, Go, Python, Rust, Java, Kotlin, Scala, Swift, PHP, Ruby, C#, C/C++, and Lua.
- **Docs & co-change sync**: Catch broken repository paths in docs and remind contributors when source changes require updating derived manifests, schemas, or migrations.
- **Static contract & governance gates**: Enforce OpenAPI 3.0/3.1 specs, SQL DDL/migration invariants, and JVM `.class` bytecode architecture rules purely offline, backed by `extends`/`locked` inheritance policies, fingerprint-keyed `baseline` files, and `tea-guard test` rule self-verification fixtures.
- **Read-only anti-bloat radar (`report`)**: Surface high-churn hotspots, directory `fix`-streaks, orphan modules, zombie rules, unused `tea-guard:ignore` directives, and redundant relaxing overrides so the gate configuration itself stays lean.

The goal is simple: **move every deterministic boundary out of prose and into a fast, reproducible gate**, while reserving human and AI judgment for design decisions that actually need it.

## Next Steps

- Try `tea-guard` in your repository: [Quick Start](../README.md#quick-start)
- Explore all engines and YAML options: [Configuration Reference](configuration.md)
