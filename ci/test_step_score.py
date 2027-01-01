"""The import score's judgement, on made-up answers: each fault must cost its own item."""
import copy
import json
import pathlib
import re
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import step_score as score  # noqa: E402

PLACE = {'centre': [5.0, 5.0, 5.0], 'box': [[0.0, 0.0, 0.0], [10.0, 10.0, 10.0]],
         'inertia': [[16e3, 0.0, 0.0], [0.0, 17e3, 0.0], [0.0, 0.0, 18e3]]}
BODY = PLACE | {'body': 0, 'solid': True, 'faces': 7, 'edges': 15, 'volume': 1000.0, 'area': 600.0,
        'tolerance': {'exact': False, 'edges': 15, 'unmeasured': 0, 'widest_mm': 2e-7}}
MESH = {'body': 0, 'triangles': 90, 'left_out': 0, 'open_edges': 0, 'folded': 0, 'turned': 0, 'turned_area': 0.0,
        'volume': 995.0, 'area': 599.0, 'box': PLACE['box']}
HOLED = BODY | {'volume': 990.0, 'faces': 9}
SOLID = PLACE | {'placed': PLACE, 'volume': 1000.0, 'area': 600.0, 'valid': True, 'faces': 7, 'flat': 6,
         'centres': [[0, 0, 0]]}


def good():
    """One part that has every point."""
    at = {'part': 0, 'seconds': 1.0, 'peak_mb': 90.0}
    ok = {'ok': True}
    stages = [
        {'stage': 'opened', 'seconds': 1.0, 'peak_mb': 90.0, 'kind': 'part', 'parts': 1, 'problems': [],
         'solids': 1, 'surfaces': 0},
        at | {'stage': 'drawn', 'bodies': [MESH]},
        at | {'stage': 'measured', 'bodies': [BODY], 'failed': []},
        at | {'stage': 'exported', 'answer': ok},
        at | {'stage': 'reopened', 'bodies': [BODY], 'drawn': [MESH], 'failed': []},
        at | {'stage': 'hole', 'flat': 6, 'place': {'diameter': 2, 'depth': 4},
              'body': 0, 'answer': ok, 'bodies': [HOLED],
              'drawn': [MESH | {'volume': 985.0}], 'failed': []},
        at | {'stage': 'hole-exported', 'answer': ok},
        at | {'stage': 'hole-reopened', 'bodies': [HOLED], 'drawn': [MESH], 'failed': []},
    ]
    # Through text, so that no two places share one object.
    return json.loads(json.dumps({
        'declared': {'solids': 1, 'surfaces': 0, 'uncertainty': 1e-5}, 'stopped': None, 'stages': stages,
        'occ': {'stopped': None, 'source': {'solids': [SOLID], 'loose_faces': 0}, 'whole': None, 'parts': {'0': {
            'part': {'solids': [SOLID], 'loose_faces': 0}, 'hole': {'solids': [SOLID | {'volume': 990.0, 'faces': 9}]},
            'drilled': [{'volume': 1000.0, 'cut': 10.0, 'shared': 10.0, 'front': 25.0}],
            'stray': 0.0}}}}))


def stage(facts, name):
    return next(s for s in facts['stages'] if s['stage'] == name)


class Judgement(unittest.TestCase):
    def lost(self, change):
        facts = good()
        change(facts)
        points, why = score.judge(facts)
        self.assertEqual(set(why) - {'unjudged'}, {i for i in score.ITEMS if points[i] is False}, why)
        return {item for item in score.ITEMS if points[item] is False}

    def test_a_good_part_has_every_point(self):
        points, why = score.judge(good())
        self.assertEqual((set(points.values()), why), ({True}, {}))

    def test_a_hole_in_a_body_that_was_not_weighed_is_judged_by_the_written_files(self):
        def unweighed(facts):
            for name in ('measured', 'reopened'):
                body = stage(facts, name)['bodies'][0]
                del body['volume']
                body['unmeasured'] = 'not closed'
        self.assertEqual(self.lost(unweighed), {'shape'})
        drilled_less = lambda f: unweighed(f) or f['occ']['parts']['0']['drilled'][0].update(cut=5.0, shared=5.0)
        self.assertEqual(self.lost(drilled_less), {'shape', 'hole'})

    def test_each_fault_costs_its_item(self):
        def solids(count):
            return lambda f: f['declared'].update(solids=count) or f['occ']['source'].update(solids=[SOLID] * count)

        def mesh(**wrong):
            return lambda f: stage(f, 'drawn')['bodies'][0].update(wrong)
        def written(name):
            return lambda f: f['occ']['parts']['0'][name]['solids'][0]

        def stopped(count):
            return lambda f: f.update(stages=f['stages'][:count], stopped='drawing takes over 300 s')
        def surface(f, faces):
            sheet = {'body': 1, 'solid': False, 'faces': faces, 'edges': 4, 'unmeasured': 'no volume', 'tolerance': {'exact': True}}
            f['declared'].update(surfaces=1)
            f['stages'][0].update(surfaces=1)
            f['occ']['source'].update(loose_faces=faces)
            f['occ']['parts']['0']['part'].update(loose_faces=faces)
            for name in ('measured', 'reopened'):
                stage(f, name)['bodies'].append(dict(sheet))
        moved = {'centre': [5.0, 5.0, 5.1]}
        cases = {
            'a body that lies elsewhere': (lambda f: stage(f, 'measured')['bodies'][0].update(moved)
                                           or stage(f, 'reopened')['bodies'][0].update(moved), {'shape'}),
            'a bore that lies elsewhere': (lambda f: [solid.update(inertia=[[16e3, 9e2, 0.0], [9e2, 17e3, 0.0], [0.0, 0.0, 18e3]])
                                                      for solid in (f['occ']['source']['solids'][0], f['occ']['source']['solids'][0]['placed'])],
                                           {'shape'}),
            'a body written elsewhere': (lambda f: written('part')(f).update(moved), {'shape'}),
            'a body reopened elsewhere': (lambda f: stage(f, 'reopened')['bodies'][0].update(moved), {'reopens'}),
            'a drawing that lies elsewhere': (mesh(box=[[0.0, 0.0, 1.0], [10.0, 10.0, 11.0]]), {'draws'}),
            'a loose surface left out': (lambda f: f['declared'].update(surfaces=1), {'opens'}),
            'a loose surface only OpenCASCADE tells of': (lambda f: f['occ']['source'].update(loose_faces=1), {'opens'}),
            'a face of a loose surface left out': (lambda f: surface(f, 1) or f['occ']['source'].update(loose_faces=2), {'opens'}),
            'a loose surface not written': (lambda f: surface(f, 1) or f['occ']['parts']['0']['part'].update(loose_faces=0), {'shape'}),
            # The volumes agree within what they scatter: only the points tell.
            'a written file without its hole': (lambda f: f['occ']['parts']['0'].update(stray=0.4), {'hole'}),
            'a stop after opening': (stopped(1), set(score.ITEMS) - {'opens'}),
            'a missing body': (solids(2), {'opens', 'shape'}),
            # 1% off: a wrong volume that no picture can show.
            'a volume 1% off': (lambda f: f['occ']['source']['solids'][0].update(volume=1010.0), {'shape'}),
            'an assembly that stops before its parts': (
                lambda f: stopped(1)(f) or f['stages'][0].update(kind='assembly') or [f['stages'][0].pop(k) for k in ('solids', 'surfaces')],
                set(score.ITEMS)),
            'a wrong volume': (lambda f: f['occ']['source']['solids'][0].update(volume=1002.0), {'shape'}),
            'an invalid file': (lambda f: f['occ']['parts']['0']['part']['solids'][0].update(valid=False), {'shape'}),
            'a missing face': (mesh(left_out=1, open_edges=4), {'draws'}),
            'an open mesh': (mesh(open_edges=4), {'draws'}),
            'a folded face': (mesh(folded=3, turned=2, turned_area=0.5), {'draws'}),
            'another part of a surface': (mesh(volume=800.0), {'draws'}),
            'an edge with no gap': (lambda f: stage(f, 'measured')['bodies'][0]['tolerance'].update(unmeasured=1),
                                    {'tolerance'}),
            'a face lost by a save': (lambda f: stage(f, 'reopened')['bodies'][0].update(faces=6), {'reopens'}),
            'a refused hole': (lambda f: stage(f, 'hole').update(answer={'refused': 'no'}), {'hole'}),
            'a hole larger than the drill': (lambda f: stage(f, 'hole')['bodies'][0].update(volume=980.0), {'hole'}),
            'a hole of another size': (lambda f: f['occ']['parts']['0']['drilled'][0].update(cut=5.0, shared=5.0), {'hole'}),
        }
        for name, (change, items) in cases.items():
            with self.subTest(name):
                self.assertEqual(self.lost(change), items)

    def test_a_file_that_does_not_open_has_no_point(self):
        def refuse(facts):
            facts['stages'] = [{'stage': 'refused', 'why': 'Face #12 is 0.5 mm off'}]
        self.assertEqual(self.lost(refuse), set(score.ITEMS))

    def test_a_hole_that_cuts_the_wall_behind_the_drill_says_so(self):
        facts = good()
        stage(facts, 'hole')['bodies'][0]['volume'] = 975.0
        facts['occ']['parts']['0']['hole']['solids'][0]['volume'] = 975.0
        self.assertEqual(score.judge(facts)[1]['hole'], 'the hole also cuts what stands in front of its face')

    def test_a_part_that_exports_only_after_its_hole_is_still_judged(self):
        facts = good()
        stage(facts, 'exported')['answer'] = {'refused': 'no'}
        facts['occ']['parts']['0'].update(part=None, drilled=None)
        self.assertEqual(set(score.judge(facts)[1]), {'shape'})

    def test_what_stops_half_way_loses_what_it_did_not_reach(self):
        def stop(facts):
            facts['stages'] = facts['stages'][:4]
            facts['stopped'] = 'saving and reopening takes over 300 s'
        self.assertEqual(self.lost(stop), {'reopens', 'hole'})

    def test_opencascade_is_no_witness_where_it_reads_less(self):
        facts = good()
        facts['occ']['source']['solids'] = []
        points, why = score.judge(facts)
        self.assertIsNone(points['shape'])
        self.assertIn('unjudged', why)

    def test_a_solid_opencascade_cannot_build_does_not_lose_the_loose_surfaces(self):
        for surfaces in (0, 1):
            facts = good()
            facts['declared'].update(surfaces=surfaces)
            stage(facts, 'opened').update(surfaces=surfaces)
            if surfaces:
                sheet = {'body': 1, 'solid': False, 'faces': 1, 'edges': 4, 'unmeasured': 'no volume',
                         'tolerance': {'exact': True}}
                stage(facts, 'measured')['bodies'].append(sheet)
                stage(facts, 'reopened')['bodies'].append(sheet)
            # OpenCASCADE failed to build the declared solid and left its faces loose.
            facts['occ']['source'] = {'solids': [], 'loose_faces': 253}
            points, why = score.judge(facts)
            self.assertIs(points['opens'], True, why)
            self.assertIsNone(points['shape'])
            self.assertIn('unjudged', why)

    def test_a_promoted_shell_count_opencascade_cannot_reconcile_is_not_lost(self):
        facts = good()
        facts['declared'] = {'solids': 1, 'surfaces': 2, 'uncertainty': 1e-5}
        stage(facts, 'opened').update(solids=2, surfaces=1)
        promoted = BODY | {'body': 1, 'volume': 1000.0, 'area': 600.0}
        sheet = {'body': 2, 'solid': False, 'faces': 1, 'edges': 4, 'unmeasured': 'no volume',
                 'tolerance': {'exact': True}}
        for name in ('measured', 'reopened'):
            stage(facts, name)['bodies'] = [BODY, promoted, sheet]
        one = SOLID | {'shell': True, 'faces': 1, 'volume': 1000.0, 'area': 600.0, 'centres': [[50, 0, 0]]}
        # Two closed shells in OpenCASCADE where SolidDraft took one surface for a solid.
        facts['occ']['source'] = {'solids': [SOLID, one, one], 'loose_faces': 2}
        facts['occ']['parts']['0']['part']['solids'] = [SOLID, SOLID | {'volume': 1000.0, 'area': 600.0}]
        points, why = score.judge(facts)
        self.assertIs(points['opens'], True, why)
        self.assertIsNone(points['shape'])
        self.assertIn(score.NO_SHELLS, why.values())

    def test_shell_faces_are_not_counted_as_loose_surface_faces(self):
        facts = good()
        facts['declared'] = {'solids': 1, 'surfaces': 2, 'uncertainty': 1e-5}
        stage(facts, 'opened').update(solids=1, surfaces=2)
        sheets = [{'body': 1, 'solid': False, 'faces': 1, 'edges': 4, 'unmeasured': 'no volume',
                   'tolerance': {'exact': True}},
                  {'body': 2, 'solid': False, 'faces': 1, 'edges': 4, 'unmeasured': 'no volume',
                   'tolerance': {'exact': True}}]
        for name in ('measured', 'reopened'):
            stage(facts, name)['bodies'] = [BODY, *sheets]
        shell = SOLID | {'shell': True, 'faces': 1, 'volume': 1000.0, 'area': 600.0}
        facts['occ']['source'] = {'solids': [SOLID, shell], 'loose_faces': 3}
        points, why = score.judge(facts)
        self.assertIs(points['opens'], True, why)

    def test_an_adaptive_volume_error_beyond_tolerance_is_unjudged_not_lost(self):
        facts = good()
        facts['occ']['source']['solids'][0].update(volume=1005.0, volume_error=6.0)
        self.assertIsNone(score.judge(facts)[0]['shape'])
        facts['occ']['source']['solids'][0].update(volume=1010.0, volume_error=1.0)
        self.assertIs(score.judge(facts)[0]['shape'], False)

    def test_a_written_volume_covered_by_the_source_spread_is_unjudged(self):
        facts = good()
        facts['occ']['source']['solids'][0].update(volume=1010.0, spread=20.0)
        points, why = score.judge(facts)
        self.assertIsNone(points['shape'])
        self.assertIn(score.NO_VOLUME, why.values())
        self.assertNotIn(score.WRITTEN_VOLUME, why.values())

    def test_a_volume_that_ran_out_of_mesh_is_unjudged_not_lost(self):
        facts = good()
        facts['occ']['source']['solids'][0].update(volume=1010.0)
        facts['occ']['fine_stopped'] = 'takes over 4096 MB'
        points, why = score.judge(facts)
        self.assertIsNone(points['shape'])
        self.assertIn('unjudged', why)

    def test_the_known_head_back_misread_uses_the_written_body_not_the_source(self):
        facts = good()
        facts['occ']['source']['solids'][0].update(volume=880933.0, area=71281.0, spread=213.0)
        self.assertIs(score.judge(facts)[0]['shape'], False)
        points, why = score.judge(facts, ('assemblies', 'HEAD_BACK'))
        self.assertIs(points['shape'], True, why)
        # A file written back wrongly is still caught.
        wrong = copy.deepcopy(facts)
        wrong['occ']['parts']['0']['part']['solids'][0].update(volume=1010.0)
        self.assertIs(score.judge(wrong, ('assemblies', 'HEAD_BACK'))[0]['shape'], False)

    def test_an_area_matching_one_opencascade_reading_while_they_disagree_is_not_lost(self):
        facts = good()
        facts['occ']['source']['solids'][0].update(
            meshed={'volume': 1010.0, 'area': 610.0, 'centre': PLACE['centre'], 'inertia': PLACE['inertia']})
        self.assertIs(score.judge(facts)[0]['shape'], True)
        facts['stages'][2]['bodies'][0]['area'] = 605.0
        stage(facts, 'reopened')['bodies'][0]['area'] = 605.0
        facts['occ']['parts']['0']['part']['solids'][0]['area'] = 605.0
        points, why = score.judge(facts)
        self.assertIsNone(points['shape'])
        self.assertIn(score.NO_AREA, why.values())

    def test_a_volume_that_moves_with_the_point_it_is_summed_about_is_no_witness(self):
        def judged(volume, spread):
            facts = good()
            facts['occ']['source']['solids'][0].update(volume=volume, spread=spread)
            # The written files have the same faces.
            for name, less in (('part', 0.0), ('hole', 10.0)):
                facts['occ']['parts']['0'][name]['solids'][0].update(volume=volume - less)
            points, why = score.judge(facts)
            return points['shape'], why
        self.assertEqual(judged(1005.0, 6.0), (None, {'unjudged': score.NO_VOLUME}))
        # A difference larger than it moves is still a fault, and so is one of the area.
        self.assertEqual(judged(1005.0, 4.0)[1], {'shape': 'volume differs from OpenCASCADE'})
        facts = good()
        facts['occ']['source']['solids'][0].update(volume=1005.0, spread=6.0, area=700.0)
        self.assertEqual(score.judge(facts)[1]['shape'], 'area differs from OpenCASCADE')

    def test_a_closed_shell_taken_for_a_solid_is_held_to_it(self):
        def shell(taken, volume=1000.0):
            def change(facts):
                facts['declared'].update(solids=1, surfaces=1)
                facts['occ']['source'].update(solids=[SOLID, SOLID | {'shell': True}], loose_faces=7)
                stage(facts, 'opened').update(solids=1 + taken, surfaces=1 - taken)
                stage(facts, 'measured')['bodies'] = [BODY, BODY | {'body': 1, 'solid': taken, 'volume': volume}]
                facts['occ']['parts']['0']['part'] = {'solids': [SOLID] * (1 + taken), 'loose_faces': 0 if taken else 7}
            return change
        for taken in (True, False):
            self.assertFalse({'opens', 'shape'} & self.lost(shell(taken)), taken)
        self.assertIn('shape', self.lost(shell(True, volume=900.0)))

    def test_mirror_images_are_told_apart_by_how_their_material_is_spread(self):
        leaning = lambda by: [[16e3, by, 0.0], [by, 17e3, 0.0], [0.0, 0.0, 18e3]]
        solids = [SOLID | {'inertia': leaning(by), 'placed': PLACE | {'inertia': leaning(by)}} for by in (900.0, -900.0)]
        bodies = [BODY | {'inertia': leaning(by)} for by in (-900.0, 900.0)]
        for body, solid in score.pairs(bodies, solids):
            self.assertEqual(body['inertia'], solid['inertia'])

    def test_a_body_is_paired_by_its_place_before_its_size(self):
        def at(x, volume, what=SOLID):
            place = {'centre': [x, 5.0, 5.0], 'box': [[x - 5, 0.0, 0.0], [x + 5, 10.0, 10.0]]}
            return what | place | {'volume': volume} | ({'placed': PLACE | place} if what is SOLID else {})
        # The integral puts the first 0.7% up, so by size alone it is the other's.
        solids = [at(5.0, 1007.0), at(55.0, 1001.0)]
        paired = [(body['centre'][0], solid['centre'][0]) for body, solid in
                  score.pairs([at(5.0, 1000.0, BODY), at(55.0, 1001.0, BODY)], solids)]
        self.assertEqual(sorted(paired), [(5.0, 5.0), (55.0, 55.0)])

    def test_the_mesh_is_the_witness_of_where_a_body_lies(self):
        off = {'centre': [5.2, 5.0, 5.0]}
        solid = SOLID | off | {'placed': PLACE | off}
        mesh = {'volume': 1000.0, 'area': 600.0, 'centre': [5.0, 5.0, 5.0], 'inertia': PLACE['inertia']}

        def judged(change, stopped=None):
            facts = good()
            facts['occ']['source']['solids'] = [solid | change]
            facts['occ']['fine_stopped'] = stopped
            points, why = score.judge(facts)
            return points['shape'], why
        # The integral alone puts it elsewhere, and so does a mesh that agrees with it.
        self.assertEqual(judged({}), (False, {'shape': score.MOVED}))
        self.assertEqual(judged({'meshed': mesh | off, 'settled': True}), (False, {'shape': score.MOVED}))
        self.assertEqual(judged({'meshed': mesh, 'settled': True}), (True, {}))
        # A mesh stopped short of its answer is no verdict.
        self.assertEqual(judged({}, 'takes over 300 s'), (None, {'unjudged': score.NO_MESH}))
        self.assertEqual(judged({'meshed': mesh | off}, 'takes over 300 s'), (None, {'unjudged': score.NO_MESH}))

    def test_a_written_volume_is_held_to_any_reading_of_the_source(self):
        def judged(shown, **source):
            facts = good()
            facts['occ']['source']['solids'] = [SOLID | source]
            stage(facts, 'measured')['bodies'][0]['volume'] = shown
            return score.judge(facts)[1].get('shape')
        # The integral of the source is off, and its fine mesh holds what was written.
        self.assertEqual(judged(1010.0, volume=1010.0), score.WRITTEN_VOLUME)
        self.assertIsNone(judged(1010.0, volume=1010.0, meshed={'volume': 1000.0, 'area': 600.0}))
        self.assertEqual(judged(-1000.0), 'a volume is below zero')
        # Stopped short of its answer, the mesh that could tell is no verdict either.
        facts = good()
        facts['occ']['source']['solids'] = [SOLID | {'volume': 1010.0}]
        facts['occ']['fine_stopped'] = 'takes over 300 s'
        stage(facts, 'measured')['bodies'][0]['volume'] = 1010.0
        points, why = score.judge(facts)
        self.assertEqual((points['shape'], why['unjudged']), (None, score.NO_MESH))

    def test_a_body_with_no_edge_has_no_gap_to_state(self):
        facts = good()
        stage(facts, 'measured')['bodies'][0]['tolerance'] = {'exact': False, 'edges': 0, 'unmeasured': 0, 'widest_mm': None}
        stage(facts, 'reopened')['bodies'][0]['tolerance'] = stage(facts, 'measured')['bodies'][0]['tolerance']
        self.assertNotIn('tolerance', score.judge(facts)[1])

    def test_a_solid_rejected_before_the_hole_is_not_the_holes_fault(self):
        def judged(before, after):
            facts = good()
            part = facts['occ']['parts']['0']
            part['part']['solids'].append(SOLID | {'valid': before})
            part['hole']['solids'].append(SOLID | {'valid': after})
            return score.judge(facts)[1].get('hole')
        self.assertIsNone(judged(False, False))
        self.assertEqual(judged(True, False), 'after the hole the solid is not valid in OpenCASCADE')

    def test_a_reader_that_finds_other_solids_is_no_witness_of_the_hole(self):
        facts = good()
        facts['occ']['source']['solids'] *= 2
        facts['occ']['parts']['0']['hole']['solids'][0]['valid'] = False
        points, why = score.judge(facts)
        self.assertEqual((points['hole'], why), (None, {'unjudged': score.NOT_WHOLE}))
        # What SolidDraft says of the hole itself still counts.
        stage(facts, 'hole')['answer'] = {'refused': 'no'}
        self.assertEqual(score.judge(facts)[1]['hole'], 'no')

    def test_what_opencascade_never_said_is_no_fault_and_no_full_mark(self):
        def judged(change):
            facts = good()
            facts['occ']['stopped'] = 'takes over 300 s'
            change(facts['occ'])
            points, why = score.judge(facts)
            return {i for i in score.ITEMS if points[i] is None}, why, score.full({'points': points, 'why': why})
        said = {'unjudged': 'OpenCASCADE takes over 300 s'}
        self.assertEqual(judged(lambda occ: occ.update(source=None, parts={})), ({'shape', 'hole'}, said, False))
        self.assertEqual(judged(lambda occ: occ['parts']['0'].pop('hole')), ({'hole'}, said, False))
        self.assertEqual(judged(lambda occ: occ['parts']['0'].pop('stray')), ({'hole'}, said, False))
        # What it did say still counts.
        self.assertIn('shape', judged(lambda occ: occ['source']['solids'][0].update(volume=1002.0) or occ['parts'].clear())[1])

    def test_alike_bodies_turned_two_ways_are_told_apart(self):
        turned = {'box': [[0.0, 0.0, 4.0], [10.0, 10.0, 6.0]], 'inertia': [[16e3, 0.0, 0.0], [0.0, 16e3, 0.0], [0.0, 0.0, 30e3]]}
        flat = SOLID | turned | {'placed': PLACE | turned}
        found = list(score.pairs([BODY, BODY | turned], [flat, SOLID]))
        self.assertEqual([score.astray(a, b) for a, b in found], [False, False])
        self.assertTrue(score.astray(BODY, flat))

    def test_a_set_of_curves_that_is_not_read_is_no_lost_body(self):
        facts = good()
        facts['stages'][0]['problems'] = ["Body 2: This STEP body's surfaces could not be read. Body 3: It is open surfaces."]
        self.assertEqual(score.judge(facts)[1], {})
        facts['declared']['surfaces'] = 1
        self.assertEqual(score.judge(facts)[1], {'opens': 'a loose surface is left out: It is open surfaces'})

    def test_an_answer_that_stops_keeps_what_was_said(self):
        said = score.heard([['reading', 'a.step'], ['source', {'solids': []}], ['whole', None], ['part', '0', {'solids': [1]}],
                            ['meshed', 0, 1], ['meshed', 0, 2]])
        self.assertEqual(said, {'source': {'solids': []}, 'whole': None, 'parts': {'0': {'part': {'solids': [1]}}},
                                'meshed': {0: 2}, 'spread': {}, 'settled': {}})

    def test_an_assembly_has_its_parts_where_the_file_has_them(self):
        facts = good()
        two = [SOLID | {'centres': [[0, 0, 0], [50, 0, 0]]}]
        facts['stages'].append({'stage': 'whole', 'mass': {'mass_properties': {'volume_mm3': 2000.0}},
                                'reopened': {'mass_properties': {'volume_mm3': 2000.0}}, 'exported': {'ok': True}})
        facts['occ']['source']['solids'], facts['occ']['whole'] = two, {'solids': copy.deepcopy(two)}
        self.assertEqual(score.judge(facts)[1], {})
        facts['occ']['whole']['solids'][0]['centres'][1][0] = 49
        self.assertEqual(set(score.judge(facts)[1]), {'shape'})

    def test_one_cause_reads_one_way(self):
        self.assertEqual(score.worded('Face #12 is 0.5 mm off.'), score.worded('Face #7 is 1.25e-3 mm off'))


class Meshes(unittest.TestCase):
    def answers(self, volumes):
        """The answers for meshes holding these volumes, and how many meshes were asked for."""
        asked = []

        def measures():
            for volume in volumes:
                asked.append(volume)
                yield [volume, 600.0, 5.0, 5.0, 5.0] + [1.0] * 9
        return [answer['volume'] for answer in score.led(measures())], len(asked)

    def test_two_coarse_meshes_that_agree_are_followed_by_a_finer_one(self):
        # The first two answers agree on 100 and the finer meshes go on to 101.
        answers, asked = self.answers([100.0, 100.0, 100.0, 100.75, 101.0])
        self.assertEqual((asked, answers[:2], round(answers[-1], 2)), (5, [100.0, 100.0], 101.08))

    def test_three_answers_that_agree_need_no_finer_mesh(self):
        self.assertEqual(self.answers([100.0] * 5), ([100.0] * 3, 4))


class Lists(unittest.TestCase):
    def test_every_file_has_an_address_and_a_hash(self):
        for name, count in {'3d-builds': 422, 'census': 3000, 'assemblies': 17}.items():
            files = score.rows(name)
            self.assertEqual((len(files), len({f['id'] for f in files})), (count, count), name)
            for row in files:
                self.assertRegex(row['sha256'], r'^[0-9a-f]{64}$')
                self.assertTrue(row['address'] == 'archive' or re.match(r'https://\S+$', row['address']), row)


if __name__ == '__main__':
    unittest.main()
