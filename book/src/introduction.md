# Start here

Test a solution on your machine before you submit it. Start by seeing the commands:

```sh
cpf --help
```

![Commands available in cpf](images/generated/help.svg)

You keep solutions, samples and your own tests in a workspace. You fetch a
problem, select it, write a solution and run `cpf test`. You can also use a
checker, test an interactive solution or search for a failing input with a
reference solution. `cpf ui` puts these tasks in a terminal interface.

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
The images in this guide come from scripted runs of cpf. Fetch images use a
public, synthetic page with a tiny sum problem. They make no site requests.
`TIME`, `MEM`, fixed dates and fixed ids replace measured or changing values;
see the [capture rules](https://github.com/jcg9129/cpforge/blob/main/book/README.md).
