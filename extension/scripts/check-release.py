"""Check the downloaded VSIX set before either registry receives a package."""
import hashlib
import json
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from zipfile import ZipFile

TARGETS = ('darwin-arm64', 'linux-x64', 'linux-arm64', 'win32-x64', 'win32-arm64', '')
PACKAGE = json.loads((Path(__file__).resolve().parents[1] / 'package.json').read_text())


def check(folder, targets=TARGETS):
    version = PACKAGE['version']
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
            for field, key in [('name', 'Id'), ('publisher', 'Publisher'), ('version', 'Version')]:
                if manifest[field] != PACKAGE[field] or identity.get(key) != PACKAGE[field]:
                    raise ValueError(f"{field} mismatch in {name}")
            binaries = [f for f in files if f.startswith('extension/bin/')]
            exe = 'partscope-core.exe' if target.startswith('win32') else 'partscope-core'
            if binaries != ([f'extension/bin/{target}/{exe}'] if target else []):
                raise ValueError(f"Unexpected native payload in {name}")
        print(hashlib.sha256(path.read_bytes()).hexdigest(), name)


if __name__ == '__main__':
    check(Path(sys.argv[1]))
