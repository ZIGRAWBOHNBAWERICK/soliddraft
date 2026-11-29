#!/usr/bin/env python3
"""Compares a STEP file with the same file after one tolerance value was changed in it.

usage: check-step-patch.py <before.step> <after.step> <expected.json>

The comparison is of the two files' own records as text. No STEP reader stands between:
the check does not trust the program that made the change to say what it changed. It
passes when all of this holds.

- Everything outside the data section is the same, byte for byte.
- One record is changed: the tolerance `changed` names by type and name. It keeps its
  number, and differs in one reference only.
- One record is gone: the value that reference pointed to. One record has come, under a
  number higher than any in the file before: the same record but for its value, `from`
  in the old one and `to` in the new.
- Every other record is in the new file under its number, with its text byte for byte,
  in the same order. The change left the records around it alone: the geometry, the
  drawings, the views, and records that no reader of manufacturing information knows.
- The file holds the kinds under `kept` in the numbers given, so the expectation says
  what the file had to keep and the check counts it.

<expected.json>:
  {"changed": {"type": "FLATNESS_TOLERANCE", "name": "Flatness of A"},
   "from": "LENGTH_MEASURE(0.05)", "to": "LENGTH_MEASURE(0.02)",
   "kept": {"DOCUMENT": 2, "GROUP": 1}}

This checker belongs to CI. The application never runs it.
"""

import json
import re
import sys

REFERENCE = re.compile(r"#\d+")
RECORD = re.compile(r"\s*#(\d+)\s*=\s*(.*)", re.DOTALL)


def sections(text, path):
    """The text before the data section's records, the records as written, and the rest."""
    start = text.find("DATA;")
    end = text.rfind("ENDSEC;")
    if start < 0 or end < start:
        raise SystemExit(f"{path}: no data section")
    start += len("DATA;")
    return text[:start], text[start:end], text[end:]


def records(data, path):
    """Each record of a data section as (number, text after the equals sign, raw text).

    A record ends at a semicolon outside a string. The raw text runs from the end of the
    record before, so the white space between two records is compared with them.
    """
    found = []
    begin = 0
    quoted = False
    for at, char in enumerate(data):
        if char == "'":
            quoted = not quoted
        elif char == ";" and not quoted:
            raw = data[begin:at + 1]
            match = RECORD.fullmatch(raw)
            if match is None:
                raise SystemExit(f"{path}: not a record: {raw.strip()[:80]}")
            found.append((int(match.group(1)), match.group(2), raw))
            begin = at + 1
    if data[begin:].strip():
        raise SystemExit(f"{path}: text after the last record: {data[begin:].strip()[:80]}")
    return found, data[begin:]


def kind(text):
    """A record's type: the name before its first bracket, or the names of a complex record."""
    if text.startswith("("):
        return "+".join(re.findall(r"([A-Z][A-Z0-9_]*)\s*\(", text))
    return text.split("(", 1)[0].strip()


def compare(before_text, after_text, expected, before_path="before", after_path="after"):
    """The failures of the comparison, and what it found in a few lines."""
    failures = []
    head, data, tail = sections(before_text, before_path)
    new_head, new_data, new_tail = sections(after_text, after_path)
    if head != new_head:
        failures.append("the text before the records differs")
    if tail != new_tail:
        failures.append("the text after the records differs")
    old, old_rest = records(data, before_path)
    new, new_rest = records(new_data, after_path)
    if old_rest != new_rest:
        failures.append("the white space after the last record differs")
    old_by_number = {number: text for number, text, _ in old}
    new_by_number = {number: text for number, text, _ in new}
    if len(old_by_number) != len(old) or len(new_by_number) != len(new):
        failures.append("a record number is used twice")

    gone = [number for number in old_by_number if number not in new_by_number]
    came = [number for number in new_by_number if number not in old_by_number]
    changed = [number for number, text in old_by_number.items()
               if number in new_by_number and new_by_number[number] != text]
    lines = [f"{len(old)} records before, {len(new)} after: {len(changed)} changed, {len(gone)} gone, {len(came)} new"]
    if (len(changed), len(gone), len(came)) != (1, 1, 1):
        for name, numbers, source in (("changed", changed, new_by_number), ("gone", gone, old_by_number),
                                      ("new", came, new_by_number)):
            for number in numbers[:8]:
                lines.append(f"{name}: #{number}={source[number][:120]}")
        failures.append("expected one record changed, one gone and one new")
        return failures, lines
    (changed,), (gone,), (came,) = changed, gone, came

    # The changed record: the named tolerance, in one reference only.
    was, now = old_by_number[changed], new_by_number[changed]
    lines.append(f"changed: #{changed}={was}")
    lines.append(f"     to: #{changed}={now}")
    want = expected["changed"]
    if kind(was) != want["type"] or not was.split("(", 1)[-1].startswith(f"'{want['name']}'"):
        failures.append(f"the changed record is not {want['type']} '{want['name']}'")
    was_references, now_references = REFERENCE.findall(was), REFERENCE.findall(now)
    differing = [(a, b) for a, b in zip(was_references, now_references) if a != b]
    if (REFERENCE.sub("#", was) != REFERENCE.sub("#", now) or len(was_references) != len(now_references)
            or differing != [(f"#{gone}", f"#{came}")]):
        failures.append(f"the changed record differs in more than its reference to #{gone}, now #{came}")

    # The value: gone under its old number, back under a fresh one, changed as said.
    lines.append(f"   gone: #{gone}={old_by_number[gone]}")
    lines.append(f"    new: #{came}={new_by_number[came]}")
    if came <= max(old_by_number):
        failures.append(f"the new record's number #{came} is not above every number the file had")
    if expected["from"] not in old_by_number[gone] or expected["to"] not in new_by_number[came]:
        failures.append(f"the value did not go from {expected['from']} to {expected['to']}")
    if old_by_number[gone].replace(expected["from"], expected["to"]) != new_by_number[came]:
        failures.append("the new value's record differs from the old in more than the value")

    # Every other record: the same bytes, white space and all, in the same order.
    rest_old = [(number, raw) for number, _, raw in old if number != gone]
    rest_new = [(number, raw) for number, _, raw in new if number != came]
    moved = [a[0] for a, b in zip(rest_old, rest_new) if a[0] != b[0]]
    if moved:
        failures.append(f"the records are in another order from #{moved[0]}")
    touched = [a[0] for a, b in zip(rest_old, rest_new) if a[0] == b[0] and a[0] != changed and a[1] != b[1]]
    if touched:
        failures.append(f"{len(touched)} other records differ, the first #{touched[0]}")
    lines.append(f"{len(rest_old) - 1 - len(touched)} other records are the same byte for byte, in the same order")

    # What the file had to keep, counted in the new file.
    counts = {}
    for _, text, _ in new:
        counts[kind(text)] = counts.get(kind(text), 0) + 1
    kept = []
    for name, number in expected.get("kept", {}).items():
        kept.append(f"{counts.get(name, 0)} {name}")
        if counts.get(name, 0) != number:
            failures.append(f"the file has {counts.get(name, 0)} {name}, not {number}")
    if kept:
        lines.append("kept as written: " + ", ".join(kept))
    return failures, lines


def main(arguments):
    if len(arguments) != 3:
        raise SystemExit(__doc__)
    before, after, expectation = arguments
    # Bytes, not lines: a changed line ending is a difference too.
    with open(before, encoding="utf-8", newline="") as file:
        before_text = file.read()
    with open(after, encoding="utf-8", newline="") as file:
        after_text = file.read()
    with open(expectation, encoding="utf-8") as file:
        expected = json.load(file)
    failures, lines = compare(before_text, after_text, expected, before, after)
    for line in lines:
        print(line)
    if failures:
        raise SystemExit(f"{after}: " + "; ".join(failures))
    print(f"{after}: only {expected['changed']['name']} changed from {before}")


if __name__ == "__main__":
    main(sys.argv[1:])
