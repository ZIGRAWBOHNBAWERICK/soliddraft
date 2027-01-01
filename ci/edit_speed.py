#!/usr/bin/env python3
"""Pair the five ordinary edits on two commits, and say which of them got slower.

Both revisions run the head's scenario runner on one CPU in alternating order. One warmup
pair is discarded. Timing means nothing outside a hosted runner.

Every run of one revision must give the same answers, or its times are no times of one edit.
Whether the answers are right is for the tests to say, not for a comparison with the build
before: that would only hold on to old numbers.

Hosted runners differ in CPU, so each run records its CPU model and a calibration figure.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import time

TARGETS = {"bracket": {27: "edit_dimension", 43: "set_value"},
           "drawing": {24: "edit_extrude"},
           "references": {17: "edit_extrude", 18: "edit_dimension"}}
LABELS = {("bracket", 27): "Bracket dimension", ("bracket", 43): "Bracket value",
          ("drawing", 24): "Drawing extrusion", ("references", 17): "Reference extrusion",
          ("references", 18): "Reference dimension"}
MEASURED_PAIRS = 9
CALIBRATION_ROUNDS = 7
# An edit counts as slower when its median click takes a tenth longer, a person could notice it,
# and it lost all pairs but one: a shared machine stalls now and then. In 18 runs before this
# was written no median rose by more than 3.3 percent.
LONGER, NOTICED_MS, LUCKY_PAIRS = 1.1, 20, 1


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def checkout(root, sha):
    subprocess.run(["git", "-C", str(root), "checkout", "--quiet", "--detach", sha], check=True)


def build(args):
    """Builds both revisions in one checkout and target, so only their difference recompiles."""
    root, kernels = args.app, {}
    # Read from this revision of the script; the manifest it reads is the checked out one.
    release = load(pathlib.Path(__file__).resolve().parent.parent / "packaging/release.py", "release")
    args.binaries.mkdir(parents=True)
    for revision, sha in (("baseline", os.environ["BASE_SHA"]), ("candidate", os.environ["HEAD_SHA"])):
        checkout(root, sha)
        kernels[revision] = release.catallax_revision(root)
        subprocess.run(["cargo", "build", "--release", "--locked", "-p", "soliddraft-cli"], cwd=root, check=True)
        (args.binaries / revision).write_bytes((root / "target/release/soliddraft").read_bytes())
        (args.binaries / revision).chmod(0o755)
    (args.binaries / "kernels.json").write_text(json.dumps(kernels, indent=2) + "\n")


def truncated(source, targets):
    """A scenario cut off after its last edit, with its export and drawing acceptance left out.

    Those run in the application scenarios job and are outside the timed clicks.
    """
    for number, tool in targets.items():
        assert source["steps"][number - 1]["tool"] == tool, f"wrong edit target: {number}"
    steps = source["steps"][:max(targets)]
    for step in steps:
        step.pop("checked_step_export", None)
        step.pop("drawing", None)
        step.pop("drawing_checks", None)
    return {**source, "steps": steps}


def heading(pins, kernels, pairs):
    line = f"Base `{pins[0]}`, head `{pins[1]}`, {pairs} measured pairs.\n\n"
    if kernels["baseline"] == kernels["candidate"]:
        return line
    return (f"Base runs Catallax `{kernels['baseline']}`, head runs Catallax `{kernels['candidate']}`. "
            "These figures show the engine and the application change together.\n\n" + line)


def answer(comparator, bundle, name, pins):
    """A command's answer or a saved part's manifest, without what differs in every run."""
    if name.endswith("/command.json"):
        value = json.loads(comparator.text(bundle / "commands" / name, bundle, pins))
        value["rebuild"].pop("background_meshes_rebuilt", None)
        return value, None
    file, entry = name.split(":")
    written, data = comparator.zip_entries(bundle / "commands" / file)[entry]
    value = json.loads(comparator.normalise(data, pins))
    value.pop("id")
    return value, written


def compare_answers(comparator, left, right, pins):
    """Two runs of one revision may differ only in names made anew and in background meshes."""
    for difference in comparator.problems(left, right, pins):
        read = re.fullmatch(r"\d{4}/(?:command\.json|part\.dwprt:manifest\.json)", difference)
        if not (read and answer(comparator, left, difference, pins) == answer(comparator, right, difference, pins)):
            raise AssertionError(f"two runs of one revision answer differently in {right}: {difference}")


def sample(folder, step):
    """One click's timing and the foreground kernel calls inside it."""
    calls = []
    for name in ("kernel.json", "display.kernel.json"):
        calls.extend(json.loads((folder / name).read_text())["calls"])
    foreground = [c for c in calls if c["on_capture_thread"] and not c.get("nested", False)]
    topology = [c for c in foreground if c["operation"] == "topology"]
    timing = step["timing"]
    return dict(click_ms=timing["elapsed_ms"], split_ms=timing["split_ms"], work=timing["work"],
                kernel_ms=sum(c["wall_ms"] for c in foreground),
                topology_ms=sum(c["wall_ms"] for c in topology),
                topology_builds=sum(1 for c in topology if ((c.get("work") or {}).get("used") or 0) > 0),
                boolean_ms=sum(c["wall_ms"] for c in foreground if c["operation"] == "boolean"),
                carrier_calls=sum(1 for c in foreground if c["operation"] == "face_carriers"))


def medians(samples):
    """Per-edit medians over measured pairs, with how many pairs the candidate won."""
    out = []
    for (scenario, step), label in LABELS.items():
        rows = {revision: {s["pair"]: s for s in samples if s["scenario"] == scenario and s["step"] == step
                           and s["revision"] == revision and not s["warmup"]}
                for revision in ("baseline", "candidate")}
        middle = {revision: {key: statistics.median(row[key] for row in rows[revision].values())
                             for key in ("click_ms", "kernel_ms", "topology_ms", "boolean_ms", "topology_builds")}
                  for revision in rows}
        before, after = middle["baseline"]["click_ms"], middle["candidate"]["click_ms"]
        out.append(dict(label=label, scenario=scenario, step=step, pairs=len(rows["candidate"]),
                        baseline=middle["baseline"], candidate=middle["candidate"],
                        reduction_percent=100 * (before - after) / before,
                        faster_pairs=sum(rows["candidate"][pair]["click_ms"] < rows["baseline"][pair]["click_ms"]
                                         for pair in rows["candidate"])))
    return out


def slower(rows):
    """The edits a person has to wait longer for."""
    waits = [(row, row["baseline"]["click_ms"], row["candidate"]["click_ms"]) for row in rows]
    return [(row["label"], before, after) for row, before, after in waits
            if after > LONGER * before and after - before > NOTICED_MS and row["faster_pairs"] <= LUCKY_PAIRS]


def table(rows):
    lines = ["| Edit | Base click, ms | Head click, ms | Reduction | Faster pairs | "
             "Topology, ms, base → head | Topology builds, base → head |",
             "|---|---:|---:|---:|---:|---:|---:|"]
    for row in rows:
        base, head = row["baseline"], row["candidate"]
        lines.append(f"| {row['label']} | {base['click_ms']:.3f} | {head['click_ms']:.3f} | "
                     f"{row['reduction_percent']:.2f}% | {row['faster_pairs']}/{row['pairs']} | "
                     f"{base['topology_ms']:.3f} → {head['topology_ms']:.3f} | "
                     f"{base['topology_builds']:g} → {head['topology_builds']:g} |")
    return "\n".join(lines) + "\n"


def calibration_workload():
    """Fixed integer and memory work, timed to compare hosts.

    It is interpreted Python because hashing would run crypto instructions that only some
    hosted CPUs have. Changing it breaks comparison with every earlier run.
    """
    state, table = 1, list(range(1 << 16))
    for _ in range(1_000_000):
        state = (state * 1103515245 + 12345) & 0x7fffffff
        slot = state & 0xffff
        table[slot], state = state, state ^ table[slot]
    return state


def calibrate(workload=calibration_workload):
    """The fastest round, since other work on the host can only slow a round down."""
    rounds = []
    for _ in range(CALIBRATION_ROUNDS):
        start = time.perf_counter()
        workload()
        rounds.append(1000 * (time.perf_counter() - start))
    return min(rounds), rounds


def cpu_model(lscpu):
    return re.search(r"^Model name:\s*(.+)$", lscpu, re.MULTILINE)[1].strip()


def host_record(out):
    """Keeps the host's identity in the artifact from the start, so a failed run has it too."""
    lscpu = subprocess.run(["lscpu"], env={**os.environ, "LC_ALL": "C"}, capture_output=True, text=True,
                           check=True).stdout
    (out / "lscpu.txt").write_text(lscpu)
    calibration_ms, calibration_rounds_ms = calibrate()
    host = dict(cpu=cpu_model(lscpu), python=platform.python_version(), calibration_ms=calibration_ms,
                calibration_rounds_ms=calibration_rounds_ms)
    (out / "host.json").write_text(json.dumps(host, indent=2) + "\n")
    return host


def host_line(host):
    return (f"CPU `{host['cpu']}`, calibration {host['calibration_ms']:.1f} ms "
            f"(fastest of {len(host['calibration_rounds_ms'])} rounds, Python {host['python']}).\n")


def run(args):
    args.out.mkdir(parents=True)
    core = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {core})
    host = host_record(args.out)
    comparator = load(args.app / "ci/compare-scenario-bundles.py", "compare_bundles")
    pins = os.environ["BASE_SHA"], os.environ["HEAD_SHA"]
    kernels = json.loads((args.binaries / "kernels.json").read_text())
    scenarios = args.out / "inputs"
    scenarios.mkdir()
    for name, targets in TARGETS.items():
        source = json.loads((args.app / f"ci/scenarios/{name}.json").read_text())
        (scenarios / f"{name}.json").write_text(json.dumps(truncated(source, targets), indent=2) + "\n")
    # Every run writes the same title block date, so a pairing that crosses midnight
    # still compares like with like.
    os.environ.setdefault("SOURCE_DATE_EPOCH", str(int(time.time())))
    samples, references = [], {}
    for pair in range(MEASURED_PAIRS + 1):
        for revision in (("baseline", "candidate") if pair % 2 == 0 else ("candidate", "baseline")):
            for name, targets in TARGETS.items():
                dest = args.out / f"{pair}-{revision}" / name
                dest.parent.mkdir(exist_ok=True)
                load_before = os.getloadavg()
                command = [sys.executable, str(args.app / "ci/run-scenarios.py"), str(scenarios / f"{name}.json"),
                           "--out", str(dest), "--soliddraft", str(args.binaries / revision),
                           "--catallax-verify", str(args.verifier), "--catallax-revision", kernels[revision]]
                with (dest.parent / f"{name}.log").open("w") as log:
                    result = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT)
                assert result.returncode == 0, f"scenario failed: {dest.parent / (name + '.log')}"
                report = json.loads((dest / "result.json").read_text())
                assert report["pass"], f"incomplete or failed scenario: {dest}"
                first = references.setdefault((name, revision), dest)
                if first != dest:
                    compare_answers(comparator, first, dest, pins)
                for number in targets:
                    row = dict(pair=pair, warmup=pair == 0, revision=revision, scenario=name, step=number,
                               load_before=load_before, load_after=os.getloadavg(),
                               **sample(dest / "commands" / f"{number:04}", report["steps"][number - 1]))
                    samples.append(row)
                    print(json.dumps(row), flush=True)
                (args.out / "samples.json").write_text(json.dumps(samples, indent=2) + "\n")
    rows = medians(samples)
    report = dict(base=pins[0], head=pins[1], core=core, host=host, measured_pairs=MEASURED_PAIRS,
                  binary_sha256={r: hashlib.sha256((args.binaries / r).read_bytes()).hexdigest()
                                 for r in ("baseline", "candidate")},
                  catallax=kernels, medians=rows, samples=samples)
    (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    title = heading(pins, kernels, MEASURED_PAIRS)
    print(title + host_line(host) + "\n" + table(rows))
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as out:
            out.write(title + host_line(host) + "\n" + table(rows))
    waits = slower(rows)
    for label, before, after in waits:
        # ci/nightly-report.py reads these lines.
        print(f"slower: {label}, {before:.0f} to {after:.0f} ms", flush=True)
    return int(bool(waits))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("build", "run"))
    parser.add_argument("--app", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--binaries", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--verifier", type=lambda value: Path(value).resolve())
    parser.add_argument("--out", type=lambda value: Path(value).resolve())
    arguments = parser.parse_args()
    sys.exit({"build": build, "run": run}[arguments.mode](arguments))
