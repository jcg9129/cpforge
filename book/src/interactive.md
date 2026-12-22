# Test an interactive solution

Test a solution that must read a value and echo it with a flush. Start a
separate local `sum` problem as in [testing](testing.md), with test id `small`.
For this example, put this deliberately wrong program in `main.py`:

```python
n = int(input())
print(n - 1, flush=True)
```

Write `interactor.py` in the same problem directory. This tiny interactor
uses the testlib APPES protocol without a C++ header:

```python
import pathlib, sys
print(3, flush=True)
response = sys.stdin.readline().strip()
accepted = response == "3"
outcome = "accepted" if accepted else "wrong-answer"
pathlib.Path(sys.argv[4]).write_text("<result outcome='" + outcome + "'/>")
sys.exit(0 if accepted else 1)
```

Keep `[problem] id`, set its `kind = "interactive"`, and merge these tables
into `problem.toml`. Remove any previous `[check]` table first:

```toml
[check]
kind = "interactive"
answer = "none"

[check.interactive]
checking = "interactor"
mode = "relay"
interactor = { sources = ["interactor.py"], language = "python", profile = "testlib" }
```

```sh
cpf test
```

![The interactor rejects the wrong echo](images/generated/interactive.svg)

cpf connects the solution and interactor with pipes. `flush=True` sends each
reply before the solution waits for another message. Here the interactor
sends `3`, reads `2` and rejects. Change the solution to `print(n, flush=True)`
and run again. Write your protocol and acceptance rule in `interactor.md`.
cpf cannot prove that an adaptive interactor is correct.

Relay mode retains transcripts for failed sessions. Passing sessions remove
them. Open a failed test in the [terminal interface](terminal.md) and press
`I` to inspect the dialogue. With the real job id from that run, use
`cpf test --rerun JOB` to repeat failed sessions with recorded seeds. Here and
below, uppercase selectors such as `JOB` stand for values you copy from output.

For solution-side playback, use `cpf test --replay-transcript JOB/small`.
The recorded stream gates replies by output bytes.

| Option | Effect |
|---|---|
| `--eager` | Feed recorded input without output-byte gates. |
| `--replay-binaries` | Select retained programs when compatible with your OS and CPU. |

Playback is a diagnostic heuristic. Matching bytes and termination do not
prove acceptance or reproduce causality.
Direct mode has no relay transcript.

Set `persistent = true` in `[check.interactive]` only when your solution
protocol supports several cases in one process. It requires relay mode and
`checking = "interactor"`. cpf starts a fresh interactor for each case and
keeps one solution process. A failure ends the session; later cases do not
run. Persistent transcripts record each case's session position. Solution-side
playback is unavailable for these sessions. Use `cpf interactor-test
--replay-transcript JOB/small` to check a retained failed case against the
current interactor instead.

`cpf interactor-test` normally checks the known-good and known-bad solutions
you declare in `[check.interactor_test]`. See
[interactive configuration and seeds](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#interactive-tests)
and [playback selectors](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#transcript-playback)
for full examples. Next, [search for a failing input](stress.md).
