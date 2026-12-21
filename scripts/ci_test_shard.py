"""Run one all-features CI lane, with integration targets discovered by Cargo."""

import json
import subprocess
import sys


NAMED_LANES = {
    "fetch": {"cli_fetch_transaction", "cli_test_run"},
    "archive": {"cli_archive", "cli_interactive", "cli_stress"},
    "engine": {
        "job_engine_linux", "session_linux", "cli_submit_stage",
        "cli_organisation", "cli_cmd",
    },
    "heavy": {"cli_fetch_transaction", "cli_archive", "cli_test_run"},
}
LANE_SETS = {
    "rest": ("fetch", "archive", "engine"),
    "mac-rest": ("heavy",),
}
# The library unit tests are the largest single binary, so each OS lane set
# runs them alone in its unit lane and its remainder runs the other targets.
UNIT_LANES = {"unit": "rest", "mac-unit": "mac-rest"}
UNIT_TARGETS = ["--lib"]
# Not --examples/--benches: those flags also select every target with
# bench = true, which by default includes the library, so the library tests
# would run in the remainder too. Examples and benches are named instead.
OTHER_TARGETS = ["--bins"]


def other_selectors(metadata):
    members = set(metadata["workspace_members"])
    selectors = OTHER_TARGETS.copy()
    for kind, flag in (("example", "--example"), ("bench", "--bench")):
        for name in sorted({
            target["name"]
            for package in metadata["packages"] if package["id"] in members
            for target in package["targets"] if kind in target["kind"]
        }):
            selectors.extend([flag, name])
    return selectors
FIXTURE_BUILD = ["-p", "cpf-fixture", "--bin", "cpf-fixture"]


def inventory(metadata):
    """Keep package identity: different members can have a test of the same name."""
    members = set(metadata["workspace_members"])
    return {
        (package["name"], target["name"])
        for package in metadata["packages"] if package["id"] in members
        for target in package["targets"] if "test" in target["kind"]
    }


def partition(metadata, remainder):
    targets = inventory(metadata)
    names = {name for _, name in targets}
    claimed = set()
    lanes = {}
    for lane in LANE_SETS[remainder]:
        wanted = NAMED_LANES[lane]
        missing = wanted - names
        if missing:
            raise ValueError(f"lane {lane}: missing test binaries: {', '.join(sorted(missing))}")
        overlap = wanted & claimed
        if overlap:
            raise ValueError(f"overlapping named lanes: {', '.join(sorted(overlap))}")
        claimed.update(wanted)
        lanes[lane] = {target for target in targets if target[1] in wanted}
    lanes[remainder] = {target for target in targets if target[1] not in claimed}
    return lanes


def lane_plan(metadata, lane):
    if lane in UNIT_LANES:
        return set(), UNIT_TARGETS.copy()
    if lane not in NAMED_LANES and lane not in LANE_SETS:
        raise ValueError(f"unknown lane: {lane}")
    remainder = "mac-rest" if lane in ("heavy", "mac-rest") else "rest"
    targets = partition(metadata, remainder)[lane]
    selectors = other_selectors(metadata) if lane == remainder else []
    # Cargo matches --test names across the selected workspace, not separately
    # against every member. One selector selects *all* matching package targets
    # (e.g. both fixture tests); names absent from other members are fine.
    # Verified in Cargo 1.88's UnitGenerator::{filter_targets,find_named_targets}
    # (src/cargo/ops/cargo_compile/unit_generator.rs), without compiling tests.
    for name in sorted({name for _, name in targets}):
        selectors.extend(["--test", name])
    return targets, selectors


def main(argv=None):
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        print("usage: ci_test_shard.py <lane>", file=sys.stderr)
        return 2
    lane = args[0]
    try:
        if lane not in NAMED_LANES and lane not in LANE_SETS and lane not in UNIT_LANES:
            raise ValueError(f"unknown lane: {lane}")
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version=1", "--no-deps", "--locked"],
            text=True,
        ))
        targets, selectors = lane_plan(metadata, lane)
    except (ValueError, subprocess.CalledProcessError) as error:
        print(f"CI shard error: {error}", file=sys.stderr)
        return 2
    print(f"Lane {lane}:", flush=True)
    for package, name in sorted(targets):
        print(f"  {package}::{name}", flush=True)
    if lane in LANE_SETS:
        print(f"  workspace {' '.join(other_selectors(metadata))}", flush=True)
    if lane in UNIT_LANES:
        print(f"  workspace {' '.join(UNIT_TARGETS)}", flush=True)
    if lane not in LANE_SETS:
        # Named lanes select no binaries, but the integration tests spawn the
        # workspace's cpf-fixture binary from the same target directory.
        build = ["cargo", "build", "--locked", *FIXTURE_BUILD]
        print("+ " + " ".join(build), flush=True)
        status = subprocess.call(build)
        if status:
            return status
    command = ["cargo", "test", "--workspace", "--all-features",
               "--no-fail-fast", "--locked", *selectors]
    print("+ " + " ".join(command), flush=True)
    return subprocess.call(command)


if __name__ == "__main__":
    sys.exit(main())
