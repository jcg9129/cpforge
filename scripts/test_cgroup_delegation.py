"""Offline checks of the privileged CI launcher; never touch a real hierarchy."""
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import test_cgroup_linux as delegation


class DelegationTests(unittest.TestCase):
    def test_actual_mount_resolution_and_component_boundary(self):
        files = {
            '/proc/self/cgroup': '0::/tenant/worker\n',
            '/proc/self/mountinfo': (
                '1 0 0:1 / /sys/fs/cgroup rw - cgroup2 cgroup rw\n'
                '2 0 0:1 /tenant /visible\\040memory rw - cgroup2 cgroup rw\n'
                '3 0 0:1 /tenant/work /wrong rw - cgroup2 cgroup rw\n'
            ),
        }
        with patch.object(Path, 'read_text', lambda path: files[str(path)]):
            self.assertEqual(delegation.hierarchy(), (Path('/visible memory'), Path('worker')))

    def test_launcher_changes_identity_only_after_entering_its_node(self):
        runner = SimpleNamespace(pw_uid=1001, pw_gid=1001)
        writes = []

        def read(path):
            if path.name == 'cgroup.controllers':
                return 'cpu memory pids\n'
            if path.name == 'cgroup.subtree_control':
                return 'memory pids\n'
            if path.name == 'cgroup.events':
                return 'populated 0\nfrozen 0\n'
            raise AssertionError(path)

        with (
            patch.object(delegation.os, 'geteuid', return_value=0),
            patch.object(delegation.os, 'getpid', return_value=123),
            patch.object(delegation.os, 'chown') as chown,
            patch.object(delegation.pwd, 'getpwnam', return_value=runner),
            patch.object(delegation, 'hierarchy', return_value=(
                Path('/cg'), Path('system.slice') / 'hosted-compute-agent.service',
            )),
            patch.object(delegation, 'remove_empty') as remove,
            patch.object(delegation.sys, 'argv', ['launcher', '/suite']),
            patch.object(Path, 'resolve', return_value=Path('/suite')),
            patch.object(Path, 'mkdir'),
            patch.object(Path, 'exists', return_value=False),
            patch.object(Path, 'read_text', read),
            patch.object(Path, 'write_text', lambda path, value: writes.append((path, value))),
            patch.object(delegation.subprocess, 'run') as run,
        ):
            delegation.main()
        node = Path('/cg') / 'cpf-ci-123'
        self.assertEqual(writes, [(Path('/cg') / 'cgroup.subtree_control', '+memory +pids')])
        self.assertEqual({call.args[0] for call in chown.call_args_list}, {
            node, node / 'cgroup.procs', node / 'cgroup.threads', node / 'cgroup.subtree_control',
        })
        command = run.call_args.args[0]
        self.assertEqual(command[:2], ['bash', '-c'])
        self.assertLess(command[2].index('printf 0'), command[2].index('exec setpriv'))
        self.assertIn('--reuid runner --regid runner', command[2])
        self.assertEqual(command[-2:], [str(node), '/suite'])
        remove.assert_called_once_with(node)

    def test_both_controllers_must_be_available_and_enabled(self):
        for available, enabled, expected_writes in [
            ('memory', 'memory', 0),
            ('memory pids', 'memory', 1),
            ('memory pids', 'pids', 1),
        ]:
            with self.subTest(available=available, enabled=enabled):
                def read(path):
                    return available if path.name == 'cgroup.controllers' else enabled

                with patch.object(Path, 'read_text', read), patch.object(Path, 'write_text') as write:
                    with self.assertRaisesRegex(RuntimeError, 'memory/pids'):
                        delegation.enable_controllers(Path('/cg'))
                self.assertEqual(write.call_count, expected_writes)
                if expected_writes:
                    write.assert_called_once_with('+memory +pids')

    def test_populated_tree_is_never_removed(self):
        with patch.object(Path, 'read_text', return_value='populated 1\n'), patch.object(Path, 'rmdir') as remove:
            with self.assertRaisesRegex(RuntimeError, 'populated'):
                delegation.remove_empty(Path('/cg/foreign'))
        remove.assert_not_called()


if __name__ == '__main__':
    unittest.main()
