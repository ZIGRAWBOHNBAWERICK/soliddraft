"""The NIST analyzer check must read SFA's output the way SFA writes it, and fail on findings."""
import hashlib
import importlib.util
import io
import json
import pathlib
import tempfile
import unittest
import zipfile
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('check_step_sfa', ROOT / 'ci/check-step-sfa.py')
sfa = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sfa)

# Lines from SFA 5.54 on the new-kinds file, run with the check's options.
CLEAN = """Using custom options file: C:\\...\\options.dat
Generating STEP Entity CSV files
datum (3)
ROSE: warning: No system schema path. Set $ROSE_RUNTIME or $ROSE_SCHEMA.
ROSE: warning: ST-Runtime does not appear to be installed. Set $ROSE_RUNTIME or $ROSE_SCHEMAS.
new-kinds-pmi(7): "SetOfgeometric_tolerance_modifier": Best-fit class is "RoseEnumSet".
CSV files written to:
"""
# Lines from SFA 5.54 on copies of that file with one fault each: a short entity, an unknown
# entity, a reference to no entity, a string where a number belongs, a bad time stamp.
FAULTS = [
    "short-entity(26): error: Expecting 2 attributes, found 1 instead.",
    "unknown-entity(26): warning: Unknown type 'NOT_AN_ENTITY', entity ignored.",
    "dangling-reference: warning: Unresolved reference to instance #999999.",
    "wrong-type(25): warning: Problems reading real in attribute 'double'.",
    " ** FileTimeStamp has the wrong format.  See Header worksheet.  [addHeaderWorksheet]",
]

# CSV files as SFA writes them: a count line, the columns, then one row per entity.
FILES = {
    'datum_system.csv': 'datum_system (1)\r\nID,name,constituents\r\n'
                        '9294,A|B|C,(3) datum_reference_compartment 9295 9296 9297\r\n',
    'id_attribute.csv': 'id_attribute (3)\r\nID,attribute_value,identified_item\r\n'
                        '9291,Bore finish,property_definition 9284\r\n'
                        '9366,Slot/length,dimensional_location 9359\r\n'
                        '9387,Slot/end radius,dimensional_size 9384\r\n',
    'flatness_tolerance.csv': 'flatness_tolerance (1)\r\n'
                              'ID,name,description,magnitude,toleranced_shape_aspect\r\n'
                              '9400,Flatness of A,,0.05 (length_measure_with_unit 9401),datum_feature 9260\r\n',
    'measure_representation_item.csv': 'measure_representation_item (1)\r\n'
                                       'ID,name,value_component,unit_component\r\n'
                                       '9286,Ra,1.6,(length_unit) (si_unit) 9287\r\n',
    'general_property.csv': 'general_property (1)\r\nID,id,name,description\r\n'
                            '9483,note 1,note 1,user defined attribute\r\n',
    'Header.csv': 'Name,p1-bracket-pmi\r\n',
}


class Output(unittest.TestCase):
    def test_a_clean_run_has_no_findings(self):
        self.assertEqual(sfa.findings(CLEAN), [])

    def test_reader_errors_warnings_and_sfa_messages_are_findings(self):
        self.assertEqual(sfa.findings(CLEAN + "\n".join(FAULTS)), [line.strip() for line in FAULTS])

    def test_sfa_gets_an_options_name_it_cannot_misread_and_must_read_it(self):
        with tempfile.TemporaryDirectory() as directory:
            step = pathlib.Path(directory, 'bracket.step')
            step.write_text('')
            # A folder name like this one made SFA skip the options file and use its defaults.
            work = pathlib.Path(directory, 'sfa-ovih21s8')
            (work / 'bracket-sfa-csv').mkdir(parents=True)
            for output, stop in ((CLEAN, None), ('** No options file was found.', 'did not read')):
                run = mock.Mock(returncode=0, stdout=output.encode(), stderr=b'')
                with mock.patch.object(sfa, 'excel_running', return_value=False), \
                        mock.patch.object(sfa.subprocess, 'run', return_value=run) as ran, \
                        mock.patch('builtins.print'):
                    if stop:
                        with self.assertRaisesRegex(SystemExit, stop):
                            sfa.analyse('sfa-cl.exe', step, work)
                    else:
                        sfa.analyse('sfa-cl.exe', step, work)
                options = ran.call_args.args[0][-1]
                self.assertEqual(ran.call_args.kwargs['cwd'], work)
                self.assertTrue((work / options).is_file())
                # sfa-cl.tcl ignores an options argument that holds one of these.
                self.assertFalse([word for word in ('vi', 'noo', 'sta', 'nol', 'syn', 'tre') if word in options])

    def test_a_crash_and_sfa_error_lines_are_findings(self):
        self.assertEqual(len(sfa.findings('*** Error processing #12=DATUM\n    while executing\n')), 2)


class Reading(unittest.TestCase):
    def read(self, files):
        with tempfile.TemporaryDirectory() as directory:
            for name, text in files.items():
                pathlib.Path(directory, name).write_bytes(text.encode())
            return sfa.reading(directory)

    def test_entity_numbers_are_left_out_and_text_keeps_its_digits(self):
        found, problems = self.read(FILES)
        self.assertEqual(problems, [])
        self.assertEqual(found['entities']['datum_system']['rows'],
                         [['A|B|C', '(3) datum_reference_compartment']])
        self.assertEqual(found['entities']['flatness_tolerance']['rows'],
                         [['Flatness of A', '', '0.05 (length_measure_with_unit)', 'datum_feature']])
        self.assertEqual(found['entities']['measure_representation_item']['rows'],
                         [['Ra', '1.6', '(length_unit) (si_unit)']])
        self.assertEqual(found['entities']['general_property']['rows'],
                         [['note 1', 'note 1', 'user defined attribute']])
        self.assertNotIn('Header', found['entities'])

    def test_items_are_named_by_id_attribute_and_tolerance_names(self):
        found, _ = self.read(FILES)
        self.assertEqual(found['items'], {
            'Bore finish': ['property_definition'],
            'Flatness of A': ['flatness_tolerance'],
            'Slot': ['dimensional_location', 'dimensional_size'],
        })

    def test_a_text_value_of_two_lines_is_one_row(self):
        # SFA writes the note 'Mask this face\X\0ADo not coat' on two lines, unquoted.
        files = FILES | {'descriptive_representation_item.csv':
                         'descriptive_representation_item (2)\r\nID,name,description\r\n'
                         '891,,Mask this face\r\nDo not coat\r\n'
                         '896,general tolerance,ISO 2768-m\r\n'}
        found, problems = self.read(files)
        self.assertEqual(problems, [])
        self.assertEqual(found['entities']['descriptive_representation_item']['rows'],
                         [['', 'Mask this face\nDo not coat'], ['general tolerance', 'ISO 2768-m']])

    def test_a_count_that_differs_from_the_rows_is_a_problem(self):
        files = dict(FILES, **{'datum.csv': 'datum (3)\r\nID,name,identification\r\n9262,,A\r\n'})
        _, problems = self.read(files)
        self.assertEqual(problems, ['datum: SFA counted 3 and wrote 1 rows'])


class Expectation(unittest.TestCase):
    def setUp(self):
        self.expected = json.loads((ROOT / 'ci/fixtures/pmi/p1-bracket-sfa.json').read_text())

    def test_the_bracket_expectation_names_its_fourteen_items(self):
        self.assertEqual(len(self.expected['items']), 14)
        self.assertEqual(self.expected['items']['Bore finish'], ['property_definition'])
        self.assertEqual(self.expected['entities']['surface_texture_representation']['rows'],
                         [['', '(1) descriptive_representation_item   (1) measure_representation_item',
                           '(geometric_representation_context) (global_uncertainty_assigned_context) '
                           '(global_unit_assigned_context)']])

    def test_the_bracket_expectation_holds_the_finish_callout_and_the_validation_counts(self):
        entities = self.expected['entities']
        self.assertEqual(entities['draughting_callout']['rows'],
                         [['Bore finish', '(1) annotation_curve_occurrence']])
        # The callout is tied twice: to the face it marks and to the finish it shows.
        self.assertEqual(entities['draughting_model_item_association']['rows'],
                         [['PMI presentation to geometry link', '', 'shape_aspect', 'draughting_model',
                           'draughting_callout'],
                          ['PMI representation to presentation link', '', 'property_definition',
                           'draughting_model', 'draughting_callout']])
        self.assertIn(['number of annotations', '1.0'], entities['integer_representation_item']['rows'])

    def test_a_reading_equal_to_the_expectation_passes_and_a_changed_row_fails(self):
        found = json.loads(json.dumps(self.expected))
        with mock.patch('builtins.print'):
            self.assertEqual(sfa.compare(found, self.expected), [])
            found['entities']['datum']['rows'][0][-1] = 'D'
            del found['items']['Bore finish']
            self.assertEqual(sfa.compare(found, self.expected), ['datum', 'items'])

    def test_install_turns_dep_off_for_sfa_cl_even_with_the_toolkit_installed(self):
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, 'w') as zipped:
            zipped.writestr('sfa-cl.exe', b'MZ')
        payload = archive.getvalue()
        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.object(sfa, 'download', return_value=payload), \
                mock.patch.object(sfa, 'SHA256', hashlib.sha256(payload).hexdigest()), \
                mock.patch.object(sfa, 'ifcsvr_version', return_value=sfa.IFCSVR_VERSION), \
                mock.patch.object(sfa.subprocess, 'run') as run, \
                mock.patch('builtins.print'):
            sfa.install(directory)
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual(commands, [['powershell', '-NoProfile', '-NonInteractive', '-Command',
                                     'Set-ProcessMitigation -Name sfa-cl.exe -Disable DEP']])

    def test_a_kept_reading_is_the_form_an_expectation_takes(self):
        found = {'entities': {'datum': {'columns': ['name'], 'rows': [['Ø']]}}, 'items': {'Bore finish': ['datum']}}
        with tempfile.TemporaryDirectory() as directory:
            path = sfa.keep(found, 'out/p1-bracket-pmi.step', pathlib.Path(directory) / 'readings')
            self.assertEqual(path.name, 'p1-bracket-pmi-sfa.json')
            self.assertEqual(json.loads(path.read_text(encoding='utf-8')), found)
            self.assertEqual(sfa.compare(found, json.loads(path.read_text(encoding='utf-8'))), [])

    def test_the_check_refuses_to_run_beside_excel(self):
        with mock.patch.object(sfa, 'excel_running', return_value=True):
            with self.assertRaises(SystemExit) as stop:
                sfa.analyse('sfa-cl.exe', 'bracket.step', '.')
        self.assertIn('Excel is running', str(stop.exception))


if __name__ == '__main__':
    unittest.main()
