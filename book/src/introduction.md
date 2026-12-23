# Start here

cpf keeps your competitive programming solutions and tests in one workspace:

- [Fetch problems and samples](fetching.md) from supported judges.
- [Organise solutions](workspaces.md) with language settings and build profiles.
- [Build, run and test](testing.md) against samples and your own cases.
- [Use checkers and interactive judges](judging.md) for problems with special judging.
- [Find failing inputs](stress.md) with a generator and reference solution.

[Start with your first solution](quick-start.md), or explore the chapters
from the sidebar. [The terminal interface](terminal.md) brings these tasks
together; the [reference chapter](reference.md) includes `cpf --help`.

Use Linux or macOS for builds and runs. Windows has no job commands yet.
It can manage workspace records, but build, test, run and stress jobs refuse
with exit status 10. The terminal interface needs the default `ui` feature.

cpf is pre-release software. Configuration and machine output can change.
Keep your sources and test data in version control. Read the
[release notes](https://github.com/jcg9129/cpforge/releases) before you update.

Local execution is not a sandbox. Run code you trust. Times on your machine
are not judge-equivalent. A process that leaves the process group and cgroup
may survive cleanup. Memory and CPU controls also depend on your host.
The [known caveats](https://github.com/jcg9129/cpforge/blob/main/ROADMAP.md#known-caveats)
describe these limits, build-cache gaps and transcript playback limits.

[Install cpf](installation.md), then [test your first solution](quick-start.md).
The images in this guide come from scripted runs of cpf. Fetch images replay
public synthetic pages with tiny demo problems. They make no site requests.
Fixed example measurements, dates and ids replace measured or changing values;
see the [capture rules](https://github.com/jcg9129/cpforge/blob/main/book/README.md).
