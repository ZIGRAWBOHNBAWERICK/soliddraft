#!/usr/bin/env python3
"""Every solid of each STEP file, read with no healing, must be valid in OpenCASCADE.

usage: check-raw-step.py ENGINE REVISION FILE...

ENGINE is a Catallax checkout at REVISION. Its translator (tools/checks/raw_step.py) reads the
file as written, so a repair by OpenCASCADE cannot hide a fault of the export. It needs its own
OCP 8 binding.
"""
import importlib.metadata
import json
import pathlib
import subprocess
import sys


def main(engine, revision, *files):
    if not files:
        sys.exit("no STEP files to check")
    assert importlib.metadata.version("cadquery-ocp") == "8.0.1.1.0", "raw STEP check requires OCP 8.0.1.1.0"
    actual = subprocess.check_output(["git", "-C", engine, "rev-parse", "HEAD"], text=True).strip()
    assert actual == revision, "raw STEP checker checkout differs from the adapter pin"
    sys.path.insert(0, str(pathlib.Path(engine) / "tools/checks"))
    from OCP.BRepCheck import BRepCheck_Analyzer
    from raw_step import raw_shapes
    invalid = []
    for path in files:
        shapes = raw_shapes(path)
        passed = bool(shapes) and all(BRepCheck_Analyzer(shape).IsValid() for shape in shapes)
        print(json.dumps({"catallax_revision": actual, "file": str(path), "raw_valid": passed}))
        if not passed:
            invalid.append(str(path))
    return 1 if invalid else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
