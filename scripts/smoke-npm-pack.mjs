#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const HOST_TARGET_MAP = {
  "darwin:arm64": { id: "darwin-arm64", rustTarget: "aarch64-apple-darwin", binName: "tea-guard" },
  "darwin:x64": { id: "darwin-x64", rustTarget: "x86_64-apple-darwin", binName: "tea-guard" },
  "linux:x64": { id: "linux-x64-gnu", rustTarget: "x86_64-unknown-linux-gnu", binName: "tea-guard" },
  "linux:arm64": { id: "linux-arm64-gnu", rustTarget: "aarch64-unknown-linux-gnu", binName: "tea-guard" },
  "win32:x64": { id: "win32-x64-msvc", rustTarget: "x86_64-pc-windows-msvc", binName: "tea-guard.exe" },
};

function runChecked(cmd, args, opts = {}) {
  const res = spawnSync(cmd, args, { encoding: "utf8", ...opts });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`${cmd} ${args.join(" ")} failed (exit ${res.status}):\n${res.stdout}\n${res.stderr}`);
  }
  return res;
}

function quoteCmdArg(arg) {
  return /[\s"&|<>^()]/.test(arg) ? `"${arg.replace(/"/g, '""')}"` : arg;
}

function findWinNpmCliJs() {
  if (process.env.npm_execpath && process.env.npm_execpath.toLowerCase().endsWith(".js") && fs.existsSync(process.env.npm_execpath)) {
    return process.env.npm_execpath;
  }
  const bundled = path.join(path.dirname(process.execPath), "node_modules/npm/bin/npm-cli.js");
  return fs.existsSync(bundled) ? bundled : null;
}

function runNpm(args, opts = {}) {
  if (process.platform !== "win32") {
    return runChecked("npm", args, opts);
  }
  const npmCliJs = findWinNpmCliJs();
  if (npmCliJs) {
    return runChecked(process.execPath, [npmCliJs, ...args], opts);
  }
  return runChecked("npm.cmd", args.map(quoteCmdArg), { ...opts, shell: true });
}

function runInstalledCli(installDir, args, cwd) {
  if (process.platform === "win32") {
    const binJs = path.join(installDir, "node_modules/@futuretea/tea-guard/bin/tea-guard.js");
    return runChecked(process.execPath, [binJs, ...args], { cwd });
  }
  const installedBin = path.join(installDir, "node_modules/.bin/tea-guard");
  return runChecked(installedBin, args, { cwd });
}

function assertManifestHygiene(mainDir, platDir) {
  const mainPkg = JSON.parse(fs.readFileSync(path.join(mainDir, "package.json"), "utf8"));
  const platPkg = JSON.parse(fs.readFileSync(path.join(platDir, "package.json"), "utf8"));
  assert.equal(mainPkg.dependencies, undefined, "main package must have zero runtime dependencies");
  assert.equal(platPkg.dependencies, undefined, "platform package must have zero dependencies");
  for (const pkg of [mainPkg, platPkg]) {
    const scripts = pkg.scripts || {};
    for (const hook of ["preinstall", "install", "postinstall", "prepare"]) {
      assert.equal(scripts[hook], undefined, `${pkg.name} must not declare ${hook} script`);
    }
  }
  return mainPkg;
}

function packAndInstallOffline(mainDir, platDir, packDir, installDir, targetId) {
  const packPlat = runNpm(["pack", "--pack-destination", packDir], { cwd: platDir });
  const packMain = runNpm(["pack", "--pack-destination", packDir], { cwd: mainDir });
  const platTgz = path.join(packDir, packPlat.stdout.trim().split(/\r?\n/).pop());
  const mainTgz = path.join(packDir, packMain.stdout.trim().split(/\r?\n/).pop());

  fs.writeFileSync(
    path.join(installDir, "package.json"),
    JSON.stringify({ name: "smoke-consumer", private: true }, null, 2)
  );
  runNpm(
    ["install", "--omit=dev", "--no-audit", "--no-fund", "--offline", platTgz, mainTgz],
    { cwd: installDir }
  );

  const installedPkgs = fs.readdirSync(path.join(installDir, "node_modules/@futuretea")).sort();
  assert.deepEqual(installedPkgs, ["tea-guard", `tea-guard-${targetId}`].sort());
  const topModules = fs
    .readdirSync(path.join(installDir, "node_modules"))
    .filter((n) => !n.startsWith("."));
  assert.deepEqual(topModules, ["@futuretea"], `unexpected transitive deps: ${topModules.join(", ")}`);
}

function verifyInstalledCli(installDir, sampleRepo, expectedVersion) {
  const verRes = runInstalledCli(installDir, ["--version"], sampleRepo);
  assert.ok(verRes.stdout.includes(expectedVersion), `unexpected --version output: ${verRes.stdout}`);

  fs.writeFileSync(path.join(sampleRepo, "src/index.ts"), "export const ok = 1;\n");
  const checkRes = runInstalledCli(installDir, ["check", "--all", "--format", "json"], sampleRepo);
  const checkJson = JSON.parse(checkRes.stdout);
  assert.equal(checkJson.schema_version, 1);
  assert.equal(checkJson.complete, true);
  assert.equal(checkJson.exit_code, 0);

  const rulesRes = runInstalledCli(installDir, ["rules", "--format", "json"], sampleRepo);
  const rulesJson = JSON.parse(rulesRes.stdout);
  assert.equal(rulesJson.schema_version, 1);
  assert.ok(rulesJson.active_count > 0);
}

function main() {
  const { values } = parseArgs({
    options: { binary: { type: "string" }, help: { type: "boolean", short: "h" } },
  });
  if (values.help) {
    console.log("Usage: node scripts/smoke-npm-pack.mjs [--binary target/release/tea-guard]");
    return;
  }
  const hostKey = `${process.platform}:${process.arch}`;
  const target = HOST_TARGET_MAP[hostKey];
  if (!target) throw new Error(`Unsupported host platform: ${hostKey}`);

  const binPath = path.resolve(
    values.binary || path.join(REPO_ROOT, "target/release", target.binName)
  );
  if (!fs.existsSync(binPath)) {
    throw new Error(`Missing compiled binary at ${binPath}; build with \`cargo build --release\` first`);
  }

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "tea-guard-npm-smoke-"));
  try {
    const artifactsDir = path.join(tmpRoot, "artifacts");
    const stageDir = path.join(tmpRoot, "staged");
    const packDir = path.join(tmpRoot, "packs");
    const installDir = path.join(tmpRoot, "consumer");
    const sampleRepo = path.join(tmpRoot, "sample-repo");
    fs.mkdirSync(path.join(artifactsDir, target.rustTarget), { recursive: true });
    for (const d of [packDir, installDir, path.join(sampleRepo, "src")]) {
      fs.mkdirSync(d, { recursive: true });
    }
    fs.copyFileSync(binPath, path.join(artifactsDir, target.rustTarget, target.binName));

    runChecked(process.execPath, [
      path.join(REPO_ROOT, "scripts/stage-npm-packages.mjs"),
      "--artifacts-dir", artifactsDir,
      "--out-dir", stageDir,
      "--only", target.id,
    ]);

    const mainDir = path.join(stageDir, "tea-guard");
    const platDir = path.join(stageDir, `tea-guard-${target.id}`);
    const mainPkg = assertManifestHygiene(mainDir, platDir);
    packAndInstallOffline(mainDir, platDir, packDir, installDir, target.id);
    verifyInstalledCli(installDir, sampleRepo, mainPkg.version);

    console.log(
      `npm pack smoke OK: @futuretea/tea-guard@${mainPkg.version} (${target.id}), 0 extra deps, check + rules JSON verified`
    );
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

main();
