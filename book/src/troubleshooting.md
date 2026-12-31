# Troubleshoot a problem

Diagnose a workspace error by running `status` in an empty directory:

```sh
cpf status
```

![A workspace error outside a workspace](images/generated/troubleshoot.svg)

Move to your workspace or initialise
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
| Page not in cache with `--offline` (`offline_miss` in JSON) | Fetch online later, or use [saved HTML](fetching.md#sites-that-block-automated-requests). |
| `challenge` or `auth_required` | Open the problem in your browser and use [saved HTML](fetching.md). |
| `unrecognized` or `parser_failure` | Check the URL, saved page and supported adapter. Site markup may have changed. |
| POJ proxy fails | Plain HTTP uses the first non-empty `http_proxy`, `HTTP_PROXY`, `ALL_PROXY`, `all_proxy`. HTTPS uses `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy`. Remove credentials from all proxy values. `NO_PROXY` takes precedence over `no_proxy`; system proxies are not discovered. POJ uses no TLS for its canonical request. |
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

Keep these limits in mind when interpreting results:

| Limit | What to do |
|---|---|
| Samples cover only their inputs. | Add edge cases and stress against a trusted brute solution. |
| Local measurements differ from a judge's. | Account for host load and controls. macOS samples memory and can miss spikes; it has no CPU limits. Pids limits are Linux-only. |
| Processes can escape containment. | Treat cleanup confirmation as an observation. Run code you trust. |
| Interactive playback covers a recorded dialogue. | Test against the interactor too. Matching a recording does not prove correctness. |
| Cache keys omit external headers, libraries and some host state. | Bypass or clear the cache after external changes, or change its salt. |

The relay performance target and minimum platform versions are not fully
verified. See the [known caveats](https://github.com/jcg9129/cpforge/blob/main/ROADMAP.md#known-caveats)
and use the [reference links](reference.md) for the contract you need.
