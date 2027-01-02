# Organise your work

Tag the local sum problem and set its workflow status:

```sh
cpf tag . practice
cpf mark . in-progress
cpf ls --tag practice
```

![The tagged problem appears in the filtered list](images/generated/organise.svg)

In `cpf ui`, the same changes are in the problem's Actions menu: Set problem
status… and Edit problem tags… open pickers, with no commands to type (see
[Organise your problems](terminal.md#organise-your-problems)).

`.` selects the current problem. Tags are labels you choose; `mark` uses the
configured workflow vocabulary: `new`, `in-progress`, `solved` and `skipped`
by default. Use `cpf untag . practice` to remove a tag. `cpf search sum`
searches metadata and notes. Listings have column headers and compact UTC dates;
`-` marks an empty field. `cpf notes --path` prints an absolute path;
`cpf notes` creates them when absent. Filters also cover site, contest, status
and dates.

Use `-q` to combine fuzzy words and field expressions:

```sh
cpf ls -q 'tag:dp,greedy -status:solved'
cpf ls -q '(tag:dp | tag:graphs) site:codeforces'
cpf ls -q 'title:"two sum"'
```

Spaces mean AND, `OR` or `|` means either, `-` excludes a match, and
parentheses group expressions. Words match letters in order and rank the
results. Queries combine with the other flags. The terminal UI's `/` filter
and the switch picker accept the same syntax; invalid edits display an error
and keep the previous results.

Group local problems in a contest with `cpf add other --contest warmup
--label B --language cpp`. Fetching a supported contest creates membership
automatically. `cpf ls --contests` lists contests. `cpf switch warmup/B`
selects a member by label. See the
[organisation commands](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#listing-and-searching)
for search and filter rules.

To export a snapshot, first review
`cpf archive sum --cleanup keep --to ./archives`. Add `--apply` only after
checking the plan. The human plan lists what it keeps and drops, the cleanup action and a command with `--plan` to apply that exact plan. `keep` leaves the working problem in place. Other cleanup
modes can remove or trash files; review their plans first. List snapshots
with `cpf ls --archived --root ./archives`. Use the snapshot id or directory
from that output with `cpf restore SNAPSHOT --into restored-sum`. Restoration
verifies the snapshot before publication and refuses conflicting destinations.
The [archive reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#archiving)
covers contest snapshots and interrupted transactions.

When a workspace looks wrong, run `cpf doctor` for configuration and host
capabilities, then `cpf fsck` for record consistency. `cpf fsck --apply`
repairs supported inconsistencies. Read its findings first; it cannot infer
missing solution code.

`cpf clean` prints a cleanup plan with a total and the `--apply` command; `cpf clean --apply` removes eligible
inactive job data and cache entries. `cpf prune` applies configured job
retention and build-cache eviction. Retained transcripts and captures can
disappear when jobs are pruned. Keep useful failing inputs by promoting them
to catalog tests. See [cleanup rules](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#cleaning)
before changing retention. Next, use [troubleshooting](troubleshooting.md)
when a command refuses or produces an unexpected result.
