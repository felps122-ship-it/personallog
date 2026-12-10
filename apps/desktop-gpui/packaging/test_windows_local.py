import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zipfile

import windows_local


class WindowsLocalPackageTests(unittest.TestCase):
    def test_portable_package_keeps_native_dependencies_resources_and_checksums(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / 'release/desktop-gpui.exe'
            crt = root / 'crt'
            binary.parent.mkdir()
            crt.mkdir()
            pe = bytearray(128)
            pe[:2] = b'MZ'
            struct.pack_into('<I', pe, 60, 64)
            pe[64:70] = b'PE\0\0\x64\x86'
            binary.write_bytes(pe)
            (binary.parent / 'onnxruntime.dll').write_bytes(pe)
            for name in ('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll'):
                (crt / name).write_bytes(pe)
            result = windows_local.package(binary, crt, root / 'output')
            with zipfile.ZipFile(result) as archive:
                manifest = json.loads(archive.read('Personallog/manifest.json'))
                self.assertEqual(manifest['target'], 'x86_64-pc-windows-msvc')
                for name in ('Personallog.exe', 'onnxruntime.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll', 'README.txt', 'LICENSE.txt', 'sqlite-sync-LICENSE.txt', 'icons/stable.icns'):
                    content = archive.read('Personallog/' + name)
                    self.assertEqual(manifest['files'][name], hashlib.sha256(content).hexdigest())
                self.assertTrue(any('/notification-icons/' in name for name in archive.namelist()))
            self.assertEqual(result.with_suffix('.zip.sha256').read_text().split()[0], hashlib.sha256(result.read_bytes()).hexdigest())

            (crt / 'msvcp140.dll').unlink()
            with self.assertRaisesRegex(ValueError, 'Missing Visual C'):
                windows_local.package(binary, crt, root / 'missing-crt')
            pe[68:70] = b'\x4c\x01'
            binary.write_bytes(pe)
            with self.assertRaisesRegex(ValueError, 'Windows x64'):
                windows_local.package(binary, crt, root / 'wrong-arch')
