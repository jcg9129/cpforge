#!/usr/bin/env python3
"""Exercise the real switch picker with the guide's PTY harness and pinned pyte.

Pass an existing UI-enabled executable: --cpf PATH. All fixtures stay in the checkout.
"""
import argparse
import os
from pathlib import Path
import shlex
import tempfile
import tomllib
import unittest

import docs_images as images


class PickerTests(unittest.TestCase):
    cpf: Path

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='.picker-test-', dir=images.ROOT)
        self.addCleanup(self.temporary.cleanup)
        root = Path(self.temporary.name)
        home = root / 'home'
        home.mkdir()
        self.env = {
            'PATH': os.defpath, 'HOME': str(home), 'XDG_CONFIG_HOME': str(home),
            'XDG_CACHE_HOME': str(home / 'cache'), 'TMPDIR': str(root),
            'TERM': 'xterm-256color', 'LANG': 'C.UTF-8', 'LC_ALL': 'C.UTF-8', 'TZ': 'UTC',
        }
        self.work = images.setup('selection', root, self.cpf, self.env)
        images.write(self.work, 'cpforge.toml', 'schema=1\n[workspace]\nactive="active"\n')
        images.run(self.cpf, self.env, self.work, 'switch', 'atcoder:abc086_a')
        self.state = self.work / '.cpforge/state.toml'
        self.before = self.state.read_bytes()
        self.link_before = os.readlink(self.work / 'active')
        self.terminal = images.Terminal(f'{shlex.quote(str(self.cpf))} switch',
                                        self.work, self.env, 100, 32)
        self.addCleanup(self.terminal.close, ui=True)
        self.terminal.wait('Select problem')

    def filter(self):
        self.terminal.send('weird')
        self.terminal.wait('Filter: weird', contains=['cses:1068', 'Weird Algorithm'],
                           absent=['timus:1068', 'atcoder:abc086_a'])

    def test_filter_and_enter_commit_selection_and_active_link(self):
        self.filter()
        self.terminal.send('\r')
        self.terminal.wait()
        self.assertEqual(self.terminal.status, 0)
        self.assertEqual(tomllib.loads(self.state.read_text())['current_problem'], 'cses:1068')
        self.assertEqual(os.readlink(self.work / 'active'), 'problems/cses/1068')

    def test_escape_cancels_without_changing_selection_or_active_link(self):
        self.filter()
        self.terminal.send('\x1b')
        self.terminal.wait()
        self.assertEqual(self.terminal.status, 6)
        self.assertEqual(self.state.read_bytes(), self.before)
        self.assertEqual(os.readlink(self.work / 'active'), self.link_before)

    def test_q_cancels_without_changing_selection(self):
        self.terminal.send('q')
        self.terminal.wait()
        self.assertEqual(self.terminal.status, 6)
        self.assertEqual(self.state.read_bytes(), self.before)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpf', type=Path, required=True)
    args, remaining = parser.parse_known_args()
    PickerTests.cpf = args.cpf.resolve(strict=True)
    unittest.main(argv=[__file__, *remaining])
