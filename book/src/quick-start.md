# Test your first solution

Test a C++ solution for CSES **Weird Algorithm**, then fix a wrong answer.

```sh
mkdir practice
cd practice
cpf init
```

![A workspace is initialised](images/generated/init.svg)

cpf creates `cpforge.toml` and its workspace records. You need `g++` with
C++23 support for this example.

Tell cpf once which language you write. Create
`~/.config/cpforge/config.toml` (the same path on macOS) with:

```toml
schema = 1
default_language = "cpp"
```

Every problem without its own language now uses C++. A problem can still
choose another one in its `problem.toml`.

The screenshots were made from recorded copies of these pages, so a live fetch gives the same problem; the site may have changed its layout since.

Fetch a problem and select it:

```sh
cpf fetch https://cses.fi/problemset/task/1068 --switch
```

![cpf fetches a problem by URL](images/generated/fetch.svg)

The problem lives in `problems/cses/1068/`. Read its statement before writing a
solution. Starting with a positive integer, print it, then repeatedly halve
an even number or replace an odd number with `3*n + 1`, ending at `1`.
The published limits are 1.00 s and 512 MB. The sample starts at `3` and
prints `3 10 5 16 8 4 2 1`.

Create `problems/cses/1068/main.cpp` with a deliberate bug: it stops before printing the final `1`:

```cpp
#include <iostream>

int main() {
    long long n;
    std::cin >> n;
    while (n != 1) {
        std::cout << n << ' ';
        n = n % 2 == 0 ? n / 2 : 3 * n + 1;
    }
}
```

Run the sample from the workspace root:

```sh
cpf test
```

![The missing final 1 gets a wrong answer](images/generated/quick-wrong.svg)

`WA` means the output differs from the answer. The diagnostic reports the
missing final token: `expected 8 tokens, got 7 (first missing: 1)`.
The result ends with `WA  0/1 passed`. Each test line also shows elapsed
time and memory when measured. Print the final `1` after the loop:

```cpp
#include <iostream>

int main() {
    long long n;
    std::cin >> n;
    while (n != 1) {
        std::cout << n << ' ';
        n = n % 2 == 0 ? n / 2 : 3 * n + 1;
    }
    std::cout << 1 << '\n';
}
```

Run the same command again:

```sh
cpf test
```

![The fixed solution passes](images/generated/quick-fixed.svg)

`OK` confirms only the registered sample. Add edge cases in [testing](testing.md),
or [fetch another problem](fetching.md). Keep this workspace for the next
chapter. Later chapters identify their separate local examples.

Everything in this chapter also works without typing commands: run `cpf ui`,
press Space (or click **Actions**) on a problem to see what you can do with
it, and press `:` to type any command with suggestions. See
[the terminal interface](terminal.md#a-first-session).
