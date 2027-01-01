import unittest

from stable_release import select_release, verify_manifest
from release_products import notes, products


class Distribution(unittest.TestCase):
    def test_download_order_and_compatible_names(self):
        expected = ['rustle-windows-x86_64.exe', 'rustle-0.6.7-windows-x86_64.msi',
                    'rustle-macos-arm64.dmg', 'rustle-macos-x86_64.dmg',
                    'rustle-x86_64.AppImage', 'rustle_0.6.7_amd64.deb']
        self.assertEqual(products('0.6.7'), set(expected) | {'rustle-x86_64.AppImage.zsync'})
        body = notes('example/Rustle', 'v0.6.7')
        links = [body.index(f'/example/Rustle/releases/download/v0.6.7/{name})') for name in expected]
        self.assertEqual(links, sorted(links))
        self.assertNotIn('.zsync', body)
        preview = notes('example/Rustle', 'v0.6.7-rc1')
        self.assertNotIn('.deb', preview)
        self.assertIn('/v0.6.7-rc1/rustle-0.6.7-rc1-windows-x86_64.msi', preview)

    def test_stable_versions_are_compared_numerically(self):
        current = {"tag_name": "v0.5.10", "draft": False, "prerelease": False}
        older = current | {"tag_name": "v0.5.9"}
        releases = [[older, current | {"tag_name": "v0.6.0", "draft": True}],
                    [current, current | {"tag_name": "v0.7.0", "prerelease": True}]]
        self.assertEqual(select_release("v0.5.10", releases), current)
        for tag in ["v0.5.9", "v0.6.0", "v0.7.0", "v0.6.0-rc1", "v0.5.10\n", "main"]:
            with self.subTest(tag=tag), self.assertRaises(SystemExit):
                select_release(tag, releases)

    def test_asset_matches_manifest_exactly_once(self):
        artifact = {"name": "binary", "sha256": "digest"}
        manifest = {"schema_version": 1, "package": "rustle", "tag": "v1.0.0", "version": "1.0.0",
                    "channel": "stable", "artifacts": [artifact]}
        verify_manifest(manifest, "v1.0.0", "binary", "digest")
        for changes in [{"tag": "v1.0.1"}, {"channel": "preview"}, {"artifacts": []},
                        {"artifacts": [artifact, artifact]}, {"artifacts": [artifact | {"sha256": "wrong"}]}]:
            with self.subTest(changes=changes), self.assertRaises(SystemExit):
                verify_manifest(manifest | changes, "v1.0.0", "binary", "digest")
