import copy
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

RUNNER = Path(__file__).resolve().parents[2] / "skills/tea-guard/scripts/go-mutation.py"
spec = importlib.util.spec_from_file_location("go_mutation", RUNNER)
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


class Probes(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.report = self.tmp / 'report.json'
        self.addCleanup(os.chdir, Path.cwd())
        repo = self.tmp / 'project'
        repo.mkdir()
        os.chdir(repo)
        m.git('init', '-q')
        Path('go.mod').write_text('module example.org/probe\n\ngo 1.22\n')
        self.path = Path('sample.go')
        self.original = 'package probe\nfunc Old(i int) bool {return i > 0}\n'
        self.path.write_text(self.original)
        self.commit()
        self.base = m.revision('HEAD')
        self.path.write_text(self.original + 'func OK(i int) bool {return i >= 1}\n')
        Path('sample_test.go').write_text(
            'package probe\nimport "testing"\n'
            'func TestOK(t *testing.T){if !OK(2){t.Fatal("bad")}}\n')
        self.commit()

    def commit(self):
        m.git('add', '.')
        m.git('-c', 'user.name=Tester', '-c', 'user.email=test@example.org',
              'commit', '-qm', 'fixture')

    def cli(self, *args, code=0):
        result = subprocess.run([sys.executable, m.__file__, '--base', self.base, *args],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, code, result.stderr + result.stdout)
        return json.loads(result.stdout) if result.stdout else None

    def test_end_to_end(self):
        head = m.revision('HEAD')
        report = self.cli()
        self.assertEqual(report['state'], 'complete')
        self.assertEqual([r['status'] for r in report['results']], ['survived'])
        self.assertEqual([p['line'] for p in report['plan']['points']], [3])
        self.assertEqual(head, m.revision('HEAD'))
        m.check_tree(head)
        self.report.write_text(json.dumps(report))
        with patch.dict(os.environ, TEA_MUTATION_SHA256=m.sha(self.report.read_bytes())):
            self.assertEqual(self.cli('--read', self.report)[0]['severity'], 'warn')
            for key in ['results', 'plan', 'restored']:
                bad = copy.deepcopy(report)
                del bad[key]
                self.report.write_text(json.dumps(bad))
                os.environ['TEA_MUTATION_SHA256'] = m.sha(self.report.read_bytes())
                self.cli('--read', self.report, code=2)
            self.report.write_text(json.dumps(report))
            self.cli('--read', self.report, code=2)
            os.environ['TEA_MUTATION_SHA256'] = m.sha(self.report.read_bytes())
            test = Path('sample_test.go')
            test.write_text(test.read_text().replace('OK(2)', 'OK(1)'))
            self.cli(code=2)
            self.commit()
            self.cli('--read', self.report, code=2)
            self.assertEqual(self.cli()['results'][0]['status'], 'test_failure')
        self.base = m.revision('HEAD')
        self.assertEqual(self.cli()['state'], 'skipped')

    @unittest.skipUnless(os.getenv('TEA_GUARD_BIN'), 'set TEA_GUARD_BIN for JSON plugin checks')
    def test_guard_plugin(self):
        self.report.write_text(json.dumps(self.cli()))
        env = patch.dict(os.environ, TEA_MUTATION_SHA256=m.sha(self.report.read_bytes()))
        env.start()
        self.addCleanup(env.stop)
        cfg = self.tmp / 'probe.yaml'
        argv = [sys.executable, m.__file__, '--plugin', str(self.report), '--base', self.base]
        cfg.write_text('version: 1\nplugins:\n  - id: go-probe\n    protocol: json\n'
                       '    argv: ' + json.dumps(argv) + '\n    timeout_ms: 10000\n')

        def check(*args, code=0):
            r = subprocess.run([os.environ['TEA_GUARD_BIN'], '--config', cfg, 'check',
                                '--format', 'json', *args], capture_output=True, text=True)
            self.assertEqual(r.returncode, code, r.stderr + r.stdout)
            return json.loads(r.stdout)['diagnostics']

        untrusted = check('--all', code=1)
        self.assertEqual(untrusted[0]['rule_id'], 'plugin/untrusted')
        pin = re.search('go-probe=[a-f0-9]{64}', untrusted[0]['hint'])[0]
        auth = ['--trust-plugin', pin]
        self.assertEqual(check('--all', *auth)[0]['severity'], 'warn')
        self.assertEqual(check('--files', 'sample.go', *auth), [])
        with patch.dict(os.environ, TEA_MUTATION_SHA256='wrong'):
            self.assertEqual(check('--all', *auth), [])

    def test_priority_and_scope(self):
        self.path.write_text(self.original + '''
func Check(i int) bool {return i < 2 && i != 0}
func Set(a []int){a[0]=1}
''')
        Path('gen.go').write_text('// Code generated by test. DO NOT EDIT.\n' + self.original)
        self.commit()
        head = m.revision('HEAD')
        args = (m.snapshot(head), self.base, head, 3)
        count, points = m.select(*args)
        self.assertEqual((count, points), m.select(*args))
        self.assertEqual(count, 5)
        self.assertEqual(sorted(x['kind'] for x in points), ['boundary', 'logic', 'logic'])

    def test_package_scope(self):
        Path('other').mkdir()
        Path('other/broken.go').write_text('package other\nvar x = unknown\n')
        self.commit()
        report = self.cli()
        self.assertEqual(report['plan']['command'][-1], '.')
        self.assertEqual(report['state'], 'complete')
        self.report.write_text(json.dumps(report))
        with patch.dict(os.environ, TEA_MUTATION_SHA256=m.sha(self.report.read_bytes())):
            self.cli('--scope', 'module', '--read', self.report, code=2)
        full = self.cli('--scope', 'module', code=2)
        self.assertEqual(full['plan']['command'][-1], './...')
        self.assertEqual(full['baseline']['status'], 'compile')
        points = [dict(file=f) for f in ['b/x.go', 'a/x.go', 'b/y.go']]
        self.assertEqual(m.test_command(points, 'packages'), m.TEST[:-1] + ['./a', './b'])
        with self.assertRaises(ValueError):
            m.test_command([dict(file='.../x.go')], 'packages')

    def test_package_without_direct_tests(self):
        Path('other').mkdir()
        Path('other/check.go').write_text('package other\nfunc F(i int) bool{return i>0}\n')
        self.commit()
        report = self.cli()
        counts = report['baseline']['passed_by_package']
        self.assertEqual(counts, {'example.org/probe': 1, 'example.org/probe/other': 0})
        self.report.write_text(json.dumps(report))
        with patch.dict(os.environ, TEA_MUTATION_SHA256=m.sha(self.report.read_bytes())):
            message = self.cli('--read', self.report)[0]['message']
            self.assertIn('no direct passing tests in example.org/probe/other', message)

    def test_snapshot_links(self):
        Path('note').write_text('ok')
        Path('alias').symlink_to('./note')
        with Path('sample_test.go').open('a') as f:
            f.write('func TestLink(t *testing.T){v,e:=os.ReadFile("alias");'
                    'if e!=nil || string(v)!="ok"{t.Fatal(e)}}\n')
        test = Path('sample_test.go')
        test.write_text(test.read_text().replace('import "testing"', 'import ("testing"; "os")'))
        self.commit()
        self.assertEqual(self.cli()['state'], 'complete')
        for target in ['alias', '../note', '/note', 'missing']:
            link = Path('other')
            link.unlink(missing_ok=True)
            link.symlink_to(target)
            self.commit()
            with self.assertRaisesRegex(ValueError, 'unsupported link'):
                m.snapshot(m.revision('HEAD'))

    def test_invalid_and_compilation(self):
        Path('sample_test.go').unlink()
        self.commit()
        self.assertEqual(self.cli(code=2)['baseline']['status'], 'invalid')
        self.path.write_text('package probe\nvar x = unknown\nfunc OK(i int) bool{return i>1}')
        self.commit()
        self.assertEqual(self.cli(code=2)['baseline']['status'], 'compile')

    def test_rename_and_red_baseline(self):
        self.base = m.revision('HEAD')
        self.path.rename('renamed.go')
        self.commit()
        self.assertEqual(self.cli()['state'], 'skipped')
        Path('renamed.go').write_text(self.original + 'func OK(i int) bool {return i < 0}')
        self.commit()
        self.assertEqual(self.cli(code=2)['baseline']['status'], 'test_failure')

    def test_event_precedence(self):
        fail = dict(Package='one', Action='fail')
        events = [dict(fail, Test='T'), fail, dict(fail, Package='two')]
        raw = b'\n'.join(json.dumps(e).encode() for e in events)
        self.assertEqual(m.classify(1, raw)[0], 'invalid')
        self.assertEqual(m.classify(1, raw + b'\npanic: test timed out')[0], 'timeout')
        self.assertEqual(m.classify(1, raw + b'\n{"Action":"build-fail"}')[0], 'compile')

    def test_timeout_and_drift(self):
        with patch.object(m, 'TEST', [sys.executable, '-c', 'import time; time.sleep(10)']):
            self.assertEqual(m.invoke('.', os.environ, 0.1)[0], 'timeout')
        base = dict(status='survived', suite='abc', tests=1)
        changed = dict(base, suite='def')
        with patch.object(m, 'run_one', side_effect=[base, changed, changed]):
            r = m.execute(dict(points=[{}], command=m.TEST), {}, {}, time.monotonic() + 100)
            self.assertEqual(r['results'][0]['status'], 'drift')
            self.assertEqual(r['state'], 'incomplete')


if __name__ == '__main__':
    unittest.main()
