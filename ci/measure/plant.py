#!/usr/bin/env python3
"""Plants the blind faults: plant.py asleep (all, woken by SD_MEASURE_FAULT) or plant.py NAME (that one, awake)."""
import json, pathlib, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
ASKED = ('({ static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); '
         '*ASKED.get_or_init(|| std::env::var("SD_MEASURE_FAULT").as_deref() == Ok("NAME")) })')
mode = sys.argv[1]
faults = json.loads((ROOT / 'ci/measure/faults.json').read_text())
texts = {}
for fault in faults:
    if mode != 'asleep' and fault['name'] != mode:
        continue
    for change in fault['changes']:
        path = ROOT / change['file']
        text = texts.get(path) or path.read_text()
        if text.count(change['find']) != 1:
            sys.exit(f"{fault['name']}: place found {text.count(change['find'])} times")
        value = ASKED.replace('NAME', fault['name']) if mode == 'asleep' else 'true'
        texts[path] = text.replace(change['find'], change['put'].replace('FAULT', value))
if not texts:
    sys.exit('nothing planted: ' + mode)
for path, text in texts.items():
    path.write_text(text)
print('planted', mode)
