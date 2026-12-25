"""Run inside Blender by check-blender.py: import one .glb and compare what Blender shows.

blender --background --factory-startup --python blender-reads.py -- FILE.glb FILE.json
"""
import json
import math
import sys

import bpy
from mathutils import Vector


def srgb(linear):
    value = 12.92 * linear if linear <= 0.0031308 else 1.055 * linear ** (1 / 2.4) - 0.055
    return round(max(0.0, min(1.0, value)) * 255)


def colours(obj):
    found = set()
    for slot in obj.material_slots:
        shader = next(n for n in slot.material.node_tree.nodes if n.type == 'BSDF_PRINCIPLED')
        r, g, b = shader.inputs['Base Color'].default_value[:3]
        found.add(f'#{srgb(r):02X}{srgb(g):02X}{srgb(b):02X}')
    return found


def main():
    glb, expected = sys.argv[sys.argv.index('--') + 1:]
    with open(expected, encoding='utf-8') as file:
        expected = json.load(file)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    end_before = scene.frame_end
    bpy.ops.import_scene.gltf(filepath=glb)
    wrong = []

    fps = scene.render.fps / scene.render.fps_base
    parts = {}
    for name in expected['parts']:
        obj = bpy.data.objects.get(name)
        if obj is None or obj.type != 'MESH':
            wrong.append(f'no part named {name!r}; the file has {sorted(o.name for o in bpy.data.objects)}')
            continue
        parts[name] = obj
        if colours(obj) != set(expected['colours'][name]):
            wrong.append(f"{name}: colours {sorted(colours(obj))}, not {expected['colours'][name]}")
    meshes = sorted(o.name for o in bpy.data.objects if o.type == 'MESH')
    if meshes != sorted(expected['parts']):
        wrong.append(f"the parts are {meshes}, not {sorted(expected['parts'])}")
    camera = bpy.data.objects.get(expected['camera']) if expected['camera'] else None
    if expected['camera'] and (camera is None or camera.type != 'CAMERA'):
        wrong.append('no camera')
        camera = None

    worst = {}
    for moment in expected['moments']:
        frame = moment['time'] * fps
        scene.frame_set(int(math.floor(frame)), subframe=frame - math.floor(frame))
        bpy.context.view_layer.update()
        far = 0.0
        for name, obj in parts.items():
            wanted = moment['parts'][name]
            world = obj.matrix_world
            # The file's points are the part's, in metres; glTF's Y up is Blender's Z up.
            reach = wanted['reach'] / 1000
            for local, at in zip([(0, 0, 0), (reach, 0, 0), (0, reach, 0), (0, 0, reach)], wanted['probes']):
                found = world @ Vector((local[0], -local[2], local[1]))
                far = max(far, (found * 1000 - Vector(at)).length)
            placed = [world @ v.co for v in obj.data.vertices]
            for pick, side in ((min, 'low'), (max, 'high')):
                for k in range(3):
                    miss = abs(pick(p[k] for p in placed) * 1000 - wanted[side][k])
                    far = max(far, miss)
        if camera is not None:
            world = camera.matrix_world
            wanted, lens = moment['camera'], expected['lens']
            forward = (world.to_3x3() @ Vector((0, 0, -1))).normalized()
            # A turn of the camera counts as far as what it looks at, here a metre.
            far = max(far, (forward - Vector(wanted['forward'])).length * 1000)
            stands = (world.translation * 1000 - Vector(wanted['eye'])).length
            if camera.data.type == 'ORTHO':
                # Blender takes the wider side, which the file gives for a 16:9 picture.
                seen = camera.data.ortho_scale * 9 / 16 / 2
                far = max(far, stands, abs(seen * 1000 - wanted['half_height']))
                if not lens['orthographic']:
                    wrong.append('the camera has no perspective')
            elif lens['orthographic']:
                # A long lens standing in: what matters is how much it shows of what it looks
                # at, and that it looks there.
                to = Vector(wanted['target']) - world.translation * 1000
                half = to.dot(forward) * math.tan(camera.data.angle_y / 2)
                # The file's places are 32-bit floats: a lens metres off stands to their step.
                step = world.translation.length * 1000 * 2 ** -23
                far = max(far, abs(half - wanted['half_height']) - 2 * step * math.tan(camera.data.angle_y / 2),
                          (to - forward * to.dot(forward)).length - 2 * step)
                if math.degrees(camera.data.angle_y) > 2.01:
                    wrong.append(f'the camera sees {math.degrees(camera.data.angle_y)} degrees high')
            else:
                far = max(far, stands)
                if abs(math.degrees(camera.data.angle_y) - lens['fov']) > 0.01:
                    wrong.append(f'the camera sees {math.degrees(camera.data.angle_y)} degrees high')
        worst[moment['time']] = far
        if far > moment['within']:
            wrong.append(f"at {moment['time']} s: {far} mm off, more than {moment['within']}")

    # What the app tells the user to set by hand.
    length = expected['length']
    taken = {'end': scene.frame_end != end_before, 'camera': scene.camera is not None and camera is not None}
    print(f'{glb}: Blender {bpy.app.version_string}: {len(parts)} parts, length {length} s at {fps} fps')
    print('  farthest off, mm:', {time: round(far, 6) for time, far in worst.items()})
    print(f"  Blender took the end frame from the file: {taken['end']}; the camera: {taken['camera']}")
    if camera is not None and taken['camera']:
        wrong.append('Blender takes the camera by itself; the message says it does not')
    if length > 0 and taken['end']:
        wrong.append(f'Blender takes the length by itself (end frame {scene.frame_end}); the message says it does not')
    for line in wrong:
        print('  WRONG:', line)
    if wrong:
        sys.exit(1)


main()
