# Test a guess-the-number solution

Create a separate local interactive problem using the quick start's C++ default:

```sh
cpf add guess --language cpp
cpf switch guess
cd problems/local/guess
```

The test input holds a hidden integer from 1 through 100. The solution knows
these bounds, prints a guess, and reads `<` when the hidden number is smaller,
`>` when it is larger, or `=` when it has guessed correctly. It has at most
7 guesses. Sites do not publish interactors, so for an online interactive
problem you write your own interactor this way.

Write this binary-search solution in `main.cpp`:

```cpp
#include <iostream>
#include <string>

int main() {
    int lo = 1, hi = 100;
    for (int turn = 0; turn < 7; ++turn) {
        int mid = (lo + hi) / 2;
        std::cout << mid << std::endl;
        std::string reply;
        if (!(std::cin >> reply)) return 1;
        if (reply == "=") return 0;
        if (reply == ">") lo = mid + 1;
        else if (reply == "<") hi = mid - 1;
        else return 1;
    }
}
```

`std::endl` flushes each guess before waiting for a reply. Write
`interactor.cpp` beside it. This implements the testlib-style APPES result-file
protocol directly, without needing `testlib.h`:

```cpp
#include <fstream>
#include <iostream>
#include <string>

int main(int argc, char** argv) {
    if (argc < 6) return 3;
    std::ifstream input(argv[1]);
    std::ofstream report(argv[4]);
    if (!report) return 3;
    auto finish = [&](const std::string& outcome, int code, const char* message) {
        report << "<result outcome='" << outcome << "'>" << message << "</result>\n";
        report.flush();
        return code;
    };
    int hidden;
    std::string extra;
    if (!(input >> hidden) || hidden < 1 || hidden > 100 || (input >> extra))
        return finish("fail", 3, "invalid hidden number");
    for (int turn = 0; turn < 7; ++turn) {
        int guess;
        if (!(std::cin >> guess) || guess < 1 || guess > 100)
            return finish("wrong-answer", 1, "missing or invalid guess");
        std::cout << (guess == hidden ? "=" : guess < hidden ? ">" : "<")
                  << std::endl;
        if (guess == hidden) return finish("accepted", 0, "guessed the number");
    }
    return finish("wrong-answer", 1, "guess limit exceeded");
}
```

The interactor reads the hidden number from the input file (`argv[1]`),
exchanges guesses and replies over stdin/stdout, and writes its result to
`argv[4]`. The remaining protocol arguments are a fresh `tout` file, the answer
path and `-appes`. Its report outcome agrees with exit 0 (accepted), 1 (wrong
answer), or 3 (interactor failure).

Keep `[problem] id`, change its `kind` to `"interactive"`, and merge these
tables into `problem.toml`, removing any previous `[check]` table:

```toml
[check]
kind = "interactive"
answer = "none"

[check.interactive]
checking = "interactor"
mode = "relay"
interactor = { sources = ["interactor.cpp"], language = "cpp", profile = "testlib" }
```

![The local problem and relay interactor configuration](images/generated/interactive-config.svg)

Create `tests/hidden.in` containing `100` and a newline. Register it without
an answer; the interactor decides acceptance:

```sh
cpf test register tests/hidden.in --id hidden
```

![Register the hidden-number test](images/generated/interactive-register.svg)

```sh
cpf test
```

![Binary search guesses 100 within seven turns](images/generated/interactive-good.svg)

Now introduce an off-by-one bug: change `lo = mid + 1` to `lo = mid`:

```cpp
#include <iostream>
#include <string>

int main() {
    int lo = 1, hi = 100;
    for (int turn = 0; turn < 7; ++turn) {
        int mid = (lo + hi) / 2;
        std::cout << mid << std::endl;
        std::string reply;
        if (!(std::cin >> reply)) return 1;
        if (reply == "=") return 0;
        if (reply == ">") lo = mid;
        else if (reply == "<") hi = mid - 1;
        else return 1;
    }
}
```

```sh
cpf test
```

![The buggy search exhausts its guesses](images/generated/interactive.svg)

For hidden number 100, it guesses 50, 75, 87, 93, 96, 98 and 99. All replies
are `>` and the interactor reports `guess limit exceeded`. Restore the `+ 1`
to exclude the previous midpoint. Write the protocol and acceptance rule in
`interactor.md`; cpf cannot prove that your interactor is correct.

Open `cpf ui`, select the failed problem, and press `I`:

![The failed seven-guess dialogue in cpf ui](images/generated/ui-transcript.svg)

Relay mode retains transcripts for failed sessions. Passing sessions remove
them. Open a failed test in the [terminal interface](terminal.md) and press
`I` to inspect the dialogue. With the real job id from that run, use
`cpf test --rerun JOB` to repeat failed sessions with recorded seeds. Here and
below, uppercase selectors such as `JOB` stand for values you copy from output.

For solution-side playback, use `cpf test --replay-transcript JOB/hidden`.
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
--replay-transcript JOB/hidden` to check a retained failed case against the
current interactor instead.

`cpf interactor-test` normally checks the known-good and known-bad solutions
you declare in `[check.interactor_test]`. See
[interactive configuration and seeds](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#interactive-tests)
and [playback selectors](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#transcript-playback)
for full examples. Next, [search for a failing input](stress.md).
