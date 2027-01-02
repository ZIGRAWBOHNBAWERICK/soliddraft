"""The import score's judgement, on made-up answers: each fault must cost its own item."""
import copy
import json
import pathlib
import re
import sys
import tempfile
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
        'declared': {'solids': 1, 'shells': [], 'sets': False, 'uncertainty': 1e-5}, 'stopped': None, 'stages': stages,
        'occ': {'stopped': None, 'source': {'solids': [SOLID], 'loose_faces': 0}, 'whole': None, 'parts': {'0': {
            'part': {'solids': [SOLID], 'loose_faces': 0}, 'hole': {'solids': [SOLID | {'volume': 990.0, 'faces': 9}]},
            'drilled': [{'volume': 1000.0, 'cut': 10.0, 'shared': 10.0, 'front': 25.0}],
            'stray': 0.0}}}}))


def stage(facts, name):
    return next(s for s in facts['stages'] if s['stage'] == name)


def two():
    """A part of two bodies, the second 50 mm along, that has every point."""
    facts = good()
    for name in ('measured', 'reopened', 'hole', 'hole-reopened'):
        bodies = stage(facts, name)['bodies']
        bodies.append(moved(copy.deepcopy(BODY), 50.0) | {'body': 1})
    for solids in (facts['occ']['source']['solids'], facts['occ']['parts']['0']['part']['solids'],
                   facts['occ']['parts']['0']['hole']['solids']):
        solids.append(moved(copy.deepcopy(SOLID), 50.0))
    facts['occ']['parts']['0']['drilled'].append(dict(facts['occ']['parts']['0']['drilled'][0]))
    facts['declared']['solids'] = 2
    stage(facts, 'opened')['solids'] = 2
    return facts


def moved(body, by):
    """A body or a reading of one, `by` mm along x."""
    for at in (body, body.get('placed')):
        if at:
            at['centre'] = [at['centre'][0] + by, *at['centre'][1:]]
            at['box'] = [[p[0] + by, *p[1:]] for p in at['box']]
    if 'centres' in body:
        body['centres'] = [body['centre']]
    return body


def shown(facts, change, body=0):
    """Changes a body the same way in all SolidDraft said of it, as a fault of its reader would."""
    for one in facts['stages']:
        if one['stage'] in ('measured', 'reopened', 'hole', 'hole-reopened'):
            for each in one['bodies']:
                if each['body'] == body:
                    change(each)


def written(facts, change, body=0):
    """Changes what OpenCASCADE reads of a body in the written file, as a fault of the writer would."""
    change(facts['occ']['parts']['0']['part']['solids'][body])


def times(what, by):
    return lambda body: body.update({what: body[what] * by})


def along(by):
    return lambda body: moved(body, by)


def source(facts, body=0):
    return facts['occ']['source']['solids'][body]


def unsure(what, share):
    """OpenCASCADE's doubt of a source volume: 'volume_error' or 'spread'."""
    return lambda f: source(f).update({what: share * source(f)['volume']})


def sheet(body, faces=1):
    return {'body': body, 'solid': False, 'faces': faces, 'edges': 4, 'unmeasured': 'no volume',
            'tolerance': {'exact': True}}


def with_sheets(facts, faces, shells, loose=None):
    """SolidDraft's surface bodies of these face counts, beside a file whose surface models have
    shells of those, with what OpenCASCADE reads of it all."""
    facts['declared']['shells'] = list(shells)
    stage(facts, 'opened')['surfaces'] = len(faces)
    for name in ('measured', 'reopened'):
        stage(facts, name)['bodies'] += [sheet(1 + i, count) for i, count in enumerate(faces)]
    facts['occ']['source']['loose_faces'] = sum(shells) if loose is None else loose
    facts['occ']['parts']['0']['part']['loose_faces'] = sum(faces)
    return facts


class Planted(unittest.TestCase):
    """The faults planted by the check of this score, each of which once kept its point."""

    def judged(self, facts=None, prepare=None, fault=None, key=None):
        facts = facts or good()
        if prepare:
            prepare(facts)
        points, why = score.judge(copy.deepcopy(facts), key)
        self.assertEqual((False in points.values(), why), (False, {}) if not prepare else (False, why), 'before the fault')
        fault(facts)
        return score.judge(facts, key)

    def lost(self, item, facts=None, prepare=None, fault=None, key=None):
        points, why = self.judged(facts, prepare, fault, key)
        self.assertIs(points[item], False, (points, why))
        return why[item]

    def test_a_doubt_about_a_volume_excuses_nothing_outside_it(self):
        error, spread = unsure('volume_error', 2e-3), unsure('spread', 2e-3)
        half = lambda f: shown(f, times('volume', 0.5)) or written(f, times('volume', 0.5))
        inside_out = lambda f: shown(f, times('volume', -1.0))
        far = lambda by: lambda f: shown(f, along(by)) or written(f, along(by))
        writes_half = lambda f: written(f, times('volume', 0.5)) or written(f, lambda s: s.update(volume_error=2.0))
        for name, prepare, fault in (('half the volume', error, half), ('inside out', error, inside_out),
                                     ('half the volume written', None, writes_half), ('100 mm off', spread, far(100)),
                                     ('1 mm off', error, far(1))):
            with self.subTest(name):
                self.lost('shape', prepare=prepare, fault=fault)
        # Inside the doubt nothing is said, either way.
        points, why = self.judged(prepare=error, fault=lambda f: shown(f, times('volume', 1.0015)))
        self.assertEqual((points['shape'], why), (None, {'unjudged': score.NO_VOLUME}))

    def test_a_volume_that_is_plainly_wrong_is_lost(self):
        self.assertEqual(self.lost('shape', fault=lambda f: shown(f, times('volume', -1.0))), 'a volume is below zero')
        self.lost('shape', fault=lambda f: shown(f, times('area', 0.98)) or written(f, times('area', 0.98)))

    def test_an_area_outside_both_readings_is_lost(self):
        def meshed(facts):
            one = source(facts)
            one['meshed'] = {'volume': one['volume'], 'area': one['area'] * 1.006, 'centre': one['centre'],
                             'inertia': one['inertia']}
        self.lost('shape', prepare=meshed,
                  fault=lambda f: shown(f, times('area', 0.5)) or written(f, times('area', 0.5)))

    def test_a_body_written_elsewhere_is_seen_beside_one_whose_volume_is_unsure(self):
        for name, fault in (('alone', lambda f: written(f, along(100), 1)),
                            ('and the unsure one a little off',
                             lambda f: written(f, times('volume', 1.0015)) or written(f, along(100), 1))):
            with self.subTest(name):
                why = self.lost('shape', facts=two(), prepare=unsure('volume_error', 2e-3), fault=fault)
                self.assertEqual(why, score.WRITTEN_MOVED)

    def test_the_errors_of_reading_and_writing_do_not_add_up(self):
        self.lost('shape', fault=lambda f: shown(f, times('volume', 1.0009)) or written(f, times('volume', 1.0018)))

    def test_a_writer_that_leaves_a_surface_body_out_is_seen(self):
        facts = with_sheets(good(), [6], [6])
        why = self.lost('shape', facts=facts, fault=lambda f: f['occ']['parts']['0']['part'].update(loose_faces=0))
        self.assertEqual(why, 'the written STEP file leaves a loose surface out')

    def test_a_face_lost_from_a_surface_body_is_seen_when_the_shell_is_closed(self):
        facts = with_sheets(good(), [6], [6])
        # OpenCASCADE takes the file's closed shell for a body too.
        facts['occ']['source']['solids'].append(SOLID | {'shell': True, 'faces': 6, 'centres': [[50, 0, 0]]})
        def one_less(f):
            for name in ('measured', 'reopened'):
                stage(f, name)['bodies'][1]['faces'] = 5
            f['occ']['parts']['0']['part']['loose_faces'] = 5
        self.assertEqual(self.lost('opens', facts=facts, fault=one_less), 'a face of a loose surface is left out')

    def test_a_surface_face_is_counted_where_opencascade_fails_to_build_a_solid(self):
        facts = with_sheets(good(), [6], [6])
        facts['occ']['source'] = {'solids': [], 'loose_faces': 253}
        points, why = score.judge(facts)
        self.assertIs(points['opens'], True, why)
        stage(facts, 'measured')['bodies'][1]['faces'] = 5
        self.assertIs(score.judge(facts)[0]['opens'], False)

    def test_a_loose_surface_in_a_set_of_curves_is_no_body_too_many(self):
        facts = with_sheets(good(), [1], [], loose=1)
        facts['declared']['sets'] = True
        self.assertEqual(score.judge(facts)[1], {})

    def test_two_shells_of_one_surface_model_are_two_bodies(self):
        self.assertEqual(score.judge(with_sheets(good(), [1, 1], [1, 1]))[1], {})

    def test_a_solid_in_the_place_of_a_surface_is_seen(self):
        for name, faces in (('the same solid twice', 7), ('another solid', 6)):
            with self.subTest(name):
                facts = with_sheets(good(), [1], [1])
                self.assertEqual(score.judge(facts)[1], {})
                stage(facts, 'opened').update(solids=2, surfaces=0)
                for stage_name in ('measured', 'reopened'):
                    stage(facts, stage_name)['bodies'][1] = BODY | {'body': 1, 'faces': faces}
                points, why = score.judge(facts)
                self.assertEqual((points['opens'], why['opens']), (False, 'a solid the file does not have'))

    def test_what_soliddraft_cannot_weigh_is_lost_whatever_opencascade_reads(self):
        facts = good()
        facts['occ']['source']['solids'] = []
        def unweighed(f):
            for name in ('measured', 'reopened'):
                body = stage(f, name)['bodies'][0]
                del body['volume']
                body['unmeasured'] = 'The file does not say on which side the material is'
        unweighed(facts)
        points, why = score.judge(facts)
        self.assertEqual((points['shape'], why['shape']), (False, 'The file does not say on which side the material is'))

    def test_the_whole_assembly_is_checked_beside_a_body_that_is_not_judged(self):
        def assembled(total):
            facts = two()
            unsure('volume_error', 2e-3)(facts)
            shown(facts, times('volume', 1.0015))
            mass = {'mass_properties': {'volume_mm3': total}}
            facts['stages'].append({'stage': 'whole', 'mass': mass, 'reopened': mass, 'exported': {'ok': True}})
            facts['occ']['whole'] = {'solids': copy.deepcopy(facts['occ']['source']['solids'])}
            return score.judge(facts)[1]
        self.assertEqual(assembled(2001.5), {'unjudged': score.NO_VOLUME})
        self.assertEqual(assembled(1000.0).get('shape'), 'the whole assembly has another volume')


class HeadBack(unittest.TestCase):
    """The one named misread: only OpenCASCADE's reading of the source gives way."""
    KEY = ('assemblies', 'HEAD_BACK')

    def facts(self):
        pin = score.KNOWN_MISREAD[self.KEY]
        facts = good()
        for name in ('measured', 'reopened'):
            stage(facts, name)['bodies'][0].update(copy.deepcopy(pin))
        stage(facts, 'drawn')['bodies'][0].update(volume=pin['volume'], area=pin['area'], box=pin['box'])
        stage(facts, 'reopened')['drawn'][0].update(volume=pin['volume'], area=pin['area'], box=pin['box'])
        for name in ('hole', 'hole-reopened'):
            stage(facts, name)['bodies'][0].update(copy.deepcopy(pin) | {'volume': pin['volume'] - 10.0, 'faces': 9})
        stage(facts, 'hole')['drawn'][0].update(volume=pin['volume'] - 10.0, area=pin['area'], box=pin['box'])
        stage(facts, 'hole-reopened')['drawn'][0].update(volume=pin['volume'], area=pin['area'], box=pin['box'])
        read = SOLID | copy.deepcopy(pin) | {'placed': copy.deepcopy(pin), 'centres': [pin['centre']]}
        facts['occ']['source']['solids'] = [read | {'volume': 880933.0, 'area': 71281.0, 'spread': 213.0}]
        parts = facts['occ']['parts']['0']
        parts['part']['solids'] = [copy.deepcopy(read)]
        parts['hole']['solids'] = [copy.deepcopy(read) | {'volume': pin['volume'] - 10.0}]
        parts['drilled'][0].update(volume=pin['volume'])
        return facts

    def test_its_source_reading_is_replaced_by_what_its_surfaces_hold(self):
        self.assertIs(score.judge(self.facts())[0]['shape'], False)
        points, why = score.judge(self.facts(), self.KEY)
        self.assertEqual((points['shape'], why), (True, {}))

    def test_everything_soliddraft_shows_and_writes_is_still_held_to_it(self):
        half = lambda what: lambda f: shown(f, times(what, 0.5)) or written(f, times(what, 0.5))
        for name, fault in (('half the volume, written so', half('volume')), ('half the area', half('area')),
                            ('100 mm off, written so', lambda f: shown(f, along(100)) or written(f, along(100))),
                            ('only the written file 100 mm off', lambda f: written(f, along(100))),
                            ('only the written volume 1% off', lambda f: written(f, times('volume', 1.01)))):
            with self.subTest(name):
                facts = self.facts()
                fault(facts)
                points, why = score.judge(facts, self.KEY)
                self.assertIs(points['shape'], False, why)


class Dimple(unittest.TestCase):
    """A knob that OpenCASCADE reads as a dimple: only the box of its reading gives way."""
    KEY = ('census', '00008579')

    def facts(self):
        box = score.KNOWN_MISREAD[self.KEY]['box']
        facts = good()
        for name in ('measured', 'reopened', 'hole', 'hole-reopened'):
            stage(facts, name)['bodies'][0]['box'] = box
        stage(facts, 'drawn')['bodies'][0]['box'] = box
        for name in ('reopened', 'hole', 'hole-reopened'):
            stage(facts, name)['drawn'][0]['box'] = box
        # The source as OpenCASCADE reads it ends lower than its surfaces do.
        low = [box[0], [box[1][0], box[1][1], 0.0]]
        facts['occ']['source']['solids'] = [SOLID | {'box': low, 'placed': PLACE | {'box': low}}]
        parts = facts['occ']['parts']['0']
        for name in ('part', 'hole'):
            reading = parts[name]['solids'][0]
            reading.update(box=box, placed=PLACE | {'box': box})
        return facts

    def test_the_box_of_its_surfaces_stands_for_the_source(self):
        self.assertIs(score.judge(self.facts())[0]['shape'], False)
        points, why = score.judge(self.facts(), self.KEY)
        self.assertEqual((points['shape'], why), (True, {}))

    def test_a_dimple_written_or_shown_is_still_lost(self):
        box = score.KNOWN_MISREAD[self.KEY]['box']
        low = [box[0], [*box[1][:2], 0.0]]
        written = lambda f: f['occ']['parts']['0']['part']['solids'][0].update(box=low, placed=PLACE | {'box': low})
        seen = lambda f: stage(f, 'measured')['bodies'][0].update(box=low)
        for name, fault in (('written', written), ('shown', seen)):
            with self.subTest(name):
                facts = self.facts()
                fault(facts)
                points, why = score.judge(facts, self.KEY)
                self.assertIs(points['shape'], False, why)


class Pairing(unittest.TestCase):
    def test_a_broken_integral_does_not_pair_two_bodies_crosswise(self):
        def at(x, wide, volume, **more):
            place = {'centre': [x, 5.0, 5.0], 'box': [[x - wide, 0.0, 0.0], [x + wide, 10.0, 10.0]]}
            return SOLID | place | {'placed': PLACE | place, 'volume': volume} | more
        bodies = [BODY | at(0.0, 5, 1000.0), BODY | at(1.0, 6, 1200.0)]
        # The integrals are off so far that by volume each is the other's; the boxes are not.
        solids = [at(0.0, 5, 1190.0), at(1.0, 6, 1010.0)]
        for body, solid in score.pairs(bodies, solids):
            self.assertEqual(body['box'], solid['box'])

    def test_a_centre_no_reading_witnesses_is_not_judged(self):
        facts = good()
        # Both readings of OpenCASCADE's put it elsewhere, and neither finds its volume.
        source(facts).update(volume=1100.0, spread=200.0, centre=[5.1, 5.0, 5.0])
        source(facts)['placed']['centre'] = [5.1, 5.0, 5.0]
        points, why = score.judge(facts)
        self.assertEqual((points['shape'], why), (None, {'unjudged': score.NO_VOLUME}))


class Declared(unittest.TestCase):
    def test_each_shell_of_a_surface_model_is_counted_with_its_faces(self):
        text = """#1=SHELL_BASED_SURFACE_MODEL('two (shells), it''s',(#2,#3));
            #2=OPEN_SHELL('',(#10,#11));#3=ORIENTED_CLOSED_SHELL('',*,#4,.F.);#4=CLOSED_SHELL('',(#12));
            #5=FACE_BASED_SURFACE_MODEL('',(#6));#6=CONNECTED_FACE_SET('',(#13,#14,#15));
            #7=GEOMETRIC_SET('',(#16));#8=MANIFOLD_SOLID_BREP('',#9);"""
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / 'a.step'
            path.write_text(text)
            said = score.declared(path)
        self.assertEqual((said['solids'], said['shells'], said['sets']), (1, [2, 1, 3], True))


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
            f['declared'].update(shells=[faces])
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
            'a loose surface left out': (lambda f: f['declared'].update(shells=[1]), {'opens'}),
            'a loose surface only OpenCASCADE tells of': (lambda f: f['occ']['source'].update(loose_faces=1), {'opens'}),
            'a face of a loose surface left out': (lambda f: surface(f, 1) or f['declared'].update(shells=[2]), {'opens'}),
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
            facts['declared'].update(shells=[1] * surfaces)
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
        facts['declared'].update(shells=[1, 1])
        stage(facts, 'opened').update(solids=2, surfaces=1)
        promoted = BODY | {'body': 1, 'volume': 1000.0, 'area': 600.0}
        sheet = {'body': 2, 'solid': False, 'faces': 1, 'edges': 4, 'unmeasured': 'no volume',
                 'tolerance': {'exact': True}}
        for name in ('measured', 'reopened'):
            stage(facts, name)['bodies'] = [BODY, promoted | {'faces': 1}, sheet]
        one = SOLID | {'shell': True, 'faces': 1, 'volume': 1000.0, 'area': 600.0, 'centres': [[50, 0, 0]]}
        # Two closed shells in OpenCASCADE where SolidDraft took one surface for a solid.
        facts['occ']['source'] = {'solids': [SOLID, one, one], 'loose_faces': 2}
        facts['occ']['parts']['0']['part'] = {'solids': [SOLID, SOLID | {'volume': 1000.0, 'area': 600.0}], 'loose_faces': 1}
        points, why = score.judge(facts)
        self.assertIs(points['opens'], True, why)
        self.assertIsNone(points['shape'])
        self.assertIn(score.NO_SHELLS, why.values())

    def test_shell_faces_are_not_counted_as_loose_surface_faces(self):
        facts = good()
        facts['declared'].update(shells=[1, 1])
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
                facts['declared'].update(solids=1, shells=[7])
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

    def test_a_written_body_is_meshed_to_be_compared_like_with_like(self):
        def judged(written_volume):
            facts = good()
            source(facts).update(volume=1020.0, spread=30.0,
                                 meshed={'volume': 1000.0, 'area': 600.0, 'centre': PLACE['centre'],
                                         'inertia': PLACE['inertia']}, settled=True)
            written(facts, lambda s: s.update(volume=1040.0))
            written(facts, lambda s: s.update(meshed={'volume': written_volume, 'area': 600.0,
                                                      'centre': PLACE['centre'], 'inertia': PLACE['inertia']}))
            return score.judge(facts)[1].get('shape')
        # The integral of the written file is off, and its mesh is that of the source.
        self.assertIsNone(judged(1000.5))
        self.assertEqual(judged(1010.0), score.WRITTEN_VOLUME)

    def test_a_body_that_either_integral_places_is_in_place(self):
        off = {'centre': [5.2, 5.0, 5.0]}
        def judged(**more):
            facts = good()
            source(facts).update(off | more)
            source(facts)['placed'] = PLACE | off
            return score.judge(facts)[1].get('shape')
        plain = {'volume': 1000.4, 'centre': PLACE['centre'], 'inertia': PLACE['inertia']}
        self.assertEqual(judged(), score.MOVED)
        self.assertIsNone(judged(plain=plain))
        self.assertEqual(judged(plain=plain | off), score.MOVED)
        # A mesh that lost faces is no witness against an integral that finds the body's volume.
        mesh = {'volume': 700.0, 'area': 400.0, 'centre': [9.0, 5.0, 5.0], 'inertia': PLACE['inertia']}
        self.assertIsNone(judged(plain=plain, meshed=mesh, settled=True))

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
        facts['declared']['shells'] = [1]
        self.assertEqual(score.judge(facts)[1], {'opens': 'a loose surface is left out: It is open surfaces'})

    def test_an_answer_that_stops_keeps_what_was_said(self):
        said = score.heard([['reading', 'a.step'], ['source', {'solids': []}], ['whole', None], ['part', '0', {'solids': [1]}],
                            ['meshed', 0, 1], ['meshed', 0, 2]])
        self.assertEqual(said, {'source': {'solids': []}, 'whole': None, 'parts': {'0': {'part': {'solids': [1]}}},
                                'meshed': {0: 2}, 'spread': {}, 'settled': {}, 'written': {}})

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
