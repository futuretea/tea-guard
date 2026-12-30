#!/usr/bin/env node

import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  accessSync,
  constants,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { parseArgs } from "node:util";

const mac = process.platform === "darwin";
const usage = `Compare two trusted tea-guard binaries on the same local checkout or a synthetic stress repo.

Usage: node scripts/benchmark.mjs [--repo DIR | --synthetic-stress] --old BIN --new BIN [options]
  --repo DIR                 Existing Git repository to benchmark
  --synthetic-stress         Generate a deterministic multi-language Git stress repo in TMPDIR
  --stress-files N           Source files per synthetic stress repo (default: 120, minimum: 10)
  --diff REV                 Git base for the explicit diff check (default: HEAD~100, or HEAD~1 in stress mode)
  --warmup N                 Unmeasured pairs per scenario (default: 1, may be 0)
  --runs N                   Measured pairs per scenario (default: 5, minimum: 1)
  --max-regression-pct P     Optional wall-time regression fail threshold in percent (e.g. 10)
  --min-regression-ms M      Minimum absolute regression in ms to trigger failure (default: 50)
  -h, --help                 Show this help

Runs default, full and explicit diff checks (JSON), plus JSON and HTML reports.
Requires macOS or Linux with /usr/bin/time. No plugin trust is granted.
Fails on differing stdout, stderr or exit codes. Matching check findings (exit 1) are valid.
Example: node scripts/benchmark.mjs --repo . --old /tmp/before --new target/release/tea-guard --diff HEAD~1`;

function count(name, value, min) {
  const n = Number(value);
  if (!/^\d+$/.test(value) || !Number.isSafeInteger(n) || n < min) {
    throw new Error(`--${name} must be an integer >= ${min}`);
  }
  return n;
}

function nonNegativeFloat(name, value) {
  const n = Number(value);
  if (!Number.isFinite(n) || n < 0) {
    throw new Error(`--${name} must be a non-negative number`);
  }
  return n;
}

function resolveBinaries(values) {
  for (const key of ["old", "new"]) {
    if (!values[key]) throw new Error(`--${key} is required`);
    values[key] = path.resolve(values[key]);
    if (!statSync(values[key]).isFile()) throw new Error(`--${key} must be an executable file`);
    accessSync(values[key], constants.X_OK);
  }
}

function resolveRepoTarget(values) {
  const synthetic = Boolean(values["synthetic-stress"]);
  if (synthetic && values.repo) throw new Error("--repo and --synthetic-stress cannot be combined");
  if (!synthetic && !values.repo) throw new Error("--repo (or --synthetic-stress) is required");
  if (values.repo) {
    values.repo = path.resolve(values.repo);
    if (!statSync(values.repo).isDirectory()) throw new Error("--repo must be a directory");
  }
  return synthetic;
}

function options() {
  const { values } = parseArgs({
    options: {
      repo: { type: "string" },
      "synthetic-stress": { type: "boolean" },
      "stress-files": { type: "string" },
      old: { type: "string" },
      new: { type: "string" },
      diff: { type: "string" },
      warmup: { type: "string" },
      runs: { type: "string" },
      "max-regression-pct": { type: "string" },
      "min-regression-ms": { type: "string" },
      help: { type: "boolean", short: "h" },
    },
  });
  if (values.help) return null;
  const synthetic = resolveRepoTarget(values);
  resolveBinaries(values);
  values.synthetic = synthetic;
  values.stressFiles = count("stress-files", values["stress-files"] ?? "120", 10);
  values.diff ??= synthetic ? "HEAD~1" : "HEAD~100";
  if (!values.diff || /^-|[\x00-\x1f\x7f]/.test(values.diff)) {
    throw new Error("Invalid --diff revision");
  }
  values.warmup = count("warmup", values.warmup ?? "1", 0);
  values.runs = count("runs", values.runs ?? "5", 1);
  values.maxRegressionPct = values["max-regression-pct"] !== undefined
    ? nonNegativeFloat("max-regression-pct", values["max-regression-pct"])
    : null;
  values.minRegressionMs = nonNegativeFloat("min-regression-ms", values["min-regression-ms"] ?? "50");
  return values;
}

const GIT_OVERRIDE_ENV_KEYS = [
  "GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_IMPLICIT_WORK_TREE", "GIT_INDEX_FILE",
  "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_PREFIX", "GIT_SHALLOW_FILE",
  "GIT_GRAFT_FILE", "GIT_REPLACE_REF_BASE", "GIT_NAMESPACE",
];

function stripGitOverrides(baseEnv) {
  const env = { ...baseEnv };
  for (const key of GIT_OVERRIDE_ENV_KEYS) delete env[key];
  return env;
}

function runGit(repo, args) {
  const env = {
    ...stripGitOverrides(process.env),
    GIT_AUTHOR_NAME: "Bench",
    GIT_AUTHOR_EMAIL: "bench@example.com",
    GIT_COMMITTER_NAME: "Bench",
    GIT_COMMITTER_EMAIL: "bench@example.com",
  };
  const res = spawnSync("git", ["-c", "commit.gpgsign=false", ...args], {
    cwd: repo,
    encoding: "utf8",
    env,
  });
  if (res.status !== 0) {
    throw new Error(`git ${args.join(" ")} failed: ${res.stderr}`);
  }
}

function writeSyntheticSources(repo, fileCount) {
  const coreCount = Math.max(4, Math.floor(fileCount / 3));
  const svcCount = Math.max(4, Math.floor(fileCount / 3));
  const goCount = Math.max(2, fileCount - coreCount - svcCount);

  for (let i = 0; i < coreCount; i += 1) {
    writeFileSync(
      path.join(repo, `src/core/mod_${i}.ts`),
      `export function computeCore${i}(items: number[], floor: number): number {\n` +
        `  let acc = 0;\n` +
        `  for (let k = 0; k < items.length; k++) {\n` +
        `    const v = items[k];\n` +
        `    if (v > floor && v < ${100 + i}) {\n` +
        `      acc += v * 2;\n` +
        `    } else {\n` +
        `      acc += v;\n` +
        `    }\n` +
        `  }\n` +
        `  return acc;\n` +
        `}\n`
    );
  }
  for (let i = 0; i < svcCount; i += 1) {
    const dep = i % coreCount;
    writeFileSync(
      path.join(repo, `src/services/svc_${i}.ts`),
      `import { computeCore${dep} } from "../core/mod_${dep}";\n` +
        `export function runSvc${i}(xs: number[]): number {\n` +
        `  return computeCore${dep}(xs, ${i}) + ${i};\n` +
        `}\n`
    );
  }
  for (let i = 0; i < goCount; i += 1) {
    writeFileSync(
      path.join(repo, `pkg/worker/w_${i}.go`),
      `package worker\n\nfunc Handle${i}(xs []int, cap int) int {\n` +
        `\tsum := 0\n\tfor _, x := range xs {\n\t\tif x > cap {\n\t\t\tsum += x\n\t\t}\n\t}\n\treturn sum\n}\n`
    );
  }
}

function createSyntheticStressRepo(baseDir, fileCount) {
  const repo = path.join(baseDir, "synthetic-repo");
  mkdirSync(path.join(repo, "src/core"), { recursive: true });
  mkdirSync(path.join(repo, "src/services"), { recursive: true });
  mkdirSync(path.join(repo, "pkg/worker"), { recursive: true });
  mkdirSync(path.join(repo, "migrations"), { recursive: true });

  writeFileSync(
    path.join(repo, "tea-guard.yaml"),
    `version: 1
graph:
  layer_stacks:
    - name: layers
      scope: "src/**"
      layers:
        - name: core
          paths: ["src/core/**"]
          can_import: ["core"]
        - name: services
          paths: ["src/services/**"]
          can_import: ["core", "services"]
clones:
  enabled: true
  min_nodes: 25
  min_lines: 6
sql:
  dialect: postgresql
  preset: safe
  paths: ["migrations/*.sql"]
`
  );
  writeFileSync(path.join(repo, "go.mod"), "module example.com/stress\n\ngo 1.22\n");
  writeFileSync(
    path.join(repo, "migrations/001_init.sql"),
    "CREATE TABLE items (id BIGINT PRIMARY KEY, name TEXT NOT NULL);\n"
  );
  writeSyntheticSources(repo, fileCount);

  runGit(repo, ["init"]);
  runGit(repo, ["add", "."]);
  runGit(repo, ["commit", "-m", "feat: initial stress corpus"]);

  writeFileSync(
    path.join(repo, "src/services/svc_0.ts"),
    `import { computeCore0 } from "../core/mod_0";\n` +
      `export function runSvc0(xs: number[]): number {\n` +
      `  const base = computeCore0(xs, 1);\n` +
      `  return base > 0 ? base + 1 : 0;\n` +
      `}\n`
  );
  runGit(repo, ["add", "src/services/svc_0.ts"]);
  runGit(repo, ["commit", "-m", "fix(services): refine svc_0"]);
  return repo;
}

function peakMiB(stats) {
  // BSD time reports bytes on macOS; GNU time's %M is in KiB on Linux.
  const match = mac
    ? stats.match(/^\s*(\d+)\s+maximum resident set size$/m)
    : stats.match(/^rss=(\d+)$/m);
  if (!match) throw new Error(`Cannot read peak RSS from /usr/bin/time (${stats.length} characters)`);
  return Number(match[1]) / (mac ? 1024 ** 2 : 1024);
}

function benchmarkEnv(dir) {
  // A caller such as a Git hook may have selected a different checkout or index.
  return {
    ...stripGitOverrides(process.env), LC_ALL: "C", GIT_OPTIONAL_LOCKS: "0", GIT_NO_LAZY_FETCH: "1",
    TEA_GUARD_CONFIG_DIR: dir, TEA_GUARD_TRUSTED_PLUGINS: "",
  };
}

async function measure(bin, args, repo, env) {
  // macOS can reopen a Node pipe via /dev/fd. Linux needs a regular file for time -o.
  const output = mac ? "/dev/fd/3" : path.join(env.TEA_GUARD_CONFIG_DIR, "time");
  const flags = mac ? ["-l"] : ["-f", "rss=%M"];
  // Keep time's own output out of stderr. Stream large reports without saving their contents.
  const stdout = createHash("sha256");
  const stderr = createHash("sha256");
  let stats = "";
  let hasOutput = false;
  const start = performance.now();
  const child = spawn("/usr/bin/time", [...flags, "-o", output, bin, ...args], {
    cwd: repo, env, stdio: ["ignore", "pipe", "pipe", mac ? "pipe" : "ignore"],
  });
  if (mac) child.stdio[3].on("data", chunk => { stats += chunk; });
  child.stdout.on("data", chunk => {
    hasOutput = true;
    stdout.update(chunk);
  });
  child.stderr.on("data", chunk => stderr.update(chunk));
  const [code, signal] = await once(child, "close");
  const ms = performance.now() - start;
  if (code !== 0 && !(args[0] === "check" && code === 1)) {
    const hint = args.includes("--diff") && code === 2
      ? "check configuration and Git history (try --diff HEAD~1 for short histories); "
      : "";
    throw new Error(`unexpected ${signal ?? `exit ${code}`}; ${hint}run the command directly for details`);
  }
  if (!hasOutput) throw new Error("empty stdout");
  const rss = peakMiB(mac ? stats : readFileSync(output, "utf8"));
  return { ms, rss, code, stdout: stdout.digest("hex"), stderr: stderr.digest("hex") };
}

function median(samples, key) {
  const sorted = samples.map(sample => sample[key]).sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function comparison(samples, key) {
  const before = median(samples.old, key);
  const after = median(samples.new, key);
  const deltaPct = before ? ((after / before - 1) * 100) : null;
  const delta = deltaPct !== null ? `${deltaPct.toFixed(1)}%` : "n/a";
  return { text: `${before.toFixed(1)} -> ${after.toFixed(1)} (${delta})`, before, after, deltaPct };
}

async function compare(args, opts, env) {
  const samples = { old: [], new: [] };
  let reference;
  const command = args.join(" ");
  for (let i = -opts.warmup; i < opts.runs; i++) {
    const round = i < 0 ? `warmup ${i + opts.warmup + 1}` : `run ${i + 1}`;
    for (const side of (i + opts.warmup) % 2 ? ["new", "old"] : ["old", "new"]) {
      const label = `${command} (${round}, ${side})`;
      try {
        const result = await measure(opts[side], args, opts.repo, env);
        reference ??= result;
        for (const key of ["code", "stdout", "stderr"]) {
          if (result[key] !== reference[key]) {
            throw new Error(`${key} mismatch against the first old run`);
          }
        }
        if (i >= 0) samples[side].push(result);
      } catch (error) {
        throw new Error(`${label}: ${error.message}`);
      }
    }
  }
  const msCmp = comparison(samples, "ms");
  const rssCmp = comparison(samples, "rss");
  console.log(`${command} | exit ${reference.code} | ${msCmp.text} | ${rssCmp.text} | matched`);
  const absDeltaMs = msCmp.after - msCmp.before;
  const regressed = opts.maxRegressionPct !== null
    && msCmp.deltaPct !== null
    && msCmp.deltaPct >= opts.maxRegressionPct
    && absDeltaMs >= opts.minRegressionMs;
  return { command, regressed, deltaPct: msCmp.deltaPct, absDeltaMs };
}

async function main() {
  const opts = options();
  if (!opts) return console.log(usage);
  if (!["darwin", "linux"].includes(process.platform)) throw new Error("Requires macOS or Linux");
  accessSync("/usr/bin/time", constants.X_OK);
  const temp = realpathSync(tmpdir());
  if (opts.repo) {
    const relative = path.relative(realpathSync(opts.repo), temp);
    if (relative !== ".." && !relative.startsWith(`..${path.sep}`)) {
      throw new Error("Set TMPDIR to a directory outside --repo to avoid changing the scan");
    }
  }
  const dir = mkdtempSync(path.join(temp, "tea-guard-bench-"));
  try {
    if (opts.synthetic) {
      opts.repo = createSyntheticStressRepo(dir, opts.stressFiles);
    }
    const env = benchmarkEnv(dir);
    console.log(`Median of ${opts.runs} alternating pairs after ${opts.warmup} warmup pair(s); old -> new`);
    console.log("Command | Status | Wall time (ms) | Peak RSS (MiB) | Output");
    const regressions = [];
    // Try the history-dependent command first so shallow checkouts fail early.
    for (const args of [
      ["check", "--diff", opts.diff, "--format", "json"],
      ["check", "--format", "json"],
      ["check", "--all", "--format", "json"],
      ["report", "--format", "json"],
      ["report", "--format", "html"],
    ]) {
      const outcome = await compare(args, opts, env);
      if (outcome.regressed) regressions.push(outcome);
    }
    if (regressions.length > 0) {
      const summary = regressions
        .map(r => `${r.command} (+${r.deltaPct.toFixed(1)}%, +${r.absDeltaMs.toFixed(1)}ms)`)
        .join("; ");
      throw new Error(
        `wall-time regression exceeded >=${opts.maxRegressionPct}% and >=${opts.minRegressionMs}ms: ${summary}`
      );
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

main().catch(error => {
  console.error(`benchmark: ${error.message}\nSee node scripts/benchmark.mjs --help`);
  process.exitCode = 1;
});
