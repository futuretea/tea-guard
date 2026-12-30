# Configuration Reference (`tea-guard.yaml`)

> **Pre-v1.0 Notice**: Configuration schema (`version: 1`) may evolve before v1.0 based on real-world feedback; compatibility locks at v1.0.

This document is the complete reference for `tea-guard.yaml`. Every configuration section enforces strict field checking (`deny_unknown_fields`), so typos or unknown keys fail fast with exit code `2`.

## Discovery, Defaults & Top-Level Keys

`tea-guard` resolves configuration in this order:

1. Explicit `--config <PATH>` CLI flag.
2. `tea-guard.yaml` in the repository root (`--root <DIR>` or current directory).
3. `.tea-guard.yaml` in the repository root.
4. Built-in defaults (`extends_defaults: true`) when no configuration file exists.

### Top-Level Keys

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `version` | integer | **required** (`1`) | Schema version. Must be `1`. |
| `extends` | list | `[]` | Repository-confined parent configs (string path or `{ path, sha256 }`). |
| `extends_defaults` | bool | `true` | Inherit built-in `size` thresholds (`600/80/15/+30/+10`), diff-scoped `graph/no-cycles`, and default `pattern.presets`. |
| `disable` | list of strings | `[]` | Exact rule IDs (e.g. `graph/no-cycles`, `pattern/no-empty-catch`), built-in preset names (e.g. `no-bare-to-throw`), `no-cycles`, or `size` (the only engine-level shorthand). |
| `exclude` | list of globs | `[]` | Global repository-relative globs excluded from scanning (in addition to `.gitignore` and `.gitattributes` `linguist-generated`/`linguist-vendored` attributes). |
| `locked` | object | `{}` | Tamper-resistant governance lock rules for inherited configs. |
| `baseline` | object | `{}` | External YAML baseline file for legacy findings. |
| `governance` | object | `{}` | Anti-fake-green settings (`on_empty_rule`, `on_stale_ignore`, `on_stale_override`, `fixtures_dir`). |
| `primitives` | list | `[]` | Single-entry safe primitive wrappers. |
| `graph` | object | `{}` | Cross-language dependency graph rules. |
| `structure` | object | `{}` | Directory structure and naming hygiene rules. |
| `docs` | object | `{}` | Repository path drift checker for Markdown and skill files. |
| `co_change` | list | `[]` | Diff-mode cross-file synchronization contracts. |
| `sync` | object | `{}` | Deterministic content mirror (`mirrors`) and structured key-set parity (`key_parity`) gates. |
| `openapi` | object | `{}` | Pure-static OpenAPI 3.0/3.1 contract gate. |
| `sql` | object | `{}` | Pure-static SQL DDL and migration contract gate. |
| `class` | object | `{}` | Pure-Rust JVM `.class` bytecode architecture gate. |
| `size` | object | enabled (`600/80/15`) | Diff-aware four-state file/function size and cyclomatic complexity ratchet. |
| `clones` | object | disabled (`enabled: false`) | Pure-static cross-language AST structural clone gate (normalized bottom-up Tree-sitter subtree hashing with maximal-family subsumption). |
| `pattern` | object | default presets | Built-in presets and custom regex / Tree-sitter query rules. |
| `radar` | object | see [Radar](#radar) | Read-only Git and architecture entropy report tuning. |
| `languages` | object | auto-detected | Per-language module/import resolution overrides. |
| `plugins` | list | `[]` | Opt-in external command plugins (see [README.md](../README.md#external-plugin-protocol-v1)). |

---

## Governance, Inheritance & Baseline

### `extends`

Offline, repository-confined configuration inheritance. `extends` **must be a YAML list** where each item is either a repository-relative path string or an object `{ path, sha256 }`.

- Enforces repository confinement (rejects `..`, absolute paths, and escaping symlinks), cycle detection, max nesting depth `8`, max visited nodes `64`, and diamond deduplication.
- Optional `sha256` (64 hex chars, optional `sha256:` prefix) is verified on the single read buffer before YAML parsing.
- Emits a deterministic `config_digest` (`sha256:...`) in JSON output.

```yaml
version: 1
extends:
  - "config/base-guard.yaml"
  - path: "config/security-guard.yaml"
    sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
```

### `locked`

Tamper-resistant governance policy enforced monotonically across all locked ancestors regardless of multi-parent ordering.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `rules` | list of strings | `[]` | Exact rule IDs, engine prefixes (e.g. `sql`, `size`), or `graph/layer/<stack>` prefixes that child configs cannot disable, override, downgrade, relax, or shadow via overrides. |
| `forbid_inline_ignore` | bool | `false` | Rejects inline `tea-guard:ignore` on locked rules with unsuppressible `meta/locked-ignore`. |
| `forbid_baseline` | bool | `false` | Rejects baseline entries for locked rules with unsuppressible `meta/locked-baseline`. |
| `forbid_global_exclude` | bool | `false` | Prevents child configs from widening top-level `exclude` beyond locked ancestors. |

```yaml
version: 1
locked:
  rules: ["size", "graph/layer/app-layers", "sql", "pattern/no-empty-catch"]
  forbid_inline_ignore: true
  forbid_baseline: true
  forbid_global_exclude: true
```

### `baseline`

External YAML baseline keyed by deterministic, line-independent diagnostic fingerprints (`tg1:<24hex>`). Designed for legacy debt in files that cannot hold inline comments (such as JSON OpenAPI specs or immutable SQL migrations).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `path` | string | none | Repository-relative path to the baseline YAML file (e.g. `.tea-guard/baseline.yaml`). |
| `fail_on_stale` | bool | `true` | Fail with unsuppressible `meta/baseline-stale` when a baseline entry no longer matches any violation (`false` downgrades to warning). |
| `require_reason` | bool | `false` | Require non-empty `reason` on every baseline entry (`meta/baseline-metadata`). |
| `require_owner` | bool | `false` | Require non-empty `owner` on every baseline entry (`meta/baseline-metadata`). |

Refresh with `tea-guard check --write-baseline` or strictly shrink resolved entries with `tea-guard check --prune-baseline` (preserves existing `reason` and `owner`).

```yaml
# tea-guard.yaml
baseline:
  path: ".tea-guard/baseline.yaml"
  fail_on_stale: true
  require_reason: true
  require_owner: true
```

Baseline file format (`.tea-guard/baseline.yaml`):

```yaml
version: 1
entries:
  - rule_id: "sql/missing-primary-key"
    file: "migrations/0001_legacy.sql"
    fingerprint: "tg1:a1b2c3d4e5f60718293a4b5c"
    message: "Table 'legacy_logs' has no primary key"
    reason: "Immutable legacy migration; tracked in #412"
    owner: "@platform-db"
```

### `governance` & Self-Test Fixtures

Prevents silent "fake green" rules that match zero files or never trigger on violations.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `on_empty_rule` | `off` \| `warn` \| `error` | `off` | Emit `meta/empty-rule-match` when a configured rule's globs match 0 repository files (`error` is unsuppressible). |
| `on_stale_ignore` | `off` \| `warn` \| `error` | `off` | In full-repository checks (`--all` / `tea-guard test`), emit `meta/stale-ignore` for unused or disabled `tea-guard:ignore` directives (`error` is unsuppressible; diff-only `co-change/*` and `structure/frozen-path/*` stay exempt in `--all`). |
| `on_stale_override` | `off` \| `warn` \| `error` | `off` | In full-repository checks (`--all` / `tea-guard test`), emit `meta/stale-override` for relaxed `size.overrides` or `structure.overrides` entries that no longer protect any over-limit file/directory (`error` is unsuppressible). |
| `fixtures_dir` | string | `.tea-guard/tests` | Repository-relative directory (no symlinks) containing `tea-guard test` fixture suites. |

Each rule case under `.tea-guard/tests/<rule_id>/` requires a `fail/` directory (must emit at least one matching diagnostic) and supports an optional (recommended) `pass/` directory (must emit 0 matching diagnostics) plus an optional `case.yaml`:

```text
.tea-guard/tests/
  pattern/no-raw-fetch/
    case.yaml            # optional metadata and exact fail assertions
    pass/ok.ts
    fail/bad.ts
```

Optional `case.yaml` schema (`fail_expect[].file` is relative to `fail/`):

```yaml
rule: "pattern/no-raw-fetch" # optional; defaults to relative case directory path
config: "tea-guard.yaml"     # optional repository-relative config override
fail_expect:                 # optional exact assertions on fail/ diagnostics
  - rule_id: "pattern/no-raw-fetch"
    file: "bad.ts"           # relative to fail/
    line: 3
    severity: error
    message_contains: "safeFetch"
    # fingerprint: "tg1:..." # optional exact fingerprint match
```

---

## Architecture & Hygiene Engines

### `graph`

Cross-language static import graph enforcement. Single `*` does **not** cross `/`; use `**` for recursive paths.

- `no_relative_parent`: list of `{ paths, exclude, severity, why, hint }` forbidding `../` relative imports.
- `layer_stacks`: list of `{ name, scope, exclude, allow_same_layer (default true), layers[] }`. Each layer defines `{ name, paths, can_import, allow_same_layer }` (per-layer `allow_same_layer` overrides stack default; omitting `can_import` allows importing the same or lower layers in list order).
- `isolate`: list of `{ name, pattern, exclude, allow_shared, why }`. Use `src/features/*/**` (not `src/features/*`) so nested files match sibling isolation.
- `no_cycles`: list of `{ name, paths, exclude, granularity: file | dir, ignore_type_only (default false) }`. Set `ignore_type_only: true` to exclude compile-time-only TypeScript `import type` edges from cycle detection.
- `forbid_imports`: list of `{ name, from, except_from, to, symbols, ignore_type_only, transitive, severity, why, hint }`.
- `no_unreachable`: list of `{ name, scope, exclude, entrypoints, ignore_test_importers (default true), severity, why, hint }`. Enforces reachability from outside `scope` and declared `entrypoints` (catching isolated files, mutually-importing dead islands, and test-only modules when `ignore_test_importers: true`).

```yaml
graph:
  no_relative_parent:
    - paths: ["src/**"]
  layer_stacks:
    - name: app-layers
      scope: "src/**"
      allow_same_layer: true
      layers:
        - name: core
          paths: ["src/core/**"]
          can_import: ["core"]
        - name: service
          paths: ["src/services/**"]
          allow_same_layer: false
          can_import: ["core"]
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
  forbid_imports:
    - name: no-db-in-ui
      from: ["src/ui/**"]
      except_from: ["src/ui/dev/**"]
      to: ["src/db/**"]
      transitive: true
      ignore_type_only: true
```

### `primitives`

Declarative single-entry safe primitive locks. Automatically excludes `entry` from the generated import/pattern check, generates a remediation hint pointing to `entry`, and fails check with `meta/missing-primitive-entry/<name>` if `entry` matches 0 repository files.

Fields: `name` (required), `entry` (required), `scope` (default `["**/*"]`), `exclude`, `forbid_imports`, `symbols`, `ignore_type_only`, `transitive`, `forbid_pattern`, `forbid_query`, `language`, `severity` (`error` | `warn` | `info`), `message`, `why`, `hint`.

```yaml
primitives:
  - name: http-client
    entry: "src/infra/http.ts"
    scope: ["src/**"]
    forbid_imports: ["axios"]
    forbid_pattern: "\\bfetch\\("
    why: "All outbound HTTP calls must use centralized timeouts and tracing."
```

### `structure`

Directory hygiene, retired-path tombstones, and opt-in monorepo workspace dependency governance.

Fields: `paths`, `exclude`, `forbid_dir_names`, `forbid_paths`, `frozen_paths`, `max_files_per_dir`, `max_subdirs_per_dir`, `max_depth`, `overrides` (`{ path, max_files, max_subdirs }`), `workspace_deps` (`{ enabled, check_version_drift, require_catalog, exclude_workspaces, allowlist, severity }`), and `package_hardening` (`{ enabled, pnpm_min_release_age_minutes, require_pnpm_block_exotic_subdeps, require_pnpm_trust_policy, forbid_exotic_deps, allowlist, severity }`).

- `frozen_paths` (`[{ name, paths, exclude, allow_delete (default true), severity, why, hint }]`) enforces read-only freeze gates in `--diff` mode (`structure/frozen-path/<name>`): untouched retired files pass, adding or modifying frozen paths fails, and deletions pass by default unless `allow_delete: false`.

- `workspace_deps` (opt-in, `enabled: false` by default) checks repository-root JS/TS workspaces (`pnpm-workspace.yaml` `catalog`/`catalogs` + `package.json#workspaces`) and repository-root Rust Cargo workspaces (`[workspace]` + `[workspace.dependencies]`) purely in-memory, emitting `structure/workspace-dep-drift`, `structure/workspace-dep-catalog`, and self-expiring `structure/workspace-dep-stale-allowlist`.

- `package_hardening` (opt-in, `enabled: false` by default) performs pure offline supply-chain hardening checks: verifies `pnpm-workspace.yaml` settings (`minimumReleaseAge` >= `pnpm_min_release_age_minutes` default `10080` [7 days; `0` disables], `blockExoticSubdeps` not `false`, `trustPolicy: no-downgrade`), and flags unpinned/exotic `package.json` (`git+`, `git://`, `git@`, `github:`, `gitlab:`, `bitbucket:`, `http(s)://`, `*`, `latest`, and unpinned `npm:<pkg>` / `npm:<pkg>@latest|*` aliases) and `Cargo.toml` (`dependencies`, `dev-dependencies`, `build-dependencies`, `workspace.dependencies`, and `target.<cfg>.*dependencies`: git deps without a 7–40 hex commit `rev` SHA, wildcard `*`) dependencies (`structure/pnpm-minimum-release-age`, `structure/pnpm-exotic-subdeps`, `structure/pnpm-trust-policy`, `structure/exotic-dependency`, and self-expiring `structure/package-hardening-stale-allowlist`).

```yaml
structure:
  paths: ["src/**"]
  forbid_dir_names: ["utils", "common", "misc"]
  forbid_paths: ["src/legacy/**"]
  max_files_per_dir: 15
  max_subdirs_per_dir: 8
  max_depth: 5
  overrides:
    - path: "src/generated"
      max_files: 50
  workspace_deps:
    enabled: true
    exclude_workspaces: ["apps/mobile"]
    allowlist: []
```

### `docs`

Opt-in broken repository path, Markdown link/local-path leak, CommonMark unrendered CJK bold, and cross-artifact symbol coverage checker across documentation, manifests, and source files.

- Validates inline backticked repository paths (`docs/broken-path`), Markdown inline links/images/reference definitions resolving to missing or escaping repository paths (`docs/broken-path`), and machine-local links (`file://`, Windows drive paths, `~/...`, and Unix local prefixes like `/Users/`, `/home/`, `/tmp/`) via `docs/local-path-link` while permitting origin-relative web paths like `/docs/intro`.
- `check_unrendered_bold: true` (default `false`) flags closing `**` delimiters after punctuation that run directly into non-whitespace text (e.g. CJK particles), emitting `docs/unrendered-bold`.
- `coverage` defines declarative cross-artifact symbol coverage rules (`{ name, from, exclude, extract, extract_template, mask_comments, diff_new_only, forbid_dangling_targets, require_in: [{ paths, pattern, extract }], allowlist, severity, why, hint }`) emitting `docs/coverage/<name>`, `docs/coverage-dangling/<name>` (when `forbid_dangling_targets: true` and `require_in[].extract` finds target declarations absent from source), and self-expiring `docs/coverage-stale-allowlist/<name>`. `extract_template` composes multi-group captures (e.g. `"{1:upper} {2}"`), and `diff_new_only: true` restricts `--diff` checks to newly added source symbols.
- Fields: `paths`, `exclude`, `roots` (auto-inferred from non-hidden top-level repo directories when empty), `ignore_patterns`, `check_unrendered_bold`, `coverage`.

```yaml
docs:
  paths: ["README.md", "AGENTS.md", "docs/**/*.md"]
  exclude: ["docs/archive/**"]
  ignore_patterns: ["src/example/**"]
  check_unrendered_bold: true
  coverage:
    - name: env-vars
      from: ["server/**/*.go"]
      exclude: ["**/*_test.go"]
      extract: 'os\.Getenv\("(APP_[A-Z0-9_]+)"\)'
      require_in:
        - paths: [".env.example"]
          pattern: "(?m)^{symbol}="
        - paths: ["docker-compose.yml"]
          pattern: "(?m)^\\s*{symbol}:"
      allowlist: []
```

### `co_change`

Diff-mode cross-file synchronization contracts. Triggers when matching files change or are deleted.

Fields: `id`, `when`, `exclude`, `when_matching` (optional regex over added/modified/removed diff lines), `require`, `require_all` (default `false` — require any one vs all patterns), `severity`, `message`, `why`, `hint`.

- Supports per-file parameterized pairing using `{name}` (single-segment capture) and `{**name}` (zero-or-more directory segments capture) in `when` and `require` while keeping standard `{a,b}` glob alternations intact (for example, `when: ["docs/{**dir}/{stem}.mdx"]` → `require: ["docs/{**dir}/{stem}.zh.mdx"]`).

```yaml
co_change:
  - id: release-version-sync
    when: ["Cargo.toml"]
    when_matching: '^version\s*='
    require: ["npm/tea-guard/package.json"]
    require_all: true
    message: "Cargo.toml version changed without updating npm/tea-guard/package.json."
```

### `sync`

Pure-static content consistency gates enforced in both `--all` and `--diff` modes (in `--diff` mode only pairs/targets affected by touched files are checked).

- `mirrors[]`: `{ name, source, target, exclude, ignore_line_endings (default true), severity, why, hint }`. Supports `{name}` and `{**name}` placeholders across `source` and `target` (emitting `sync/mirror/<name>` on missing or drifted copies).
- `key_parity[]`: `{ name, base, targets, exclude, forbid_extra (default true), forbid_empty (default false), ignore_plural_suffixes, allowlist, severity, why, hint }`. Flattens nested keys across `.json`, `.yaml`/`.yml`, `.toml`, and Apple `.strings` files, emitting `sync/key-parity/<name>` and self-expiring `sync/key-parity-stale-allowlist/<name>`. `ignore_plural_suffixes` (e.g. `["_one", "_few", "_many", "_other"]`) aligns CLDR plural families by stem across languages.

```yaml
sync:
  mirrors:
    - name: embedded-locales
      source: "shared/locales/{stem}.json"
      target: "desktop/internal/i18n/locales/{stem}.json"
      hint: "Run desktop/scripts/sync-locales.sh"
  key_parity:
    - name: shared-locales
      base: "shared/locales/en.json"
      targets: ["shared/locales/*.json"]
      ignore_plural_suffixes: ["_one", "_few", "_many", "_other"]
```

---

## Static Contract & Bytecode Engines

### `openapi`

Pure-static OpenAPI 3.0 / 3.1 (YAML and JSON) contract gate with repository-confined local `$ref` resolution and cycle detection.

- **Top-level keys**: `paths`, `exclude`, `groups`, `route_prefixes`, `require_operation_id` (`false`), `allowed_tags`, `require_security` (`false`), `forbid_route_overlap` (`true`), `require_explicit_response_fields` (`false`), `require_enum_parameters`, `require_response_envelope`, `forbid_remote_refs` (`true`), `severity` (`error`).
- **`groups[]` keys**: `name` (required; `"default"` is reserved when top-level `paths` is also set), `paths` (required), `exclude`, and optional per-group overrides `route_prefixes`, `require_security`, `require_response_envelope`, `allowed_tags`.

```yaml
openapi:
  forbid_route_overlap: true
  forbid_remote_refs: true
  require_operation_id: true
  require_explicit_response_fields: true
  require_enum_parameters: ["status", "sort"]
  groups:
    - name: public-api
      paths: ["api/public/**/*.yaml"]
      route_prefixes: ["/v1/"]
      require_security: true
      allowed_tags: ["orders", "users"]
      require_response_envelope: ["data", "request_id"]
```

### `sql`

Pure-static SQL DDL and migration contract gate. Replays DDL files in sorted path order with zero live database connection and fails fast on dialect-mismatched flags.

- **Core settings**: `dialect` (`generic` | `postgresql` | `mysql` | `sqlite`, default `generic`), `preset` (`safe` | `recommended`), `paths`, `exclude`, `min_version` (numeric version floor; earlier migrations are still replayed into `SchemaCatalog` while suppressing historical diagnostics except `sql/modified-migration`), `severity` (`error`).
- **Presets** (any individual boolean flag can still override the preset):
  - `safe`: enables `check_foreign_key_integrity`, `check_transaction_safety`, `forbid_unqualified_dml`, `forbid_duplicate_migration_versions`.
  - `recommended`: includes `safe` plus `forbid_destructive_ddl`, `forbid_modify_existing_migrations`, `require_primary_key`, `forbid_redundant_indexes`, `forbid_float_types`, and dialect-appropriate online-DDL/type guards below.
- **Statement & schema guards**: `forbid_destructive_ddl`, `forbid_unqualified_dml`, `require_if_not_exists`, `require_primary_key`, `require_explicit_nullability`, `require_table_comment`, `require_column_comment`, `forbid_float_types`, `required_indexes` (`{ table, columns, unique, leading_only, where_clause }`; `unique: true` cannot combine with `leading_only: true`).
- **Relation, index & multi-tenant guards**: `check_foreign_key_integrity`, `require_foreign_key_index`, `forbid_cascade_delete`, `forbid_cascade_update`, `forbid_redundant_indexes`, `forbid_fk_cycles`, `forbid_check_constraints`, `forbid_composite_foreign_keys`, `forbid_foreign_keys_on` (table names or `"*"`), `multi_tenant` (`{ column, exclude_tables, require_on_all_tables }`).
- **Migration discipline & snapshot drift**: `forbid_modify_existing_migrations`, `forbid_duplicate_migration_versions` (also detects cross-branch collisions against `<base>` tip under `--diff <base>...`), `require_down_migration` (verifies `.up.sql` has a sibling `.down.sql` even when `exclude` omits `*.down.sql`), `max_altered_tables_per_migration` (caps distinct existing tables altered per file to prevent cross-table lock holds), `check_transaction_safety`, `schema_snapshot` (repository-relative SQL snapshot file for AST-level drift checks).
- **Dialect-specific flags** (require matching `dialect`, otherwise exit `2`):
  - `postgresql`: `implicit_transaction` (recognizes top-level `SET LOCAL lock_timeout` / `SET LOCAL statement_timeout` for runners wrapping each file in an implicit transaction), `require_concurrent_index`, `require_concurrent_drop_index` (`DROP INDEX CONCURRENTLY` is natively preprocessed and checked for transaction safety), `require_single_statement_concurrent_index`, `require_lock_timeout`, `require_statement_timeout`, `require_not_valid_constraints`, `forbid_table_rewrite_ddl`, `require_timestamptz`.
  - `mysql`: `require_utf8mb4`.
  - `sqlite`: `require_strict_tables`.

```yaml
sql:
  dialect: postgresql
  preset: recommended
  paths: ["migrations/*.sql"]
  exclude: ["migrations/*.down.sql"]
  require_foreign_key_index: true
  forbid_cascade_delete: true
  required_indexes:
    - table: orders
      columns: ["tenant_id", "created_at"]
      leading_only: true
      where_clause: "deleted_at IS NULL"
  multi_tenant:
    column: tenant_id
    exclude_tables: ["schema_migrations"]
    require_on_all_tables: true
  schema_snapshot: "db/schema.sql"
```

### `class`

Pure-Rust JVM `.class` bytecode architecture gate (zero JVM runtime required). Maps diagnostics back to `.java` / `.kt` / `.scala` source lines via `SourceFile` and `LineNumberTable`.

- **Artifact discovery**: `classes_dirs` (repository-relative directories). When omitted, auto-discovers Maven (`target/classes`) and Gradle (`build/classes/{java,kotlin,scala}/main`), plus test class directories when `exclude_tests: false`.
- **Scope & strictness**: `packages`, `exclude_packages`, `exclude_tests` (`true`), `severity` (`error`), `require_bytecode` (`false`). Missing or stale `.class` files warn and skip locally, and escalate to unsuppressible `error` diagnostics when `CI=true`/`1`, `require_bytecode: true`, or `governance.on_empty_rule: error`.
- **Built-in guards**: `forbid_reflection`, `forbid_field_injection`, `forbid_package_cycles`.
- **Declarative `rules[]`**: each rule has `id`, optional `description`/`severity`/`why`/`hint`, required `select`, and at least one of `must` or `forbid`:
  - `select`: `reside_in`, `name_matching` (regex), `annotated_with`, `extend`, `implement`, `modifiers` (`public` | `abstract` | `final` | `interface` | `enum` | `record` | `annotation`).
  - `must`: `reside_in`, `name_matching`, `annotated_with`, `not_annotated_with`, `extend`, `implement`, `modifiers`, `not_depend_on`.
  - `forbid`: `depend_on`, `depend_on_annotated`, `call_methods` (`<fqn>.<method>`), `annotated_with`, `extend`, `implement`.
  - Package globs use `*` (one segment) and `**` (recursive sub-packages).

```yaml
class:
  packages: ["com.acme.**"]
  forbid_reflection: true
  forbid_field_injection: true
  forbid_package_cycles: true
  rules:
    - id: domain-no-spring
      select:
        reside_in: ["com.acme.domain.**"]
      forbid:
        depend_on: ["org.springframework.**"]
        call_methods: ["java.lang.System.exit"]
      hint: "Keep domain classes framework-free."
```

---

## Size, Pattern & Radar

### `size`

Diff-aware four-state ratchet with optional dual warning/error thresholds (`0 < warn < max`).

| Key | Default | Description |
|-----|---------|-------------|
| `enabled` | `true` | Enable size and complexity checks. |
| `warn_file_lines` / `max_file_lines` | none / `600` | File line-count warning / error threshold. |
| `warn_func_lines` / `max_func_lines` | none / `80` | Function line-count warning / error threshold. |
| `warn_cyclomatic` / `max_cyclomatic` | none / `15` | Cyclomatic complexity warning / error threshold. |
| `legacy_growth_limit` | `30` | Max net added lines allowed on an already-oversized file in `--diff` mode. |
| `legacy_func_growth_limit` | `10` | Max net added lines allowed on an already-oversized function in `--diff` mode. |
| `exclude_tests` | `false` | Exclude detected test files from size checks. |
| `exclude` | `[]` | Additional globs excluded from size checks. |
| `overrides` | `[]` | Per-path threshold overrides (`{ paths, warn_*, max_*, legacy_* }`). |
| `asset_budgets` | `[]` | Diff-aware byte size ratchets for binary/static assets (`{ name, paths, exclude, max_bytes, warn_bytes, severity, why, hint }`). In `--diff` mode, shrinking an already-oversized asset passes while adding or growing past `max_bytes` fails. |

### `clones`

Opt-in pure-static cross-language AST structural clone gate (`clones/duplicate-structure`), using normalized bottom-up Tree-sitter subtree hashing (normalizing identifiers and literals while preserving control-flow structure and operators), maximal-family subsumption, a single-file multi-function guard, and built-in noise filtering for pure static data tables, import lists, and auto-generated codegen files. Protected monotonically by `locked`.

| Key | Default | Description |
|-----|---------|-------------|
| `enabled` | `false` | Enable structural clone enforcement in `tea-guard check` (note: read-only `tea-guard report` surfaces clones automatically via `radar.top_clones`). |
| `paths` | `["**/*"]` | Target source globs. |
| `exclude` | `[]` | Excluded globs. |
| `exclude_tests` | `true` | Skip detected test files. |
| `min_nodes` | `30` | Minimum named AST nodes in a candidate subtree (`>= 1`). |
| `min_lines` | `6` | Minimum line span of a candidate subtree (`>= 1`). |
| `min_occurrences` | `2` | Minimum matching sites required to report a clone group (`>= 2`). |
| `diff_new_only` | `true` | In `--diff`/`--staged` mode, only flag clone groups touching changed lines. |
| `severity` | `error` | Diagnostic severity (`error` \| `warn` \| `info`). |
| `why` / `hint` | none | Optional custom rationale and remediation guidance. |

```yaml
clones:
  enabled: true
  min_nodes: 30
  min_lines: 6
  diff_new_only: true
```

### `pattern`

- **Built-in `presets`**:
  - Enabled by default (`extends_defaults: true`): `no-bare-to-throw`, `no-empty-catch`, `no-only-tests`.
  - Opt-in: `no-bare-todo` (tracks bare `TODO`/`FIXME` comments without issue/ticket links across all built-in Tree-sitter languages).
- **Custom `rules[]`**: `{ id, paths, exclude, regex, all_of, unless_matching, within, mask_comments_and_strings, multiline, query, language, severity, message, why, hint }`.
  - Specify either regex matcher(s) (`regex` and/or `all_of`) or Tree-sitter `query` + `language`.
  - **Scoped regex combinators**:
    - `within`: `file` (default) or `function` (evaluates each parsed Tree-sitter function body independently, isolating nested functions/closures from outer wrappers; applies to built-in Tree-sitter languages).
    - `all_of`: list of regexes that must all match within the chosen scope (`regex`, if also set, acts as the first required pattern and line anchor). Scoped rules always match multi-line slices with `(?m)` line anchors (`^`/`$`).
    - `unless_matching`: optional negative regex; if it matches anywhere in the same scope, the match is suppressed. In `--diff` mode, removing or breaking an `unless_matching` guard triggers a diagnostic even if the `all_of` lines were untouched.
    - Works with `mask_comments_and_strings: true` so comments/strings never satisfy `all_of` or `unless_matching`. Cannot be combined with `query` (`within: function`, `all_of`, `unless_matching`, `mask_comments_and_strings`, and `multiline` are rejected on `query` rules).

```yaml
pattern:
  presets: ["no-bare-todo"]
  rules:
    - id: no-console-log
      paths: ["src/**/*.ts"]
      regex: "\\bconsole\\.log\\("
      mask_comments_and_strings: true
      message: "Use the structured logger instead of console.log."
    - id: native-button-hover-guard
      paths: ["desktop/internal/app/**/*.go"]
      within: function
      all_of:
        - "\\bNewButton\\("
        - "SetBezelStyle\\("
      unless_matching: "SetShowsBorderOnlyWhileMouseInside\\("
      mask_comments_and_strings: true
      message: "Bezelled buttons must set hover border mode."
```

### `radar`

Tuning options for read-only `tea-guard report`.

| Key | Default | Description |
|-----|---------|-------------|
| `window_days` | `14` | Git history window in days. |
| `max_commits` | `200` | Maximum recent commits inspected (after applying `ignore_commit_patterns`). |
| `ignore_commit_patterns` | `[]` | Regexes matching noisy commit subjects (e.g. `^v?\d+\.\d+\.\d+$` release bumps) excluded before history metrics and `max_commits` truncation (fetches up to `max(max_commits * 10, 2000)` commits within `window_days` and emits a radar warning if the safety cap is hit). |
| `dir_depth` | `2` | Directory aggregation depth for fix-streak, revert hotspot, and topology metrics. |
| `fix_streak_threshold` | `3` | Consecutive `fix` commits in a directory required to emit `ALERT radar/fix-streak`. |
| `top_hotspots` | `10` | Max file churn hotspots shown. |
| `orphan_exclude` | `[]` | Extra globs excluded from zero-in-degree `ORPHAN` detection. |
| `top_orphans` | `20` | Max orphan modules shown. |
| `cross_domain_fix_threshold` | `3` | Minimum sibling domains touched in one fix commit to flag `CROSS_DOMAIN_FIX`. |
| `top_cross_domain_fixes` | `10` | Max cross-domain fix clusters shown. |
| `co_change_min_commits` | `3` | Minimum co-commits (`>= 2`) required to surface an unconfigured `HIDDEN_CO_CHANGE` pair (excluding pairs already covered by `co_change`, `sync.mirrors`, or `sync.key_parity`). |
| `co_change_min_confidence_pct` | `70` | Minimum confidence percentage (`1..=100`, `co_commits / min(commits_a, commits_b)`) for `HIDDEN_CO_CHANGE`. |
| `top_hidden_co_changes` | `10` | Max `HIDDEN_CO_CHANGE` pairs shown (`0` disables hidden co-change mining). |
| `bypass_min_wrapper_callers` | `3` | Minimum internal callers for a layer wrapper before flagging external `BYPASS` candidates. |
| `bypass_ignore` | `[]` | External packages excluded from `BYPASS` detection. |
| `top_bypasses` | `10` | Max bypass candidates shown. |
| `top_dirs` | `10` | Max directory fan-in/fan-out and `REVERT_HOTSPOT` entries shown. |
| `top_todos` | `10` | Max directory TODO/FIXME/HACK/XXX entries shown. |
| `top_clones` | `10` | Max cross-language AST structural `CLONE` groups shown (`0` disables clone extraction in `report`). |
| `clone_min_nodes` | `30` | Minimum named AST nodes per clone fragment in `report` (`>= 1`). |
| `clone_min_lines` | `6` | Minimum line span per clone fragment in `report` (`>= 1`). |

---

## Language Resolution (`languages`)

Most layouts are auto-discovered (monorepo nearest-ancestor `tsconfig.json`/`jsconfig.json`, JS/TS workspace `pnpm-workspace.yaml` / `package.json#workspaces` + member `package.json#exports`, `go.work`/`go.mod` with confined local `replace`, Rust crates, JVM source roots, Swift SPM `Sources/`/`Modules/`, PHP `composer.json` PSR-4, C# namespaces). Use `languages` when custom roots or include paths are needed:

```yaml
languages:
  typescript:
    tsconfig: "tsconfig.base.json"
  go:
    go_mod: "backend/go.mod"
  python:
    source_roots: ["src"]
  java:
    source_roots: ["service/src/main/java"]
  kotlin:
    source_roots: ["service/src/main/kotlin"]
  scala:
    source_roots: ["service/src/main/scala"]
  swift:
    module_roots: ["Packages/Core/Sources"]
  php:
    source_roots: ["app"]
  ruby:
    source_roots: ["lib"]
  c:
    include_dirs: ["include"]
  cpp:
    include_dirs: ["include"]
  lua:
    source_roots: ["lua"]
```

---

## Inline Suppression & Unsuppressible Rules

See [README.md](../README.md#inline-suppression-tea-guardignore) for comment syntax and [SECURITY.md](../SECURITY.md#security-model) for the authoritative list of unsuppressible security, governance, and strict-bytecode rules.
