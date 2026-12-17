"""Real cgroup memory fixtures; invoked only by the delegated Linux suite."""
import os
from pathlib import Path
import signal
import sys
import time


def publish(path, text):
    """Write a barrier file whole: the test treats existence as readiness and
    may kill this process immediately after it appears."""
    path = Path(path)
    temporary = path.with_name(f'.{path.name}.{os.getpid()}.tmp')
    temporary.write_text(text)
    os.replace(temporary, path)


def own_group():
    group = next(line[3:] for line in Path('/proc/self/cgroup').read_text().splitlines()
                 if line.startswith('0::'))
    for line in Path('/proc/self/mountinfo').read_text().splitlines():
        left, right = line.split(' - ', 1)
        if right.split()[0] != 'cgroup2':
            continue
        fields = left.split()
        root, mount = fields[3:5]
        for escaped, plain in [('\\040', ' '), ('\\011', '\t'), ('\\012', '\n'), ('\\134', '\\')]:
            root = root.replace(escaped, plain)
            mount = mount.replace(escaped, plain)
        try:
            return Path(mount) / Path(group).relative_to(root)
        except ValueError:
            continue
    raise AssertionError('cgroup mount not found')


def child_oom():
    group = own_group()
    # The supervisor installs group OOM by default. A same-uid fixture may
    # change it to exercise the specified parent-survives-child-OOM exit.
    (group / 'memory.oom.group').write_text('0')
    pid = os.fork()
    if pid == 0:
        Path('/proc/self/oom_score_adj').write_text('1000')
        memory = bytearray(256 << 20)
        for index in range(0, len(memory), 4096):
            memory[index] = 1
        os._exit(98)
    _, status = os.waitpid(pid, 0)
    assert os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGKILL, status


def escaped_child():
    group = own_group()
    (group / 'nested').mkdir()
    ready, acknowledgement = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(ready)
        os.setsid()
        (group / 'nested' / 'cgroup.procs').write_text('0')
        os.write(acknowledgement, b'1')
        while True:
            time.sleep(10)
    os.close(acknowledgement)
    assert os.read(ready, 1) == b'1'
    publish(sys.argv[2], str(pid))


mode = sys.argv[1]
if mode in ('session_oom', 'session_hold'):
    publish(sys.argv[3], str(own_group()))
    deadline = time.monotonic() + 5
    while not Path(sys.argv[4]).exists():
        assert time.monotonic() < deadline, 'session peer did not enter its leaf'
        time.sleep(0.005)
    mode = 'child_oom' if mode == 'session_oom' else 'hold'
if mode == 'child_oom':
    child_oom()
elif mode == 'oom_then_hold':
    child_oom()
    publish(sys.argv[2], 'ready')
    time.sleep(30)
elif mode in ('escape', 'escape_hold'):
    escaped_child()
    if mode == 'escape_hold':
        time.sleep(30)
elif mode == 'peak':
    children = []
    for _ in range(2):
        pid = os.fork()
        if pid == 0:
            memory = bytearray(32 << 20)
            time.sleep(0.5)
            os._exit(0)
        children.append(pid)
    for pid in children:
        assert os.waitpid(pid, 0)[1] == 0
elif mode in ('identity', 'pids_identity'):
    group = own_group()
    if mode == 'pids_identity':
        assert (group / 'pids.max').read_text().strip() == '4'
    else:
        assert (group / 'memory.oom.group').read_text().strip() == '1'
    publish(sys.argv[2], str(group))
    time.sleep(0.15)
elif mode == 'hold':
    time.sleep(30)
elif mode == 'exit':
    pass
else:
    raise AssertionError(mode)
