# tea-guard

[![CI](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml/badge.svg)](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml)
[![npm version](https://img.shields.io/npm/v/%40futuretea%2Ftea-guard)](https://www.npmjs.com/package/@futuretea/tea-guard)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

[English](README.md) | **简体中文**

基于 Rust 编写的跨语言、单二进制仓库控熵与架构门禁 CLI。

`tea-guard` 原生支持 **TypeScript/JavaScript**、**Go**、**Python**、**Rust**、**Java**、**Kotlin**、**Scala**、**Swift**、**PHP**、**Ruby**、**C#**、**C/C++** 和 **Lua**，提供确定性架构依赖边界、目录结构卫生、文档/Skill 路径防漂移、diff 模式跨文件协同改动契约、增量体量与复杂度棘轮、高置信度 AST/正则规则、只读反膨胀 Git 熵雷达，以及默认拒绝的外部插件协议——且**零目标语言运行时依赖**（无需安装 `node`、`tsc`、`go`、`python`、`cargo`、`javac`、`kotlinc`、`swiftc`、`php`、`ruby`、`dotnet`、`clang` 或 `lua`）。

## 为什么需要 tea-guard？

在高频迭代与 AI 辅助编码的仓库中，纯文字规范（如 `AGENTS.md`、`REVIEW.md`）在长上下文下容易被遗忘，而各仓库手写的自定义 lint 脚本往往脆弱且绑定单一语言。`tea-guard` 与各语言原生检查器（`tsc`、`golangci-lint`、`ruff`、`clippy`）互补，用一份声明式 `tea-guard.yaml` 守住**仓库级结构不变量**——速度快到每次改动都能运行，默认按 `git diff HEAD` 增量生效，老仓库无需推倒重来即可接入。完整设计理念见 [docs/why-entropy-control.md](docs/why-entropy-control.md)。

## 核心保障

1. **内置引擎零外部运行时**：`graph`、`structure`、`docs`、`co_change`、`openapi`、`sql`、`class`、`size`、`pattern` 与 `radar` 完全依靠内置 Tree-sitter 语法解析器、纯静态解析器（`sqlparser`、`ristretto_classfile`）与本地文件系统/Git 元数据运行。
2. **外部插件默认拒绝（fail-closed）**：`tea-guard.yaml` 中声明的外部命令绝不静默执行，必须经本地授权（`tea-guard trust`）、CI 指纹白名单（`--trust-plugin <id>=<sha256>` / `TEA_GUARD_TRUSTED_PLUGINS`）或显式全量授权（`--trust-plugins`）。
3. **零配置开箱即用**：在没有 `tea-guard.yaml` 的任意仓库直接运行 `tea-guard check`，即自动启用内置增量体量棘轮、新增循环依赖拦截与高置信度代码/测试坏味道 preset。
4. **静态盲区保守放行**：动态导入、未解析的内部通配导入与 Go dot-import 绝不在 `check` 中制造误报，仅在 `--verbose` 与 `report` 中如实披露（JVM 外部通配符导入仍会生成外部依赖边，避免绕过 `forbid_imports`）。

## 安装

### npm / pnpm（推荐用于 JS/TS 仓库或快速试用）

通过平台专属 `optionalDependencies` 分发预编译原生二进制，**零 `postinstall` 脚本**：

```bash
# 免安装直接运行
npx @futuretea/tea-guard check

# 或锁定版本安装为开发依赖
pnpm add -D @futuretea/tea-guard
pnpm exec tea-guard check
```

支持的预编译平台：`darwin-arm64`、`darwin-x64`、`linux-x64-gnu`、`linux-arm64-gnu`、`win32-x64-msvc`。

### GitHub Releases（无需 Node.js，适合 Go / Python / CI 容器）

从 [GitHub Releases](https://github.com/futuretea/tea-guard/releases) 下载对应平台压缩包并核验 `SHA256SUMS.txt`。

### 从源码编译（Cargo）

```bash
cargo install --git https://github.com/futuretea/tea-guard
# 或在本地克隆目录编译安装：
cargo install --path .
```

### AI Agent Skill

本仓库内置独立的通用 Agent Skill（[skills/tea-guard/SKILL.md](skills/tea-guard/SKILL.md)），帮助 AI 编码助手正确使用 `--format agent`、遵守插件信任与锁定规则红线，并通过 `tea-guard test` 验证自定义规则：

```bash
npx skills add futuretea/tea-guard
```

## 快速上手

```bash
# 基于 HEAD 跑增量检查（支持零配置）
tea-guard check

# 跑全仓库检查并输出适合 Agent 消费的紧凑格式
tea-guard check --all --format agent

# 自动探测语言、测试、文档、SQL 迁移与 OpenAPI 规范，生成开箱通过的 tea-guard.yaml
tea-guard init

# 跑只读熵体检报告（配置合法时恒定退出码 0）
tea-guard report --format human

# 运行纯静态 pass/fail 规则自测样例集（防规则空跑或误报）
tea-guard test

# 为当前仓库配置的外部插件写入信任授权
tea-guard trust
```

`tea-guard check --format agent` 输出示例：

```text
ERROR graph/layer/app-layers src/core/order.ts:4 | Layer 'core' in 'app-layers' cannot import layer 'api' ('src/api/http.ts')
  hint: Only targets listed in 'core.can_import' are allowed
SUMMARY mode=diff scanned=184 errors=1 warnings=0 suppressed=0 unresolved=0 exit=1
```

## `tea-guard.yaml` 配置示例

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

## CLI 子命令与退出码

| 命令 | 说明 |
|------|------|
| `tea-guard check [--diff <rev\|base...> \| --all] [--scope <path\|glob>] [--files <path>...] [--write-baseline \| --prune-baseline] [--format human\|agent\|json\|github\|sarif] [--trust-plugin <id>=<sha256>] [--trust-plugins] [--verbose]` | 执行规则门禁。在有提交历史的 Git 仓库中默认按 `--diff HEAD` 增量运行（支持合并基线 `--diff <base>...` / `<base>...HEAD`）；无提交历史时自动回退为 `--all` 并提示。`--scope` 保留全仓依赖图上下文并按目标路径/glob 过滤输出；`--files` 跳过全仓扫描仅跑文件局部引擎（`size`、`pattern`、`docs`），适合 Hook 快检；`--prune-baseline` 仅裁剪已修复/重复基线条目，绝不刷入新违规。 |
| `tea-guard test [--fixtures <dir>] [--rule <rule_id>] [--scan-repo] [--sample-limit <n>] [--format human\|agent\|json]` | 纯静态内存运行 `pass/` 与 `fail/` 规则自测样例集，验证自定义规则与基线行为是否真实生效（永不执行外部插件）。支持 `--rule` 定向跑单规则样例，以及 `--scan-repo` 统计目标规则在当前仓库的存量违规总数与样例。 |
| `tea-guard report [--scope <path\|glob>] [--format human\|agent\|json\|html] [-o <path>] [--open] [--exclude-tests] [--verbose]` | 只读熵体检雷达（高频大文件热点、目录连续 `fix` 熔断、净增排行、目录拓扑与命名混用、目录级扇入扇出与环簇、源码注释 TODO/FIXME/HACK/XXX 聚合、基线收敛统计、僵尸规则、零入度孤岛模块、失效 `ignore`、冗余放宽 `override`、豁免统计与解析盲区）。`--format html` 生成零外链单文件分层热成像体检页（可配 `--open` 一键在浏览器打开或 `-o <path>` 保存）。永不执行外部插件。 |
| `tea-guard trust` | 为当前仓库配置的外部插件计算 SHA-256 指纹并写入仓库外的用户信任账本（`0600` 原子写 JSON）。 |
| `tea-guard init [--force] [--minimal]` | 自动探测仓库（语言、测试、文档、TSX 视图、SQL 迁移与方言、OpenAPI 3.x 规范）生成开箱通过的 `tea-guard.yaml`（加 `--minimal` 生成静态样板）。文件已存在且未加 `--force` 时以退出码 `2` 拒绝覆盖。 |

| 退出码 | 含义 |
|--------|------|
| `0` | 检查通过（无 `error` 级诊断），或 `report` / `trust` / `init` 执行成功。 |
| `1` | 存在 `error` 级规则违规（含未授权插件 `plugin/untrusted` 或格式错误的 `meta/invalid-ignore`）。 |
| `2` | 配置错误、无效的 YAML/glob/正则/Tree-sitter query、无效 `--diff` 引用、插件 `cwd` 越界、插件超时或插件 JSON 协议错误。 |

## 配置项速览（`tea-guard.yaml`）

> **v1.0 前提示**：配置 schema（`version: 1`）在 v1.0 前可能结合真实使用反馈演进，v1.0 起锁定兼容性。

`tea-guard` 按顺序查找 `tea-guard.yaml`、`.tea-guard.yaml`，均不存在时启用内置默认规则（`extends_defaults: true`）。

- `extends_defaults`：默认 `true`，继承内置 `size`（600/80/15/+30/+10）、增量 `graph/no-cycles` 以及 `pattern.presets`（`no-bare-to-throw`、`no-empty-catch`、`no-only-tests`）。
- `extends`：仓内受限的离线配置继承（支持路径字符串或 `{ path, sha256 }` 单次读取完整性校验，带环/深度/总节点数保护、菱形继承去重，并在 JSON 报告输出确定性 `config_digest`）。
- `locked`：防篡改锁定策略（`rules`、`forbid_inline_ignore`、`forbid_baseline`、`forbid_global_exclude`），对所有锁定祖先的最终语义状态统一校验（不受多父顺序影响）——拦住子配置 `disable`、规则覆写、`severity` 降级、阈值/开关放宽、`overrides` 顺序遮蔽与运行时绕过（`meta/locked-ignore`、`meta/locked-baseline`）。
- `baseline`：受治理外部基线文件（`path`、`fail_on_stale`、`require_reason`、`require_owner`），基于与行号无关的稳定指纹（`tg1:<24hex>`）管理存量历史债，适配 JSON OpenAPI 与不可变 SQL 迁移等不便写行内注释的文件；支持 `--write-baseline` 刷新或 `--prune-baseline` 只减不增裁剪，并自动保留既有 `reason`/`owner`。
- `governance`：防“假绿灯”配置（`on_empty_rule: off | warn | error` 拦截匹配 0 个文件的死规则，以及可选 `fixtures_dir` 指定 `tea-guard test` 样例目录）。
- `disable`：关闭指定的 preset 或规则 ID（如 `no-bare-to-throw`、`size`、`graph/no-cycles`）。
- `primitives`：声明式单入口安全原语锁（`name`、`entry`、`scope`、`exclude`、`forbid_imports` / `symbols` / `transitive`、`forbid_pattern` 或 `forbid_query` + `language`、`hint`），自动排除 `entry` 自身、自动生成指向 `entry` 的修复提示，并在 `entry` 匹配 0 个文件时报错。
- `graph`：`no_relative_parent`、多作用域 `layer_stacks`（`scope`、`exclude`、`allow_same_layer`、`can_import`）、兄弟域隔离 `isolate`（`exclude`、`allow_shared`）、循环依赖 `no_cycles`（`granularity: file | dir`、`exclude`）、禁导 `forbid_imports`（`except_from`、`symbols`、`ignore_type_only`、`transitive: true`）。
- `structure`：`paths`、`exclude`、`forbid_dir_names`、`forbid_paths`（退役路径墓碑）、`max_files_per_dir`、`max_subdirs_per_dir`、`max_depth` 与目录级 `overrides`。
- `docs`：可选的仓内路径防漂移检查（`paths`、`exclude`、`roots`、`ignore_patterns`），支持 `README.md`、`REVIEW.md`、`AGENTS.md`、`docs/**/*.md` 与项目 Skill，在 `--diff` 和 `--all` 模式下均生效并跳过代码块与非根路径词元。
- `co_change`：diff 模式跨文件协同改动契约（`id`、`when`、`exclude`、可选针对增删改行的 `when_matching` 正则、`require`、`require_all`），确保源改动或删除时同步更新派生文件、清单或迁移脚本。
- `openapi`：可选的纯静态 OpenAPI 3.0/3.1（YAML/JSON）契约门禁（`paths`、`exclude`、多分组 `groups`、`route_prefixes`、`require_operation_id`、`allowed_tags`、`require_security`、`forbid_route_overlap`、`require_explicit_response_fields`、`require_enum_parameters`、`require_response_envelope`、`forbid_remote_refs`），支持仓内受限 `$ref` 解析与循环检测。
- `sql`：可选的纯静态 SQL DDL 与迁移契约门禁（`preset`：`safe`［确定性静态 Bug 规则］| `recommended`［按方言自动展开的推荐工程护栏］且支持任意字段显式覆盖、`dialect`：`generic` | `postgresql` | `mysql` | `sqlite`、`paths`、`exclude`、语句级门禁 `forbid_destructive_ddl` / `forbid_unqualified_dml` / `require_if_not_exists`、终态结构契约 `require_primary_key` / `require_explicit_nullability` / `require_table_comment` / `require_column_comment` / `required_indexes`（支持 `unique`、`leading_only` 与部分索引 `where_clause`）、关系/索引/多租户完整性 `check_foreign_key_integrity` / `require_foreign_key_index` / `forbid_cascade_delete` / `forbid_redundant_indexes` / `forbid_fk_cycles` / `forbid_check_constraints` / `forbid_composite_foreign_keys` / `forbid_foreign_keys_on`（指定表名或 `"*"`）/ `multi_tenant`、迁移纪律 `forbid_modify_existing_migrations` / `forbid_duplicate_migration_versions`、方言级在线 DDL 与类型门禁 `check_transaction_safety` / `require_concurrent_index`（仅覆盖 `CREATE INDEX`，`sqlparser 0.64` 暂不支持解析 `DROP INDEX CONCURRENTLY`）/ `require_lock_timeout` / `require_not_valid_constraints` / `forbid_table_rewrite_ddl` / `require_utf8mb4` / `require_strict_tables` / `forbid_float_types` / `require_timestamptz`，以及静态 AST `schema_snapshot` 漂移检测）；按路径顺序静态 replay、无需连接活库，并在方言与规则错配时启动即报错。
- `class`：可选的纯 Rust JVM `.class` 字节码架构门禁（支持 `classes_dirs` 及 Maven/Gradle 输出目录自动发现、`require_bytecode`、`packages`、`exclude_packages`、`exclude_tests`、`severity`，内置 `forbid_reflection` / `forbid_field_injection` / `forbid_package_cycles` 护栏，以及类 ArchUnit 声明式 `rules`：`select` + `must` / `forbid`，覆盖 `*`/`**` 包通配、类名正则、修饰符、注解、传递 `extend`/`implement`、真实字节码依赖 `depend_on`/`depend_on_annotated` 与方法调用 `call_methods`）；进程内直接解析 `.class`、零 JVM 运行时依赖，并借助 `SourceFile` + `LineNumberTable` 映回精确源码行号；本地缺/过期 `.class` 时默认告警跳过，CI 环境、`require_bytecode: true` 或 `governance.on_empty_rule: error` 时自动升级为 error 阻断。
- `size`：四态增量棘轮，支持可选警告/强制双档位阈值（`exclude_tests`、`warn_file_lines`、`max_file_lines`、`warn_func_lines`、`max_func_lines`、`warn_cyclomatic`、`max_cyclomatic`、`legacy_growth_limit`、`legacy_func_growth_limit`、`exclude` 与按路径分档的 `overrides`）。
- `languages`：Monorepo 多 `tsconfig.json` 就近自动发现（或显式 `languages.typescript.tsconfig`）、Go `go.work`/`go.mod` 与仓内受限本地 `replace` 解析、Python `source_roots`、Rust crate 解析、共享 JVM（`java`/`kotlin`/`scala`）自动推导/可配 `source_roots`、跨语言解析、外部通配符依赖边、高置信内联全限定注解/类型/表达式调用提取（防局部变量遮蔽）以及无歧义同包 Java 隐式类引用解析（字节码/反射/传递继承分析见 `class` 引擎）、Swift SPM 模块自动发现（`languages.swift.module_roots`）、PHP `composer.json` PSR-4 与命名空间索引（`languages.php.source_roots`）、Ruby `require`/`require_relative`（`languages.ruby.source_roots`）、C# 命名空间与类型索引、C/C++ `#include` 解析（`languages.c.include_dirs` / `languages.cpp.include_dirs`）及 Lua `require` 解析（`languages.lua.source_roots`）。
- `pattern`：内置 `presets`（默认启用 `no-bare-to-throw`、`no-empty-catch`、`no-only-tests`；可选启用全语言 `no-bare-todo`）与自定义 `rules`（`regex` 支持可选 `mask_comments_and_strings: true` 语法树遮罩与线性时间 `multiline: true`，或 Tree-sitter `query` + `language`），`--diff` 模式下支持多行跨度与块内纯删除锚点精确命中。
- `radar`：`window_days`、`max_commits`、`dir_depth`、`fix_streak_threshold`、`top_hotspots`、`orphan_exclude`、`top_orphans`、`cross_domain_fix_threshold`、`top_cross_domain_fixes`、`bypass_min_wrapper_callers`、`bypass_ignore`、`top_bypasses`、`top_dirs`、`top_todos`（输出目录拓扑与命名混用、目录级扇入扇出与环簇、源码注释 TODO/FIXME/HACK/XXX 聚合、基线收敛统计、零入度 `ORPHAN`、未命中 `STALE_IGNORE`、冗余放宽 `STALE_OVERRIDE`、跨兄弟域共现修复 `CROSS_DOMAIN_FIX` 与外部依赖原语旁路 `BYPASS`）。

## 行内抑制（`tea-guard:ignore`）

每条抑制注释都**必须**同时写明 `rule_id` 和 `--` 后的具体原因：

```ts
// tea-guard:ignore size/file-lines -- generated client file (首行代码前的顶部注释作用于文件级诊断)

// tea-guard:ignore graph/layer/app-layers -- intentional adapter bridge (独立注释行作用于下一行)
import { bridge } from "@/server/bridge";

expect(() => run()).toThrow(); // tea-guard:ignore pattern/no-bare-to-throw -- 行尾注释作用于当前行
```

- 缺少 `rule_id` 或 `-- <reason>` 会触发不可抑制的 `meta/invalid-ignore` 错误。
- 安全与完整性规则 `plugin/untrusted` 与 `meta/invalid-ignore` **永远不可抑制**。

## 外部插件协议 v1

外部插件通过信任校验后，直接以 `argv` 数组方式拉起（绝不经过 `sh -c`）：

```yaml
plugins:
  - id: schema-policy
    argv: ["pnpm", "exec", "vitest", "run", "src/db/schema.spec.ts"]
    cwd: "."
    protocol: exit-code # 或 "json"
    timeout_ms: 30000   # 上限 300000
```

### 信任账本与指纹
- 账本路径优先级：`TEA_GUARD_CONFIG_DIR/trusted.json` > `XDG_CONFIG_HOME/tea-guard/trusted.json` > `~/.config/tea-guard/trusted.json`。
- 内容指纹对 `("v2", id, argv, rel_cwd, protocol)` 做 SHA-256 哈希，同一插件配置在不同工作目录、`git worktree` 和 CI runner 上产出一致的 64 位摘要；修改 `id`、`argv`、`cwd` 或 `protocol` 会立即失效。
- 本地账本按仓库规范 Git 公共目录（`--git-common-dir`，天然共享给关联 `git worktree` 且防跨仓复制重放）或非 Git 目录的规范根路径隔离。
- 临时 PR CI 请优先使用 `--trust-plugin <id>=<sha256>`（可重复）或 `TEA_GUARD_TRUSTED_PLUGINS`（逗号/换行分隔）精确放行已审定插件，而非无条件放行的 `--trust-plugins`；`tea-guard trust` 会直接输出可复制的 `<id>=<sha256>`。
- `cwd` 经规范化并严格限制在 `canonical_repo_root` 内（通过 `..` 或符号链接逃逸将以退出码 `2` 终止）。

### 传给插件的环境变量契约

| 变量 | `--diff <rev>` 模式 | `--all` 模式 |
|------|---------------------|--------------|
| `TEA_GUARD_REPO_ROOT` | 仓库根目录的规范绝对路径 | 同左 |
| `TEA_GUARD_MODE` | `diff` | `all` |
| `TEA_GUARD_DIFF_BASE` | 解析后的 diff 基准引用（如 `HEAD`） | 空字符串（`""`） |
| `TEA_GUARD_CHANGED_FILES_FILE` | 包含 `\n` 分隔的变更相对 POSIX 路径的临时文件（退出/超时自动删除） | 包含 `\n` 分隔的全部扫描相对 POSIX 路径的临时文件（退出/超时自动删除） |

### 输出协议
- **`exit-code`**：退出码 `0` 通过；非零输出一条 `plugin/<id>` 错误诊断并附 stderr/stdout 尾部摘要；拉起失败或超时以退出码 `2` 结束。
- **`json`**：退出码 `0` 或 `1`，stdout 输出诊断 JSON 数组（必填 `file` 和 `message`；可选 `line`、`severity` 默认 `error`、`rule_id` 默认 `plugin/<id>`、`why`、`hint`；stdout 上限 `4 MiB`）。退出码 `>= 2`、非法 JSON、拉起失败或超时以退出码 `2` 结束。

## 发版流程（维护者）

1. 在 `Cargo.toml` 与 `npm/tea-guard/package.json`（含 `optionalDependencies`）中同步升级 `version`。
2. 在 GitHub 仓库配置具有 `@futuretea` scope 发布权限的 `NPM_TOKEN` Secret。
3. 推送匹配标签（如 `git tag vX.Y.Z && git push origin vX.Y.Z`）触发 `.github/workflows/release.yml`，自动构建 5 平台二进制、创建带 `SHA256SUMS.txt` 的 GitHub Release，并依次发布平台包与 `@futuretea/tea-guard`（公开仓库自动附加 npm `--provenance`）。

## 贡献、安全与许可证

- **变更记录**：见 [CHANGELOG.md](CHANGELOG.md)。
- **参与贡献**：见 [CONTRIBUTING.md](CONTRIBUTING.md)（本地构建、测试与分层架构约定）。
- **安全策略**：见 [SECURITY.md](SECURITY.md)（插件信任模型与漏洞反馈方式）。
- **开源协议**：[Apache-2.0](LICENSE) © 2026 futuretea。
