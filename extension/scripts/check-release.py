"""Check the downloaded VSIX set before either registry receives a package."""
import argparse
import hashlib
import json
import xml.etree.ElementTree as ET
from pathlib import Path
from zipfile import ZipFile

TARGETS = ('darwin-arm64', 'linux-x64', 'linux-arm64', 'win32-x64', 'win32-arm64', '')
PACKAGE = json.loads((Path(__file__).resolve().parents[1] / 'package.json').read_text(encoding='utf-8'))


def check(folder, targets=TARGETS, publisher=None):
    version = PACKAGE['version']
    expected_publisher = publisher or PACKAGE['publisher']
    expected = {f"part-scope-{target + '-' if target else ''}{version}.vsix": target
                for target in targets}
    names = {p.name for p in folder.glob('*.vsix')}
    if names != expected.keys():
        raise ValueError(f"Missing or unexpected packages: {sorted(names ^ expected.keys())}")
    for name, target in expected.items():
        path = folder / name
        with ZipFile(path) as archive:
            files = archive.namelist()
            if len(set(files)) != len(files) or archive.testzip():
                raise ValueError(f"Duplicate or corrupt entry in {name}")
            manifest = json.loads(archive.read('extension/package.json'))
            identity = ET.fromstring(archive.read('extension.vsixmanifest')).find('.//{*}Identity')
            if identity is None or identity.get('TargetPlatform', '') != target:
                raise ValueError(f"Platform mismatch in {name}")
            expected_fields = [
                ('name', 'Id', PACKAGE['name']),
                ('publisher', 'Publisher', expected_publisher),
                ('version', 'Version', version),
            ]
            for field, key, expected_val in expected_fields:
                if manifest[field] != expected_val or identity.get(key) != expected_val:
                    raise ValueError(f"{field} mismatch in {name}: expected {expected_val}")
            binaries = [f for f in files if f.startswith('extension/bin/')]
            exe = 'partscope-core.exe' if target.startswith('win32') else 'partscope-core'
            if binaries != ([f'extension/bin/{target}/{exe}'] if target else []):
                raise ValueError(f"Unexpected native payload in {name}")
            if target and not target.startswith('win32'):
                mode = (archive.getinfo(binaries[0]).external_attr >> 16) & 0o7777
                if (mode & 0o111) == 0:
                    raise ValueError(f"Native binary {binaries[0]} in {name} is missing +x permission")
        print(hashlib.sha256(path.read_bytes()).hexdigest(), name)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description='Validate packaged PartScope .vsix artifacts.')
    parser.add_argument('folder', type=Path)
    parser.add_argument('--publisher', default=None, help='Expected publisher ID (defaults to extension/package.json)')
    args = parser.parse_args()
    check(args.folder, publisher=args.publisher)

