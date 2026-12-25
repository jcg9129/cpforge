# Submit an inlined solution

You can write with your personal library, test locally with `-I <your library>`,
and inline it for every judge before submitting. Judges do not have your personal
library. Keep the original source in the workspace; `cpf submit-prep` writes and
tests a separate artifact, then keeps a version of it under `.cpforge/submit/`.
Stage mode requires Linux or macOS.

This guide uses a tiny local header and a stand-in inliner, so the examples need
neither distill nor a real library. Configure your real inliner the same way,
using its own arguments and, when available, a `version` probe. The stand-in
handles just the one include shown here.

Create `/home/you/personal-library/lib.hpp` (replace `/home/you` with your own
absolute directory throughout):

```cpp
// A tiny personal library.
long long add(long long a, long long b) { return a + b; }
```

Save this helper as `/home/you/inline.py`. It takes an output path, one source
path, the header path and an optional second output path:

```text
from pathlib import Path
import sys

output, source, header, *second = map(Path, sys.argv[1:])
inline = source.read_text().replace('#include "lib.hpp"', header.read_text())
output.write_text("".join(line for line in inline.splitlines(keepends=True)
                          if not line.lstrip().startswith("//")))
if second:
    second[0].write_text(inline)
```

Add these tables to your user configuration (see [workspaces](workspaces.md)).
The normal build can find your personal library. The `judge` profile replaces
the whole build command and omits that include path:

```toml
[languages.cpp.build]
argv = ["g++", "-std=c++17", "-O2", "-I/home/you/personal-library", "{sources}", "-o", "{artifact}"]

[languages.cpp.profiles.judge.build]
argv = ["g++", "-std=c++17", "-O2", "{sources}", "-o", "{artifact}"]

[languages.cpp.submit]
argv = ["python3", "/home/you/inline.py", "{submit_file}", "{solution_sources}", "/home/you/personal-library/lib.hpp", "{submit_dir}/full.cpp"]
profile = "judge"
```

The generic submit table applies to every site. `profile = "judge"` makes the
artifact test use the build and run stages of that profile. An incomplete
inline that leaves `#include "lib.hpp"` behind now fails with `CE`, instead of
passing because of the local `-I` flag. CLI `--profile <name>` overrides this
setting. Keep judge build commands free of personal include paths, including
in site overrides, and check inherited include environment variables too.

## Keep a second output

An inliner can write the code-removal result to `{submit_file}` and keep
the full inline at `{submit_dir}/full.cpp`. The helper above stands in for
code removal by stripping comment lines from the primary output. It writes
the plain inline to the optional second path. cpf tests the primary and
copies it with `--copy`; `full.cpp` stays untested in the same published
version and is listed with `also:` after `path:`. You can open that second
file if you sometimes want to submit the full inline instead.
Each file's `path:` or `also:` line shows its size in bytes, plus KiB to one
decimal for files of at least 1024 bytes (for example, `(42183 bytes, 41.2 KiB)`).
Directory paths have no size suffix. Check the size against your judge's
source-size limit, especially after inlining: cpf displays the size but does
not check or enforce a limit.

Use the local `sum` problem and registered `small` test from [testing](testing.md).
Put this in its `main.cpp`; leave the header outside the workspace:

```cpp
#include <iostream>
#include "lib.hpp"

int main() {
    long long a, b;
    std::cin >> a >> b;
    std::cout << add(a, b) << '\n';
}
```

```sh
cpf test
cpf submit-prep --copy
```

Local testing uses the include path. Submission runs the inliner, builds the
artifact with `judge`, tests it, and publishes only a passing artifact. It
prints the submission path and, for known sites, the judge's submit URL.
`--copy` requests the primary file on your clipboard. Open the judge's page
and submit that artifact. Your original `main.cpp` still has its include.

The captures use the stand-in setup above. The stand-in has no `version`
probe, so cpf warns that the submission tool is unpinned; with your real
inliner, add a probe so each version records which tool produced it:

![The original builds with the personal include path](images/generated/submit-local.svg)

![The inlined artifact passes with the judge profile](images/generated/submit-inline.svg)

A site can override the submit table with another inliner command, flags or
`judge` value. When a site accepts your original source unchanged, turn stage
mode off just there:

```toml
[sites.local.languages.cpp]
submit = false
```

Other sites retain the generic inliner. Precedence is user generic → workspace
generic → user site → workspace site; commands and `version` replace as units.
`cpf config show --origin` shows the effective submit mode and its origin.
`cpf submit-prep --source-copy` forces an untested source copy for one invocation;
source copy ignores the table's profile and refuses CLI `--profile`.
