# Troubleshoot a problem

Find why a command refuses before you change your solution. For example,
run `status` in an empty directory outside a workspace:

```sh
cpf status
```

![A workspace error outside a workspace](images/generated/troubleshoot.svg)

This is a workspace error, not a verdict. Move to your workspace or initialise
an existing directory with `cpf init`. If selection is missing, use
`cpf ls` and `cpf switch sum` for an existing problem. `cpf current --path`
shows which directory you select.

For a configuration error, run:

```sh
cpf config check
```

![A valid demo configuration passes inspection](images/generated/config-check.svg)

Fix the named file and key. Use `cpf config show` for effective values and
`cpf config paths` to see which files supply them. An unresolved language
needs `default_language` or the problem's `[config] language`.
`cpf doctor` shows missing toolchains and unsupported local limits.

| Symptom | What you do |
|---|---|
| No tests or unchecked output | Register input and an answer with `test register` or `test add`. Check `test ls`. |
| `WA` after a successful build | Inspect expected and received output in `cpf ui`. Add the failing input as a test. |
| Build fails or a compiler is missing | Read compiler stderr. Install the toolchain named in the effective language. |
| An explicit memory or CPU limit refuses | Read `doctor`. Choose a mechanism your OS supports. |
| `offline_miss` | Fetch online later, or use a supported synthetic/saved page with `--from-html`. |
| `challenge` or `auth_required` | Open the problem in your browser and use [saved HTML](fetching.md). |
| `unrecognized` or `parser_failure` | Check the URL, saved page and supported adapter. Site markup may have changed. |
| Refetch reports a conflict | Inspect local sample edits and revisions. User tests remain separate. |
| A lock is busy | Wait for the other cpf command to finish. Do not delete lock files during a run. |
| Cached build looks stale | Rerun with `--no-cache`, then clear the cache if needed. |
| UI refuses its terminal | Run it with terminal stdin and stderr; check that the build includes `ui`. |
| Windows execution exits 10 | Run jobs on Linux or macOS. Windows has no job supervisor yet. |

The exit status tells scripts what kind of outcome occurred:

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | Solution failure or a score below full credit |
| 2 | Usage error |
| 3 | Build or submission tool failure |
| 4 | Not fully verified |
| 5 | Judge, generator, brute or test-data failure |
| 6 | Cancelled; Unix normally exits by the signal instead |
| 7 | Configuration or plan error |
| 8 | Workspace or selection error |
| 9 | Partial work, including an approved fetch placeholder |
| 10 | Execution or editor infrastructure failure |
| 11 | Output delivery failure |
| 12 | Site or network failure |
| 70 | Internal cpf error |

On Unix, your shell normally shows 130 for Ctrl-C and 143 for SIGTERM.
Read the [exit-status reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#exit-statuses)
for precedence and command-specific details.

**Does passing samples mean accepted?** No. Samples check only those inputs.
Add edge cases and stress against a trusted brute solution.

**Are timings and resource measurements the same as the judge?** No. Local
load, host controls and measurement scope differ. macOS samples memory and
can miss spikes. CPU limits there are unavailable; pids limits are Linux-only.

**Is cleanup a sandbox guarantee?** No. Processes can escape containment.
Cleanup confirmation records an observation, not proof that nothing survives.

**Does playback prove an interactive solution is correct?** No. It is a
heuristic over a recorded dialogue, not the interactor's full behavior.

**Can cached builds miss a toolchain change?** Yes. External headers,
libraries, backends and host state are not all captured. Bypass or clear the
cache, or change its salt. The relay performance target and minimum platform
versions are not fully verified. See all
[known caveats](https://github.com/jcg9129/cpforge/blob/main/ROADMAP.md#known-caveats).
Use the [reference links](reference.md) for the exact contract you need.
