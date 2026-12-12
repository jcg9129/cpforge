"""Prepare a disposable delegation without migrating the Actions runner."""
import os
from pathlib import Path
import pwd
import subprocess
import sys
import time


def unescape(field):
    for escaped, plain in [('\\040', ' '), ('\\011', '\t'), ('\\012', '\n'), ('\\134', '\\')]:
        field = field.replace(escaped, plain)
    return field


def hierarchy():
    own = next(line[3:] for line in Path('/proc/self/cgroup').read_text().splitlines()
               if line.startswith('0::'))
    candidates = []
    for line in Path('/proc/self/mountinfo').read_text().splitlines():
        left, right = line.split(' - ', 1)
        if right.split()[0] != 'cgroup2':
            continue
        fields = left.split()
        root, mount = map(unescape, fields[3:5])
        try:
            relative = Path(own).relative_to(root)
        except ValueError:
            continue
        candidates.append((len(Path(root).parts), Path(mount), relative))
    _, mount, relative = max(candidates)
    return mount, relative


def remove_empty(node):
    events = dict(line.split() for line in (node / 'cgroup.events').read_text().splitlines())
    if events.get('populated') != '0':
        raise RuntimeError(f'cannot remove populated delegation: {node}')
    for child in node.iterdir():
        if child.is_dir():
            remove_empty(child)
    node.rmdir()


def enable_controllers(path):
    required = {'memory', 'pids'}
    available = set((path / 'cgroup.controllers').read_text().split())
    if not required <= available:
        raise RuntimeError(f'memory/pids controllers unavailable at {path}')
    (path / 'cgroup.subtree_control').write_text('+memory +pids')
    enabled = set((path / 'cgroup.subtree_control').read_text().split())
    if not required <= enabled:
        raise RuntimeError(f'memory/pids controllers not enabled at {path}')


def main():
    if os.geteuid() != 0:
        raise RuntimeError('delegation setup needs sudo')
    executable = Path(sys.argv[1]).resolve(strict=True)
    mount, relative = hierarchy()
    # The visible mount is the root of the real hierarchy on hosted runners.
    # A direct child needs only this visible ancestor enabled. Never move any
    # process from a manager-owned node, especially Runner.Worker itself.
    path = mount
    enable_controllers(path)
    node = path / f'cpf-ci-{os.getpid()}'
    node.mkdir()
    # The launcher must enter this node before cpf moves itself to supervisor/.
    # Enabling domain controllers here while it still contains the launcher
    # would violate the no-internal-process rule; cpf enables its own path.
    # Verify that both controllers are available for that later step.
    if not {'memory', 'pids'} <= set((node / 'cgroup.controllers').read_text().split()):
        node.rmdir()
        raise RuntimeError('memory/pids controllers not propagated to delegation')
    runner = pwd.getpwnam('runner')
    for entry in [node, *(node / name for name in ('cgroup.procs', 'cgroup.threads', 'cgroup.subtree_control'))]:
        os.chown(entry, runner.pw_uid, runner.pw_gid)
    print(f'cgroup v2 mount: {mount}; runner path: {relative}; delegation: {node}', flush=True)
    # bash is a new dedicated launcher, initially root. setpriv changes uid and
    # execs in place, so no sudo monitor or parent shell shares the delegation.
    command = [
        'bash', '-c',
        'set -euo pipefail\nprintf 0 > "$1/cgroup.procs"\n'
        'export CPF_TEST_CGROUP=1\n'
        'exec setpriv --reuid runner --regid runner --init-groups '
        '"$2" --exact delegated_cgroup_suite --test-threads=1 --nocapture',
        'cpf-cgroup-launcher', str(node), str(executable),
    ]
    try:
        subprocess.run(command, check=True, timeout=600)
    finally:
        if (node / 'cgroup.kill').exists():
            (node / 'cgroup.kill').write_text('1')
        deadline = time.monotonic() + 10
        while 'populated 0' not in (node / 'cgroup.events').read_text().splitlines():
            if time.monotonic() >= deadline:
                raise RuntimeError(f'delegation still populated: {node}')
            time.sleep(0.01)
        remove_empty(node)


if __name__ == '__main__':
    main()
