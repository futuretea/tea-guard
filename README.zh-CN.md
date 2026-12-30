# tea-guard

[![CI](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml/badge.svg)](https://github.com/futuretea/tea-guard/actions/workflows/ci.yml)
[![npm version](https://img.shields.io/npm/v/%40futuretea%2Ftea-guard)](https://www.npmjs.com/package/@futuretea/tea-guard)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

[English](README.md) | **简体中文**

基于 Rust 编写的跨语言、单二进制仓库控熵与架构门禁 CLI。

`tea-guard` 提供确定性架构依赖边界、目录结构卫生、文档/Skill 路径防漂移、diff 模式跨文件协同改动契约、纯静态 OpenAPI/SQL/JVM `.class` 字节码契约门禁、增量体量与复杂度棘轮、高置信度 AST/正则规则、防篡改团队治理（`extends`/`locked`/`baseline`）、只读 Git 熵雷达以及默认拒绝的外部插件协议。原生支持 **TypeScript/JavaScript**、**Go**、**Python**、**Rust**、**Java**、**Kotlin**、**Scala**、**Swift**、**PHP**、**Ruby**、**C#**、**C/C++** 和 **Lua**，且**零目标语言运行时依赖**（无需安装 `node`、`tsc`、`go`、`python`、`cargo`、`javac`、`kotlinc`、`swiftc`、`php`、`ruby`、`dotnet`、`clang` 或 `lua`）。

## 为什么需要 tea-guard？

在高频迭代与 AI 辅助编码的仓库中，纯文字规范（如 `AGENTS.md`、`REVIEW.md`）在长上下文下容易被遗忘，而各仓库手写的自定义 lint 脚本往往脆弱且绑定单一语言。`tea-guard` 与各语言原生检查器（`tsc`、`golangci-lint`、`ruff`、`clippy`）互补，用一份声明式 `tea-guard.yaml` 守住**仓库级结构不变量**——速度快到每次改动都能运行，默认按 `git diff HEAD` 增量生效，老仓库无需推倒重来即可接入。完整设计理念见 [docs/why-entropy-control.md](docs/why-entropy-control.md)（English）。

## 核心保障

1. **内置引擎零外部运行时**：`graph`、`structure`、`docs`、`co_change`、`sync`、`openapi`、`sql`、`class`、`size`、`clones`、`pattern` 与 `radar` 完全依靠内置 Tree-sitter 语法解析器、纯静态解析器（`sqlparser`、`ristretto_classfile`）与本地文件系统/Git 元数据运行。
2. **外部插件默认拒绝（fail-closed）**：`tea-guard.yaml` 中声明的外部命令绝不静默执行，必须经本地授权（`tea-guard trust`）、CI 指纹白名单（`--trust-plugin <id>=<sha256>` / `TEA_GUARD_TRUSTED_PLUGINS`）或显式全量授权（`--trust-plugins`）。
3. **零配置开箱即用**：在没有 `tea-guard.yaml` 的任意仓库直接运行 `tea-guard check`，即自动启用内置增量体量棘轮、新增循环依赖拦截与高置信度代码/测试坏味道 preset。
4. **静态盲区保守放行**：动态导入、未解析的内部通配导入与 Go dot-import 绝不在 `check` 中制造误报，仅在 `--verbose` 与 `report` 中如实披露（JVM 外部通配符导入仍会生成外部依赖边，避免绕过 `forbid_imports`）。

## 安装

### Homebrew（macOS / Linux，推荐全局原生安装）

```bash
brew install futuretea/tap/tea-guard
```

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
npx skills add futuretea/tea-guard --skill tea-guard -g
```

该 Skill 同时附带零额外运行时依赖的离线 [tea-guard.yaml 配置速查](skills/tea-guard/references/configuration.md)、[变更复用审查指南](skills/tea-guard/references/reuse-review.md)、[Agent Stop Hook 与 pre-commit 配置模板](skills/tea-guard/references/agent-hooks.md)、[按投入产出比排序的熵债治理流程](skills/tea-guard/references/entropy-remediation.md)，以及 [Go](skills/tea-guard/references/go-mutation.md) 和
[TypeScript + Vitest](skills/tea-guard/references/ts-mutation.md) 的可选变异测试指南与脚本。
以上命令将 Skill 安装到目标仓库之外的用户目录。需要验证关键断言时，再按指南在已获授权的隔离环境中准备依赖。
单独安装 CLI 不包含这些脚本，静态检查也不会执行它们。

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

# 查看合并继承与锁定后的生效规则清单或单条规则说明
tea-guard rules --format human

# 运行纯静态 pass/fail 规则自测样例集（需先在 .tea-guard/tests/<rule_id>/{pass,fail} 创建样例）
tea-guard test

# 为当前仓库配置的外部插件写入信任授权
tea-guard trust
```

> **提示**：在尚未创建 `.tea-guard/tests/<rule_id>/{pass,fail}`（或 `governance.fixtures_dir`）样例目录前，直接执行 `tea-guard test` 会以退出码 `2` 报错。目录结构与 `case.yaml` 格式见 [Governance & Self-Test Fixtures](docs/configuration.md#governance--self-test-fixtures)（English）。

[可选的 Go 断言检查](docs/testing-quality.md)提供可运行的规则与正反样例。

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

**全局参数**（可放在任意子命令前或后）：`--config <path>`（显式指定配置文件路径）、`--root <dir>`（仓库根目录，默认当前目录）。

| 命令 | 说明 |
|------|------|
| `tea-guard check [--diff <rev\|base...> \| --all \| --staged] [--scope <path\|glob>] [--files <path>...] [--fail-on error\|warn\|none] [--warning-exit-code <3-255>] [--no-inline-ignores] [-o, --output <path>] [--write-baseline \| --prune-baseline] [--format human\|agent\|json\|github\|sarif] [--trust-plugin <id>=<sha256>] [--trust-plugins] [--verbose]` | 执行规则门禁。在有提交历史的 Git 仓库中默认按 `--diff HEAD` 增量运行（支持合并基线 `--diff <base>...` / `<base>...HEAD`）；`--staged` 直接基于 Git 暂存区快照检查（忽略工作区未暂存改动并在配置存在未暂存漂移时快速中止）；`--scope` 保留全仓依赖图上下文并过滤输出；`--files` 仅跑文件局部引擎（JSON 中标记 `complete: false`）；`--fail-on` / `--warning-exit-code` 自定义 CI 退出策略；`--no-inline-ignores` 纯内存审计行内忽略；`-o/--output` 将报告直接落盘。`--write-baseline` 与 `--prune-baseline` 强制全仓扫描，且与 `--diff`、`--staged`、`--scope`、`--files`、`--no-inline-ignores` 互斥。 |
| `tea-guard rules [--engine <name>] [--locked-only] [--include-disabled] [--explain <rule_id>] [--format human\|agent\|json]` | 列出并解释经过 `extends`、`extends_defaults` 与 preset 合并后的生效/禁用/锁定规则（只读，永不执行外部插件）。 |
| `tea-guard test [--fixtures <dir>] [--rule <rule_id>] [--scan-repo] [--sample-limit <n>] [--format human\|agent\|json]` | 纯静态内存运行 `pass/` 与 `fail/` 规则自测样例集，验证自定义规则与基线行为是否真实生效（永不执行外部插件）。支持 `--rule` 定向跑单规则样例，以及 `--scan-repo` 统计目标规则在当前仓库的存量违规总数与样例。 |
| `tea-guard report [--scope <path\|glob>] [--format human\|agent\|json\|html] [-o, --output <path>] [--open] [--exclude-tests] [--verbose]` | 只读熵体检雷达（高频大文件热点、目录连续 `fix` 熔断、回滚热点、净增排行、跨语言 AST 结构克隆、隐性协同改动、目录拓扑与命名混用、目录级扇入扇出与环簇、源码注释 TODO/FIXME/HACK/XXX 聚合、基线收敛统计、僵尸规则、零入度孤岛模块、失效 `ignore`、冗余放宽 `override`、豁免统计与解析盲区）。`--format html` 生成零外链单文件分层热成像体检页（可配 `--open` 一键在浏览器打开——仅支持 `--format html`，否则退出码 `2`——或用 `-o, --output <path>` 保存）。永不执行外部插件。 |
| `tea-guard trust` | 为当前仓库配置的外部插件计算 SHA-256 指纹并写入仓库外的用户信任账本（`0600` 原子写 JSON）。 |
| `tea-guard init [--force] [--minimal]` | 自动探测仓库（语言、测试、文档、TSX 视图、SQL 迁移与方言、OpenAPI 3.x 规范）生成开箱通过的 `tea-guard.yaml`（加 `--minimal` 生成静态样板）。文件已存在且未加 `--force` 时以退出码 `2` 拒绝覆盖。 |

| 退出码 | 含义 |
|--------|------|
| `0` | `check` 通过（或 `--fail-on none` 且无不可抑制的安全/治理错误）、`test` 全部样例通过，或 `report` / `rules` / `trust` / `init` 执行成功。 |
| `1` | 按 `--fail-on` 触发规则失败（默认 `error`）、任意不可抑制的安全/治理/严格字节码错误（即使传入 `--fail-on none` 仍返回 `1`，含 `plugin/untrusted`、`meta/invalid-ignore`、`meta/locked-*`、`meta/baseline-*`），或 `tea-guard test` 存在失败样例。 |
| `2` | 配置/YAML/schema/继承/基线错误、`locked` 策略违例、`--staged` 检测到配置未暂存漂移、无效 glob/正则/Tree-sitter query/`--diff` 引用/`--warning-exit-code`、缺少样例目录或 `--rule`/`--explain` 无匹配、非 HTML 格式使用 `--open`、插件 `cwd` 越界、插件超时或插件 JSON 协议错误（`--format json` 下同时输出结构化 JSON 错误封套）。 |
| `3–255` | 显式传入 `--warning-exit-code <N>` 且仅存在警告时返回的自定义退出码。 |

## 配置总览（`tea-guard.yaml`）

> **v1.0 前提示**：配置 schema（`version: 1`）在 v1.0 前可能结合真实使用反馈演进，v1.0 起锁定兼容性。

`tea-guard` 按顺序查找 `--config <path>`、`tea-guard.yaml`、`.tea-guard.yaml`，均不存在时启用内置默认规则（`extends_defaults: true`）。所有配置节均开启严格字段校验（`deny_unknown_fields`）。完整字段定义、默认值与最小可用 YAML 示例见 **[docs/configuration.md](docs/configuration.md)（English）**。

| 分类 | 配置节 | 能力摘要 |
|------|--------|---------|
| **顶层与团队治理** | `version`、`extends_defaults`、`disable`、`exclude`、`extends`、`locked`、`baseline`、`governance` | 内置默认规则（`size` 600/80/15、增量 `graph/no-cycles`、默认 preset）、全局排除、列表式仓内离线继承 `extends`（可选 `sha256` 校验）、单调防篡改 `locked`、基于指纹的外部 `baseline`、`on_empty_rule` 与 `tea-guard test` 样例配置（[详情](docs/configuration.md#governance-inheritance--baseline)）。 |
| **架构与目录卫生** | `graph`、`primitives`、`structure`、`docs`、`co_change` | 多作用域 `layer_stacks`（支持栈级与单层 `allow_same_layer`）、兄弟域 `isolate`、`file`/`dir` 环检测、传递 `forbid_imports`、`no_relative_parent`、单入口安全原语锁 `primitives`、目录上限与墓碑、Markdown 路径/链接防漂移与本机路径拦截、diff 协同改动契约（[详情](docs/configuration.md#architecture--hygiene-engines)）。 |
| **静态契约与字节码** | `openapi`、`sql`、`class` | 纯静态 OpenAPI 3.0/3.1 契约门禁（多分组与仓内 `$ref`）、SQL DDL/迁移回放（`generic`/`postgresql`/`mysql`/`sqlite`、`safe`/`recommended` preset、在线 DDL 与快照漂移）以及纯 Rust JVM `.class` 字节码架构门禁（[详情](docs/configuration.md#static-contract--bytecode-engines)）。 |
| **体量、克隆、模式、雷达与语言** | `size`、`clones`、`pattern`、`radar`、`languages` | 四态增量体量棘轮（支持警告/强制双档阈值 `warn_*`/`max_*`）、跨语言 AST 结构克隆门禁（`clones`）、默认与可选 `no-bare-todo` preset、语法树遮罩/多行/作用域正则与 Tree-sitter query 规则、Git 与克隆熵雷达调优及各语言解析覆写（[详情](docs/configuration.md#size-pattern--radar)）。 |

## 官方 GitHub Action（`action.yml`）

仓库根目录内置复合 GitHub Action（[action.yml](action.yml)），自动下载并经 `SHA256SUMS.txt` 校验预编译二进制，支持 PR 合并基线增量检查（`--diff <base>...HEAD`）、单条置顶更新的 PR 汇总评论（含源码 `#L` 跳转、折叠警告与 Job Summary），以及可选的 diff hunk 行内 Review 评论与 SARIF 报告输出。

## 行内抑制（`tea-guard:ignore`）

每条抑制注释都**必须**同时写明 `rule_id` 和 `--` 后的具体原因：

```ts
// tea-guard:ignore size/file-lines -- generated client file (首行代码前的顶部注释作用于文件级诊断)

// tea-guard:ignore graph/layer/app-layers -- intentional adapter bridge (独立注释行作用于下一行)
import { bridge } from "@/server/bridge";

expect(() => run()).toThrow(); // tea-guard:ignore pattern/no-bare-to-throw -- 行尾注释作用于当前行
```

- 在同一代码行上方连续堆叠多条独立 `tea-guard:ignore` 注释时，全部作用于该目标代码行；规则名不匹配或隔行失配时，诊断会自动附加近邻提示。
- 缺少 `rule_id` 或 `-- <reason>` 会触发不可抑制的 `meta/invalid-ignore` 错误。
- 安全、治理与严格字节码完整性规则（`plugin/untrusted`、`meta/invalid-ignore`、`meta/locked-*`、`meta/baseline-*`、`error` 级 `meta/empty-rule-match` 与严格字节码模式下的 `class/*`）**永远不可抑制**——完整清单见 [SECURITY.md](SECURITY.md#security-model)（English）。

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
- 账本路径优先级：`TEA_GUARD_CONFIG_DIR/trusted.json` > `XDG_CONFIG_HOME/tea-guard/trusted.json` > `$HOME/.config/tea-guard/trusted.json`。在 Windows（默认未设置 `HOME`）上运行 `tea-guard trust` 前，请先设置 `TEA_GUARD_CONFIG_DIR`（或 `XDG_CONFIG_HOME` / `HOME`）。
- 内容指纹对 `("v2", id, argv, rel_cwd, protocol)` 做 SHA-256 哈希，同一插件配置在不同工作目录、`git worktree` 和 CI runner 上产出一致的 64 位摘要；修改 `id`、`argv`、`cwd` 或 `protocol` 会立即失效。
- 本地账本按仓库规范 Git 公共目录（`--git-common-dir`，天然共享给关联 `git worktree` 且防跨仓复制重放）或非 Git 目录的规范根路径隔离。
- 临时 PR CI 请优先使用 `--trust-plugin <id>=<sha256>`（可重复）或 `TEA_GUARD_TRUSTED_PLUGINS`（逗号、分号或换行分隔）精确放行已审定插件，而非无条件放行的 `--trust-plugins`；`tea-guard trust` 会直接输出可复制的 `<id>=<sha256>`。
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

1. 在 `Cargo.toml` 与 `npm/tea-guard/package.json`（含 `optionalDependencies`）中同步升级 `version`，并运行 `node scripts/stage-npm-packages.mjs --check-only` 校验一致。
2. 在 `CHANGELOG.md` 中将 `[Unreleased]` 归档至 `## [X.Y.Z]` 并补齐文末 compare 链接。
3. 在 GitHub 仓库配置具有 `@futuretea` scope 发布权限的 `NPM_TOKEN` Secret。
4. 推送匹配标签（如 `git tag vX.Y.Z && git push origin vX.Y.Z`）触发 `.github/workflows/release.yml`，自动构建 5 平台二进制、创建带 `SHA256SUMS.txt` 的 GitHub Release，并依次发布平台包与 `@futuretea/tea-guard`（公开仓库自动附加 npm `--provenance`）。

## 贡献、安全与许可证

- **变更记录**：见 [CHANGELOG.md](CHANGELOG.md)。
- **参与贡献**：见 [CONTRIBUTING.md](CONTRIBUTING.md)（本地构建、测试与分层架构约定）。
- **安全策略**：见 [SECURITY.md](SECURITY.md)（插件信任模型与漏洞反馈方式）。
- **开源协议**：[Apache-2.0](LICENSE) © 2026 futuretea。
