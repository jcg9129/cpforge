# Find reference material

Look up a flag before you use it. Ask the installed binary for its current
commands, then ask a subcommand for help:

```sh
cpf --help
cpf test --help
```

![The current CLI command list](images/generated/help.svg)

Use these references for details that this guide leaves out. They track the
code on `main`; select your release tag in GitHub when you use older code.

| You need | Reference |
|---|---|
| Commands, flags, keys and exit codes | [Command reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md) |
| Checkers, validators, groups and limits | [Judging guide](https://github.com/jcg9129/cpforge/blob/main/docs/judging.md) |
| Configuration layers, languages and templates | [Configuration contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/config.md) |
| Inspecting effective configuration | [Config inspection](https://github.com/jcg9129/cpforge/blob/main/docs/config-inspection.md) |
| Comparison rules | [Comparator specification](https://github.com/jcg9129/cpforge/blob/main/docs/compare-spec.md) |
| Processes and measurements | [Execution contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/execution.md) |
| Workspace records and revisions | [Storage contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/storage.md) |
| Site adapters, URL forms, HTTP and saved pages | [Sites contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/sites.md) |
| Stress and shrinking | [Stress contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/stress.md) |
| Snapshots and restore | [Archive contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/archive.md) |
| Preparing submissions | [Submission contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/submit.md) |
| Machine output | [Report contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/report.md) |
| Availability and caveats | [Roadmap](https://github.com/jcg9129/cpforge/blob/main/ROADMAP.md) |

The contracts define behavior. Design documents can describe work that is not
yet implemented. When you need a runnable path, start with this guide or the
command reference. To improve the guide, use the edit link on its Pages site;
images are generated as [described in the contributor notes](https://github.com/jcg9129/cpforge/blob/main/book/README.md).
