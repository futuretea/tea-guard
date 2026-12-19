'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync, spawnSync } = require('node:child_process');
const runner = path.resolve(__dirname, '../../skills/tea-guard/scripts/ts-mutation.cjs');
const { validateDependencies, candidates, classify, execute, sha } = require(runner);

test('TypeScript AST limits edits to changed operators, including TSX and Unicode', () => {
  for (const ext of ['ts','cts','mts','tsx']) {
    const text = 'const a = "😂 >= x"; // x > y\nconst b = a.length > 1 && a !== "";\nconst c = 1 < 2';
    const points = candidates('a.' + ext, text, [[2,1]]);
    assert.deepEqual(points.sort((a,b) => a.start-b.start).map(p => p.old), ['>', '&&', '!==']);
    for (const p of points) assert.ok(text.startsWith(p.old, p.start));
  }
  assert.equal(candidates('x.tsx', 'const a = <span>{n >= 1}</span>', [[1,1]]).length, 1);
  assert.throws(() => candidates('x.ts', 'const = ;', [[1,1]]));
});

test('dependency links stay inside copied modules', () => {
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'ts-deps-')));
  try {
    const target = path.join(tmp,'file');
    fs.writeFileSync(target, 'text');
    fs.symlinkSync('file', path.join(tmp,'valid'));
    validateDependencies(tmp);
    fs.symlinkSync(target, path.join(tmp,'absolute'));
    assert.throws(() => validateDependencies(tmp), /unsupported dependency link/);
    fs.unlinkSync(path.join(tmp,'absolute'));
    fs.symlinkSync('..', path.join(tmp,'outside'));
    assert.throws(() => validateDependencies(tmp), /unsupported dependency link/);
  } finally { fs.rmSync(tmp,{recursive:true,force:true}); }
});

test('invalid suites and timeout cannot kill a mutant', () => {
  const row = { name:'/tmp/a', status:'failed', assertionResults:[] };
  const data = { testResults:[row], numTotalTests:1, numPassedTests:0, numFailedTests:1, success:false };
  assert.equal(classify(data, 1, '/tmp').status, 'invalid');
  row.assertionResults.push({ fullName:'X', status:'failed', failureMessages:['Test timed out'] });
  assert.equal(classify(data, 1, '/tmp').status, 'timeout');
  row.assertionResults[0].failureMessages = ['Expected 1'];
  assert.equal(classify(data, 1, '/tmp').status, 'test_failure');
});

test('drift, broken controls and empty plans', async () => {
  const plan = { points:[{}] };
  const ok = { suite:'a', status:'survived' };
  const run = (...seq) => execute(null, plan, () => ({ ...seq.shift() }));
  assert.equal((await run(ok, { ...ok,suite:'b' }, ok)).results[0].status, 'drift');
  assert.equal((await run(ok, ok, { ...ok,suite:'b' })).state, 'incomplete');
  assert.equal((await run({ status:'invalid' })).results.length, 0);
  assert.equal((await execute(null, { points:[] })).state, 'skipped');
});

test('real Vitest, clean snapshot, external reader, skipped diff and failed baseline', () => {
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'ts-check-')));
  const cwd = path.join(tmp, 'repo');
  const git = (...args) => execFileSync('git', args, { cwd }).toString().trim();
  const write = (file, text) => fs.writeFileSync(path.join(cwd, file), text);
  const commit = () => {
    git('add', '.');
    git('-c','user.name=Test','-c','user.email=t@example.org','commit','-qm','fixture');
    return git('rev-parse','HEAD');
  };
  try {
    fs.mkdirSync(cwd);
    git('init', '-q');
    write('.gitignore','node_modules/\n');
    write('package.json','{"type":"module"}');
    write('src.ts','export const ok = (x:number) => x > 0;\n');
    const base = commit();
    write('src.ts','export const ok = (x:number) => x >= 1;\nexport const spare = (x:number) => x < 5;\n');
    write('types.d.ts','declare const x: number;\n');
    const unit = 'import {test,expect} from "vitest";import {ok} from "./src";test("edge",()=>expect(ok(1)).toBe(1>0));';
    fs.mkdirSync(path.join(cwd, 'spec'));
    write('vitest.config.ts', 'export default {root:"spec"}');
    write('spec/src.test.ts',unit.replace('./src','../src'));
    write('package.json', JSON.stringify({ type:'module', scripts:{ build:'node -e "process.exit(1)"' } }));
    const head = commit();
    fs.cpSync(process.env.VITEST_MODULES || path.join(__dirname,'node_modules'),
      path.join(cwd,'node_modules'), { recursive:true, verbatimSymlinks:true });
    let digest = '';
    const cli = (args=[], code=0, extra={}) => {
      const r = spawnSync(process.execPath, [runner,'--base',base,...args],
        { cwd, encoding:'utf8', env:{ ...process.env, TEA_MUTATION_SHA256:digest, ...extra } });
      assert.equal(r.status, code, r.stderr + r.stdout);
      return r.stdout ? JSON.parse(r.stdout) : null;
    };
    assert.equal(cli(['--build'],2).baseline.status,'build_failure');
    const report = cli();
    assert.equal(report.state,'complete');
    assert.equal(report.plan.candidates,2);
    assert.deepEqual(report.results.map(r=>r.status).sort(), ['survived','test_failure']);
    assert.equal(git('status','--porcelain'),'');
    const file = path.join(tmp,'report.json');
    fs.writeFileSync(file, JSON.stringify(report));
    cli(['--read',file],2);
    digest = sha(fs.readFileSync(file));
    assert.equal(cli(['--read',file]).length,1);
    assert.equal(cli(['--plugin',file],0,{TEA_GUARD_MODE:'all'}).length,1);
    cli(['--limit','1','--read',file],2);
    write('spec/src.test.ts', unit.replace('./src','../src').replace('ok(1)','ok(0)'));
    cli([],2);
    commit();
    assert.equal(cli([],2).baseline.status,'test_failure');
    cli(['--read',file],2);
    const skip = spawnSync(process.execPath,[runner,'--base',head],
      { cwd, encoding:'utf8' });
    assert.equal(JSON.parse(skip.stdout).state,'skipped');
  } finally { fs.rmSync(tmp,{recursive:true,force:true}); }
});
