# Test your first solution

Test a C++ sum solution against a sample, then fix a wrong answer.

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

The screenshots in this guide use recorded demo pages, so titles and samples
may differ from the live site.

Fetch a problem and select it:

```sh
cpf fetch https://cses.fi/problemset/task/1
cpf switch cses:1
```

![cpf fetches a problem by URL](images/generated/fetch.svg)

The problem lives in `problems/cses/1/`. Read its statement before writing a
solution. The recorded demo asks for the sum of two integers.

Create `problems/cses/1/main.cpp` with a deliberate subtraction bug:

```cpp
#include <iostream>

int main() {
    long long a, b;
    std::cin >> a >> b;
    std::cout << a - b << '\n';
}
```

Run the sample from the workspace root:

```sh
cpf test
```

![The subtraction solution gets a wrong answer](images/generated/quick-wrong.svg)

`WA` means the output differs from the answer. Inspect the failed sample,
then change `main.cpp` to add the two values:

```cpp
#include <iostream>

int main() {
    long long a, b;
    std::cin >> a >> b;
    std::cout << a + b << '\n';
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
