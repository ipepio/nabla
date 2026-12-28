#!/usr/bin/env python3
"""Render the AltStore Classic feed from a published GitHub release (macOS, no signing key)."""
import hashlib
import io
import json
import plistlib
import re
import stat
import subprocess
import sys
import tempfile
import zipfile
from datetime import datetime
from pathlib import Path, PurePosixPath

REPO = 'ipepio/nabla'
WEBSITE = f'https://github.com/{REPO}'
BUNDLE_ID = 'com.ipepio.nabla.mobile'
MAX_SIZE = 256 * 1024 * 1024


def ipa_asset(release: dict) -> dict:
    tag = release['tag_name']
    if release['draft'] or release['prerelease'] or not re.fullmatch(r'v\d+\.\d+\.\d+', tag):
        raise ValueError('Expected a published stable vX.Y.Z release')
    datetime.fromisoformat(release['published_at'].replace('Z', '+00:00'))
    name = f'Nabla_Mobile_{tag[1:]}_aarch64.ipa'
    assets = [a for a in release['assets'] if a['name'] == name]
    if len(assets) != 1:
        raise ValueError(f'Expected exactly one {name}')
    asset = assets[0]
    if (asset['state'] != 'uploaded' or not 0 < asset['size'] <= MAX_SIZE
            or asset['browser_download_url'] != f'{WEBSITE}/releases/download/{tag}/{name}'):
        raise ValueError('Missing or unexpected public IPA URL, size or status')
    return asset


def entitlements(app: Path) -> list:
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True)
    raw = subprocess.check_output(['codesign', '-d', '--entitlements', '-', '--xml', str(app)])
    return sorted(plistlib.loads(raw)) if raw.strip() else []


def inspect_ipa(data: bytes, signing_info):
    # Never execute IPA code. Reject additional targets until their permissions
    # can be accurately represented rather than advertising just the main app.
    with tempfile.TemporaryDirectory() as temp, zipfile.ZipFile(io.BytesIO(data)) as archive:
        entries = archive.infolist()
        if sum(e.file_size for e in entries) > MAX_SIZE or len(entries) > 10000:
            raise ValueError('Oversized IPA')
        for entry in entries:
            path = PurePosixPath(entry.filename)
            if (path.is_absolute() or '..' in path.parts or stat.S_ISLNK(entry.external_attr >> 16)
                    or any(p.endswith('.appex') for p in path.parts)):
                raise ValueError('Unsupported IPA layout')
        archive.extractall(temp)
        apps = list(Path(temp).rglob('*.app'))
        if len(apps) != 1 or apps[0].parent != Path(temp) / 'Payload':
            raise ValueError('Expected one application in Payload')
        app = apps[0]
        info = plistlib.loads((app / 'Info.plist').read_bytes())
        if (info['CFBundleIdentifier'] != BUNDLE_ID or info['DTPlatformName'] != 'iphoneos'
                or info['CFBundleExecutable'] != app.stem):
            raise ValueError('Unexpected bundle identity or platform')
        # zipfile does not preserve the executable bit required by codesign.
        (app / app.stem).chmod(0o755)
        permissions = {
            'entitlements': signing_info(app),
            'privacy': {k: v for k, v in info.items() if 'UsageDescription' in k},
        }
        return info, permissions


def order(version: dict):
    return tuple(tuple(map(int, version[key].split('.'))) for key in ('version', 'buildVersion'))


def build_source(release: dict, data: bytes, previous=None, signing_info=entitlements) -> dict:
    asset = ipa_asset(release)
    digest = hashlib.sha256(data).hexdigest()
    if len(data) != asset['size'] or asset['digest'] != 'sha256:' + digest:
        raise ValueError('IPA does not match the published asset')
    info, permissions = inspect_ipa(data, signing_info)
    tag = release['tag_name']
    if (info['CFBundleShortVersionString'] != tag[1:]
            or not re.fullmatch(r'\d+(?:\.\d+){0,2}', info['CFBundleVersion'])
            or not re.fullmatch(r'\d+(?:\.\d+){0,2}', info['MinimumOSVersion'])):
        raise ValueError('Invalid IPA version, build or minimum iOS version')
    notes = (release.get('body') or '').replace('\r\n', '\n')
    summary = next((p.strip() for p in notes.split('\n\n') if p.strip() and not p.startswith('#')), '')
    current = {
        'version': tag[1:], 'buildVersion': info['CFBundleVersion'],
        'date': release['published_at'], 'localizedDescription': summary,
        'downloadURL': asset['browser_download_url'], 'size': len(data),
        'minOSVersion': info['MinimumOSVersion'], 'sha256': digest,
    }
    history = []
    if previous is not None:
        old, = previous['apps']
        if old['bundleIdentifier'] != BUNDLE_ID:
            raise ValueError('Source identity changed')
        for entry in old['versions']:
            if order(entry) > order(current):
                raise ValueError('Refusing to downgrade the source')
            if entry['downloadURL'] == current['downloadURL']:
                # GitHub uses one URL per release tag. Do not retain an obsolete
                # build under the same URL or accept a silently replaced binary.
                if order(entry) == order(current) and entry['sha256'] != digest:
                    raise ValueError('Replaced IPA needs a new build number')
                continue
            history.append(entry)
    icon = f'https://raw.githubusercontent.com/{REPO}/{tag}/src-tauri/icons/icon.png'
    return {
        'name': 'Nabla', 'website': WEBSITE, 'iconURL': icon,
        'apps': [{
            'name': info['CFBundleName'], 'bundleIdentifier': BUNDLE_ID,
            'developerName': 'ipepio', 'iconURL': icon, 'category': 'developer',
            'subtitle': 'Use Nabla on your iPhone.',
            'localizedDescription': 'Pair your iPhone with Nabla on your computer. Follow chats, '
                                    'manage tasks and answer requests remotely. Optional speech '
                                    'models run on your phone. Agents and credentials stay on the workstation.',
            'versions': [current, *history], 'appPermissions': permissions,
        }],
        'news': [],
    }


def download(url: str) -> bytes:
    # Public URLs only. Never send a GitHub access token to the download redirect.
    return subprocess.check_output(['curl', '--disable', '--proto', '=https', '--fail', '--silent',
                                    '--show-error', '--location', '--retry', '3', '--max-time', '120',
                                    '--max-filesize', str(MAX_SIZE), url])


def main():
    if len(sys.argv) != 2:
        raise SystemExit('usage: python3 scripts/altstore.py github-release.json')
    path = Path(__file__).resolve().parents[1] / 'altstore.json'
    try:
        release = json.loads(Path(sys.argv[1]).read_text(encoding='utf-8'))
        previous = json.loads(path.read_text(encoding='utf-8')) if path.exists() else None
    except (OSError, ValueError) as error:
        raise SystemExit(f'Cannot load release or current feed: {error}') from error
    ipa = download(ipa_asset(release)['browser_download_url'])
    source = build_source(release, ipa, previous)
    if not download(source['iconURL']).startswith(b'\x89PNG\r\n\x1a\n'):
        raise ValueError('Missing release icon')
    print(json.dumps(source, indent=2, ensure_ascii=False))


if __name__ == '__main__':
    main()
