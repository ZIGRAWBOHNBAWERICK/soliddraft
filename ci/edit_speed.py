#!/usr/bin/env python3
"""Pair the five ordinary edits on a pull request and its base, and compare their answers.

Both revisions run the head's scenario runner on one CPU in alternating order. One warmup
pair is discarded. Answers must match in every run; kernel work may differ, so it is
recorded, never compared. Timing means nothing outside a hosted runner.

A pull request that moves the Catallax pin runs two kernels, whose answers may rightly
differ. Each revision then has to agree only with itself, and the medians are labelled as a
pin move, not a same-kernel comparison.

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
PIN = re.compile(r'pub const CATALLAX_REVISION: &str = "([0-9a-f]{40})";')
PIN_SOURCE = "crates/soliddraft-kernel-catallax/src/lib.rs"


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
    args.binaries.mkdir(parents=True)
    for revision, sha in (("baseline", os.environ["BASE_SHA"]), ("candidate", os.environ["HEAD_SHA"])):
        checkout(root, sha)
        kernels[revision] = PIN.search((root / PIN_SOURCE).read_text())[1]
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


def pin_moved(kernels):
    return kernels["baseline"] != kernels["candidate"]


def answer_group(name, revision, kernels):
    """Which runs must give one answer: every run of a scenario, or each kernel's own."""
    return (name, revision) if pin_moved(kernels) else name


def comparison(kernels):
    if pin_moved(kernels):
        return "pin move: part files, recipes, kernel questions, views and command answers identical within each revision"
    return "identical part files, recipes, kernel questions, views and command answers in every run"


def heading(pins, kernels, pairs):
    line = f"Base `{pins[0]}`, head `{pins[1]}`, {pairs} measured pairs.\n\n"
    if not pin_moved(kernels):
        return line
    return (f"**Pin move, not a same-kernel comparison.** Base runs Catallax `{kernels['baseline']}`, head runs "
            f"Catallax `{kernels['candidate']}`. Each revision's answers are compared only with its own runs. "
            "These figures show the pin and the application change together.\n\n" + line)


# Answers the comparator reads as values, not bytes. A field may be new or gone in them.
PARSED = re.compile(r"\d{4}/(?:command\.json|part\.dwprt:manifest\.json)|protocol\.json")
ABSENT = object()


def opened(value):
    """The value with every text that is a JSON object read as one, so that a pointer goes on into it."""
    if isinstance(value, dict):
        return {key: opened(inner) for key, inner in value.items()}
    if isinstance(value, list):
        return [opened(inner) for inner in value]
    if isinstance(value, str) and value.startswith("{"):
        try:
            return opened(json.loads(value))
        except json.JSONDecodeError:
            pass
    return value


def load_expected_differences(path):
    """Read exact, reviewable JSON differences for this PR's baseline/candidate pair."""
    expected = {}
    for entry in json.loads(path.read_bytes()):
        scenario, file, pointer = (entry[key] for key in ("scenario", "file", "pointer"))
        before, after = entry.get("baseline", ABSENT), entry.get("candidate", ABSENT)
        scalars = all(type(value) in (str, int, float, bool, type(None)) for value in (before, after))
        added_or_gone = (before is ABSENT) != (after is ABSENT)
        if (scenario not in TARGETS
                or not (PARSED.fullmatch(file) or re.fullmatch(r"\d{4}/(?:question-\d+|recipe)\.json", file))
                or not re.fullmatch(r"(?:/(?:[^~/]|~[01])*)+", pointer)
                or not (scalars or (added_or_gone and PARSED.fullmatch(file)))
                or (scalars and json.dumps(before) == json.dumps(after))
                or not entry["reason"].strip()):
            raise ValueError(f"invalid expected edit difference: {entry}")
        fields = expected.setdefault(scenario, {}).setdefault(file, {})
        if pointer in fields:
            raise ValueError(f"duplicate expected edit difference: {scenario}/{file}{pointer}")
        fields[pointer] = before, after
    return expected


# Keep the JSON token spans so every byte outside a listed scalar still has to match.
JSON_TOKEN = re.compile(r'"(?:[^"\\]|\\.)*"|[{}\[\]:,]|[^ \t\r\n{}\[\]:,]+', re.DOTALL)


def json_scalars(text):
    tokens = iter(JSON_TOKEN.finditer(text))

    def walk(token, pointer):
        if token[0] not in ("{", "["):
            yield pointer, token
            return
        obj = token[0] == "{"
        end = "}" if obj else "]"
        token = next(tokens)
        index = 0
        while token[0] != end:
            if obj:
                key = json.loads(token[0]).replace("~", "~0").replace("/", "~1")
                next(tokens)  # colon
                token = next(tokens)
            else:
                key = str(index)
                index += 1
            yield from walk(token, f"{pointer}/{key}")
            if next(tokens)[0] == end:
                return
            token = next(tokens)

    yield from walk(next(tokens), "")


def mask_expected(text, expected, side, label):
    text = text.decode()
    # These paths point to JSON scalars, not arbitrary substrings or whole subtrees.
    json.loads(text)
    pending = expected.copy()
    chunks, end = [], 0
    for pointer, token in json_scalars(text):
        if pointer not in pending:
            continue
        value = pending.pop(pointer)[side]
        if json.dumps(json.loads(token[0])) != json.dumps(value):
            raise AssertionError(f"unexpected value in {label}: {pointer}")
        chunks.extend((text[end:token.start()], "\0"))
        end = token.end()
    if pending:
        raise AssertionError(f"expected difference missing in {label}: {min(pending)}")
    return "".join((*chunks, text[end:]))


def parsed_answer(comparator, bundle, name, pins):
    """The protocol, a command answer or a saved part's manifest, without what may differ in every run."""
    if name == "protocol.json":
        return opened(json.loads(comparator.text(bundle / name, bundle, pins))), None
    if name.endswith("/command.json"):
        value = json.loads(comparator.text(bundle / "commands" / name, bundle, pins))
        value["rebuild"].pop("background_meshes_rebuilt", None)
        return opened(value), None
    file, entry = name.split(":")
    written, data = comparator.zip_entries(bundle / "commands" / file)[entry]
    value = json.loads(comparator.normalise(data, pins))
    value.pop("id")
    return value, written


def take_expected(value, expected, side, label):
    """Removes each listed field from a parsed answer, after checking what it holds."""
    for pointer, sides in expected.items():
        *parents, last = [key.replace("~1", "/").replace("~0", "~") for key in pointer.split("/")[1:]]
        holder = value
        for key in parents:
            holder = holder[int(key)] if isinstance(holder, list) else holder.get(key, {})
        last = int(last) if isinstance(holder, list) else last
        there = isinstance(last, int) or last in holder
        found = holder[last] if there else ABSENT
        same = found is sides[side] if ABSENT in (found, sides[side]) else json.dumps(found) == json.dumps(sides[side])
        if not same:
            raise AssertionError(f"unexpected value in {label}: {pointer}")
        if isinstance(holder, dict):
            holder.pop(last, None)
        else:
            holder[last] = None


def compare_answers(comparator, left, right, pins, expected=None):
    """Accept only exact listed field changes and differences in background mesh delivery."""
    pending = {} if expected is None else expected.copy()
    for difference in comparator.problems(left, right, pins):
        fields = pending.pop(difference, {})
        # Every byte of the protocol counts unless a field of it is listed.
        if PARSED.fullmatch(difference) and (fields or difference != "protocol.json"):
            answers = [parsed_answer(comparator, root, difference, pins) for root in (left, right)]
            for side, (value, _) in enumerate(answers):
                take_expected(value, fields, side, f"{(left, right)[side]}: {difference}")
            if answers[0] == answers[1]:
                continue
        elif fields:
            masked = [
                mask_expected(comparator.normalise((root / "commands" / difference).read_bytes(), pins),
                              fields, side, f"{root}: {difference}")
                for side, root in enumerate((left, right))
            ]
            if masked[0] == masked[1]:
                continue
        raise AssertionError(f"application answers differ in {right}: {difference}")
    if pending:
        raise AssertionError(f"expected difference missing in {right}: {min(pending)}{min(pending[min(pending)])}")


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
    expected = load_expected_differences(args.expected_differences) if args.expected_differences else {}
    if expected and pin_moved(kernels):
        raise ValueError("expected edit differences require the same Catallax pin")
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
                group = answer_group(name, revision, kernels)
                if group in references:
                    first_revision, first = references[group]
                    allowed = expected.get(name) if (first_revision, revision) == ("baseline", "candidate") else None
                    compare_answers(comparator, first, dest, pins, allowed)
                else:
                    references[group] = revision, dest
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
                  catallax=kernels, pin_move=pin_moved(kernels), comparison=comparison(kernels),
                  medians=rows, samples=samples)
    (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    title = heading(pins, kernels, MEASURED_PAIRS)
    print(title + host_line(host) + "\n" + table(rows))
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as out:
            out.write(title + host_line(host) + "\n" + table(rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("build", "run"))
    parser.add_argument("--app", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--binaries", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--verifier", type=lambda value: Path(value).resolve())
    parser.add_argument("--out", type=lambda value: Path(value).resolve())
    parser.add_argument("--expected-differences", type=Path, help="JSON field changes declared for this PR")
    arguments = parser.parse_args()
    {"build": build, "run": run}[arguments.mode](arguments)
