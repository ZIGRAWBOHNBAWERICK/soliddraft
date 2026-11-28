"""The record comparison must pass a one-value change and fail on anything more."""
import importlib.util
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('check_step_patch', ROOT / 'ci/check-step-patch.py')
patch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(patch)

BEFORE = """ISO-10303-21;
HEADER;
FILE_NAME('part.step','',(''),(''),'','','');
ENDSEC;
DATA;
#1=PRODUCT('Part; one','Part','',(#2));
#2=PRODUCT_CONTEXT('',#3,'mechanical');
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#20=SHAPE_ASPECT('A','',#1,.T.);
#30=FLATNESS_TOLERANCE('Flatness of A','',#31,#20);
#31=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#40=PERPENDICULARITY_TOLERANCE('Square','',#41,#20);
#41=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#50=DOCUMENT('DRW-7','Inspection drawing','',#51);
#51=DOCUMENT_TYPE('configuration controlled document version');
#52=GROUP('Supplier review','kept as written');
ENDSEC;
END-ISO-10303-21;
"""
AFTER = BEFORE.replace(
    "#30=FLATNESS_TOLERANCE('Flatness of A','',#31,#20);\n#31=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);\n",
    "#30=FLATNESS_TOLERANCE('Flatness of A','',#53,#20);\n",
).replace(
    "#52=GROUP('Supplier review','kept as written');\n",
    "#52=GROUP('Supplier review','kept as written');\n#53=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.02),#10);\n",
)
EXPECTED = {
    'changed': {'type': 'FLATNESS_TOLERANCE', 'name': 'Flatness of A'},
    'from': 'LENGTH_MEASURE(0.05)',
    'to': 'LENGTH_MEASURE(0.02)',
    'kept': {'DOCUMENT': 1, 'DOCUMENT_TYPE': 1, 'GROUP': 1, 'LENGTH_UNIT+NAMED_UNIT+SI_UNIT': 1},
}


def failures(after, expected=None, before=BEFORE):
    return patch.compare(before, after, expected or EXPECTED)[0]


class RecordComparison(unittest.TestCase):
    def test_one_value_changed_in_its_own_records_passes(self):
        found, lines = patch.compare(BEFORE, AFTER, EXPECTED)
        self.assertEqual(found, [])
        self.assertIn('9 other records are the same byte for byte, in the same order', lines)
        self.assertIn('kept as written: 1 DOCUMENT, 1 DOCUMENT_TYPE, 1 GROUP, 1 LENGTH_UNIT+NAMED_UNIT+SI_UNIT', lines)

    def test_a_semicolon_in_a_string_does_not_end_a_record(self):
        found, _ = patch.records("\n#1=PRODUCT('Part; one','Part','',(#2));\n#2=X();\n", 'file')
        self.assertEqual([number for number, _, _ in found], [1, 2])

    def test_no_change_is_not_a_patch(self):
        self.assertEqual(failures(BEFORE), ['expected one record changed, one gone and one new'])

    def test_a_customer_record_that_changed_fails(self):
        after = AFTER.replace("'kept as written'", "'rewritten'")
        self.assertEqual(failures(after), ['expected one record changed, one gone and one new'])

    def test_white_space_changed_beside_another_record_fails(self):
        after = AFTER.replace("\n#50=DOCUMENT(", "\n\n#50=DOCUMENT(")
        self.assertEqual(failures(after), ['1 other records differ, the first #50'])

    def test_a_reused_number_fails(self):
        after = AFTER.replace('#53', '#32')
        self.assertIn("the new record's number #32 is not above every number the file had", failures(after))

    def test_the_other_tolerance_must_not_be_the_one_changed(self):
        after = BEFORE.replace(
            "#40=PERPENDICULARITY_TOLERANCE('Square','',#41,#20);\n#41=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);\n",
            "#40=PERPENDICULARITY_TOLERANCE('Square','',#53,#20);\n",
        ).replace(
            "#52=GROUP('Supplier review','kept as written');\n",
            "#52=GROUP('Supplier review','kept as written');\n#53=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.02),#10);\n",
        )
        self.assertIn("the changed record is not FLATNESS_TOLERANCE 'Flatness of A'", failures(after))

    def test_a_second_changed_attribute_fails(self):
        after = AFTER.replace("#30=FLATNESS_TOLERANCE('Flatness of A','',#53,#20);", "#30=FLATNESS_TOLERANCE('Flatness of A','x',#53,#20);")
        self.assertIn('the changed record differs in more than its reference to #31, now #53', failures(after))

    def test_a_new_unit_on_the_value_fails(self):
        after = AFTER.replace('LENGTH_MEASURE(0.02),#10', 'LENGTH_MEASURE(0.02),#2')
        self.assertIn("the new value's record differs from the old in more than the value", failures(after))

    def test_a_changed_header_fails(self):
        after = AFTER.replace("FILE_NAME('part.step'", "FILE_NAME('other.step'")
        self.assertEqual(failures(after), ['the text before the records differs'])

    def test_a_kind_the_file_had_to_keep_is_counted(self):
        expected = dict(EXPECTED, kept={'DOCUMENT': 2})
        self.assertEqual(failures(AFTER, expected), ['the file has 1 DOCUMENT, not 2'])

    def test_line_endings_are_compared(self):
        self.assertEqual(failures(AFTER.replace('\n', '\r\n'), before=BEFORE.replace('\n', '\r\n')), [])
        mixed = AFTER.replace("#51=DOCUMENT_TYPE('configuration controlled document version');\n",
                              "#51=DOCUMENT_TYPE('configuration controlled document version');\r\n")
        self.assertEqual(failures(mixed), ['1 other records differ, the first #52'])


if __name__ == '__main__':
    unittest.main()
