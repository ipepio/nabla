"""Offline checks for the public AltStore Classic feed. No signing credentials."""
import copy
import hashlib
import io
import plistlib
import unittest
import zipfile

from scripts.altstore import build_source


def fixture(version='0.6.0', build='5', extra=None, **overrides) -> tuple[dict, bytes]:
    info = {
        'CFBundleName': 'Nabla Mobile', 'CFBundleIdentifier': 'com.ipepio.nabla.mobile',
        'CFBundleExecutable': 'Nabla Mobile', 'CFBundleShortVersionString': version,
        'CFBundleVersion': build, 'MinimumOSVersion': '16.0', 'DTPlatformName': 'iphoneos',
        'NSMicrophoneUsageDescription': 'Dictate locally.', 'NSCameraUsageDescription': 'Scan QR.',
        **overrides,
    }
    data = io.BytesIO()
    with zipfile.ZipFile(data, 'w') as archive:
        archive.writestr('Payload/Nabla Mobile.app/Info.plist', plistlib.dumps(info, fmt=plistlib.FMT_BINARY))
        archive.writestr('Payload/Nabla Mobile.app/Nabla Mobile', b'test')
        if extra:
            archive.writestr(extra, b'not executable')
    ipa = data.getvalue()
    name = f'Nabla_Mobile_{version}_aarch64.ipa'
    url = f'https://github.com/ipepio/nabla/releases/download/v{version}/{name}'
    asset = {'name': name, 'state': 'uploaded', 'size': len(ipa), 'digest': 'sha256:' + hashlib.sha256(ipa).hexdigest(),
             'browser_download_url': url}
    release = {'tag_name': 'v' + version, 'draft': False, 'prerelease': False, 'assets': [asset],
               'published_at': '2026-12-28T11:17:37Z', 'body': '# Nabla\n\nWhat changed.\n\n## Installers'}
    return release, ipa


def generate(args, previous=None):
    return build_source(*args, previous=previous, signing_info=lambda app: ['example.entitlement'])


class AltStoreTests(unittest.TestCase):
    def test_reads_real_binary_plist_and_declares_permissions(self):
        release, data = fixture()
        source = generate((release, data))
        self.assertEqual(source['news'], [])
        app, = source['apps']
        self.assertEqual(app['bundleIdentifier'], 'com.ipepio.nabla.mobile')
        self.assertEqual(app['appPermissions'], {
            'entitlements': ['example.entitlement'],
            'privacy': {'NSMicrophoneUsageDescription': 'Dictate locally.', 'NSCameraUsageDescription': 'Scan QR.'},
        })
        version, = app['versions']
        self.assertEqual(version['version'], '0.6.0')
        self.assertEqual(version['buildVersion'], '5')
        self.assertEqual(version['minOSVersion'], '16.0')
        self.assertEqual(version['date'], release['published_at'])
        self.assertEqual(version['size'], len(data))
        self.assertEqual(version['downloadURL'], release['assets'][0]['browser_download_url'])
        self.assertIn('What changed.', version['localizedDescription'])

    def test_retains_history_newest_first_and_does_not_duplicate_a_retry(self):
        old = generate(fixture())
        latest = fixture('0.10.0', '6')
        new = generate(latest, old)
        self.assertEqual(new, generate(latest, new))
        self.assertEqual([v['version'] for v in new['apps'][0]['versions']], ['0.10.0', '0.6.0'])
        self.assertEqual(len(old['apps'][0]['versions']), 1)
        with self.assertRaises(ValueError):
            generate(fixture('0.9.9', '7'), new)

    def test_rejects_nonpublic_wrong_or_tampered_builds(self):
        release, data = fixture()
        for change in [{'draft': True}, {'prerelease': True}, {'assets': []},
                       {'assets': release['assets'] * 2}, {'tag_name': 'v0.7.0'}]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                generate(({**release, **change}, data))
        for change in [{'size': 1}, {'digest': 'sha256:bad'}, {'state': 'starter'},
                       {'browser_download_url': 'https://example.org/nabla.ipa'}]:
            altered = copy.deepcopy(release)
            altered['assets'][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                generate((altered, data))
        with self.assertRaises(ValueError):
            generate((release, data[:-1] + b'x'))

    def test_new_build_at_same_url_replaces_the_unavailable_entry(self):
        previous = generate(fixture())
        next_feed = generate(fixture(build='6'), previous)
        current, = next_feed['apps'][0]['versions']
        self.assertEqual(current['buildVersion'], '6')
        with self.assertRaises(ValueError):
            generate(fixture(NSFaceIDUsageDescription='Unlock'), previous)

    def test_plist_identity_and_platform_must_match(self):
        for fields in [{'CFBundleIdentifier': 'com.example'}, {'CFBundleShortVersionString': '0.5.0'},
                       {'DTPlatformName': 'iphonesimulator'}, {'CFBundleVersion': 'bad'}]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                generate(fixture(**fields))

    def test_unexpected_packages_are_never_silently_advertised(self):
        for name in ['Payload/Other.app/Info.plist', 'Payload/Nabla Mobile.app/PlugIns/Other.appex/Info.plist', '../foo']:
            with self.subTest(name=name), self.assertRaises(ValueError):
                generate(fixture(extra=name))
