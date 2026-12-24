"""Retarget packaged .vsix archives to a different publisher namespace (e.g. Open VSX)."""
import json
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from zipfile import ZipFile, ZipInfo

PACKAGE = json.loads((Path(__file__).resolve().parents[1] / 'package.json').read_text(encoding='utf-8'))
IDENTITY_RE = re.compile(r'(<Identity\b[^>]*>)')


def clone_zipinfo(src_info: ZipInfo) -> ZipInfo:
    dst_info = ZipInfo(filename=src_info.filename, date_time=src_info.date_time)
    dst_info.compress_type = src_info.compress_type
    dst_info.comment = src_info.comment
    dst_info.extra = src_info.extra
    dst_info.create_system = src_info.create_system
    dst_info.internal_attr = src_info.internal_attr
    dst_info.external_attr = src_info.external_attr
    return dst_info


def rewrite_manifest_xml(raw_xml: str, old_publisher: str, new_publisher: str) -> str:
    attr_pattern = re.compile(r'(\bPublisher=")(' + re.escape(old_publisher) + r')(")')

    def replace_identity(match: re.Match[str]) -> str:
        tag = match.group(1)
        updated_tag, count = attr_pattern.subn(rf'\g<1>{new_publisher}\g<3>', tag, count=1)
        if count != 1:
            raise ValueError(f'Expected Publisher="{old_publisher}" in Identity tag, got: {tag}')
        return updated_tag

    updated_xml, tag_count = IDENTITY_RE.subn(replace_identity, raw_xml, count=1)
    if tag_count != 1:
        raise ValueError('Could not locate <Identity ...> tag in extension.vsixmanifest')

    identity = ET.fromstring(updated_xml).find('.//{*}Identity')
    if identity is None or identity.get('Publisher') != new_publisher:
        raise ValueError('XML verification failed after updating Publisher in extension.vsixmanifest')
    return updated_xml


def retarget_vsix(src_path: Path, dst_path: Path, new_publisher: str, old_publisher: str) -> None:
    saw_package_json = False
    saw_vsixmanifest = False
    with ZipFile(src_path, 'r') as src_zip, ZipFile(dst_path, 'w') as dst_zip:
        for info in src_zip.infolist():
            data = src_zip.read(info.filename)
            if info.filename == 'extension/package.json':
                manifest = json.loads(data.decode('utf-8'))
                if manifest.get('publisher') != old_publisher:
                    raise ValueError(
                        f"{src_path.name}: expected publisher '{old_publisher}', found '{manifest.get('publisher')}'"
                    )
                manifest['publisher'] = new_publisher
                data = (json.dumps(manifest, indent=2) + '\n').encode('utf-8')
                saw_package_json = True
            elif info.filename == 'extension.vsixmanifest':
                updated = rewrite_manifest_xml(data.decode('utf-8'), old_publisher, new_publisher)
                data = updated.encode('utf-8')
                saw_vsixmanifest = True
            dst_zip.writestr(clone_zipinfo(info), data, compress_type=info.compress_type)

    if not (saw_package_json and saw_vsixmanifest):
        raise ValueError(f'{src_path.name}: missing extension/package.json or extension.vsixmanifest')


def main(argv: list[str]) -> None:
    if len(argv) != 4:
        raise SystemExit('Usage: retarget-vsix-publisher.py <src_dir> <dst_dir> <publisher>')

    src_dir = Path(argv[1])
    dst_dir = Path(argv[2])
    new_publisher = argv[3].strip()
    if not new_publisher:
        raise ValueError('Target publisher must not be empty')

    old_publisher = PACKAGE['publisher']
    vsix_files = sorted(src_dir.glob('*.vsix'))
    if not vsix_files:
        raise ValueError(f'No .vsix files found in {src_dir}')

    dst_dir.mkdir(parents=True, exist_ok=True)
    for src_path in vsix_files:
        dst_path = dst_dir / src_path.name
        retarget_vsix(src_path, dst_path, new_publisher, old_publisher)
        print(f'Retargeted {src_path.name}: {old_publisher} -> {new_publisher}')


if __name__ == '__main__':
    main(sys.argv)
