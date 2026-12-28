"""Offline checks for guide facts, recipes, and the executable C++ examples.

Uses g++ when available; never builds Rust, runs cpf, or makes HTTP requests.
"""
import re
import shutil
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

import docs_examples as examples
import docs_images as images


class GuideExampleTests(unittest.TestCase):
    def test_chapters_and_recipes_share_the_cpp_sources_and_config(self):
        expected = {
            'quick-start': ([examples.WEIRD_BAD, examples.WEIRD_GOOD], []),
            'testing': ([examples.SUM_GOOD, examples.BOUNDS_BAD], []),
            'judging': ([examples.CHECKER, examples.VALIDATOR], [examples.CHECKER_CONFIG]),
            'interactive': ([examples.GUESS_GOOD, examples.INTERACTOR, examples.GUESS_BAD,
                             examples.ADAPTIVE_INTERACTOR],
                            [examples.INTERACTIVE_CONFIG, examples.ADAPTIVE_CONFIG]),
            'stress': ([examples.PRODUCT_BAD, examples.GENERATOR, examples.PRODUCT_GOOD],
                       [examples.GENERATOR_CONFIG, examples.STRESS_CONFIG]),
        }
        for chapter, (sources, configs) in expected.items():
            with self.subTest(chapter=chapter):
                text = (images.ROOT / 'book/src' / (chapter + '.md')).read_text()
                self.assertEqual(re.findall(r'```cpp\n(.*?)```', text, re.S), sources)
                for config in configs:
                    self.assertIn('```toml\n' + config + '```', text)
        for chapter in (images.ROOT / 'book/src').glob('*.md'):
            text = chapter.read_text()
            self.assertNotRegex(text, r'```python|--language python|language = "python"|main\.py')
            self.assertNotRegex(text, r'cses.fi/problemset/task/1\b|cses:1\b|cses/1/')
        note = ('The screenshots were made from recorded copies of these pages, so a live '
                'fetch gives the same problem; the site may have changed its layout since.')
        self.assertIn(note, (images.ROOT / 'book/src/quick-start.md').read_text())

    def test_replay_facts_and_samples(self):
        for name, identity, title, time, memory, samples in [
            ('cses', 'cses:1068', 'Weird Algorithm', 1000, 512 * 1024**2,
             [('3\n', '3 10 5 16 8 4 2 1\n')]),
            ('product', 'atcoder:abc086_a', 'Product', 2000, 256 * 1024**2,
             [('3 4\n', 'Even\n'), ('1 21\n', 'Odd\n')]),
        ]:
            with self.subTest(fixture=name):
                directory, case = images.fixture_case(name)
                expected = case['expect']
                self.assertEqual(expected['identity'], identity)
                self.assertEqual(expected['title'], title)
                self.assertEqual(expected['limits'], dict(time_ms=time, memory_bytes=memory))
                self.assertEqual([(s['input'], s['answer']) for s in expected['samples']], samples)
                body = (directory / case['exchange'][0]['body']).read_text()
                for input_, answer in samples:
                    self.assertIn('<pre>' + input_.rstrip('\n') + '</pre>', body)
                    self.assertIn('<pre>' + answer.rstrip('\n') + '</pre>', body)
                self.assertIn(title, body)
        directory, case = images.fixture_case('abc086')
        self.assertEqual(case['expect']['title'], 'AtCoder Beginner Contest 086')
        self.assertEqual(case['expect']['members'], [[x, 'atcoder:abc086_' + x.lower()] for x in 'ABCD'])
        body = (directory / 'body.html').read_text()
        for title in ('Product', '1 21', 'Traveling', 'Checker'):
            self.assertIn('>' + title + '<', body)
        self.assertEqual(body.count('<td>2 sec</td>'), 4)
        self.assertEqual(body.count('<td>256 MiB</td>'), 4)

    def test_stress_and_interactive_capture_stages(self):
        items = {item['id']: item for item in images.captures()}
        for id_ in ('stress', 'stress-samples', 'stress-config', 'stress-details',
                    'stress-promote', 'stress-fixed', 'stress-clean', 'ui-stress', 'ui-stress-form'):
            self.assertEqual(items[id_]['replay'], 'product')
        self.assertEqual(items['stress']['command'], 'cpf stress --seed 5 --iterations 1 --shrink')
        self.assertEqual(items['stress-clean']['command'],
                         'cpf stress --seed 5 --iterations 20 --no-iteration-progress')
        self.assertEqual(items['stress-promote']['command'], 'cpf test add --from-stress FAILURE')
        self.assertEqual(items['stress']['exit'], 1)
        self.assertEqual(items['interactive']['exit'], 1)
        self.assertEqual(items['interactive-good'].get('exit', 0), 0)
        self.assertEqual(items['interactive-register']['command'],
                         'cpf test register tests/hidden.in --id hidden')

    def test_site_configuration_matches_chapter_and_uses_offline_placeholders(self):
        chapter = (images.ROOT / 'book/src/workspaces.md').read_text()
        self.assertIn(examples.SITE_CONFIG.strip(), chapter)
        items = {item['id']: item for item in images.captures()}
        for id_ in ('site-codeforces', 'site-atcoder', 'site-debug'):
            self.assertEqual(items[id_]['setup'], 'sites')
            self.assertIn('config show --origin', items[id_]['command'])
        self.assertIn('--profile debug', items['site-debug']['command'])
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            with patch.object(images, 'run') as run:
                images.setup('sites', root, Path('cpf'), {'XDG_CONFIG_HOME': str(root / 'config')})
            calls = [call.args[3:] for call in run.call_args_list]
            self.assertEqual(len(calls), 3)
            for call in calls[1:]:
                self.assertEqual(call[-2:], ('--offline', '--create-on-failure'))
            config = tomllib.loads((root / 'config/cpforge/config.toml').read_text())
            self.assertEqual(config['sites']['atcoder']['languages']['cpp']['build']['argv'][1], '-std=gnu++20')

    def test_submission_recipe_uses_a_stand_in_and_a_library_free_judge_profile(self):
        chapter = (images.ROOT / 'book/src/submitting.md').read_text()
        for snippet in (examples.PERSONAL_HEADER, examples.PERSONAL_SOURCE,
                        examples.STAND_IN_INLINER, examples.SUBMIT_CONFIG):
            self.assertIn(snippet, chapter)
        self.assertIn('cpf submit-prep --copy', chapter)
        items = {item['id']: item for item in images.captures()}
        self.assertEqual(items['submit-local']['command'], 'cpf test')
        self.assertEqual(items['submit-inline']['setup'], 'submit')
        self.assertEqual(items['submit-inline']['columns'], 120)
        capture = images.screen_text((images.OUTPUT / 'submit-inline.svg').read_text())
        files = ('/tmp/cpf-demo/demo/.cpforge/submit/sum/'
                 'v-20261223T120000000Z-1a2b3c4d/files/')
        # CI regenerates the SVGs; accept the committed capture before that
        # regeneration too, while checking exact file sizes when present.
        inline = examples.PERSONAL_SOURCE.replace('#include "lib.hpp"', examples.PERSONAL_HEADER)
        primary = ''.join(line for line in inline.splitlines(keepends=True)
                          if not line.lstrip().startswith('//'))
        for line, label, name, source in zip(capture[1:3], ('path', 'also'),
                                             ('main.cpp', 'full.cpp'), (primary, inline)):
            path = re.escape(f'{label}: {files}{name}')
            suffix = re.escape(f' ({len(source.encode("utf-8"))} bytes)')
            self.assertRegex(line, f'^{path}(?:{suffix})?$')
        self.assertTrue(capture[3].startswith('cpf: warning:'))
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            with patch.object(images, 'run') as run:
                work = images.setup('submit', root, Path('cpf'),
                                    {'XDG_CONFIG_HOME': str(root / 'config')})
            self.assertIn(('test', 'register', 'tests/small.in', '--answer',
                           'tests/small.ans', '--id', 'small'),
                          [call.args[3:] for call in run.call_args_list])
            config = tomllib.loads((root / 'config/cpforge/config.toml').read_text())
            language = config['languages']['cpp']
            self.assertEqual(language['submit']['profile'], 'judge')
            self.assertEqual(language['submit']['argv'][-1], '{submit_dir}/full.cpp')
            self.assertTrue(any(arg.startswith('-I') for arg in language['build']['argv']))
            self.assertFalse(any(arg.startswith('-I') for arg in language['profiles']['judge']['build']['argv']))
            self.assertEqual((work / 'problems/local/sum/main.cpp').read_text(), examples.PERSONAL_SOURCE)
            self.assertFalse((work / 'problems/local/sum/lib.hpp').exists())
            self.assertEqual((root / 'personal-library/lib.hpp').read_text(), examples.PERSONAL_HEADER)
            self.assertEqual((root / 'inline.py').read_text(), examples.STAND_IN_INLINER)

    @unittest.skipUnless(shutil.which('g++'), 'g++ required for the inliner example')
    def test_personal_library_build_and_complete_and_incomplete_inline(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            library, workspace, artifact = (root / name for name in ('library', 'workspace', 'artifact'))
            for directory in (library, workspace, artifact):
                directory.mkdir()
            (library / 'lib.hpp').write_text(examples.PERSONAL_HEADER)
            source = workspace / 'main.cpp'
            source.write_text(examples.PERSONAL_SOURCE)
            helper = root / 'inline.py'
            helper.write_text(examples.STAND_IN_INLINER)
            binary = root / 'main'
            def compile_source(path, *flags):
                return subprocess.run(['g++', '-std=c++17', *flags, str(path), '-o', str(binary)],
                                      capture_output=True, text=True, timeout=30)
            self.assertEqual(compile_source(source, '-I' + str(library)).returncode, 0)
            self.assertEqual(subprocess.check_output([binary], input=b'1 2\n', timeout=5), b'3\n')
            inlined = artifact / 'main.cpp'
            inlined.write_text(source.read_text())
            incomplete = compile_source(inlined)
            self.assertNotEqual(incomplete.returncode, 0)
            self.assertIn('lib.hpp', incomplete.stderr)
            subprocess.run(['python3', str(helper), str(inlined), str(source), str(library / 'lib.hpp')],
                           check=True, timeout=5)
            self.assertNotIn('#include "lib.hpp"', inlined.read_text())
            self.assertEqual(compile_source(inlined).returncode, 0)
            self.assertEqual(subprocess.check_output([binary], input=b'1 2\n', timeout=5), b'3\n')
            self.assertEqual(source.read_text(), examples.PERSONAL_SOURCE)

    def test_inliner_keeps_a_second_unstripped_output(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            helper, source, header, primary, full = (root / name for name in
                                                    ('inline.py', 'source.cpp', 'lib.hpp',
                                                     'main.cpp', 'full.cpp'))
            helper.write_text(examples.STAND_IN_INLINER)
            source.write_text(examples.PERSONAL_SOURCE)
            header.write_text(examples.PERSONAL_HEADER)
            subprocess.run(['python3', '-B', str(helper), str(primary), str(source),
                            str(header), str(full)], check=True, timeout=5)
            plain = examples.PERSONAL_SOURCE.replace('#include "lib.hpp"',
                                                     examples.PERSONAL_HEADER)
            self.assertEqual(full.read_text(), plain)
            self.assertEqual(primary.read_text(), ''.join(
                line for line in plain.splitlines(keepends=True)
                if not line.lstrip().startswith('//')))
            self.assertNotEqual(primary.read_bytes(), full.read_bytes())
            self.assertEqual(source.read_text(), examples.PERSONAL_SOURCE)

    def test_saved_ids_execute_verbatim_but_titles_use_the_fixed_epoch(self):
        items = {item['id']: item for item in images.captures()}
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            work = Path(temp)
            titles = []
            for epoch in ('ab' * 16, 'cd' * 16):
                failure = 'f-' + epoch + '-0-0'
                images.write(work, 'failure-id', failure)
                command, cwd, title = images.invocation(items['stress-promote'], work)
                self.assertEqual(command, 'cpf test add --from-stress ' + failure)
                self.assertEqual(cwd, work)
                titles.append(title)
                command, cwd, _ = images.invocation(items['stress-details'], work)
                self.assertEqual(command, 'cat input out/brute out/candidate')
                self.assertEqual(cwd.name, failure + '-s')
            self.assertEqual(titles, ['cpf test add --from-stress f-' + images.FAILURE_EPOCH + '-0-0'] * 2)
            images.write(work, 'failure-id', 'invalid id')
            with self.assertRaises(ValueError):
                images.invocation(items['stress-promote'], work)

    def test_stress_iteration_and_interactive_recipes_preserve_records(self):
        recipes = ('stress', 'stress-samples', 'stress-config', 'stress-details',
                   'stress-promote', 'stress-fixed', 'stress-clean', 'ui-stress',
                   'interactive', 'interactive-register', 'interactive-good', 'ui-transcript',
                   'interactive-adaptive-good', 'interactive-adaptive-bad')
        for recipe in recipes:
            with self.subTest(recipe=recipe), tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
                root = Path(temp)
                def record_cli(cpf, env, cwd, *args, **kwargs):
                    if args == ('init',):
                        images.write(cwd, 'cpforge.toml', 'schema = 1\n')
                    elif args[0] == 'fetch':
                        images.write(cwd, 'problems/atcoder/abc086_a/problem.toml',
                                     'schema = 1\n[problem]\nid = "atcoder:abc086_a"\ntitle = "Product"\n')
                    elif args[0] == 'add':
                        images.write(cwd, 'problems/local/guess/problem.toml',
                                     'schema = 1\n[problem]\nid = "local:guess"\nkind = "batch"\n')
                    elif args[0] == 'stress':
                        images.write(cwd, 'problems/atcoder/abc086_a/stress/failures/f-demo/input', '4 7\n')
                with patch.object(images, 'run', side_effect=record_cli) as run:
                    work = images.setup(recipe, root, Path('cpf'), {'XDG_CONFIG_HOME': str(root / 'config')})
                calls = [c.args[3:] for c in run.call_args_list]
                if recipe.startswith('stress') or recipe == 'ui-stress':
                    problem = work / 'problems/atcoder/abc086_a'
                    config = tomllib.loads((problem / 'problem.toml').read_text())
                    self.assertEqual(config['problem']['id'], 'atcoder:abc086_a')
                    self.assertEqual(config['stress']['generator'],
                                     dict(sources=['gen.cpp'], language='cpp-gen'))
                    workspace = tomllib.loads((work / 'cpforge.toml').read_text())
                    self.assertEqual(workspace['languages']['cpp-gen']['run']['argv'], ['{artifact}', '{size}'])
                    self.assertEqual((problem / 'gen.cpp').read_text(), examples.GENERATOR)
                    self.assertEqual((problem / 'brute.cpp').read_text(), examples.PRODUCT_GOOD)
                    fixed = recipe in ('stress-fixed', 'stress-clean')
                    self.assertEqual((problem / 'main.cpp').read_text(),
                                     examples.PRODUCT_GOOD if fixed else examples.PRODUCT_BAD)
                    if fixed:
                        self.assertIn(('test', 'add', '--from-stress', 'f-demo'), calls)
                else:
                    problem = work / 'problems/local/guess'
                    config = tomllib.loads((problem / 'problem.toml').read_text())
                    self.assertEqual(config['problem'], dict(id='local:guess', kind='interactive'))
                    self.assertEqual(config['check']['interactive']['interactor']['language'], 'cpp')
                    self.assertEqual((problem / 'tests/hidden.in').read_text(), '100\n')
                    adaptive = 'adaptive' in recipe or recipe == 'ui-transcript'
                    self.assertEqual((problem / 'interactor.cpp').read_text(),
                                     examples.ADAPTIVE_INTERACTOR if adaptive else examples.INTERACTOR)
                    if adaptive:
                        self.assertNotIn('seed', config['check']['interactive']['interactor'])
                        self.assertEqual((problem / 'tests/adaptive.in').read_text(), '')
                        self.assertIn(('test', 'register', 'tests/adaptive.in', '--id', 'adaptive'), calls)
                    else:
                        self.assertEqual((problem / 'tests/midpoint.in').read_text(), '50\n')
                        self.assertIn(('test', 'register', 'tests/midpoint.in', '--id', 'midpoint'), calls)
                    registered = ('test', 'register', 'tests/hidden.in', '--id', 'hidden')
                    self.assertEqual(registered in calls, not adaptive and recipe != 'interactive-register')
                    self.assertEqual((problem / 'main.cpp').read_text(),
                                     examples.GUESS_GOOD if recipe.endswith('good') else examples.GUESS_BAD)
                self.assertFalse(list(work.rglob('*.py')))


@unittest.skipUnless(shutil.which('g++'), 'C++ guide examples require g++')
class CppExampleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(dir=images.ROOT)
        cls.addClassCleanup(cls.temp.cleanup)
        cls.root = Path(cls.temp.name)
        cls.programs = {}
        for name in ('SUM_GOOD', 'SUM_BAD', 'WEIRD_GOOD', 'WEIRD_BAD', 'PRODUCT_GOOD',
                     'PRODUCT_BAD', 'GENERATOR', 'CHECKER', 'VALIDATOR',
                     'GUESS_GOOD', 'GUESS_BAD', 'INTERACTOR', 'ADAPTIVE_INTERACTOR'):
            source, program = cls.root / (name + '.cpp'), cls.root / name
            source.write_text(getattr(examples, name))
            subprocess.run(['g++', '-std=gnu++23', '-O2', '-Wall', str(source), '-o', str(program)],
                           check=True, capture_output=True, timeout=30,
                           env={**images.os.environ, 'TMPDIR': str(cls.root)})
            cls.programs[name] = program

    def execute(self, name, input_='', args=()):
        return subprocess.run([str(self.programs[name]), *map(str, args)], input=input_,
                              text=True, capture_output=True, timeout=5)

    def test_sum_weird_and_product_samples_and_counterexample(self):
        self.assertEqual(self.execute('SUM_GOOD', '1 2\n').stdout, '3\n')
        self.assertEqual(self.execute('SUM_BAD', '1 2\n').stdout, '-1\n')
        self.assertEqual(self.execute('WEIRD_GOOD', '3\n').stdout, '3 10 5 16 8 4 2 1\n')
        self.assertEqual(self.execute('WEIRD_BAD', '3\n').stdout.split(), '3 10 5 16 8 4 2'.split())
        self.assertEqual(self.execute('WEIRD_GOOD', '1\n').stdout, '1\n')
        for input_, answer in [('3 4\n', 'Even\n'), ('1 21\n', 'Odd\n')]:
            for role in ('PRODUCT_GOOD', 'PRODUCT_BAD'):
                self.assertEqual(self.execute(role, input_).stdout, answer)
        for input_ in ('4 7\n', '2 1\n'):
            self.assertEqual(self.execute('PRODUCT_GOOD', input_).stdout, 'Even\n')
            self.assertEqual(self.execute('PRODUCT_BAD', input_).stdout, 'Odd\n')
        self.assertEqual(self.execute('PRODUCT_GOOD', '10000 10000\n').stdout, 'Even\n')

    def test_seeded_generator_and_shrink_schedule(self):
        for size, expected in [(8, '4 7\n'), (1, '1 1\n'), (2, '2 1\n')]:
            for _ in range(2):
                self.assertEqual(self.execute('GENERATOR', args=(size, 5)).stdout, expected)
        for seed in range(5, 25):
            input_ = self.execute('GENERATOR', args=(8, seed)).stdout
            a, b = map(int, input_.split())
            self.assertTrue(1 <= a <= 8 and 1 <= b <= 8)
            expected = 'Even\n' if a * b % 2 == 0 else 'Odd\n'
            self.assertEqual(self.execute('PRODUCT_GOOD', input_).stdout, expected)
        self.assertNotEqual(self.execute('GENERATOR', args=(0, 5)).returncode, 0)

    def test_checker_and_validator_protocols(self):
        actual, answer, report = [self.root / name for name in ('actual', 'answer', 'report')]
        answer.write_text('3\n')
        for output, code, outcome in [(' 3 \n', 0, 'accepted'), ('4\n', 1, 'wrong-answer')]:
            actual.write_text(output)
            result = self.execute('CHECKER', args=(self.root / 'input', actual, answer, report, '-appes'))
            self.assertEqual(result.returncode, code)
            self.assertIn("outcome='" + outcome + "'", report.read_text())
        for input_, code in [('1 2\n', 0), ('-100 100\n', 0), ('101 2\n', 1),
                             ('1 2 extra\n', 1), ('1\n', 1), ('x 2\n', 1)]:
            self.assertEqual(self.execute('VALIDATOR', input_).returncode, code)

    def session(self, solution, hidden, adaptive=False):
        input_, report = self.root / 'hidden.in', self.root / 'result.xml'
        input_.write_text(str(hidden) + '\n')
        report.unlink(missing_ok=True)
        role = 'ADAPTIVE_INTERACTOR' if adaptive else 'INTERACTOR'
        with subprocess.Popen([str(self.programs[role]), str(input_), str(self.root / 'tout'),
                               str(self.root / 'unused-answer'), str(report), '-appes'],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as interactor:
            with subprocess.Popen([str(self.programs[solution])], stdin=interactor.stdout,
                                  stdout=interactor.stdin) as candidate:
                interactor.stdin.close()
                interactor.stdout.close()
                try:
                    status = interactor.wait(timeout=5)
                    candidate.wait(timeout=5)
                finally:
                    if interactor.poll() is None: interactor.kill()
                    if candidate.poll() is None: candidate.kill()
        return status, report.read_text()

    def test_binary_search_accepts_every_hidden_number_and_bug_exhausts_guesses(self):
        for hidden in range(1, 101):
            with self.subTest(hidden=hidden):
                status, report = self.session('GUESS_GOOD', hidden)
                self.assertEqual(status, 0)
                self.assertIn("outcome='accepted'", report)
        status, report = self.session('GUESS_BAD', 100)
        self.assertEqual(status, 1)
        self.assertIn("outcome='wrong-answer'", report)
        self.assertIn('guess limit exceeded', report)
        status, report = self.session('GUESS_GOOD', 0)
        self.assertEqual(status, 3)
        self.assertIn("outcome='fail'", report)

        status, report = self.session('GUESS_BAD', 50)
        self.assertEqual(status, 0)
        self.assertIn("outcome='accepted'", report)

    def test_adaptive_search_takes_seven_guesses_and_bug_always_fails(self):
        status, report = self.session('GUESS_GOOD', 0, adaptive=True)
        self.assertEqual(status, 0)
        self.assertIn('guessed the number in 7 guesses', report)
        status, report = self.session('GUESS_BAD', 50, adaptive=True)
        self.assertEqual(status, 1)
        self.assertIn("outcome='wrong-answer'", report)
        self.assertIn('guess limit exceeded; still consistent: 100..100', report)

    def adaptive_dialogue(self, guesses):
        report = self.root / 'adaptive-result.xml'
        report.unlink(missing_ok=True)
        result = self.execute('ADAPTIVE_INTERACTOR', '\n'.join(map(str, guesses)) + '\n',
                              args=(self.root / 'ignored', self.root / 'tout',
                                    self.root / 'unused-answer', report, '-appes'))
        return result, report.read_text()

    def test_adaptive_interval_rule_and_upper_ties(self):
        # Probe both tie sites using every possible number as the next guess.
        # This also tests guesses outside the current interval but inside 1..100.
        for prefix in ([], [50], [50, 75], [50, 75, 88], [50, 75, 88, 94, 97]):
            for guess in range(1, 101):
                result, _ = self.adaptive_dialogue([*prefix, guess])
                lo, hi = 1, 100
                for value, reply in zip([*prefix, guess], result.stdout.split(), strict=True):
                    if reply == '=':
                        self.assertEqual((lo, hi), (value, value))
                        break
                    smaller = [n for n in range(lo, hi + 1) if n < value]
                    larger = [n for n in range(lo, hi + 1) if n > value]
                    self.assertEqual(reply, '>' if len(larger) >= len(smaller) else '<')
                    kept, other = (larger, smaller) if reply == '>' else (smaller, larger)
                    self.assertTrue(kept)
                    self.assertGreaterEqual(len(kept), len(other))
                    lo, hi = kept[0], kept[-1]
        # Both ties (at 88 and 97) keep the upper part, without a seed.
        guesses = [50, 75, 88, 94, 97, 99, 100]
        first, report = self.adaptive_dialogue(guesses)
        second, repeated = self.adaptive_dialogue(guesses)
        self.assertEqual((first.returncode, first.stdout, report),
                         (second.returncode, second.stdout, repeated))
        self.assertEqual(first.returncode, 0)
        self.assertEqual(first.stdout.split(), ['>'] * 6 + ['='])
        result, report = self.adaptive_dialogue([50, 75, 87, 93, 96, 98, 99])
        self.assertEqual(result.stdout.split(), ['>'] * 7)
        self.assertIn('still consistent: 100..100', report)

    def test_adaptive_rejects_missing_invalid_and_excess_guesses(self):
        for guesses in ([], ['x'], [0], [101], [50, 'x'], [1] * 8):
            result, report = self.adaptive_dialogue(guesses)
            self.assertEqual(result.returncode, 1)
            self.assertIn("outcome='wrong-answer'", report)
            self.assertIn('guess limit exceeded' if guesses == [1] * 8 else 'missing or invalid guess', report)
            self.assertLessEqual(len(result.stdout.split()), 7)


if __name__ == '__main__':
    unittest.main()
