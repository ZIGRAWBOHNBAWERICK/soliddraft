"""Every number field of the app is the shared one.

egui's own number widgets read their rounded text back into the value they hold, so
tabbing through a field changes it. `crates/soliddraft-app/src/number_field.rs` wraps them
so that only what the user types is read; nothing else may use them directly.
"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHARED = ROOT / "crates" / "soliddraft-app" / "src" / "number_field.rs"

# egui's widgets and the `Ui` helpers that make one. `WidgetType::DragValue` and
# `WidgetType::Slider` only name a widget's role for the accessibility tree.
DIRECT = re.compile(
    r"(?<!WidgetType::)\b(?:DragValue\b|Slider\b(?=\s*(?:::|<|,|\}|;|$)))|\bdrag_angle(?:_tau)?\s*\(",
    re.MULTILINE,
)
# Text a user typed is read by `soliddraft_model::typed_number` alone. These files read numbers
# out of text the app itself or a file wrote.
READ = re.compile(r"\bparse::<f(?:32|64)>\s*\(")
WRITTEN = {
    "dimension_edit.rs": "the reader's own answer",
    "geometry_message.rs": "a refusal's words",
    "import/mod.rs": "an exact decimal, kept as text",
    "main.rs": "a command line",
    "measure/answer.rs": "a number just shown",
    "pmi/tools.rs": "a tool call",
    "script/back.rs": "a script",
    "script/write.rs": "a script",
    "values_tab.rs": "a name's first word",
}
# Comments and string literals hold no code.
NOT_CODE = re.compile(r'//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*"', re.DOTALL)


def direct_uses(source):
    """The line numbers where `source` uses one of egui's number widgets."""
    code = NOT_CODE.sub(lambda found: "\n" * found.group().count("\n"), source)
    return [code.count("\n", 0, found.start()) + 1 for found in DIRECT.finditer(code)]


class NumberFields(unittest.TestCase):
    def test_no_form_uses_the_widgets_directly(self):
        used = [
            f"{path.relative_to(ROOT)}:{line}"
            for path in sorted(ROOT.glob("crates/*/src/**/*.rs"))
            if path != SHARED
            for line in direct_uses(path.read_text(encoding="utf-8"))
        ]
        self.assertEqual(used, [], "take a number through soliddraft_app::number_field")

    def test_typed_numbers_have_one_reader(self):
        app = SHARED.parent
        read = {
            path.relative_to(app).as_posix()
            for path in app.glob("**/*.rs")
            if READ.search(NOT_CODE.sub("", path.read_text(encoding="utf-8")))
        }
        self.assertEqual(sorted(read - WRITTEN.keys()), [], "read typed text with soliddraft_model::typed_number")
        self.assertEqual(sorted(WRITTEN.keys() - read), [], "no longer reads a number: take it off the list")

    def test_the_scan_sees_every_way_in(self):
        for source in (
            "ui.add(egui::DragValue::new(&mut x));",
            "use egui::{DragValue, Ui};",
            "ui.add(egui::Slider::new(&mut x, 0.0..=1.0));",
            "use egui::Slider;",
            "let s: Slider<'_>;",
            "ui.drag_angle(&mut radians);",
        ):
            self.assertEqual(direct_uses(source), [1], source)
        for source in (
            "WidgetInfo::labeled(egui::WidgetType::DragValue, true, name)",
            "egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, name)",
            "// egui::DragValue::new",
            "NumberSlider::new(&mut x, 0..=1)",
        ):
            self.assertEqual(direct_uses(source), [], source)


if __name__ == "__main__":
    unittest.main()
