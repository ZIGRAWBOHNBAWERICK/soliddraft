"""The 3D PDF check's own geometry and decoding must be right before it judges a file."""
import importlib.util
import pathlib
import struct
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('check_pdf3d', ROOT / 'ci/check-pdf3d.py')
pdf3d = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pdf3d)

TRIANGLE = ([0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0])
# A tetrahedron, wound outward.
POINTS = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)]
FACES = [(0, 2, 1), (0, 1, 3), (1, 2, 3), (0, 3, 2)]


class Geometry(unittest.TestCase):
    def test_distance_to_a_triangle_by_face_edge_and_corner(self):
        for point, distance in [
            ([1.0, 1.0, 0.0], 0.0),
            ([1.0, 1.0, 2.5], 2.5),
            ([2.0, -3.0, 0.0], 3.0),
            ([-3.0, -4.0, 0.0], 5.0),
            ([4.0, 4.0, 0.0], 8 ** 0.5),
        ]:
            self.assertAlmostEqual(pdf3d.distance_to_triangle(point, *TRIANGLE), distance)

    def test_a_mesh_is_closed_only_with_every_edge_shared_the_opposite_way(self):
        self.assertTrue(pdf3d.closed(POINTS, FACES))
        self.assertFalse(pdf3d.closed(POINTS, FACES[:3]))
        self.assertFalse(pdf3d.closed(POINTS, FACES[:3] + [(0, 2, 3)]))

    def test_a_point_is_on_the_face_named_or_it_is_not(self):
        bore = {'cylinder': {'through': [30, 25, 0], 'along': [0, 0, 1], 'radius': 4}}
        self.assertTrue(pdf3d.on_face([34.0, 25.0, 12.0], bore))
        self.assertTrue(pdf3d.on_face([30.0, 21.0, 0.5], bore))
        self.assertFalse(pdf3d.on_face([34.1, 25.0, 12.0], bore))
        underside = {'plane': {'through': [0, 0, 0], 'normal': [0, 0, 1]}}
        self.assertTrue(pdf3d.on_face([30.0, 19.847, 0.0], underside))
        self.assertFalse(pdf3d.on_face([30.0, 19.847, 0.01], underside))


class Decoding(unittest.TestCase):
    def test_a_name_is_utf_16_with_its_mark(self):
        self.assertEqual(pdf3d.text_string('FEFF0042006F00720065002000D8'), 'Bore \u00d8')
        with self.assertRaises(SystemExit):
            pdf3d.text_string('0042')

    def test_blocks_are_stepped_by_their_padded_sizes(self):
        # Two blocks: five bytes of data padded to eight, then four with four of metadata.
        data = struct.pack('<III', 1, 5, 0) + b'abcde\0\0\0' + struct.pack('<III', 2, 4, 3) + b'wxyz' + b'm\0\0\0'
        self.assertEqual(list(pdf3d.blocks(data, 0, len(data))), [(1, 12, 5), (2, 32, 4)])
        with self.assertRaises(SystemExit):
            list(pdf3d.blocks(data + b'\0\0\0\0', 0, len(data) + 4))

    def test_a_cross_reference_entry_must_point_at_its_object(self):
        body = b'%PDF-1.7\n1 0 obj\n<< >>\nendobj\n'
        table = b'xref\n0 2\n0000000000 65535 f \n%010d 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n'
        good = body + table % (9, len(body))
        self.assertEqual(list(pdf3d.pdf_objects(good)), [1])
        with self.assertRaises(SystemExit):
            pdf3d.pdf_objects(body + table % (10, len(body)))


def block(kind, data):
    return struct.pack('<III', kind, len(data), 0) + data + b'\0' * (-len(data) % 4)


def name(text):
    return struct.pack('<H', len(text)) + text.encode()


def stream(order=('shader', 'material')):
    """A U3D stream of a header, one shader and the material it names."""
    parts = {
        'shader': block(0xFFFFFF53, name('Shader') + struct.pack('<If5I', 1, 0.0, 0x617, 0x606, 1, 0, 0) + name('Material')),
        'material': block(0xFFFFFF54, name('Material') + struct.pack('<I14f', 0x3F, *[0.5] * 14)),
    }
    body = b''.join(parts[key] for key in order)
    size = 12 + 32 + len(body)
    return block(0x00443355, struct.pack('<hhIIQId', -1, 0, 0x0C, size, size, 106, 0.001)) + body


class WhatAcrobatNeeds(unittest.TestCase):
    def test_a_shader_comes_before_the_material_it_names(self):
        self.assertEqual(pdf3d.read_u3d(stream()), (0.001, {}, {}))
        with self.assertRaises(SystemExit):
            pdf3d.read_u3d(stream(order=('material', 'shader')))


if __name__ == '__main__':
    unittest.main()
