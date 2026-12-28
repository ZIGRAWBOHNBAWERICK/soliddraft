"""The app's controls, messages and text share one look.

`crates/soliddraft-app/src/look.rs` holds the tick box, the round choice, the outlined text box
and the message; `theme::text` holds the text sizes. A form that draws its own drifts from the
rest, so nothing else may.
"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = ROOT / "crates" / "soliddraft-app" / "src"
SHARED = {APP / "look.rs", APP / "theme.rs"}

OWN = {
    "take a tick box or a choice from look": re.compile(
        r"\.(?:checkbox|radio|radio_value)\s*\(|\b(?:Checkbox|RadioButton)::(?:new|without_text)\b"
    ),
    "fold it with look::fold": re.compile(r"\.collapsing\s*\(|\bCollapsingHeader::new\b"),
    "say it with look::message or look::result": re.compile(r"\.colored_label\s*\("),
    "take the text size from theme::text": re.compile(
        r"\b(?:font|font_medium|font_semibold|mono|proportional|monospace|size)\s*\(\s*\d+(?:\.\d+)?\s*\)"
    ),
}
# Comments and string literals hold no code.
NOT_CODE = re.compile(r'//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*"', re.DOTALL)


def own_looks(source):
    """What `source` draws on its own, as (line, advice)."""
    code = NOT_CODE.sub(lambda found: "\n" * found.group().count("\n"), source)
    return sorted(
        (code.count("\n", 0, found.start()) + 1, advice)
        for advice, pattern in OWN.items()
        for found in pattern.finditer(code)
    )


class Look(unittest.TestCase):
    def test_every_form_takes_the_shared_look(self):
        own = [
            f"{path.relative_to(ROOT)}:{line}: {advice}"
            for path in sorted(APP.glob("**/*.rs"))
            if path not in SHARED
            for line, advice in own_looks(path.read_text(encoding="utf-8"))
        ]
        self.assertEqual(own, [])

    def test_the_scan_sees_each_of_them(self):
        for source in (
            'ui.checkbox(&mut on, "Flip");',
            "ui.add(egui::Checkbox::new(&mut on, words));",
            "ui.radio(chosen, label);",
            "ui.colored_label(theme::error(), why);",
            'ui.collapsing("Details", |ui| {});',
            "theme::font(11.5)",
            "RichText::new(words).size(11.0)",
        ):
            self.assertEqual(len(own_looks(source)), 1, source)
        for source in ("look::tick(ui, &mut on, words)", "theme::font(text::SMALL)", "// ui.checkbox(", "rect.size()"):
            self.assertEqual(own_looks(source), [], source)


if __name__ == "__main__":
    unittest.main()
