"""Every character the app can write has a glyph in the fonts it ships.

Drawings and PDF are set in Inter with the drafting signs font behind it
(crates/soliddraft-drawing/fonts), and the app has both as well, so a character neither
has shows as an empty box. This reads every string literal of the crates whose text
reaches the screen or a sheet, the same way test_user_text.py does, and the drawing
styles and templates. It fails on a character without a glyph: add the sign to
make_drafting_signs.py and build the font again, or write the text another way.
"""

import re
import struct
import tomllib
import unicodedata
import unittest
from pathlib import Path

from test_user_text import CRATES, ROOT, literals

FONTS = ROOT / "crates" / "soliddraft-drawing" / "fonts"
# Looked at by code, never drawn: the noncharacters and the replacement character that
# readers of other programs' files test for.
NOT_DRAWN = {"\ufffd", "\ufffe", "\uffff", "\ufeff"}
ESCAPE = re.compile(r"\\u\{([0-9a-fA-F]+)\}")


def characters(path: Path) -> set:
    """The characters a TrueType font maps to a glyph (cmap formats 4 and 12)."""
    data = path.read_bytes()
    count = struct.unpack(">H", data[4:6])[0]
    tables = {data[12 + 16 * i:16 + 16 * i]: struct.unpack(">I", data[20 + 16 * i:24 + 16 * i])[0]
              for i in range(count)}
    cmap = tables[b"cmap"]
    found = set()
    for i in range(struct.unpack(">H", data[cmap + 2:cmap + 4])[0]):
        sub = cmap + struct.unpack(">I", data[cmap + 8 + 8 * i:cmap + 12 + 8 * i])[0]
        kind = struct.unpack(">H", data[sub:sub + 2])[0]
        if kind == 4:
            size = struct.unpack(">H", data[sub + 6:sub + 8])[0]
            segments = size // 2
            ends = struct.unpack(f">{segments}H", data[sub + 14:sub + 14 + size])
            at = sub + 16 + size
            starts = struct.unpack(f">{segments}H", data[at:at + size])
            deltas = struct.unpack(f">{segments}H", data[at + size:at + 2 * size])
            offsets_at = at + 2 * size
            offsets = struct.unpack(f">{segments}H", data[offsets_at:offsets_at + size])
            for k in range(segments):
                for code in range(starts[k], min(ends[k], 0xFFFE) + 1):
                    glyph = (code + deltas[k]) & 0xFFFF
                    if offsets[k]:
                        here = offsets_at + 2 * k + offsets[k] + 2 * (code - starts[k])
                        glyph = struct.unpack(">H", data[here:here + 2])[0]
                    if glyph:
                        found.add(chr(code))
        elif kind == 12:
            for k in range(struct.unpack(">I", data[sub + 12:sub + 16])[0]):
                first, last, _ = struct.unpack(">III", data[sub + 16 + 12 * k:sub + 28 + 12 * k])
                found.update(map(chr, range(first, last + 1)))
    return found


def written():
    """Yields (file, character) for the text the app can draw."""
    for crate in CRATES:
        source_root = ROOT / "crates" / crate / "src"
        for path in sorted(source_root.rglob("*.rs")):
            if path.name == "tests.rs" or "tests" in path.relative_to(source_root).parts:
                continue
            for _, text, _ in literals(path.read_text(encoding="utf-8")):
                text = ESCAPE.sub(lambda m: chr(int(m.group(1), 16)), text)
                yield from ((path, c) for c in text if ord(c) > 126)

    def strings(value):
        if isinstance(value, str):
            yield value
        elif isinstance(value, dict):
            for item in value.values():
                yield from strings(item)
        elif isinstance(value, list):
            for item in value:
                yield from strings(item)

    drawing = ROOT / "crates" / "soliddraft-drawing"
    for path in sorted([*drawing.glob("styles/*.toml"), *drawing.glob("templates/*.toml")]):
        for text in strings(tomllib.loads(path.read_text(encoding="utf-8"))):
            yield from ((path, c) for c in text if ord(c) > 126)


class GlyphTest(unittest.TestCase):
    def test_every_character_the_app_writes_has_a_glyph(self):
        have = characters(FONTS / "Inter-Regular.ttf") | characters(FONTS / "DraftingSigns.ttf")
        missing = {}
        for path, c in written():
            if c not in have and c not in NOT_DRAWN:
                missing.setdefault(c, str(path.relative_to(ROOT)))
        named = [f"U+{ord(c):04X} {unicodedata.name(c, '?')} in {path}" for c, path in sorted(missing.items())]
        self.assertEqual(named, [], "no font the app ships draws these")

    def test_the_drafting_signs_are_there(self):
        have = characters(FONTS / "Inter-Regular.ttf") | characters(FONTS / "DraftingSigns.ttf")
        self.assertEqual([c for c in "⌀□⌴⌵↧⊥∥∠⌒⌓⌖◎⌭⌯⌰⏥⏤○↗ⓂⓁⓅ" if c not in have], [])


if __name__ == "__main__":
    unittest.main()
