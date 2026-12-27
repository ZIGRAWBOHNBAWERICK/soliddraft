"""Tests for the paired edit timing's reading of its samples."""
import importlib.util
import json
import pathlib
import tempfile
import types
import unittest
import zipfile
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("edit_speed", ROOT / "edit_speed.py")
edit_speed = importlib.util.module_from_spec(spec)
spec.loader.exec_module(edit_speed)
CALIBRATION_ANSWER = 160301056


def row(pair, revision, click, warmup=False, scenario="references", step=17):
    return dict(pair=pair, warmup=warmup, revision=revision, scenario=scenario, step=step, click_ms=click,
                kernel_ms=click / 2, topology_ms=click / 4, boolean_ms=click / 8, topology_builds=1)


def rows_for_every_edit():
    samples = []
    for scenario, step in edit_speed.LABELS:
        samples += [row(0, "baseline", 9999, True, scenario, step), row(0, "candidate", 1, True, scenario, step)]
        for pair, (base, head) in enumerate([(100, 90), (120, 80), (80, 85)], 1):
            samples += [row(pair, "baseline", base, False, scenario, step),
                        row(pair, "candidate", head, False, scenario, step)]
    return samples


class Medians(unittest.TestCase):
    def test_warmup_is_left_out_and_pairs_are_won_by_pair(self):
        result = {r["label"]: r for r in edit_speed.medians(rows_for_every_edit())}
        extrusion = result["Reference extrusion"]
        self.assertEqual(set(result), set(edit_speed.LABELS.values()))
        self.assertEqual((extrusion["baseline"]["click_ms"], extrusion["candidate"]["click_ms"]), (100, 85))
        self.assertEqual((extrusion["faster_pairs"], extrusion["pairs"]), (2, 3))
        self.assertAlmostEqual(extrusion["reduction_percent"], 15)

    def test_the_table_has_one_row_per_edit(self):
        text = edit_speed.table(edit_speed.medians(rows_for_every_edit()))
        self.assertEqual(len(text.splitlines()), 2 + len(edit_speed.LABELS))
        self.assertIn("| Reference extrusion | 100.000 | 85.000 | 15.00% | 2/3 |", text)


class Host(unittest.TestCase):
    def test_the_calibration_workload_has_not_changed(self):
        self.assertEqual(edit_speed.calibration_workload(), CALIBRATION_ANSWER)

    def test_calibration_keeps_the_fastest_round(self):
        ticks = iter([0, 3, 3, 4, 4, 9] + [9, 11] * (edit_speed.CALIBRATION_ROUNDS - 3))
        with mock.patch.object(edit_speed.time, "perf_counter", lambda: next(ticks)):
            fastest, rounds = edit_speed.calibrate(lambda: None)
        self.assertEqual(fastest, 1000)
        self.assertEqual(len(rounds), edit_speed.CALIBRATION_ROUNDS)

    def test_the_cpu_model_comes_from_its_own_line(self):
        lscpu = "Vendor ID:   AuthenticAMD\nModel name:   AMD EPYC 7763 64-Core Processor\nModel:   1\n"
        self.assertEqual(edit_speed.cpu_model(lscpu), "AMD EPYC 7763 64-Core Processor")

    def test_the_host_line_names_the_cpu_and_the_figure(self):
        line = edit_speed.host_line(dict(cpu="Test CPU", python="3.12.3", calibration_ms=412.34,
                                         calibration_rounds_ms=[412.34] * 7))
        self.assertEqual(line, "CPU `Test CPU`, calibration 412.3 ms (fastest of 7 rounds, Python 3.12.3).\n")


class Truncation(unittest.TestCase):
    def test_a_scenario_stops_after_its_last_edit_without_export_acceptance(self):
        checks = [{"pointer": "/summary/drawing/up_to_date", "equals": True}]
        drawing_checks = [{"pointer": "/summary/drawing/sheets/0/views/0/preview", "equals": False}]
        source = dict(steps=[dict(tool="sketch", drawing={}),
                             dict(tool="edit_extrude", checks=checks, drawing_checks=drawing_checks,
                                  checked_step_export={}), dict(tool="save")])
        self.assertEqual(edit_speed.truncated(source, {2: "edit_extrude"})["steps"],
                         [dict(tool="sketch"), dict(tool="edit_extrude", checks=checks)])

    def test_a_moved_edit_is_refused(self):
        with self.assertRaises(AssertionError):
            edit_speed.truncated(dict(steps=[dict(tool="sketch")]), {1: "edit_extrude"})

    def test_the_named_edits_are_where_the_scenarios_have_them(self):
        for name, targets in edit_speed.TARGETS.items():
            source = json.loads((ROOT / "scenarios" / f"{name}.json").read_text())
            self.assertEqual(len(edit_speed.truncated(source, targets)["steps"]), max(targets))


class PinMove(unittest.TestCase):
    same = dict(baseline="a" * 40, candidate="a" * 40)
    moved = dict(baseline="a" * 40, candidate="b" * 40)

    def test_one_kernel_keeps_every_run_of_a_scenario_in_one_group(self):
        self.assertEqual(edit_speed.answer_group("bracket", "baseline", self.same),
                         edit_speed.answer_group("bracket", "candidate", self.same))

    def test_a_pin_move_compares_each_kernel_with_itself(self):
        self.assertNotEqual(edit_speed.answer_group("bracket", "baseline", self.moved),
                            edit_speed.answer_group("bracket", "candidate", self.moved))
        self.assertEqual(edit_speed.answer_group("bracket", "candidate", self.moved),
                         edit_speed.answer_group("bracket", "candidate", self.moved))

    def test_one_kernel_keeps_its_heading_and_claim(self):
        self.assertEqual(edit_speed.heading(("x", "y"), self.same, 9), "Base `x`, head `y`, 9 measured pairs.\n\n")
        self.assertEqual(edit_speed.comparison(self.same),
                         "identical part files, recipes, kernel questions, views and command answers in every run")

    def test_a_pin_move_says_so_and_names_both_kernels(self):
        text = edit_speed.heading(("x", "y"), self.moved, 9)
        self.assertTrue(text.startswith("**Pin move, not a same-kernel comparison.**"))
        self.assertIn(f"Base runs Catallax `{'a' * 40}`, head runs Catallax `{'b' * 40}`", text)
        self.assertTrue(text.endswith("Base `x`, head `y`, 9 measured pairs.\n\n"))
        self.assertTrue(edit_speed.comparison(self.moved).startswith("pin move: "))


class Answers(unittest.TestCase):
    def bundle(self, root, background):
        folder = root / "commands" / "0001"
        folder.mkdir(parents=True)
        command = dict(rebuild=dict(background_meshes_rebuilt=background), summary=dict(faces=6))
        (folder / "command.json").write_text(json.dumps(command))
        return root

    def comparator(self, differences):
        return types.SimpleNamespace(problems=lambda *_: differences, text=lambda path, *_: path.read_text())

    def test_only_a_background_mesh_count_may_differ(self):
        with tempfile.TemporaryDirectory() as temp:
            left = self.bundle(pathlib.Path(temp) / "left", 1)
            right = self.bundle(pathlib.Path(temp) / "right", 2)
            edit_speed.compare_answers(self.comparator(["0001/command.json"]), left, right, None)
            with self.assertRaisesRegex(AssertionError, "0001/recipe.json"):
                edit_speed.compare_answers(self.comparator(["0001/recipe.json"]), left, right, None)

    def test_another_command_difference_is_refused(self):
        with tempfile.TemporaryDirectory() as temp:
            left = self.bundle(pathlib.Path(temp) / "left", 1)
            right = self.bundle(pathlib.Path(temp) / "right", 1)
            text = (right / "commands/0001/command.json").read_text().replace('"faces": 6', '"faces": 7')
            (right / "commands/0001/command.json").write_text(text)
            with self.assertRaisesRegex(AssertionError, "0001/command.json"):
                edit_speed.compare_answers(self.comparator(["0001/command.json"]), left, right, None)

    def test_a_listed_name_may_differ_in_an_answer_and_a_saved_file(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            left, right = (self.bundle(root / side, 1) for side in ("left", "right"))

            def write(bundle, name, called, faces=6):
                command = dict(rebuild={}, summary=dict(faces=faces, part=name))
                (bundle / "commands/0001/command.json").write_text(json.dumps(command))
                with zipfile.ZipFile(bundle / "commands/0001/part.dwprt", "w") as z:
                    entry = zipfile.ZipInfo("manifest.json")
                    z.writestr(entry, json.dumps(dict(id=str(bundle), format="soliddraft-part/2", **called)))

            write(left, "Part1", {})
            write(right, "bracket", dict(called=dict(name="bracket")))
            manifest = root / "expected.json"
            manifest.write_text(json.dumps([
                dict(scenario="drawing", file="0001/command.json", pointer="/summary/part",
                     baseline="Part1", candidate="bracket", reason="Named after its file."),
                dict(scenario="drawing", file="0001/part.dwprt:manifest.json", pointer="/called",
                     candidate=dict(name="bracket"), reason="Named after its file."),
            ]))
            expected = edit_speed.load_expected_differences(manifest)["drawing"]
            bundles = edit_speed.load(ROOT / "compare-scenario-bundles.py", "bundles")
            both = ["0001/command.json", "0001/part.dwprt:manifest.json"]
            comparator = types.SimpleNamespace(problems=lambda *_: both, text=bundles.text,
                                               normalise=bundles.normalise, zip_entries=bundles.zip_entries)
            edit_speed.compare_answers(comparator, left, right, None, expected)
            for name, called, faces, problem in (
                ("bracket", dict(called=dict(name="bracket")), 7, "answers differ"),
                ("other", dict(called=dict(name="bracket")), 6, "unexpected value.*/summary/part"),
                ("bracket", dict(called=dict(name="other")), 6, "unexpected value.*/called"),
                ("bracket", {}, 6, "unexpected value.*/called"),
            ):
                with self.subTest(name=name, called=called, faces=faces):
                    write(right, name, called, faces)
                    with self.assertRaisesRegex(AssertionError, problem):
                        edit_speed.compare_answers(comparator, left, right, None, expected)

    def test_a_listed_name_may_differ_in_the_protocol_and_in_the_json_it_quotes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)

            def write(side, title, scale="1:1"):
                (root / side).mkdir(exist_ok=True)
                answer = dict(title=title, scale=scale)
                protocol = [dict(text=json.dumps(answer, indent=2), structuredContent=answer)]
                (root / side / "protocol.json").write_text(json.dumps(protocol))
                return root / side

            left, right = write("left", "Part1"), write("right", "bracket")
            manifest = root / "expected.json"
            manifest.write_text(json.dumps([
                dict(scenario="drawing", file="protocol.json", pointer=f"/0/{field}/title",
                     baseline="Part1", candidate="bracket", reason="Named after its part.")
                for field in ("text", "structuredContent")
            ]))
            expected = edit_speed.load_expected_differences(manifest)["drawing"]
            comparator = self.comparator(["protocol.json"])
            edit_speed.compare_answers(comparator, left, right, None, expected)
            with self.assertRaisesRegex(AssertionError, "answers differ.*protocol.json"):
                edit_speed.compare_answers(comparator, left, right, None)
            write("right", "bracket", "1:2")
            with self.assertRaisesRegex(AssertionError, "answers differ.*protocol.json"):
                edit_speed.compare_answers(comparator, left, right, None, expected)

    def test_only_listed_question_fields_may_differ_and_must_occur(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            left, right = (self.bundle(root / side, 1) for side in ("left", "right"))
            for bundle in (left, right):
                (bundle / "scenario.json").write_text('{"steps":[{}]}')
                (bundle / "result.json").write_text('{"steps":[{}]}')
                (bundle / "protocol.json").write_text("[]")
            file = "0001/question-0000.json"
            baseline, candidate = (bundle / "commands" / file for bundle in (left, right))
            def question(first, second):
                # Identical profiles keep the geometry unchanged if their references are swapped.
                sketch = dict(op="sketch", loops=[[{"op": "circle", "radius": 2}]])
                return {"problem": {"steps": [
                    dict(sketch, id=first), dict(sketch, id=second),
                    dict(id="op_20", op="extrude", profile=first, distance=72),
                    dict(id="op_21", op="extrude", profile=second, distance=72),
                ]}}

            baseline.write_text(json.dumps(question("op_9", "op_10")))
            retained = question("op_3", "op_4")
            candidate_text = json.dumps(retained)
            candidate.write_text(candidate_text)
            manifest = root / "expected.json"
            manifest.write_text(json.dumps([
                dict(scenario="drawing", file=file, pointer=f"/problem/steps/{field}",
                     baseline=old, candidate=new, reason="Retain the unchanged sketch.")
                for field, old, new in (
                    ("0/id", "op_9", "op_3"), ("1/id", "op_10", "op_4"),
                    ("2/profile", "op_9", "op_3"), ("3/profile", "op_10", "op_4"),
                )
            ]))
            expected = edit_speed.load_expected_differences(manifest)["drawing"]
            comparator = edit_speed.load(ROOT / "compare-scenario-bundles.py", "bundles")
            edit_speed.compare_answers(comparator, left, right, None, expected)

            for changed in ('"distance": 73', '"distance":72'):
                with self.subTest(changed=changed):
                    candidate.write_text(candidate_text.replace('"distance": 72', changed, 1))
                    with self.assertRaisesRegex(AssertionError, file):
                        edit_speed.compare_answers(comparator, left, right, None, expected)

            first, second = retained["problem"]["steps"][2:]
            first["profile"], second["profile"] = second["profile"], first["profile"]
            candidate.write_text(json.dumps(retained))
            with self.assertRaisesRegex(AssertionError, "/problem/steps/2/profile"):
                edit_speed.compare_answers(comparator, left, right, None, expected)

            candidate.write_bytes(baseline.read_bytes())
            with self.assertRaisesRegex(AssertionError, "expected difference missing"):
                edit_speed.compare_answers(comparator, left, right, None, expected)


if __name__ == "__main__":
    unittest.main()
