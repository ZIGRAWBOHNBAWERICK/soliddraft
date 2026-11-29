"""Failures must not accept an enumerated, software, fallback or unknown adapter, or blame the app for a hidden page."""

import io
from pathlib import Path
import plistlib
import struct
import tempfile
import unittest

try:
    from PIL import Image
except ImportError:  # CI lint has no Pillow; the Mac gates and `ci/run lint` on a Mac do.
    Image = None

from run import REFERENCE, compare_pictures, console_unlocked, harness_revision, picture, require_hardware, selected_native, srgb, wait_drawn


class AdapterGateTests(unittest.TestCase):
    def test_native_uses_selected_adapter_not_enumerated_hardware(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'render.log'
            log.write_text(
                '[INFO egui_wgpu] Adapter: backend: Vulkan, device_type: DiscreteGpu, name: "NVIDIA"\n'
                '[WARN egui_wgpu] Software rasterizer detected - loss of performance expected. '
                'backend: Vulkan, device_type: Cpu, name: "llvmpipe"\n', encoding='utf-8')
            adapter = selected_native(log)
            self.assertEqual(adapter['name'], '"llvmpipe"')
            with self.assertRaisesRegex(ValueError, 'Software or fallback'):
                require_hardware(adapter, {'Vulkan'})

    def test_browser_rejects_forced_software_even_if_reported_as_non_fallback(self):
        for adapter in (
            {'backend': 'WebGPU', 'vendor': 'google', 'architecture': 'swiftshader', 'fallback': False},
            {'backend': 'WebGPU', 'vendor': 'nvidia', 'fallback': True},
        ):
            with self.subTest(adapter=adapter), self.assertRaisesRegex(ValueError, 'Software or fallback'):
                require_hardware(adapter, {'WebGPU'})

    def test_browser_rejects_missing_adapter_identity_and_webgl(self):
        for adapter in (None, {'backend': 'WebGPU', 'fallback': False},
                        {'backend': 'WebGPU', 'vendor': 'nvidia', 'fallback': None},
                        {'backend': 'webgl2', 'description': 'NVIDIA'}):
            with self.subTest(adapter=adapter), self.assertRaises(ValueError):
                require_hardware(adapter, {'WebGPU'})

    def test_browser_accepts_identified_hardware(self):
        require_hardware({'backend': 'WebGPU', 'vendor': 'nvidia', 'fallback': False}, {'WebGPU'})
        require_hardware({'backend': 'WebGPU', 'vendor': 'apple', 'architecture': 'apple-m3',
                          'fallback': None}, {'WebGPU'})


class WebGpuSpellingTests(unittest.TestCase):
    """wgpu names the browser backend `BrowserWebGpu`; the page probe writes `WebGPU`."""

    def test_any_case_of_the_backend_is_matched(self):
        apple = {'vendor': 'apple', 'architecture': 'metal-3', 'fallback': None}
        for spelling in ('WebGPU', 'webgpu', 'BrowserWebGpu'):
            with self.subTest(spelling=spelling):
                require_hardware({'backend': spelling, **apple}, {spelling})
                require_hardware({'backend': spelling.upper(), **apple}, {spelling})
                require_hardware({'backend': spelling.lower(), **apple}, {spelling})

    def test_hardware_and_fallback_checks_still_apply_to_every_spelling(self):
        for adapter in (
            {'backend': 'BrowserWebGpu', 'vendor': 'google', 'architecture': 'swiftshader', 'fallback': False},
            {'backend': 'BrowserWebGpu', 'vendor': 'nvidia', 'fallback': True},
            {'backend': 'BrowserWebGpu', 'vendor': 'nvidia', 'fallback': None},
            {'backend': 'BrowserWebGpu', 'fallback': False},
            {'backend': 'BrowserWebGpu', 'vendor': 'apple', 'fallback': False, 'device_type': 'Cpu'},
            {'backend': 'Gl', 'vendor': 'apple', 'fallback': False},
            {'backend': 'webgl2', 'description': 'Apple GPU'},
        ):
            with self.subTest(adapter=adapter), self.assertRaises(ValueError):
                require_hardware(adapter, {'WebGPU', 'BrowserWebGpu'})


def display_p3_like():
    """A matrix and gamma 2.2 RGB profile with Display P3 primaries, built byte by byte so the
    sample needs no system profile."""
    def fixed(*values):
        return b''.join(struct.pack('>i', round(v * 65536)) for v in values)

    white = fixed(0.9642, 1.0, 0.8249)
    curve = b'curv\0\0\0\0' + struct.pack('>IH', 1, round(2.2 * 256)) + b'\0\0'
    tags = {b'wtpt': b'XYZ \0\0\0\0' + white, b'cprt': b'text\0\0\0\0test\0',
            b'desc': b'desc\0\0\0\0' + struct.pack('>I', 5) + b'test\0' + bytes(78),
            b'rTRC': curve, b'gTRC': curve, b'bTRC': curve}
    for name, primary in ((b'rXYZ', (0.5151, 0.2412, -0.0011)), (b'gXYZ', (0.2920, 0.6922, 0.0419)),
                          (b'bXYZ', (0.1571, 0.0666, 0.7841))):
        tags[name] = b'XYZ \0\0\0\0' + fixed(*primary)
    table, body = b'', b''
    start = 128 + 4 + 12 * len(tags)
    for name, data in tags.items():
        data += bytes(-len(data) % 4)
        table += name + struct.pack('>II', start + len(body), len(data))
        body += data
    header = bytearray(128)
    header[0:4] = struct.pack('>I', start + len(body))
    header[8:12] = struct.pack('>I', 0x02400000)
    header[12:24] = b'mntrRGB XYZ '
    header[36:40] = b'acsp'
    header[68:80] = white
    return bytes(header) + struct.pack('>I', len(tags)) + table + body


def expected_srgb(pixel):
    """The sRGB value of a `display_p3_like` pixel, from the profile's numbers alone."""
    primaries = ((0.5151, 0.2412, -0.0011), (0.2920, 0.6922, 0.0419), (0.1571, 0.0666, 0.7841))
    linear = [(value / 255) ** 2.2 for value in pixel]
    xyz = [sum(primaries[column][row] * linear[column] for column in range(3)) for row in range(3)]
    # XYZ (D50) to linear sRGB, the inverse of the Bradford-adapted sRGB primaries.
    inverse = ((3.1338561, -1.6168667, -0.4906146), (-0.9787684, 1.9161415, 0.0334540),
               (0.0719453, -0.2289914, 1.4052427))
    out = []
    for row in inverse:
        light = min(1.0, max(0.0, sum(weight * value for weight, value in zip(row, xyz))))
        out.append(round(255 * (12.92 * light if light <= .0031308 else 1.055 * light ** (1 / 2.4) - .055)))
    return tuple(out)


def profiled(color, size=(1200, 870)):
    image = Image.new('RGB', size, color)
    image.info['icc_profile'] = display_p3_like()
    return image


def save(image, path):
    image.save(path, icc_profile=image.info.get('icc_profile'))


@unittest.skipIf(Image is None, 'needs Pillow')
class ProfileConversionTests(unittest.TestCase):
    def test_a_profiled_sample_is_converted_to_srgb(self):
        for sample in ((140, 110, 100), (40, 80, 40), (120, 125, 127)):
            with self.subTest(sample=sample):
                converted = srgb(profiled(sample)).getpixel((0, 0))
                for got, want in zip(converted, expected_srgb(sample)):
                    self.assertAlmostEqual(got, want, delta=2, msg=f'{sample} -> {converted}')
        self.assertNotEqual(srgb(profiled((40, 80, 40))).getpixel((0, 0)), (40, 80, 40))

    def test_an_unprofiled_capture_is_unchanged(self):
        image = Image.new('RGBA', (8, 8), (40, 80, 40, 255))
        image.putpixel((3, 4), (200, 10, 20, 255))
        converted = srgb(image)
        self.assertEqual(converted.mode, 'RGB')
        self.assertEqual(converted.tobytes(), image.convert('RGB').tobytes())

    def test_a_capture_with_an_explicit_srgb_profile_is_unchanged(self):
        from PIL import ImageCms

        image = Image.new('RGB', (16, 16))
        image.putdata([(x * 16, (x * 7 + y * 13) % 256, 255 - y * 16) for y in range(16) for x in range(16)])
        image.info['icc_profile'] = ImageCms.ImageCmsProfile(ImageCms.createProfile('sRGB')).tobytes()
        self.assertEqual(srgb(image).tobytes(), image.convert('RGB').tobytes())

    def test_an_unreadable_profile_is_an_error_not_a_guess(self):
        image = Image.new('RGB', (2, 2), (1, 2, 3))
        image.info['icc_profile'] = b'not an ICC profile'
        with self.assertRaisesRegex(ValueError, 'Unreadable embedded ICC profile'):
            srgb(image)

    def test_the_masks_see_srgb_and_the_screenshot_file_is_kept(self):
        # A body whose red and blue differ by 0 in the capture's own values: under the
        # material rule it is invisible until the capture is converted to sRGB (blue - red = 18).
        def scene(path, body):
            image = profiled((235, 235, 235))
            image.paste(body, (400, 350, 800, 600))
            save(image, path)

        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            save(profiled((235, 235, 235)), folder / 'empty.png')
            scene(folder / 'part.png', (40, 80, 40))
            before = (folder / 'part.png').read_bytes()
            self.assertEqual(picture(folder / 'empty.png', folder / 'part.png').size, (64, 64))
            self.assertEqual((folder / 'part.png').read_bytes(), before)
            # The same pixels with no profile attached are read as sRGB, and no body shows.
            for name in ('empty', 'part'):
                with Image.open(folder / f'{name}.png') as image:
                    plain = image.convert('RGB')
                plain.info.pop('icc_profile')
                plain.save(folder / f'plain-{name}.png')
            with self.assertRaisesRegex(ValueError, 'No filled part'):
                picture(folder / 'plain-empty.png', folder / 'plain-part.png')


@unittest.skipIf(Image is None, 'needs Pillow')
class EvidenceTests(unittest.TestCase):
    def test_raw_captures_and_reference_are_kept_beside_the_srgb_readings(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            save(profiled((235, 235, 235)), folder / 'empty.png')
            image = profiled((235, 235, 235))
            image.paste((40, 80, 40), (400, 350, 800, 600))
            save(image, folder / 'p1.png')
            raw = {name: (folder / f'{name}.png').read_bytes() for name in ('empty', 'p1')}
            try:
                compare_pictures(folder)
            except ValueError:
                pass  # the synthetic body is not the P1 bracket; only the kept files matter here
            for name in ('empty', 'p1'):
                self.assertEqual((folder / f'{name}.png').read_bytes(), raw[name])
                with Image.open(folder / f'{name}-srgb.png') as kept:
                    self.assertEqual(kept.size, (1200, 870))
            self.assertEqual((folder / REFERENCE.name).read_bytes(), REFERENCE.read_bytes())
            with Image.open(folder / 'p1-srgb.png') as kept:
                self.assertEqual(kept.getpixel((500, 400)), srgb(image).getpixel((500, 400)))


class HarnessRevisionTests(unittest.TestCase):
    def test_the_revision_is_a_commit_with_a_dirty_mark_when_the_harness_has_edits(self):
        revision = harness_revision()
        if revision is None:
            self.skipTest('not a git checkout')
        self.assertRegex(revision, r'^[0-9a-f]{40}(-dirty)?$')


class BrowserSessionTests(unittest.TestCase):
    """A hidden page never draws, so the gate must say so instead of timing out on the app."""

    @staticmethod
    def registry(*sessions):
        return plistlib.dumps({'IOConsoleLocked': False, 'IOConsoleUsers': list(sessions)})

    def test_locked_session_is_refused(self):
        unlocked = {'kCGSSessionUserIDKey': 501, 'kCGSSessionOnConsoleKey': True}
        locked = {**unlocked, 'CGSSessionScreenIsLocked': True, 'CGSSessionScreenLockedTime': 1795789773}
        self.assertTrue(console_unlocked(self.registry(unlocked), 501))
        self.assertFalse(console_unlocked(self.registry(locked), 501))
        # Another user's unlocked session on the console does not make this user's Safari visible.
        self.assertFalse(console_unlocked(self.registry({**unlocked, 'kCGSSessionUserIDKey': 502}), 501))
        self.assertFalse(console_unlocked(self.registry({**unlocked, 'kCGSSessionOnConsoleKey': False}), 501))
        self.assertFalse(console_unlocked(self.registry(), 501))

    def test_timeout_on_a_hidden_page_names_the_hidden_page(self):
        # The Safari 27 record from a locked Mac: started, overlay hidden, canvas never configured.
        record = {'renderer': None, 'document': None, 'ready': True, 'status': None, 'visibility': 'hidden'}

        def viewport():
            return wait_drawn(lambda: record['renderer'] and record['ready'], 'the shipping Wasm viewport', record,
                              seconds=0.1)

        with self.assertRaisesRegex(RuntimeError, 'viewport: the page was hidden'):
            viewport()
        record['visibility'] = 'visible'
        with self.assertRaisesRegex(RuntimeError, r'^Timed out waiting for the shipping Wasm viewport$'):
            viewport()


if __name__ == '__main__':
    unittest.main()
