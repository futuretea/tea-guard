import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("benchmark.mjs", import.meta.url));

function run(candidate, ...args) {
  const dir = mkdtempSync(path.join(tmpdir(), "benchmark-test-"));
  try {
    const repo = path.join(dir, "target repo");
    mkdirSync(repo);
    const trace = path.join(dir, "trace");
    writeFileSync(trace, "");
    for (const side of ["old", "new"]) {
      writeFileSync(path.join(dir, `${side} bin`), `#!/bin/sh
set -eu
echo "${side} $*" >> "$TRACE"
[ -z "$TEA_GUARD_TRUSTED_PLUGINS" ] && [ "$TEA_GUARD_CONFIG_DIR" != "$TMPDIR" ] || exit 2
${side === "new" ? candidate : ""}
printf 'same output\\n'
if [ "$1" = check ]; then exit 1; fi
`, { mode: 0o700 });
    }
    const result = spawnSync(process.execPath, [script, "--repo", "target repo",
      "--old", "old bin", "--new", "new bin", ...args], {
      cwd: dir, encoding: "utf8",
      env: {
        ...process.env, TMPDIR: dir, TRACE: trace, GIT_DIR: path.join(dir, "other.git"),
        GIT_INDEX_FILE: path.join(dir, "other.index"), TEA_GUARD_CONFIG_DIR: dir,
        TEA_GUARD_TRUSTED_PLUGINS: "unused",
      },
    });
    assert.ifError(result.error);
    assert.deepEqual(readdirSync(repo), []);
    assert.deepEqual(readdirSync(dir).filter(name => name.startsWith("tea-guard-bench-")), []);
    return { ...result, trace: readFileSync(trace, "utf8").trim() };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("alternates paired runs for all scenarios and accepts matching check findings", () => {
  const result = run("", "--runs", "2", "--diff", "HEAD~1");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  const commands = ["check --diff HEAD~1 --format json", "check --format json",
    "check --all --format json", "report --format json", "report --format html"];
  const order = ["old", "new", "new", "old", "old", "new"];
  assert.equal(result.trace, commands.flatMap(cmd => order.map(side => `${side} ${cmd}`)).join("\n"));
  assert.match(result.stdout, /Median of 2 alternating pairs after 1 warmup/);
  assert.equal(result.stdout.match(/\| matched/g)?.length, 5);
  assert.match(result.stdout, /check --all --format json \| exit 1/);
  assert.match(result.stdout, /report --format html \| exit 0/);
});

for (const [candidate, message] of [
  ["printf different", "stdout mismatch"],
  ["printf different >&2", "stderr mismatch"],
  ["echo 'same output'; exit 0", "code mismatch"],
  ["exit 2", "unexpected exit 2"],
  ["exit 0", "empty stdout"],
]) {
  test(`stops on ${message}`, () => {
    const result = run(candidate, "--warmup", "0", "--runs", "1");
    assert.equal(result.status, 1);
    assert.match(result.stderr, /check --diff HEAD~100 .*run 1, new/);
    assert.ok(result.stderr.includes(message), result.stderr);
    assert.doesNotMatch(result.stderr, /different/);
    assert.equal(result.trace.split("\n").length, 2);
  });
}

test("does not inherit the caller's Git directory or index", () => {
  const result = run('[ -z "${GIT_DIR-}${GIT_INDEX_FILE-}" ] || exit 2', "--warmup", "0", "--runs", "1");
  assert.equal(result.status, 0, result.stderr);
});

test("rejects a temporary directory inside the target before starting measurements", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "benchmark-test-"));
  try {
    const result = spawnSync(process.execPath, [script, "--repo", dir,
      "--old", process.execPath, "--new", process.execPath], {
      encoding: "utf8", env: { ...process.env, TMPDIR: dir },
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /TMPDIR/);
    assert.deepEqual(readdirSync(dir), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("rejects invalid counts before running a binary", () => {
  for (const args of [["--runs", "0"], ["--warmup=1.5"]]) {
    const result = run("", ...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /must be an integer/);
    assert.equal(result.trace, "");
  }
});

test("enforces optional wall-time regression threshold when both pct and ms limits are exceeded", () => {
  const result = run(
    "sleep 0.08",
    "--warmup",
    "0",
    "--runs",
    "1",
    "--max-regression-pct",
    "10",
    "--min-regression-ms",
    "20"
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /wall-time regression exceeded/);
});

test("supports --synthetic-stress without requiring --repo", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "benchmark-stress-test-"));
  try {
    for (const side of ["old", "new"]) {
      writeFileSync(
        path.join(dir, `${side} bin`),
        "#!/bin/sh\nset -eu\n[ -f tea-guard.yaml ] && [ -d .git ] || exit 2\nprintf 'ok\\n'\n",
        { mode: 0o700 }
      );
    }
    const result = spawnSync(
      process.execPath,
      [
        script,
        "--synthetic-stress",
        "--stress-files",
        "12",
        "--old",
        "old bin",
        "--new",
        "new bin",
        "--warmup",
        "0",
        "--runs",
        "1",
      ],
      { cwd: dir, encoding: "utf8", env: { ...process.env, TMPDIR: dir } }
    );
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /check --diff HEAD~1 --format json \| exit 0/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
